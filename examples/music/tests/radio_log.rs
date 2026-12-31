//! A station's address can hold a key or a password: it's in no log, not even at `debug`.
//!
//! Its own test binary, with one test: a global subscriber.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use yapp_music::radio;
use yapp_music::settings::Station;

const KEY: &str = "never-printed-4f1c";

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

/// A server that answers with `answer` and hangs up.
async fn serve(answer: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        loop {
            let (mut tcp, _) = listener.accept().await.unwrap();
            let _ = tcp.read(&mut [0; 4_096]).await;
            let _ = tcp.write_all(answer.as_bytes()).await;
        }
    });
    at
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_in_a_stations_address_is_in_no_log() {
    let logs = Captured::default();
    let writer = logs.clone();
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();
    // Nobody is there; hung up without a word; a list cut off; a kind that quotes the key.
    let nobody = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gone = nobody.local_addr().unwrap().to_string();
    drop(nobody);
    let hung_up = serve(String::new()).await;
    let cut = "HTTP/1.1 200 OK\r\ncontent-type: audio/x-scpls\r\ncontent-length: 900\r\n\r\n[play";
    let cut_off = serve(cut.into()).await;
    let quotes = format!("HTTP/1.1 200 OK\r\ncontent-type: a/{KEY}\r\ncontent-length: 0\r\n\r\n");
    let quotes = serve(quotes).await;
    let mut playing = Vec::new();
    for (name, at) in [
        ("Ada", gone),
        ("Bea", hung_up),
        ("Cleo", cut_off),
        ("Dana", quotes),
    ] {
        let address = format!("http://me:{KEY}@{at}/{KEY}?key={KEY}");
        let station = Station {
            name: name.into(),
            address,
            at_home: true,
        };
        playing.push(radio::play(Arc::new(station)));
    }
    let read = || String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    let told = |logs: &str| logs.matches("trying again").count() >= 4;
    for _ in 0..200 {
        if told(&read()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let logs = read();
    assert!(told(&logs), "each says that it's tried again:\n{logs}");
    assert!(logs.contains("Cleo"), "by its name:\n{logs}");
    assert!(!logs.contains(KEY), "logged:\n{logs}");
}
