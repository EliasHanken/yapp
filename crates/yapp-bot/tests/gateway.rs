//! The gateway client against a scripted server: it opens the gateway with its token in
//! the `Authorization` header and never puts it in a frame, stops for good when the
//! server refuses the token, handles each event once and acks it, reconnects with backoff after a drop, resumes (an event
//! re-sent after a lost ack is acked again but not handled twice), and stops for good
//! when its token is revoked or another connection takes over. A server that goes silent is
//! left for a new connection.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use yapp_bot::gateway::{Options, run};
use yapp_bot::types::{DeliveryId, EventEnvelope};
use yapp_bot::{Bot, BotToken, Client, Error};
use yapp_protocol::bot_gateway::{BotClientFrame, BotServerFrame, close};

const TOKEN: &str = "yapp_b_gateway-test-token-never-logged";
const GOLDEN: &str = include_str!("../../protocol/tests/golden/event_message_created.json");

type Ws = WebSocketStream<TcpStream>;

fn event() -> EventEnvelope {
    let mut e: EventEnvelope = serde_json::from_str(GOLDEN).unwrap();
    e.delivery_id = DeliveryId::new();
    e
}

fn ready() -> BotServerFrame {
    let e = event();
    BotServerFrame::Ready {
        installation_id: e.installation_id,
        app_id: e.app_id,
        workspace_id: e.workspace_id,
    }
}

/// Accept a connection, checking it opened with the token as its bearer.
async fn accept(listener: &TcpListener) -> Ws {
    let (tcp, _) = listener.accept().await.unwrap();
    tokio_tungstenite::accept_hdr_async(tcp, |request: &Request, response: Response| {
        let bearer = request.headers().get("authorization").unwrap();
        assert_eq!(bearer, &format!("Bearer {TOKEN}"));
        Ok(response)
    })
    .await
    .unwrap()
}

/// Refuse the next connection with `status`, as the server does a bad token.
async fn refuse(listener: &TcpListener, status: u16) {
    let (tcp, _) = listener.accept().await.unwrap();
    let refused = tokio_tungstenite::accept_hdr_async(tcp, move |_: &Request, _: Response| {
        let mut answer = ErrorResponse::new(None);
        *answer.status_mut() = StatusCode::from_u16(status).unwrap();
        Err(answer)
    })
    .await;
    assert!(refused.is_err());
}

async fn recv(ws: &mut Ws) -> BotClientFrame {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("a frame in time")
            .expect("open")
            .unwrap();
        if let Message::Text(text) = msg {
            assert!(
                !text.contains(TOKEN),
                "the token is never in a frame: {text}"
            );
            return BotClientFrame::decode(&text).unwrap();
        }
    }
}

async fn send(ws: &mut Ws, frame: &BotServerFrame) {
    ws.send(Message::text(serde_json::to_string(frame).unwrap()))
        .await
        .unwrap();
}

/// The server's first frame: `ready`.
async fn say_ready(ws: &mut Ws) {
    send(ws, &ready()).await;
}

async fn acked(ws: &mut Ws) -> DeliveryId {
    let BotClientFrame::Ack { delivery_id } = recv(ws).await;
    delivery_id
}

async fn close_with(ws: &mut Ws, code: u16) {
    ws.close(Some(CloseFrame {
        code: code.into(),
        reason: "".into(),
    }))
    .await
    .unwrap();
}

