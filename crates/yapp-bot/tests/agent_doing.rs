//! What an agent says of its work, on the wire, against a scripted server.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use yapp_bot::types::{AgentDoingKind, ChannelId, MessageId, SayAgentDoingRequest};
use yapp_bot::{BotToken, Client, Error};

/// The next request, answered with `status`: its first line, and its body.
async fn next(listener: &TcpListener, status: &str) -> (String, Value) {
    let (mut tcp, _) = listener.accept().await.unwrap();
    let mut request = String::new();
    loop {
        let mut some = [0; 4096];
        let n = tcp.read(&mut some).await.unwrap();
        assert!(n > 0, "the request ended early: {request}");
        request += std::str::from_utf8(&some[..n]).unwrap();
        let Some((head, body)) = request.split_once("\r\n\r\n") else {
            continue;
        };
        let has_body = head.to_lowercase().contains("content-length: ");
        let body = match serde_json::from_str(body) {
            Ok(body) => body,
            Err(_) if has_body => continue,
            Err(_) => Value::Null,
        };
        let answer = format!("HTTP/1.1 {status}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
        tcp.write_all(answer.as_bytes()).await.unwrap();
        return (head.lines().next().unwrap().to_owned(), body);
    }
}

#[tokio::test]
async fn an_agent_says_what_it_does_and_that_its_over() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let client = Client::new(&server, BotToken::new("yapp_b_doing-test").unwrap()).unwrap();
    let (channel, order) = (ChannelId::new(), MessageId::new());
    let at = format!("/v1/bot/channels/{channel}/doing/{order} HTTP/1.1");
    let helpers = SayAgentDoingRequest {
        kind: AgentDoingKind::Helpers,
        helpers: Some(2),
    };

    let (said, (line, body)) = tokio::join!(
        client.say_agent_doing(channel, order, &helpers),
        next(&listener, "204 No Content"),
    );
    said.unwrap();
    assert_eq!(line, format!("PUT {at}"));
    assert_eq!(body, json!({ "kind": "helpers", "helpers": 2 }));

    let (over, (line, body)) = tokio::join!(
        client.end_agent_doing(channel, order),
        next(&listener, "204 No Content"),
    );
    over.unwrap();
    assert_eq!((line, body), (format!("DELETE {at}"), Value::Null));

    let (refused, _) = tokio::join!(
        client.say_agent_doing(channel, order, &helpers),
        next(&listener, "409 Conflict"),
    );
    assert!(matches!(refused, Err(Error::Api { status: 409, .. })));
}
