//! The pass for the media server is never logged: a bot enters a room, over HTTP and with the
//! real media part, and the media server turns it away. Everything logged down to `debug` is
//! kept, by the kit and by the libraries under it (`trace` is the WebSocket library's, which
//! writes whole requests: see the crate's documentation).
//!
//! Its own test binary, with one test, as yapp-bot's: a global subscriber.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use yapp_bot::types::ChannelId;
use yapp_bot::{BotToken, Client};
use yapp_bot_voice::{JoinError, Voice};

const TOKEN: &str = "yapp_b_never-printed-1d7b";
const PASS: &str = "never-printed-9c2e";

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, some: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(some);
        Ok(some.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

async fn head(tcp: &mut TcpStream) -> String {
    let mut all = Vec::new();
    while !all.windows(4).any(|four| four == b"\r\n\r\n") {
        let mut some = [0; 4096];
        match tcp.read(&mut some).await.unwrap() {
            0 => break,
            n => all.extend_from_slice(&some[..n]),
        }
    }
    String::from_utf8_lossy(&all).into_owned()
}

/// A YAPP server and a media server in one, which knows the bot and refuses its pass with
/// `refusal`, quoting it. What was asked is kept.
async fn serve(
    listener: TcpListener,
    refusal: Arc<Mutex<&'static str>>,
    asked: Arc<Mutex<Vec<String>>>,
) {
    let media = format!("ws://{}", listener.local_addr().unwrap());
    loop {
        let (mut tcp, _) = listener.accept().await.unwrap();
        let (asked, media) = (Arc::clone(&asked), media.clone());
        let refusal = *refusal.lock().unwrap();
        tokio::spawn(async move {
            let request = head(&mut tcp).await;
            let line = request.lines().next().unwrap_or_default().to_owned();
            let (status, body) = if line.starts_with("PUT /v1/bot/voice/") {
                let place = serde_json::json!({
                    "since": "2026-12-30T12:00:00Z",
                    "pass": { "url": media, "token": PASS },
                });
                ("201 Created", place.to_string())
            } else if line.starts_with("DELETE /v1/bot/voice/") {
                ("204 No Content", String::new())
            } else {
                assert!(
                    request.contains(PASS),
                    "the media server gets the pass: {line}"
                );
                (refusal, format!("no permission with the token {PASS}"))
            };
            asked.lock().unwrap().push(line);
            let answer = format!(
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = tcp.write_all(answer.as_bytes()).await;
        });
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pass_that_is_refused_is_in_no_log_and_no_error() {
    let logs = Captured::default();
    let writer = logs.clone();
    // With what the libraries log through `log`.
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let asked = Arc::default();
    let refusal = Arc::new(Mutex::new(""));
    tokio::spawn(serve(listener, Arc::clone(&refusal), Arc::clone(&asked)));

    let voice = Voice::new(&Client::new(&server, BotToken::new(TOKEN).unwrap()).unwrap());
    let mut errors = String::new();
    // One the library gives up on at once, and one it tries again after.
    for status in ["401 Unauthorized", "503 Service Unavailable"] {
        *refusal.lock().unwrap() = status;
        let joining = voice.join(ChannelId::new());
        let joined = tokio::time::timeout(Duration::from_secs(60), joining).await;
        let e = joined.unwrap().unwrap_err();
        assert!(matches!(e, JoinError::Media(_)), "{e:?}");
        assert!(e.to_string().contains(&status[..3]), "{e}");
        errors += &format!("{e} {e:?} {voice:?}");
    }

    let logs = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(logs.contains("not retrying") && logs.contains("retrying... (1/"));
    assert!(
        logs.contains("livekit"),
        "the libraries' logs are in it: {logs}"
    );
    for secret in [PASS, TOKEN] {
        assert!(!logs.contains(secret), "logged:\n{logs}");
        assert!(!errors.contains(secret), "{errors}");
    }
    let asked = asked.lock().unwrap();
    assert!(
        asked.first().is_some_and(|a| a.contains("?pass=true")),
        "{asked:?}"
    );
    assert!(
        asked.last().is_some_and(|a| a.starts_with("DELETE")),
        "{asked:?}"
    );
}
