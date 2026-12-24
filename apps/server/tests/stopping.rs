//! The server as a program, asked to stop the way a service manager does on every deploy:
//! it stops in an orderly way, which is what carries calls over (ADR-0013).
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::process::Stdio;
use std::time::Duration;

use sqlx::{ConnectOptions as _, PgPool};
use tokio::io::{AsyncBufReadExt as _, AsyncRead, BufReader};
use tokio::process::Command;

const LONG: Duration = Duration::from_secs(60);

/// Read `out` until a line has `word` in it.
async fn says(out: &mut (impl AsyncRead + Unpin), word: &str) -> bool {
    let mut lines = BufReader::new(out).lines();
    let said = async {
        while let Ok(Some(line)) = lines.next_line().await {
            if line.contains(word) {
                return true;
            }
        }
        false
    };
    tokio::time::timeout(LONG, said).await.unwrap_or(false)
}

#[sqlx::test(migrations = "./migrations")]
async fn told_to_terminate_it_stops_in_order(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let url = pool.connect_options().to_url_lossy().to_string();
    let mut server = Command::new(env!("CARGO_BIN_EXE_yapp-server"))
        .args(["serve", "--bind", "127.0.0.1:0", "--data-dir"])
        .arg(dir.path())
        .env("DATABASE_URL", url)
        .env("RUST_LOG", "info")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut out = server.stdout.take().unwrap();
    assert!(says(&mut out, "listening").await);
    // The word is out just before it listens for being told.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let pid = server.id().unwrap().to_string();
    let sent = Command::new("kill").args(["-TERM", &pid]).status().await;
    assert!(sent.unwrap().success());
    let ended = tokio::time::timeout(LONG, server.wait()).await;
    let ended = ended.expect("it stops").unwrap();
    assert!(ended.success(), "ended by the signal: {ended}");
}
