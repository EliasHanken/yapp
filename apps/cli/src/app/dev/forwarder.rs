//! For the TypeScript and Python templates: the CLI opens the bot gateway itself, with
//! the bot's token, and forwards each event to the bot on `127.0.0.1` as a signed
//! webhook, exactly as the server would sign it (`yapp_bot::webhook::sign` with the
//! app's secret). An event is acked once the bot answers `2xx` within 10 seconds;
//! otherwise it isn't, and the server sends it again later. So a webhook bot works
//! behind a home router, with no public address.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use url::Url;
use yapp_bot::webhook::{SIGNATURE_HEADER, TIMESTAMP_HEADER, sign};
use yapp_bot::{Bot, BotToken, Client, WebhookSecret};
use yapp_protocol::events::{Event, EventEnvelope};

use super::Output;

/// How long the bot has to answer a webhook, as the server gives it.
pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);

/// The environment variable that tells a webhook bot `app dev`'s nonce, the path it
/// answers it on, and the header it answers with.
pub const NONCE_ENV: &str = "YAPP_DEV_NONCE";
pub const CHECK_PATH: &str = "/yapp-dev";
pub const NONCE_HEADER: &str = "YAPP-Dev-Nonce";

/// A fresh nonce: 128 random bits, in hex.
pub fn nonce() -> anyhow::Result<String> {
    let mut bytes = [0u8; 16];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes)
        .map_err(|_| anyhow::anyhow!("no randomness for app dev's nonce"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// How long [`Forwarder::listener`] waits for a connection to the bot's port.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// Who answers on the bot's port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Listener {
    /// Nothing yet.
    Nobody,
    /// The bot `app dev` started: it knows the nonce.
    Ours,
    /// Something else, which gets no events.
    Stranger,
}

/// One webhook, ready to send: its body and its two headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signed {
    pub body: Vec<u8>,
    pub timestamp: i64,
    pub signature: String,
}

/// `event` as the server would send it at `now` (Unix seconds), signed with `secret`.
pub fn signed(
    secret: &WebhookSecret,
    event: &EventEnvelope,
    now: i64,
) -> serde_json::Result<Signed> {
    let body = serde_json::to_vec(event)?;
    let signature = sign(secret, now, &body);
    Ok(Signed {
        body,
        timestamp: now,
        signature,
    })
}

/// Sends events to the bot's webhook handler on this machine.
pub struct Forwarder {
    http: reqwest::Client,
    url: Url,
    secret: WebhookSecret,
}

impl std::fmt::Debug for Forwarder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Forwarder")
            .field("url", &self.url.as_str())
            .finish_non_exhaustive()
    }
}

impl Forwarder {
    /// A forwarder to the bot listening on `127.0.0.1:port`.
    pub fn new(port: u16, secret: WebhookSecret) -> anyhow::Result<Forwarder> {
        Forwarder::with_timeout(port, secret, ANSWER_TIMEOUT)
    }

    /// [`Forwarder::new`], giving the bot `timeout` to answer.
    pub fn with_timeout(
        port: u16,
        secret: WebhookSecret,
        timeout: Duration,
    ) -> anyhow::Result<Forwarder> {
        let http = super::local_http_client(timeout)?;
        let url = Url::parse(&format!("http://127.0.0.1:{port}/"))?;
        Ok(Forwarder { http, url, secret })
    }