#[tokio::test]
async fn it_resumes_after_a_drop_without_handling_an_event_twice_and_stops_when_revoked() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let handled = Arc::new(Mutex::new(Vec::<DeliveryId>::new()));
    let seen = Arc::clone(&handled);
    let bot = Bot::new(Client::new(&server, BotToken::new(TOKEN).unwrap()).unwrap()).on_event(
        move |_client, e| {
            let seen = Arc::clone(&seen);
            async move {
                seen.lock().unwrap().push(e.delivery_id);
                Ok(())
            }
        },
    );
    let options = Options {
        min_backoff: Duration::from_millis(10),
        max_backoff: Duration::from_millis(50),
        ready_timeout: Duration::from_secs(5),
        ..Options::default()
    };
    let running = tokio::spawn(run(Arc::new(bot), options));

    // 1. The server restarts before saying ready: the bot comes back.
    let mut ws = accept(&listener).await;
    close_with(&mut ws, close::SERVER_RESTART).await;
    drop(ws);

    // 2. One event, handled and acked; then the connection drops (the ack never counted).
    let first = event();
    let mut ws = accept(&listener).await;
    say_ready(&mut ws).await;
    send(
        &mut ws,
        &BotServerFrame::Event {
            event: Box::new(first.clone()),
        },
    )
    .await;
    assert_eq!(acked(&mut ws).await, first.delivery_id);
    drop(ws);

    // 3. Resume: the server sends what it hadn't had acked, then what's new.
    let second = event();
    let mut ws = accept(&listener).await;
    say_ready(&mut ws).await;
    for e in [&first, &second] {
        send(
            &mut ws,
            &BotServerFrame::Event {
                event: Box::new(e.clone()),
            },
        )
        .await;
    }
    let mut acks = vec![acked(&mut ws).await, acked(&mut ws).await];
    acks.sort();
    let mut want = vec![first.delivery_id, second.delivery_id];
    want.sort();
    assert_eq!(acks, want, "both acked, the re-sent one too");

    // 4. The token is revoked: the bot stops, and says why.
    close_with(&mut ws, close::REVOKED).await;
    let ended = tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .expect("stops")
        .unwrap();
    assert!(matches!(ended, Err(Error::TokenRefused(_))), "{ended:?}");

    assert_eq!(
        *handled.lock().unwrap(),
        vec![first.delivery_id, second.delivery_id],
        "each event handled once, in order"
    );
}

#[tokio::test]
async fn a_handler_that_fails_is_not_acked_and_runs_again_when_resent() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let tries = Arc::new(Mutex::new(0_u32));
    let count = Arc::clone(&tries);
    let bot = Bot::new(Client::new(&server, BotToken::new(TOKEN).unwrap()).unwrap()).on_event(
        move |_client, _e| {
            let count = Arc::clone(&count);
            async move {
                let mut n = count.lock().unwrap();
                *n += 1;
                if *n == 1 {
                    Err(Error::Network("the first try fails".into()))
                } else {
                    Ok(())
                }
            }
        },
    );
    let running = tokio::spawn(run(Arc::new(bot), Options::default()));

    let e = event();
    let mut ws = accept(&listener).await;
    say_ready(&mut ws).await;
    let frame = BotServerFrame::Event {
        event: Box::new(e.clone()),
    };
    send(&mut ws, &frame).await;
    // No ack comes for the failed try: the server would re-send after its ack timeout.
    let nothing = tokio::time::timeout(Duration::from_millis(300), ws.next()).await;
    assert!(nothing.is_err(), "no ack for a failed handler: {nothing:?}");
    send(&mut ws, &frame).await;
    assert_eq!(acked(&mut ws).await, e.delivery_id);
    assert_eq!(*tries.lock().unwrap(), 2);

    close_with(&mut ws, close::REPLACED).await;
    let ended = tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(ended, Err(Error::Replaced)), "{ended:?}");
}

#[tokio::test]
async fn a_token_the_server_refuses_stops_the_bot() {
    for status in [401, 403] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        let bot = Bot::new(Client::new(&server, BotToken::new(TOKEN).unwrap()).unwrap());
        let running = tokio::spawn(run(Arc::new(bot), Options::default()));
        refuse(&listener, status).await;
        let ended = tokio::time::timeout(Duration::from_secs(5), running)
            .await
            .expect("stops, no retry")
            .unwrap();
        assert!(
            matches!(ended, Err(Error::TokenRefused(_))),
            "{status}: {ended:?}"
        );
    }
}

