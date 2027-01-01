//! Voice rooms on the wire, against a scripted server: what a bot asks of them, and what its
//! gateway says of them.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::SinkExt as _;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use yapp_bot::types::{ChannelId, PlaceEnded, UserId};
use yapp_bot::{Bot, BotToken, Client, HearsVoice, VoiceNews};
use yapp_protocol::bot_voice::MAX_HERE;

fn client(listener: &TcpListener) -> Client {
    let server = format!("http://{}", listener.local_addr().unwrap());
    Client::new(&server, BotToken::new("yapp_b_voice-test").unwrap()).unwrap()
}

/// A server that answers one request after another with these; the requests come back.
async fn answers(
    all: Vec<(&'static str, Value)>,
) -> (Client, tokio::task::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = client(&listener);
    let seen = tokio::spawn(async move {
        let mut seen = Vec::new();
        for (status, body) in all {
            let (mut tcp, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !is_whole(&request) {
                let mut some = [0; 4096];
                let n = tcp.read(&mut some).await.unwrap();
                assert!(n > 0, "the request ended early");
                request.extend_from_slice(&some[..n]);
            }
            let body = if body.is_null() {
                String::new()
            } else {
                body.to_string()
            };
            let answer = format!(
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            tcp.write_all(answer.as_bytes()).await.unwrap();
            seen.push(String::from_utf8(request).unwrap());
        }
        seen
    });
    (client, seen)
}

fn is_whole(request: &[u8]) -> bool {
    let request = String::from_utf8_lossy(request);
    let Some((head, body)) = request.split_once("\r\n\r\n") else {
        return false;
    };
    let length = head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        (name.eq_ignore_ascii_case("content-length")).then(|| value.trim().parse().unwrap())
    });
    body.len() >= length.unwrap_or(0)
}

fn body(request: &str) -> Value {
    serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap()
}

#[tokio::test]
async fn a_place_is_taken_told_of_and_left() {
    let since = "2026-12-30T12:00:00Z";
    let pass = json!({ "url": "wss://media.example.org", "token": "never-printed" });
    let (client, seen) = answers(vec![
        ("201 Created", json!({ "since": since, "pass": pass })),
        ("200 OK", json!({ "since": since })),
        ("204 No Content", Value::Null),
    ])
    .await;
    let room = ChannelId::new();
    let place = client.take_place(room, None, true).await.unwrap();
    assert!(!format!("{place:?}").contains("never-printed"));
    assert_eq!(place.pass.unwrap().token, "never-printed");
    let told = client.take_place(room, Some("Paper lanterns"), false).await;
    assert_eq!(told.unwrap().pass, None);
    client.leave_place(room).await.unwrap();

    let seen = seen.await.unwrap();
    assert!(seen[0].starts_with(&format!("PUT /v1/bot/voice/{room}?pass=true ")));
    assert_eq!(body(&seen[0]), json!({}));
    assert!(seen[1].starts_with(&format!("PUT /v1/bot/voice/{room} ")));
    assert_eq!(body(&seen[1]), json!({ "playing": "Paper lanterns" }));
    assert!(seen[2].starts_with(&format!("DELETE /v1/bot/voice/{room} ")));
}

#[tokio::test]
async fn many_people_are_asked_about_in_parts() {
    let people: Vec<UserId> = (0..=MAX_HERE).map(|_| UserId::new()).collect();
    let (client, seen) = answers(vec![
        ("200 OK", json!({ "ids": [people[3]] })),
        ("200 OK", json!({ "ids": [people[MAX_HERE]] })),
    ])
    .await;
    let room = ChannelId::new();
    let there = client.who_is_in(room, &people).await.unwrap();
    assert_eq!(there, [people[3], people[MAX_HERE]]);
    let seen = seen.await.unwrap();
    assert!(seen[0].starts_with(&format!("POST /v1/bot/voice/{room}/here ")));
    assert_eq!(body(&seen[0])["ids"].as_array().unwrap().len(), MAX_HERE);
    assert_eq!(body(&seen[1]), json!({ "ids": [people[MAX_HERE]] }));
}

#[tokio::test]
async fn the_gateway_tells_of_voice_rooms_in_order() {
    #[derive(Clone, Default)]
    struct Hears(Arc<Mutex<Vec<VoiceNews>>>);
    impl HearsVoice for Hears {
        fn heard(&self, news: VoiceNews) {
            self.0.lock().unwrap().push(news);
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hears = Hears::default();
    let bot = Bot::new(client(&listener)).voice(&hears);
    let channel = ChannelId::new();
    let room = |listened: bool| {
        json!({ "type": "voice.room", "channel_id": channel, "allowed": true, "anyone": true,
                "listened": listened, "everyone": listened })
    };
    let frames = [
        json!({ "type": "ready", "installation_id": yapp_bot::types::InstallationId::new(),
                "app_id": yapp_bot::types::AppId::new(),
                "workspace_id": yapp_bot::types::WorkspaceId::new() }),
        room(false),
        room(true),
        json!({ "type": "voice.ended", "channel_id": channel, "why": "sent_out" }),
    ];
    let serving = async {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        for frame in frames {
            ws.send(Message::text(frame.to_string())).await.unwrap();
        }
        while hears.0.lock().unwrap().len() < 4 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::select! {
        ended = bot.run() => panic!("{ended:?}"),
        served = tokio::time::timeout(Duration::from_secs(20), serving) => served.unwrap(),
    }
    let room = |listened| VoiceNews::Room {
        channel,
        allowed: true,
        anyone: true,
        listened,
        everyone: listened,
    };
    let why = PlaceEnded::SentOut;
    let heard = [
        VoiceNews::Connected,
        room(false),
        room(true),
        VoiceNews::Ended { channel, why },
    ];
    assert_eq!(*hears.0.lock().unwrap(), heard);
}
