//! Sending a card (`message_cards.v1`): the client asks a server once whether it takes
//! cards, and sends one that doesn't the text and the buttons instead of a message it
//! would refuse. A scripted HTTP server plays the bot API.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use yapp_bot::types::{ChannelId, UserId};
use yapp_bot::{BotToken, Card, Client, Message, TestRun};

/// The next request on `tcp`: its first line and its JSON body, if any.
async fn read(tcp: &mut TcpStream) -> (String, Value) {
    let mut got = Vec::new();
    loop {
        let text = String::from_utf8_lossy(&got).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = head
                .lines()
                .filter_map(|l| l.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .map_or(0, |(_, n)| n.trim().parse().unwrap());
            if body.len() >= length {
                let line = head.lines().next().unwrap_or_default().to_owned();
                return (line, serde_json::from_str(body).unwrap_or(Value::Null));
            }
        }
        let mut buf = [0; 4096];
        let n = tcp.read(&mut buf).await.unwrap();
        assert_ne!(n, 0, "closed early");
        got.extend_from_slice(&buf[..n]);
    }
}

/// A server that says it can do `features`, and what was posted to it.
async fn server(features: Value) -> (Client, Arc<Mutex<Vec<(String, Value)>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    let mut me: Value = serde_json::from_str(include_str!(
        "../../protocol/tests/golden/app_bot_self.json"
    ))
    .unwrap();
    if !features.is_null() {
        me["features"] = features;
    }
    tokio::spawn(async move {
        loop {
            let (mut tcp, _) = listener.accept().await.unwrap();
            let (line, body) = read(&mut tcp).await;
            let answer = match line.starts_with("GET /v1/bot/me ") {
                true => me.clone(),
                false => json!({
                    "id": yapp_bot::types::MessageId::new(),
                    "channel_id": ChannelId::new(),
                    "author": { "id": UserId::new(), "bot": true },
                    "body": body["body"],
                    "created_at": "2026-12-22T20:00:00Z",
                }),
            }
            .to_string();
            log.lock().unwrap().push((line, body));
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                 Connection: close\r\nContent-Length: {}\r\n\r\n",
                answer.len()
            );
            tcp.write_all((head + &answer).as_bytes()).await.unwrap();
        }
    });
    let token = BotToken::new("yapp_b_cards-test").unwrap();
    (Client::new(&addr, token).unwrap(), seen)
}

fn message() -> Message {
    Message::text("Who's in?")
        .card(Card::new().people("In", [UserId::new()]))
        .primary("in", "In")
}

fn kinds(body: &Value) -> Vec<&str> {
    let list = body["components"].as_array().unwrap();
    list.iter().map(|c| c["type"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn a_server_with_cards_is_asked_once() {
    let (client, seen) = server(json!(["message_cards.v1"])).await;
    let sent = client.post(ChannelId::new(), message()).await.unwrap();
    client
        .edit(ChannelId::new(), sent.id, message())
        .await
        .unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 3, "asked once, posted, edited: {seen:?}");
    assert!(seen[0].0.starts_with("GET /v1/bot/me "));
    assert_eq!(kinds(&seen[1].1), ["card", "button"]);
    assert_eq!(kinds(&seen[2].1), ["card", "button"]);
}

#[tokio::test]
async fn an_older_server_gets_the_text_and_the_buttons() {
    let (client, seen) = server(Value::Null).await;
    client.post(ChannelId::new(), message()).await.unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen[1].1["body"], "Who's in?");
    assert_eq!(kinds(&seen[1].1), ["button"]);
}

/// A card with rows for a server from before them (`message_cards.v2`).
#[tokio::test]
async fn a_server_with_cards_alone_gets_the_card_without_the_rows() {
    let run = || TestRun::new(212).failed("an empty basket can't be paid", "got 200");
    let whole = || Message::text("Failed").card(Card::new().heading("Tests").tests(run()));
    let sent = async |features: Value, message: Message| {
        let (client, seen) = server(features).await;
        client.post(ChannelId::new(), message).await.unwrap();
        let seen = seen.lock().unwrap();
        seen[1].1["components"].clone()
    };
    let old = json!(["message_cards.v1"]);
    let kinds = |components: &Value| {
        let content = components[0]["content"].as_array().unwrap();
        (content.iter())
            .map(|node| node["type"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(kinds(&sent(old.clone(), whole()).await), ["heading"]);
    let both = json!(["message_cards.v1", "message_cards.v2"]);
    assert_eq!(kinds(&sent(both, whole()).await), ["heading", "rows"]);
    // Nothing left of it is no card.
    let rows = Message::text("Failed").card(Card::new().tests(run()));
    assert_eq!(sent(old, rows).await, Value::Null);
}

#[tokio::test]
async fn a_message_without_a_card_asks_nothing() {
    let (client, seen) = server(Value::Null).await;
    client.post(ChannelId::new(), "Hello").await.unwrap();
    assert_eq!(seen.lock().unwrap().len(), 1);
}