#[tokio::test]
async fn what_a_newer_server_sends_is_skipped_or_acked_and_the_bot_carries_on() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let bot = Bot::new(Client::new(&server, BotToken::new(TOKEN).unwrap()).unwrap());
    let running = tokio::spawn(run(Arc::new(bot), Options::default()));

    let mut ws = accept(&listener).await;
    say_ready(&mut ws).await;
    // A frame type this build doesn't know: skipped, the connection stays.
    ws.send(Message::text(r#"{"type":"draining","in_secs":30}"#))
        .await
        .unwrap();
    // An event type it doesn't know: acked (no handler wants it), so it isn't re-sent
    // forever.
    let mut newer = serde_json::to_value(event()).unwrap();
    newer["type"] = "channel.created".into();
    newer["data"] = serde_json::json!({ "channel": { "name": "help" } });
    let id: DeliveryId = serde_json::from_value(newer["delivery_id"].clone()).unwrap();
    ws.send(Message::text(
        serde_json::json!({ "type": "event", "event": newer }).to_string(),
    ))
    .await
    .unwrap();
    assert_eq!(acked(&mut ws).await, id);
    // And what it knows still works on the same connection.
    let e = event();
    send(
        &mut ws,
        &BotServerFrame::Event {
            event: Box::new(e.clone()),
        },
    )
    .await;
    assert_eq!(acked(&mut ws).await, e.delivery_id);

    close_with(&mut ws, close::REPLACED).await;
    let ended = tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(ended, Err(Error::Replaced)), "{ended:?}");
}

/// The server was away when the bot asked for its panels: it asks again as soon as it's
/// connected, not half a minute later.
#[tokio::test]
async fn once_its_connected_the_bot_looks_after_its_panels_at_once() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let client = Client::new(&server, BotToken::new(TOKEN).unwrap()).unwrap();
    let panel = yapp_bot::Panel::new("list", |_, _| async {
        Ok(yapp_bot::PanelPage::new().text("Hello"))
    });
    let running = tokio::spawn(Bot::new(client).panel(&panel).run());

    // Everything but the gateway is answered with a 503.
    let mut asked = 0;
    let mut gateway = None;
    let first = async |asked: &mut u32, gateway: &mut Option<TcpStream>| {
        let (mut tcp, _) = listener.accept().await.unwrap();
        let mut start = [0; 32];
        while tcp.peek(&mut start).await.unwrap() < start.len() {
            tokio::task::yield_now().await;
        }
        if start.starts_with(b"GET /v1/bot/me") {
            let mut request = vec![0; 4096];
            let _ = tcp.read(&mut request).await.unwrap();
            let away = "HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\n\
                        Content-Length: 0\r\n\r\n";
            tcp.write_all(away.as_bytes()).await.unwrap();
            *asked += 1;
        } else {
            *gateway = Some(tcp);
        }
    };
    while asked == 0 || gateway.is_none() {
        first(&mut asked, &mut gateway).await;
    }
    // The bot has read that answer by then.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(asked, 1);
    let ws = tokio_tungstenite::accept_async(gateway.take().unwrap()).await;
    let mut ws = ws.unwrap();
    say_ready(&mut ws).await;
    let again = async {
        while asked < 2 {
            first(&mut asked, &mut gateway).await;
        }
    };
    let soon = tokio::time::timeout(Duration::from_secs(5), again).await;
    running.abort();
    soon.expect("it asks again once it's connected");
}

/// Sleep and routers cut a connection without a word: nothing says that it's gone.
#[tokio::test]
async fn it_leaves_a_server_that_went_silent_and_stays_with_a_quiet_one() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let bot = Bot::new(Client::new(&server, BotToken::new(TOKEN).unwrap()).unwrap());
    let options = Options {
        min_backoff: Duration::from_millis(10),
        max_backoff: Duration::from_millis(50),
        ready_timeout: Duration::from_secs(5),
        ping_every: Duration::from_millis(100),
        silent_for: Duration::from_millis(600),
    };
    let running = tokio::spawn(run(Arc::new(bot), options));

    // It takes the call and says nothing at all; then no more after `ready`.
    let (mute, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut silent = accept(&listener).await;
    say_ready(&mut silent).await;
    let mut quiet = tokio::time::timeout(Duration::from_secs(5), accept(&listener))
        .await
        .expect("a new connection");
    drop((mute, silent));

    // This one has nothing to tell either, but it's there: it reads, so it answers pings.
    say_ready(&mut quiet).await;
    let stays = tokio::time::timeout(Duration::from_secs(2), listener.accept());
    tokio::select! {
        none = stays => assert!(none.is_err(), "it left a server that's there"),
        () = async { while let Some(Ok(_)) = quiet.next().await {} } => panic!("it hung up"),
    }
    running.abort();
}
