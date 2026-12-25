//! Two handlers changing what's kept under one key, against a server that takes its time;
//! and a webhook bot that forgot to keep its panel.
#![allow(clippy::unwrap_used)]

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use yapp_bot::webhook::sign;
use yapp_bot::{
    Bot, BotToken, Client, Panel, PanelPage, WebhookRequest, WebhookSecret, WebhookVerifier,
};

/// Keeps one value for each path, and answers after a moment.
async fn storage() -> Client {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let kept = Arc::new(Mutex::new(std::collections::HashMap::<String, Value>::new()));
    tokio::spawn(async move {
        loop {
            let (mut tcp, _) = listener.accept().await.unwrap();
            let kept = Arc::clone(&kept);
            tokio::spawn(async move {
                let mut buf = vec![0; 16384];
                let mut n = 0;
                let body = loop {
                    n += tcp.read(&mut buf[n..]).await.unwrap();
                    let text = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        continue;
                    };
                    let length = head.to_lowercase();
                    let length = length.split("content-length: ").nth(1);
                    let length = length.map_or(0, |l| {
                        l.split("\r\n").next().unwrap().parse::<usize>().unwrap()
                    });
                    if body.len() >= length {
                        break (head.to_owned(), body.to_owned());
                    }
                };
                let (head, body) = body;
                let mut words = head.split(' ');
                let (method, path) = (words.next().unwrap(), words.next().unwrap().to_owned());
                tokio::time::sleep(Duration::from_millis(20)).await;
                let answer = if method == "PUT" {
                    let sent: Value = serde_json::from_str(&body).unwrap();
                    kept.lock().unwrap().insert(path, sent["value"].clone());
                    "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n".to_owned()
                } else {
                    let found = kept.lock().unwrap().get(&path).cloned();
                    let (status, body) = match found {
                        Some(value) => (
                            "200 OK",
                            json!({ "key": "presses", "value": value, "updated_at": "2026-12-25T00:00:00Z" }),
                        ),
                        None => (
                            "404 Not Found",
                            json!({ "error": { "code": "not_found", "message": "no" } }),
                        ),
                    };
                    let body = body.to_string();
                    format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
                         Connection: close\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                };
                tcp.write_all(answer.as_bytes()).await.unwrap();
            });
        }
    });
    Client::new(&server, BotToken::new("yapp_b_update-test").unwrap()).unwrap()
}

#[tokio::test]
async fn of_many_changes_at_once_none_is_lost() {
    let client = storage().await;
    let changes: Vec<_> = (0..8)
        .map(|n| {
            let client = client.clone();
            tokio::spawn(async move {
                let add = |all: &mut Vec<i32>| {
                    all.push(n);
                    all.len()
                };
                client.update("presses", add).await.unwrap()
            })
        })
        .collect();
    let mut places = Vec::new();
    for change in changes {
        places.push(change.await.unwrap());
    }
    places.sort_unstable();
    assert_eq!(places, [1, 2, 3, 4, 5, 6, 7, 8]);
    let mut kept: Vec<i32> = client.stored("presses").await.unwrap().unwrap();
    kept.sort_unstable();
    assert_eq!(kept, [0, 1, 2, 3, 4, 5, 6, 7]);
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The only test here that reads the log.
#[tokio::test]
async fn a_webhook_bot_that_keeps_no_panel_is_told_once() {
    let log = Log::default();
    let writer = log.clone();
    let to_log = tracing_subscriber::fmt().with_writer(move || writer.clone());
    tracing::subscriber::set_global_default(to_log.finish()).unwrap();

    let secret = WebhookSecret::new("yapp_whsec_update-test").unwrap();
    let verifier = WebhookVerifier::new(secret.clone());
    let client = Client::new(
        "http://127.0.0.1:9",
        BotToken::new("yapp_b_update-test").unwrap(),
    );
    let panel = Panel::new("list", |_, _| async { Ok(PanelPage::new().text("Hello")) });
    let bot = Bot::new(client.unwrap()).panel(&panel);
    let path = format!(
        "{}/../protocol/tests/golden/event_message_created.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let body = std::fs::read(path).unwrap();
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let (timestamp, signature) = (now.to_string(), sign(&secret, now, &body));
    for _ in 0..2 {
        let request = WebhookRequest {
            timestamp: Some(&timestamp),
            signature: Some(&signature),
            body: &body,
        };
        assert_eq!(bot.handle_webhook(&verifier, &request).await, 200);
    }
    let said = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert_eq!(said.matches("bot.keep_panels()").count(), 1, "{said}");
}