    /// Who listens on the bot's port: the bot `app dev` started answers `GET
    /// /yapp-dev` with `nonce`, which only it was given. Never sent the nonce itself.
    pub async fn listener(&self, nonce: &str) -> Listener {
        let Ok(url) = self.url.join(CHECK_PATH.trim_start_matches('/')) else {
            return Listener::Stranger;
        };
        // Whether anything listens, apart from whether it answers: on Windows a
        // connection to a closed port is retried for about two seconds before it's
        // refused, which would otherwise end the request's timeout first and read as a
        // stranger that never answers.
        let port = self.url.port().unwrap_or(80);
        let connect = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port));
        match tokio::time::timeout(CONNECT_TIMEOUT, connect).await {
            Ok(Ok(_)) => {}
            Ok(Err(_)) | Err(_) => return Listener::Nobody,
        }
        let answer = self
            .http
            .get(url)
            .timeout(Duration::from_secs(2))
            .send()
            .await;
        match answer {
            Err(e) if e.is_connect() => Listener::Nobody,
            Err(_) => Listener::Stranger,
            Ok(answer) => {
                let echoed = answer
                    .headers()
                    .get(NONCE_HEADER)
                    .is_some_and(|v| v.as_bytes() == nonce.as_bytes());
                if answer.status().is_success() && echoed {
                    Listener::Ours
                } else {
                    Listener::Stranger
                }
            }
        }
    }

    /// Send `event` to the bot; its answer's status. Never the body or the secret in an
    /// error.
    pub async fn forward(&self, event: &EventEnvelope) -> Result<u16, String> {
        let signed = signed(&self.secret, event, unix_now()).map_err(|_| {
            format!(
                "a {} event this yapp-cli can't write",
                event.event.type_name()
            )
        })?;
        let answer = self
            .http
            .post(self.url.clone())
            .header("content-type", "application/json")
            .header(TIMESTAMP_HEADER, signed.timestamp.to_string())
            .header(SIGNATURE_HEADER, signed.signature)
            .body(signed.body)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    "the bot didn't answer within 10 s".to_owned()
                } else {
                    "the bot isn't listening".to_owned()
                }
            })?;
        Ok(answer.status().as_u16())
    }
}

/// Run the gateway for the bot with `token` on `server`, forwarding every event, until
/// the token stops working or another connection takes over.
pub async fn run(
    server: Url,
    token: BotToken,
    forwarder: Arc<Forwarder>,
    out: Output,
) -> yapp_bot::Result<()> {
    let client = Client::new(server.as_str(), token)?;
    let bot = Bot::new(client).on_event(move |_, event| {
        let forwarder = Arc::clone(&forwarder);
        let out = Arc::clone(&out);
        async move { forward_one(&forwarder, &event, &out).await }
    });
    yapp_bot::gateway::run(Arc::new(bot), yapp_bot::gateway::Options::default()).await
}

