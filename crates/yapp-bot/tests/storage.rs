//! What a bot keeps, through the SDK: against a scripted server.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use yapp_bot::{BotToken, Client, Error};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Game {
    what: String,
    going: Vec<String>,
}

/// A server that answers one request with `status` and `body`; the request comes back.
async fn once(status: &str, body: &str) -> (Client, tokio::task::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let answer = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nConnection: close\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let seen = tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        let mut buf = vec![0; 8192];
        let mut n = 0;
        // Headers and body may come apart: read until the body's end or a short pause.
        while let Ok(Ok(read)) = tokio::time::timeout(
            std::time::Duration::from_millis(200),
            tcp.read(&mut buf[n..]),
        )
        .await
        {
            if read == 0 {
                break;
            }
            n += read;
        }
        tcp.write_all(answer.as_bytes()).await.unwrap();
        String::from_utf8_lossy(&buf[..n]).into_owned()
    });
    let client = Client::new(&server, BotToken::new("yapp_b_storage-test").unwrap()).unwrap();
    (client, seen)
}

#[tokio::test]
async fn a_value_goes_out_and_comes_back_as_its_type() {
    let game = Game {
        what: "Valorant".into(),
        going: vec!["ada".into()],
    };
    let (client, seen) = once("204 No Content", "").await;
    client.store("game:7", &game).await.unwrap();
    let request = seen.await.unwrap();
    assert!(
        request.starts_with("PUT /v1/bot/storage/game:7 "),
        "{request}"
    );
    let (_, body) = request.split_once("\r\n\r\n").unwrap();
    // As values: the order of keys depends on what else is built along.
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(body).unwrap(),
        serde_json::json!({ "value": { "what": "Valorant", "going": ["ada"] } })
    );

    let kept =
        r#"{"value":{"what":"Valorant","going":["ada"]},"updated_at":"2026-12-22T21:00:00Z"}"#;
    let (client, _) = once("200 OK", kept).await;
    assert_eq!(client.stored::<Game>("game:7").await.unwrap(), Some(game));

    // Kept by an older version of the bot, say.
    let (client, _) = once("200 OK", kept).await;
    let r = client.stored::<Vec<u8>>("game:7").await;
    assert!(matches!(r, Err(Error::Decode(_))), "{r:?}");
}

#[tokio::test]
async fn nothing_kept_is_none_and_a_bad_key_is_never_sent() {
    let gone = r#"{"error":{"code":"not_found","message":"not found"}}"#;
    let (client, _) = once("404 Not Found", gone).await;
    assert_eq!(client.stored::<Game>("game:7").await.unwrap(), None);

    // Nothing listens there: sending would be a network error.
    let client = Client::new(
        "http://127.0.0.1:9",
        BotToken::new("yapp_b_storage-test").unwrap(),
    )
    .unwrap();
    for bad in ["", "..", "a/b", "a b"] {
        assert!(matches!(client.forget(bad).await, Err(Error::Config(_))));
        assert!(matches!(client.store(bad, &1).await, Err(Error::Config(_))));
        let r = client.stored::<Game>(bad).await;
        assert!(matches!(r, Err(Error::Config(_))), "{r:?}");
    }
}
