//! The process against a scripted server: whom it gives the key, and what it does when a
//! bot is removed. The real server runs it in `apps/server/tests/official_apps.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use yapp_bot::Bot;
use yapp_official_bots::{OfficialBot, Options, run};

const KEY: &str = "yapp_k_for-tests";
/// Longer than anything here takes, on a busy machine.
const PATIENCE: Duration = Duration::from_secs(20);

/// The process only looks at its id here: nobody gives it a token to run on.
const BOTS: &[OfficialBot] = &[OfficialBot {
    manifest: "",
    id: "yapp.test",
    build: Bot::new,
    page: None,
}];

/// An HTTP server that answers as `script` says and remembers what it was asked.
struct Scripted {
    addr: SocketAddr,
    /// Each request's first line and headers.
    asked: Arc<Mutex<Vec<String>>>,
}

impl Scripted {
    /// `script` gets a request's target and answers its status line's end, further
    /// headers and body.
    async fn start(
        script: impl Fn(&str) -> (&'static str, String, String) + Send + Sync + 'static,
    ) -> Scripted {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let (seen, script) = (Arc::clone(&asked), Arc::new(script));
        tokio::spawn(async move {
            while let Ok((mut tcp, _)) = listener.accept().await {
                let (seen, script) = (Arc::clone(&seen), Arc::clone(&script));
                tokio::spawn(async move {
                    let (mut head, mut buf) = (Vec::new(), [0; 1024]);
                    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                        match tcp.read(&mut buf).await {
                            Ok(n) if n > 0 => head.extend_from_slice(&buf[..n]),
                            _ => return,
                        }
                    }
                    let head = String::from_utf8_lossy(&head).into_owned();
                    let target = head.split(' ').nth(1).unwrap_or_default().to_owned();
                    seen.lock().unwrap().push(head);
                    let (status, headers, body) = script(&target);
                    let answer = format!(
                        "HTTP/1.1 {status}\r\n{headers}Content-Type: application/json\r\n\
                         Connection: close\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = tcp.write_all(answer.as_bytes()).await;
                });
            }
        });
        Scripted { addr, asked }
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }

    fn asked_for(&self, what: &str) -> usize {
        self.asked().iter().filter(|r| r.contains(what)).count()
    }

    async fn until(&self, what: &str) {
        let asked = async {
            while self.asked_for(what) == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(PATIENCE, asked)
            .await
            .unwrap_or_else(|_| panic!("never asked for {what}: {:?}", self.asked()));
    }

    /// The key file this server would have written, in `dir`.
    fn key_file(&self, dir: &Path) -> PathBuf {
        let path = dir.join("key");
        let start = json!({ "server": self.addr, "key": KEY });
        std::fs::write(&path, start.to_string()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        path
    }
}

fn quick() -> Options {
    Options {
        min_backoff: Duration::from_millis(10),
        max_backoff: Duration::from_millis(20),
    }
}

fn listing(rev: &str, installations: &[&str]) -> String {
    let installations: Vec<_> = installations
        .iter()
        .map(|id| json!({ "id": id, "app": "yapp.test" }))
        .collect();
    json!({ "rev": rev, "installations": installations }).to_string()
}

#[tokio::test]
async fn a_removed_bot_is_dropped() {
    let id = "0190a000-0000-7000-8000-000000000001";
    // It never gets a token, so while it's kept it goes on asking for one.
    let server = Scripted::start(move |target| {
        std::thread::sleep(Duration::from_millis(5));
        match target {
            "/v1/app/installations" => ("200 OK", String::new(), listing("with", &[id])),
            "/v1/app/installations?rev=with" => ("200 OK", String::new(), listing("without", &[])),
            t if t.ends_with("/token") => ("404 Not Found", String::new(), "{}".into()),
            _ => ("200 OK", String::new(), listing("without", &[])),
        }
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let key_file = server.key_file(dir.path());
    let process = tokio::spawn(async move { run(BOTS, &key_file, quick()).await });
    server.until("?rev=without").await;
    // One it was just asking for may still land.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let before = server.asked_for("/token");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(server.asked_for("/token"), before, "still running");
    process.abort();
}

#[tokio::test]
async fn the_key_never_follows_a_redirect() {
    let elsewhere = Scripted::start(|_| ("200 OK", String::new(), listing("x", &[]))).await;
    let there = format!("Location: http://{}/v1/app/taken\r\n", elsewhere.addr);
    let server =
        Scripted::start(move |_| ("307 Temporary Redirect", there.clone(), String::new())).await;
    let dir = tempfile::tempdir().unwrap();
    let key_file = server.key_file(dir.path());
    let process = tokio::spawn(async move { run(BOTS, &key_file, quick()).await });
    server.until(KEY).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(elsewhere.asked().is_empty(), "{:?}", elsewhere.asked());
    process.abort();
}

/// The name of the variable that makes this test program the process itself, below.
const AS_PROCESS: &str = "YAPP_TEST_BOTS_KEY_FILE";

/// A proxy is named in the environment, which a test can only set for another program: so
/// this one runs itself again, as the bots' process.
#[tokio::test]
async fn the_key_never_goes_through_a_proxy() {
    if let Some(key_file) = std::env::var_os(AS_PROCESS) {
        let process = run(BOTS, Path::new(&key_file), quick());
        let _ = tokio::time::timeout(PATIENCE, process).await;
        return;
    }
    let proxy = Scripted::start(|_| ("200 OK", String::new(), listing("x", &[]))).await;
    let server = Scripted::start(|_| ("200 OK", String::new(), listing("x", &[]))).await;
    let dir = tempfile::tempdir().unwrap();
    let through = format!("http://{}", proxy.addr);
    let mut process = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "the_key_never_goes_through_a_proxy"])
        .env(AS_PROCESS, server.key_file(dir.path()))
        .envs(["http_proxy", "HTTP_PROXY", "all_proxy", "ALL_PROXY"].map(|name| (name, &through)))
        .env_remove("no_proxy")
        .env_remove("NO_PROXY")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let either = async {
        while server.asked().is_empty() && proxy.asked().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let asked = tokio::time::timeout(PATIENCE, either).await;
    process.kill().unwrap();
    process.wait().unwrap();
    asked.expect("the process asked nobody");
    assert!(proxy.asked().is_empty(), "the proxy saw the key");
    assert!(server.asked()[0].contains(KEY));
}
