//! Live lines on the wire, against a scripted server that is both the gateway and the bot API:
//! the bot sends when the server says that somebody looks, with its token and never in a frame,
//! stops when nobody does, and begins anew after a new connection.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use futures_util::SinkExt;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use yapp_bot::gateway::{Options, run};
use yapp_bot::types::{AppId, ChannelId, InstallationId, WorkspaceId};
use yapp_bot::{Bot, BotToken, Client, LiveLines};
use yapp_protocol::bot_gateway::BotServerFrame;

const TOKEN: &str = "yapp_b_live-lines-test-token-never-logged";

/// What the server is told to do next.
enum Say {
    Frame(BotServerFrame),
    /// Drop the gateway connection: the bot comes back.
    Drop,
}

/// A post as it came: its first line and what was in it.
type Post = (String, Value);

/// Serve one bot: `say` goes to its gateway, and what it posts comes back.
async fn serve(
    listener: TcpListener,
    mut say: mpsc::UnboundedReceiver<Say>,
    posts: mpsc::UnboundedSender<Post>,
) {
    let (gateways, mut gateway) = mpsc::unbounded_channel::<TcpStream>();
    let accept = async {
        loop {
            let (mut tcp, _) = listener.accept().await.unwrap();
            let head = head(&mut tcp).await;
            if head.to_ascii_lowercase().contains("upgrade: websocket") {
                gateways.send(tcp).unwrap();
                continue;
            }
            assert!(head.contains(&format!("Bearer {TOKEN}")), "{head}");
            let posts = posts.clone();
            tokio::spawn(async move {
                let post = post(&mut tcp, &head).await;
                let answer = "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n";
                tcp.write_all(answer.as_bytes()).await.unwrap();
                let _ = posts.send(post);
            });
        }
    };
    let speak = async {
        while let Some(tcp) = gateway.recv().await {
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let ready = BotServerFrame::Ready {
                installation_id: InstallationId::new(),
                app_id: AppId::new(),
                workspace_id: WorkspaceId::new(),
            };
            send(&mut ws, &ready).await;
            loop {
                match say.recv().await {
                    Some(Say::Frame(frame)) => send(&mut ws, &frame).await,
                    Some(Say::Drop) => break,
                    None => return,
                }
            }
        }
    };
    tokio::join!(accept, speak);
}

async fn send(ws: &mut tokio_tungstenite::WebSocketStream<TcpStream>, frame: &BotServerFrame) {
    let text = serde_json::to_string(frame).unwrap();
    assert!(!text.contains(TOKEN));
    ws.send(Message::text(text)).await.unwrap();
}

/// A request's head, without taking it off the connection: a gateway's is read again by the
/// WebSocket library.
async fn head(tcp: &mut TcpStream) -> String {
    let mut buf = vec![0; 8192];
    loop {
        let n = tcp.peek(&mut buf).await.unwrap();
        let seen = String::from_utf8_lossy(&buf[..n]);
        if let Some((head, _)) = seen.split_once("\r\n\r\n") {
            return head.to_owned();
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn post(tcp: &mut TcpStream, head: &str) -> Post {
    let length = head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        (name.eq_ignore_ascii_case("content-length")).then(|| value.trim().parse::<usize>().ok())?
    });
    let mut all = vec![0; head.len() + 4 + length.unwrap_or(0)];
    tcp.read_exact(&mut all).await.unwrap();
    let body = serde_json::from_slice(&all[head.len() + 4..]).unwrap_or(Value::Null);
    (head.lines().next().unwrap_or_default().to_owned(), body)
}

fn watching(channel: ChannelId, on: bool) -> Say {
    Say::Frame(BotServerFrame::Watching {
        channel_id: channel,
        panel_id: "server".into(),
        sheet: "log".into(),
        on,
    })
}

async fn next(posts: &mut mpsc::UnboundedReceiver<Post>) -> Post {
    let post = tokio::time::timeout(Duration::from_secs(10), posts.recv()).await;
    post.expect("a post in time").unwrap()
}

#[tokio::test]
async fn lines_go_while_the_server_says_that_somebody_looks() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let (say, said) = mpsc::unbounded_channel();
    let (posted, mut posts) = mpsc::unbounded_channel();
    tokio::spawn(serve(listener, said, posted));

    let channel = ChannelId::new();
    let log = LiveLines::new("server", "log");
    log.write(channel, "a");
    log.write(channel, "b");
    let client = Client::new(&server, BotToken::new(TOKEN).unwrap()).unwrap();
    let bot = Bot::new(client).live_lines(&log);
    let options = Options {
        min_backoff: Duration::from_millis(20),
        max_backoff: Duration::from_millis(50),
        ..Options::default()
    };
    tokio::spawn(run(std::sync::Arc::new(bot), options));

    // Somebody looks at another bot's idea of a sheet: nothing happens.
    say.send(Say::Frame(BotServerFrame::Watching {
        channel_id: channel,
        panel_id: "server".into(),
        sheet: "other".into(),
        on: true,
    }))
    .unwrap();
    say.send(watching(channel, true)).unwrap();
    let (request, body) = next(&mut posts).await;
    let path = format!("POST /v1/bot/channels/{channel}/panels/server/lines/log ");
    assert!(request.starts_with(&path), "{request}");
    assert_eq!(body, json!({ "start": true, "lines": ["a", "b"] }));

    log.write(channel, "c");
    assert_eq!(next(&mut posts).await.1, json!({ "lines": ["c"] }));

    say.send(watching(channel, false)).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    log.write(channel, "d");
    let quiet = tokio::time::timeout(Duration::from_millis(1500), posts.recv()).await;
    assert!(quiet.is_err(), "nobody looks: {quiet:?}");

    // A new connection: the server says again that somebody looks, and the last lines go
    // again as a beginning.
    say.send(watching(channel, true)).unwrap();
    let again = json!({ "start": true, "lines": ["a", "b", "c", "d"] });
    assert_eq!(next(&mut posts).await.1, again);
    say.send(Say::Drop).unwrap();
    say.send(watching(channel, true)).unwrap();
    assert_eq!(next(&mut posts).await.1, again);
}
