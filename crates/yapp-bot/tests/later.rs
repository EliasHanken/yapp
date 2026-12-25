//! A handler that takes longer than the first seconds: the bot asks for more time by itself,
//! and whoever waits hears something whatever becomes of it. A scripted server plays the bot
//! API. The seconds are real, so they're few: the first time to answer is one second here.
#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use yapp_bot::types::{ChannelId, DeliveryId, EventEnvelope, InteractionId, UserId};
use yapp_bot::{Bot, BotToken, Client, Dispatched, Error};

/// What the bot said, each with the time since the start.
type Said = Arc<Mutex<Vec<Value>>>;

/// A server that takes every answer; `knows_later`, or is from before.
async fn server(knows_later: bool) -> (Client, Said) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let said = Said::default();
    let log = Arc::clone(&said);
    tokio::spawn(async move {
        loop {
            let (mut tcp, _) = listener.accept().await.unwrap();
            let log = Arc::clone(&log);
            tokio::spawn(async move {
                let mut buf = vec![0; 8192];
                let mut n = 0;
                let body: Value = loop {
                    n += tcp.read(&mut buf[n..]).await.unwrap();
                    let text = String::from_utf8_lossy(&buf[..n]);
                    let body = text.split_once("\r\n\r\n").map_or("", |(_, body)| body);
                    if let Ok(body) = serde_json::from_str(body) {
                        break body;
                    }
                };
                let later = body["later"] == true;
                let (status, answer) = match later {
                    true if knows_later => {
                        let until = OffsetDateTime::now_utc() + time::Duration::seconds(10);
                        let until = until.format(&Rfc3339).unwrap();
                        ("200 OK", json!({ "expires_at": until }))
                    }
                    true => (
                        "400 Bad Request",
                        json!({ "error": { "code": "invalid_request", "message": "later?" } }),
                    ),
                    false => ("200 OK", json!({})),
                };
                log.lock().unwrap().push(body);
                let answer = answer.to_string();
                let answer = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
                     Connection: close\r\nContent-Length: {}\r\n\r\n{answer}",
                    answer.len()
                );
                tcp.write_all(answer.as_bytes()).await.unwrap();
            });
        }
    });
    let token = BotToken::new("yapp_b_later-test").unwrap();
    (Client::new(&address, token).unwrap(), said)
}

/// `/slow`, just used, with a second to answer.
fn used() -> EventEnvelope {
    let now = OffsetDateTime::now_utc();
    let (at, until) = (now, now + time::Duration::seconds(1));
    serde_json::from_value(json!({
        "version": yapp_bot::types::EVENT_VERSION,
        "delivery_id": DeliveryId::new(),
        "installation_id": UserId::new(),
        "app_id": UserId::new(),
        "workspace_id": UserId::new(),
        "occurred_at": at.format(&Rfc3339).unwrap(),
        "type": "interaction",
        "data": {
            "interaction_id": InteractionId::new(),
            "channel_id": ChannelId::new(),
            "user": { "id": UserId::new(), "username": "bob", "display_name": "Bob", "bot": false },
            "expires_at": until.format(&Rfc3339).unwrap(),
            "kind": "command", "name": "slow", "text": "", "options": [],
        },
    }))
    .unwrap()
}

async fn heard(said: &Said, how_many: usize) -> Vec<Value> {
    for _ in 0..60 {
        if said.lock().unwrap().len() >= how_many {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Nothing more comes.
    tokio::time::sleep(Duration::from_millis(200)).await;
    said.lock().unwrap().clone()
}

fn later() -> Value {
    json!({ "later": true })
}

fn only_you(body: &str) -> Value {
    json!({ "body": body, "ephemeral": true })
}

#[tokio::test]
async fn a_quick_handler_never_asks_for_more() {
    let (client, said) = server(true).await;
    let bot = Bot::new(client).command("slow", |i| async move { i.reply_private("Here").await });
    assert_eq!(bot.dispatch(used()).await.unwrap(), Dispatched::Handled);
    assert_eq!(heard(&said, 1).await, [only_you("Here")]);
}

#[tokio::test]
async fn a_slow_handler_gets_more_time_and_the_event_is_taken_meanwhile() {
    let (client, said) = server(true).await;
    let bot = Bot::new(client).command("slow", |i| async move {
        let first = i.expires_at();
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(i.expires_at() > first);
        i.reply_private("Here").await
    });
    let started = std::time::Instant::now();
    assert_eq!(bot.dispatch(used()).await.unwrap(), Dispatched::Handled);
    assert!(started.elapsed() < Duration::from_millis(1200));
    assert_eq!(heard(&said, 2).await, [later(), only_you("Here")]);
}

#[tokio::test]
async fn whoever_was_told_to_wait_hears_how_it_ended() {
    let slowly = || tokio::time::sleep(Duration::from_millis(900));
    let went_wrong = only_you(yapp_bot::WENT_WRONG);

    let (client, said) = server(true).await;
    let bot = Bot::new(client).command("slow", move |_i| async move {
        slowly().await;
        Err(Error::Config("no".into()))
    });
    bot.dispatch(used()).await.unwrap();
    assert_eq!(heard(&said, 2).await, [later(), went_wrong.clone()]);

    let (client, said) = server(true).await;
    let bot = Bot::new(client).command("slow", move |_i| async move {
        slowly().await;
        panic!("a mistake in the bot")
    });
    bot.dispatch(used()).await.unwrap();
    assert_eq!(heard(&said, 2).await, [later(), went_wrong]);

    // It ends without a word: that's an acknowledgement.
    let (client, said) = server(true).await;
    let bot = Bot::new(client).command("slow", move |_i| async move {
        slowly().await;
        Ok(())
    });
    bot.dispatch(used()).await.unwrap();
    assert_eq!(heard(&said, 2).await, [later(), json!({})]);

    // It gave the interaction to something else, which answers.
    let (client, said) = server(true).await;
    let bot = Bot::new(client).command("slow", move |i| async move {
        slowly().await;
        tokio::spawn(async move {
            slowly().await;
            i.reply_private("Here").await.unwrap();
        });
        Ok(())
    });
    bot.dispatch(used()).await.unwrap();
    assert_eq!(heard(&said, 2).await, [later(), only_you("Here")]);
}

#[tokio::test]
async fn a_handler_can_ask_by_itself_and_an_older_server_changes_nothing() {
    let (client, said) = server(true).await;
    let bot = Bot::new(client).command("slow", |i| async move {
        i.later().await?;
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(1300)).await;
            i.reply_private("Here").await.unwrap();
        });
        Ok(())
    });
    bot.dispatch(used()).await.unwrap();
    assert_eq!(heard(&said, 2).await, [later(), only_you("Here")]);

    let (client, said) = server(false).await;
    let bot = Bot::new(client).command("slow", |i| async move {
        tokio::time::sleep(Duration::from_millis(800)).await;
        i.reply_private("Just in time").await
    });
    bot.dispatch(used()).await.unwrap();
    assert_eq!(heard(&said, 2).await, [later(), only_you("Just in time")]);
}
