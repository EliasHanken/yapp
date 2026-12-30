//! Answering an interaction within its deadline: over a rate limit, the answer waits as
//! the server asks and tries again when that still fits before the interaction expires,
//! and gives up at once when it doesn't. A scripted HTTP server plays the bot API.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use time::OffsetDateTime;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use yapp_bot::types::{ErrorCode, InteractionId};
use yapp_bot::{BotToken, Client, Error};
use yapp_protocol::interactions::BotAnswerRequest;

const LIMITED: &str = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1\r\n\
    Content-Type: application/json\r\nConnection: close\r\nContent-Length: 73\r\n\r\n\
    {\"error\":{\"code\":\"rate_limited\",\"message\":\"over the limit\",\"limit\":null}}";
const ANSWERED: &str = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
    Connection: close\r\nContent-Length: 2\r\n\r\n{}";

/// A server answering each request with the next of `responses`; returns its address
/// and the request lines it saw.
async fn scripted(responses: Vec<&'static str>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    tokio::spawn(async move {
        for response in responses {
            let (mut tcp, _) = listener.accept().await.unwrap();
            let mut buf = vec![0; 8192];
            let n = tcp.read(&mut buf).await.unwrap();
            let request = String::from_utf8_lossy(&buf[..n]).to_string();
            log.lock()
                .unwrap()
                .push(request.lines().next().unwrap_or_default().to_owned());
            tcp.write_all(response.as_bytes()).await.unwrap();
        }
    });
    (addr, seen)
}

fn client(addr: &str) -> Client {
    Client::new(addr, BotToken::new("yapp_b_answer-test").unwrap()).unwrap()
}

#[tokio::test]
async fn a_rate_limited_answer_is_tried_again_while_there_is_time() {
    let (addr, seen) = scripted(vec![LIMITED, ANSWERED]).await;
    let id = InteractionId::new();
    let expires = OffsetDateTime::now_utc() + time::Duration::seconds(30);
    client(&addr)
        .answer(id, expires, &BotAnswerRequest::default())
        .await
        .unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert_eq!(
        seen[1],
        format!("POST /v1/bot/interactions/{id}/answer HTTP/1.1")
    );
}

#[tokio::test]
async fn a_rate_limited_answer_gives_up_when_the_wait_would_be_too_late() {
    // Far apart, for a slow machine: making the client and asking once took all of 800 ms on CI.
    let long = LIMITED.replace("Retry-After: 1\r", "Retry-After: 90\r");
    let (addr, seen) = scripted(vec![String::leak(long)]).await;
    let expires = OffsetDateTime::now_utc() + time::Duration::seconds(60);
    let started = tokio::time::Instant::now();
    let r = client(&addr)
        .answer(InteractionId::new(), expires, &BotAnswerRequest::default())
        .await;
    assert!(
        r.as_ref().is_err_and(|e| e.is(ErrorCode::RateLimited)),
        "{r:?}"
    );
    assert!(
        matches!(r, Err(Error::Api { retry_after: Some(d), .. }) if d == Duration::from_secs(90))
    );
    // Waiting until it expires, or for as long as it was told, takes a minute or more.
    assert!(started.elapsed() < Duration::from_secs(30), "didn't wait");
    assert_eq!(seen.lock().unwrap().len(), 1);
}