/// Forward one event from the gateway; `Ok` (and so acked) only on a `2xx`.
async fn forward_one(
    forwarder: &Forwarder,
    event: &EventEnvelope,
    out: &Output,
) -> yapp_bot::Result<()> {
    let kind = event.event.type_name();
    if matches!(event.event, Event::Unknown) {
        // Acked, as the SDKs do: a newer server's event the bot couldn't read either.
        out("[event] skipped an event this yapp-cli doesn't know (a newer server?)".to_owned());
        return Ok(());
    }
    match forwarder.forward(event).await {
        Ok(status) if (200..300).contains(&status) => {
            out(format!("[event] {kind}: the bot answered {status}"));
            Ok(())
        }
        Ok(status) => {
            out(format!(
                "[event] {kind}: the bot answered {status}; the server will send it again"
            ));
            Err(yapp_bot::Error::Network(format!(
                "the bot answered {status}"
            )))
        }
        Err(why) => {
            out(format!(
                "[event] {kind}: {why}; the server will send it again"
            ));
            Err(yapp_bot::Error::Network(why))
        }
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use yapp_bot::webhook::{WebhookRequest, WebhookVerifier};

    use super::*;

    fn golden() -> EventEnvelope {
        serde_json::from_str(include_str!(
            "../../../../../crates/protocol/tests/golden/event_interaction_command.json"
        ))
        .unwrap()
    }

    fn secret() -> WebhookSecret {
        WebhookSecret::new("yapp_whsec_test-secret-for-forwarding").unwrap()
    }

    /// Answers every request on `listener` with `head` (a status line and headers).
    fn answer_with(listener: std::net::TcpListener, head: &'static str) {
        use std::io::{Read as _, Write as _};
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let _ = write!(
                    stream,
                    "{head}Content-Length: 0\r\nConnection: close\r\n\r\n"
                );
            }
        });
    }

    #[tokio::test]
    async fn only_the_bot_that_knows_the_nonce_gets_events() {
        let nonce = nonce().unwrap();
        assert_eq!(nonce.len(), 32);
        assert_ne!(nonce, super::nonce().unwrap());

        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let to = |port| Forwarder::new(port, secret()).unwrap();
        assert_eq!(to(port).listener(&nonce).await, Listener::Nobody);

        let ours = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let ours_port = ours.local_addr().unwrap().port();
        let head: &'static str =
            Box::leak(format!("HTTP/1.1 200 OK\r\n{NONCE_HEADER}: {nonce}\r\n").into_boxed_str());
        answer_with(ours, head);
        assert_eq!(to(ours_port).listener(&nonce).await, Listener::Ours);

        let stranger = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let stranger_port = stranger.local_addr().unwrap().port();
        answer_with(stranger, "HTTP/1.1 404 Not Found\r\n");
        assert_eq!(to(stranger_port).listener(&nonce).await, Listener::Stranger);

        let wrong = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let wrong_port = wrong.local_addr().unwrap().port();
        answer_with(wrong, "HTTP/1.1 200 OK\r\nYAPP-Dev-Nonce: guessed\r\n");
        assert_eq!(to(wrong_port).listener(&nonce).await, Listener::Stranger);

        // Something that takes the connection and never answers is a stranger too,
        // not "nobody yet": the wait ends instead of polling it forever.
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let silent_port = silent.local_addr().unwrap().port();
        let _held = std::thread::spawn(move || {
            let held: Vec<_> = silent.incoming().take(1).collect();
            std::thread::sleep(Duration::from_secs(5));
            drop(held);
        });
        assert_eq!(to(silent_port).listener(&nonce).await, Listener::Stranger);
    }

    #[test]
    fn a_forwarded_webhook_verifies_as_the_servers_would() {
        let event = golden();
        let now = unix_now();
        let s = signed(&secret(), &event, now).unwrap();
        let req = WebhookRequest {
            timestamp: Some(&s.timestamp.to_string()),
            signature: Some(&s.signature),
            body: &s.body,
        };
        let verified = WebhookVerifier::new(secret()).verify(&req).unwrap();
        assert_eq!(verified, event);

        let wrong = WebhookSecret::new("yapp_whsec_another").unwrap();
        assert!(WebhookVerifier::new(wrong).verify(&req).is_err());
    }

    /// The templates' own verifiers, run with the language on this machine (skipped,
    /// saying so, when it isn't: nothing is ever installed).
    #[test]
    fn a_forwarded_webhook_verifies_with_the_templates_own_verifiers() {
        let dir = std::env::temp_dir().join(format!("yapp-cli-fwd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let s = signed(&secret(), &golden(), unix_now()).unwrap();
        std::fs::write(dir.join("body.json"), &s.body).unwrap();
        std::fs::write(
            dir.join("verify.py"),
            include_str!("../template/python/verify.py"),
        )
        .unwrap();
        std::fs::write(
            dir.join("verify.ts"),
            include_str!("../template/typescript/verify.ts"),
        )
        .unwrap();
        let ts = s.timestamp.to_string();

        let python = "import sys; sys.path.insert(0, '.'); from verify import verify\n\
                      why = verify(sys.argv[1], sys.argv[2], open('body.json', 'rb').read(), [sys.argv[3]])\n\
                      print(why or 'ok')";
        run_checked(&dir, "python3", &["-I", "-c", python], &ts, &s.signature);

        let node = "import { verify } from './verify.ts'; import { readFileSync } from 'node:fs';\n\
                    const [ts, sig, secret] = process.argv.slice(-3);\n\
                    const v = verify(ts, sig, readFileSync('body.json'), [secret]);\n\
                    console.log(v.ok ? 'ok' : v.why);";
        std::fs::write(dir.join("check.ts"), node).unwrap();
        run_checked(&dir, "node", &["check.ts"], &ts, &s.signature);
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn run_checked(dir: &std::path::Path, program: &str, args: &[&str], ts: &str, sig: &str) {
        let out = std::process::Command::new(program)
            .args(args)
            .args([ts, sig, secret().expose()])
            .current_dir(dir)
            .output();
        match out {
            Err(_) => eprintln!("skipped {program}: not on this machine"),
            Ok(out) if !out.status.success() && program == "node" => {
                // Node before 22.18 can't run .ts as it is.
                eprintln!(
                    "skipped node: {}",
                    String::from_utf8_lossy(&out.stderr)
                        .lines()
                        .next()
                        .unwrap_or("")
                );
            }
            Ok(out) => {
                let said = String::from_utf8_lossy(&out.stdout);
                assert_eq!(
                    said.trim(),
                    "ok",
                    "{program}: {said} {}",
                    String::from_utf8_lossy(&out.stderr)
                );
            }
        }
    }
}
