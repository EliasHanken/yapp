//! Tokens and secrets are never logged or printed. Everything the SDK logs at every
//! level while a bot connects, is refused, reconnects and is revoked is captured, and so
//! is every `Debug` and error the bot's own code could print; none holds the token.
//!
//! Its own test binary, with one test: a global subscriber, so no other test's thread
//! can make `tracing` skip a callsite.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use yapp_bot::gateway::{Options, run};
use yapp_bot::{Bot, BotToken, Client, WebhookSecret, WebhookVerifier};
use yapp_protocol::bot_gateway::close;

const SECRET_PART: &str = "never-printed-4f1c";

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn no_token_or_secret_reaches_a_log_or_a_debug_print() {
    let logs = Captured::default();
    let writer = logs.clone();
    tracing::subscriber::set_global_default(
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish(),
    )
    .unwrap();

    let token = BotToken::new(format!("yapp_b_{SECRET_PART}")).unwrap();
    let secret = WebhookSecret::new(format!("yapp_whsec_{SECRET_PART}")).unwrap();

    // A server that drops the first connection after hello, then revokes the token.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let serving = tokio::spawn(async move {
        for code in [close::SERVER_RESTART, close::REVOKED] {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let hello = ws.next().await.unwrap().unwrap();
            assert!(matches!(hello, Message::Text(t) if t.contains(SECRET_PART)));
            ws.close(Some(CloseFrame {
                code: code.into(),
                reason: "".into(),
            }))
            .await
            .unwrap();
        }
    });

    let client = Client::new(&server, token.clone()).unwrap();
    let bot = Bot::new(client.clone());
    let printed = format!("{token:?} {secret:?} {client:?} {bot:?}");
    let options = Options {
        min_backoff: Duration::from_millis(10),
        ..Options::default()
    };
    let ended = tokio::time::timeout(Duration::from_secs(10), run(Arc::new(bot), options))
        .await
        .expect("the bot stops once revoked")
        .unwrap_err();
    serving.await.unwrap();

    // An API call that fails, and a webhook that fails to verify, log and return errors.
    let refused = client.me().await.unwrap_err();
    let verifier = WebhookVerifier::new(secret);
    let not_verified = verifier
        .verify(&yapp_bot::WebhookRequest {
            timestamp: Some("1"),
            signature: Some("v1=00"),
            body: b"{}",
        })
        .unwrap_err();

    let printed =
        format!("{printed} {ended:?} {ended} {refused:?} {refused} {not_verified:?} {verifier:?}");
    let logs = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(logs.contains("reconnecting"), "logs were captured: {logs}");
    assert!(!logs.contains(SECRET_PART), "a secret was logged:\n{logs}");
    assert!(
        !printed.contains(SECRET_PART),
        "a secret was printed:\n{printed}"
    );
    assert!(printed.contains("<redacted>"), "{printed}");
}
