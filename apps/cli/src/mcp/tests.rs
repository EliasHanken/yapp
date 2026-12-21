//! The bridge against stand-in servers: framing and caps, notifications, the transport's
//! headers, event streams, the errors it answers with, redirects, plain HTTP, and the
//! token never shown. The end-to-end run against the real server is in tests/mcp.rs.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use base64::Engine as _;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use url::Url;

use super::framing::{self, Line};
use super::relay::{Bridge, MAX_ANSWER_BYTES, mirrored};
use super::token::McpToken;
use super::{endpoint, serve, sse};

/// Token-shaped and never real: `yapp_mcp_` and 43 base64url characters.
const TOKEN: &str = "yapp_mcp_T3st0nly-n0t-a-real-t0ken_q8Zr4VxW2mKp9LdYc";
/// Its random part alone, in case anything printed it without the prefix.
const TOKEN_TAIL: &str = "T3st0nly-n0t-a-real-t0ken_q8Zr4VxW2mKp9LdYc";

/// What a stand-in server was sent: each request's headers and body.
#[derive(Clone, Default)]
struct Seen(Arc<Mutex<Vec<(HeaderMap, Value)>>>);

impl Seen {
    fn count(&self) -> usize {
        self.0.lock().unwrap().len()
    }

    fn header(&self, i: usize, name: &str) -> Option<String> {
        self.0.lock().unwrap()[i]
            .0
            .get(name)
            .map(|v| v.to_str().unwrap().to_owned())
    }
}

async fn listen(router: Router) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    addr
}

/// A server answering each `POST /v1/mcp` with `answer(request)`, keeping what it got.
async fn server<F>(answer: F) -> (SocketAddr, Seen)
where
    F: Fn(&Value) -> Response + Clone + Send + Sync + 'static,
{
    let seen = Seen::default();
    let kept = seen.clone();
    let router = Router::new().route(
        "/v1/mcp",
        post(move |headers: HeaderMap, body: Bytes| {
            let (kept, answer) = (kept.clone(), answer.clone());
            async move {
                let value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let response = answer(&value);
                kept.0.lock().unwrap().push((headers, value));
                response
            }
        }),
    );
    (listen(router).await, seen)
}

/// The usual answer: a result for a request, `202` for anything else.
fn echo(request: &Value) -> Response {
    match request.get("id") {
        Some(id) => axum::Json(json!({ "jsonrpc": "2.0", "id": id, "result": {} })).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

fn bridge_to(addr: SocketAddr) -> Bridge {
    let server = Url::parse(&format!("http://{addr}")).unwrap();
    Bridge::new(
        endpoint::of(&server).unwrap(),
        McpToken::new(TOKEN).unwrap(),
    )
    .unwrap()
}

/// Feed `input` to `bridge`: every stdout line as JSON, and stderr. Checks on the way
/// that stdout is only JSON lines and that neither shows the token.
async fn run(bridge: &mut Bridge, input: &[u8]) -> (Vec<Value>, String) {
    let (mut out, mut diag) = (Vec::new(), Vec::new());
    serve(bridge, input, &mut out, &mut diag).await.unwrap();
    let (out, diag) = (
        String::from_utf8(out).unwrap(),
        String::from_utf8(diag).unwrap(),
    );
    for shown in [&out, &diag] {
        assert!(!shown.contains(TOKEN_TAIL), "the token was shown: {shown}");
    }
    let lines = out
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|_| panic!("not JSON on stdout: {l}")))
        .collect();
    (lines, diag)
}

fn request(id: i64, method: &str) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "method": method }).to_string()
}

fn notification(method: &str) -> String {
    json!({ "jsonrpc": "2.0", "method": method }).to_string()
}

fn lines(messages: &[String]) -> Vec<u8> {
    messages
        .iter()
        .flat_map(|m| format!("{m}\n").into_bytes())
        .collect()
}

/// The bridge's own error in `answer`: its message and `data.reason`.
fn bridge_error(answer: &Value) -> (String, String) {
    assert_eq!(answer["error"]["code"], -32000, "{answer}");
    (
        answer["error"]["message"].as_str().unwrap().to_owned(),
        answer["error"]["data"]["reason"]
            .as_str()
            .unwrap()
            .to_owned(),
    )
}

#[tokio::test]
async fn lines_are_split_on_newlines_whatever_the_reads() {
    // Two bytes a read, so lines and `\r\n`s straddle reads.
    let input: &[u8] = b"one\r\ntwo\n\nlast without a newline";
    let mut reader = tokio::io::BufReader::with_capacity(2, input);
    let mut got = Vec::new();
    while let Some(line) = framing::next_line(&mut reader, 64).await.unwrap() {
        got.push(line);
    }
    let message = |s: &str| Line::Message(s.as_bytes().to_vec());
    assert_eq!(
        got,
        [
            message("one"),
            message("two"),
            message(""),
            message("last without a newline")
        ]
    );
}

#[tokio::test]
async fn a_line_past_the_cap_is_dropped_whole_and_the_next_is_read() {
    let input: &[u8] = b"0123456789\nok\n";
    let mut reader = tokio::io::BufReader::with_capacity(3, input);
    assert_eq!(
        framing::next_line(&mut reader, 4).await.unwrap(),
        Some(Line::TooLong)
    );
    assert_eq!(
        framing::next_line(&mut reader, 4).await.unwrap(),
        Some(Line::Message(b"ok".to_vec()))
    );
    assert_eq!(framing::next_line(&mut reader, 4).await.unwrap(), None);
}

#[tokio::test]
async fn a_line_over_64_kib_gets_an_error_with_a_null_id_and_the_bridge_goes_on() {
    assert_eq!(
        framing::MAX_LINE_BYTES,
        64 * 1024,
        "the server's own request cap"
    );
    let (addr, seen) = server(echo).await;
    let mut bridge = bridge_to(addr);
    let huge = format!(
        r#"{{"jsonrpc":"2.0","id":1,"method":"x","params":{{"p":"{}"}}}}"#,
        "a".repeat(framing::MAX_LINE_BYTES)
    );
    let (out, diag) = run(&mut bridge, &lines(&[huge, request(2, "ping")])).await;
    assert_eq!(out.len(), 2);
    assert_eq!(out[0]["id"], Value::Null);
    assert_eq!(out[0]["error"]["code"], -32600);
    assert_eq!(out[1], json!({ "jsonrpc": "2.0", "id": 2, "result": {} }));
    assert_eq!(seen.count(), 1, "the long line was never sent");
    assert!(diag.contains("over 64 KiB"), "{diag}");
}

#[tokio::test]
async fn a_line_that_isnt_json_gets_a_parse_error_and_isnt_sent() {
    let (addr, seen) = server(echo).await;
    let mut bridge = bridge_to(addr);
    let (out, _) = run(&mut bridge, b"{not json\n\n   \n").await;
    assert_eq!(out.len(), 1, "blank lines are skipped");
    assert_eq!(out[0]["error"]["code"], -32700);
    assert_eq!(out[0]["id"], Value::Null);
    assert_eq!(seen.count(), 0);
}

#[tokio::test]
async fn notifications_and_responses_get_no_answer() {
    let (addr, seen) = server(echo).await;
    let mut bridge = bridge_to(addr);
    let response = json!({ "jsonrpc": "2.0", "id": "s1", "result": {} }).to_string();
    let input = lines(&[
        notification("notifications/initialized"),
        response,
        request(7, "tools/list"),
    ]);
    let (out, _) = run(&mut bridge, &input).await;
    assert_eq!(out, [json!({ "jsonrpc": "2.0", "id": 7, "result": {} })]);
    assert_eq!(seen.count(), 3, "all three were sent");
}

#[tokio::test]
async fn a_refused_notification_is_noted_but_not_answered() {
    let (addr, _) = server(|_| StatusCode::UNAUTHORIZED.into_response()).await;
    let mut bridge = bridge_to(addr);
    let (out, diag) = run(
        &mut bridge,
        &lines(&[notification("notifications/initialized")]),
    )
    .await;
    assert!(out.is_empty());
    assert!(diag.contains("invalid, expired or revoked"), "{diag}");
}

#[tokio::test]
async fn an_answer_on_several_lines_comes_back_on_one() {
    let (addr, _) = server(|request| {
        let pretty = serde_json::to_string_pretty(
            &json!({ "jsonrpc": "2.0", "id": request["id"], "result": { "a": [1, 2] } }),
        )
        .unwrap();
        ([(header::CONTENT_TYPE, "application/json")], pretty).into_response()
    })
    .await;
    let mut bridge = bridge_to(addr);
    let (out, _) = run(&mut bridge, &lines(&[request(1, "tools/list")])).await;
    assert_eq!(
        out,
        [json!({ "jsonrpc": "2.0", "id": 1, "result": { "a": [1, 2] } })]
    );
}

#[tokio::test]
async fn the_session_header_is_carried_until_a_new_handshake() {
    let (addr, seen) = server(|request| {
        let mut response = echo(request);
        if request["method"] == "initialize" {
            response
                .headers_mut()
                .insert("mcp-session-id", "session-1".parse().unwrap());
        }
        response
    })
    .await;
    let mut bridge = bridge_to(addr);
    let input = lines(&[
        request(1, "initialize"),
        notification("notifications/initialized"),
        request(2, "tools/list"),
        request(3, "initialize"),
    ]);
    run(&mut bridge, &input).await;
    assert_eq!(seen.header(0, "mcp-session-id"), None);
    assert_eq!(
        seen.header(1, "mcp-session-id").as_deref(),
        Some("session-1")
    );
    assert_eq!(
        seen.header(2, "mcp-session-id").as_deref(),
        Some("session-1")
    );
    assert_eq!(
        seen.header(3, "mcp-session-id"),
        None,
        "a new handshake starts afresh"
    );
}

#[tokio::test]
async fn the_token_and_the_transports_headers_are_sent() {
    let (addr, seen) = server(|request| {
        if request["method"] == "initialize" {
            let result = json!({ "protocolVersion": "2025-11-25", "capabilities": {} });
            return axum::Json(json!({ "jsonrpc": "2.0", "id": request["id"], "result": result }))
                .into_response();
        }
        echo(request)
    })
    .await;
    let mut bridge = bridge_to(addr);
    let modern = |id: i64, name: &str| {
        json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {
            "name": name, "arguments": {},
            "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28" },
        }})
        .to_string()
    };
    let input = lines(&[
        request(1, "initialize"),
        request(2, "tools/list"),
        modern(3, "search_messages"),
        modern(4, "héllo"),
    ]);
    let (out, _) = run(&mut bridge, &input).await;
    assert_eq!(out.len(), 4);

    assert_eq!(
        seen.header(0, "authorization").as_deref(),
        Some(format!("Bearer {TOKEN}").as_str())
    );
    assert_eq!(
        seen.header(0, "accept").as_deref(),
        Some("application/json, text/event-stream")
    );
    assert_eq!(
        seen.header(0, "content-type").as_deref(),
        Some("application/json")
    );
    assert_eq!(
        seen.header(0, "origin"),
        None,
        "MCP clients aren't browsers"
    );
    // 2025-11-25: no version on the handshake, the agreed one after it.
    assert_eq!(seen.header(0, "mcp-protocol-version"), None);
    assert_eq!(
        seen.header(1, "mcp-protocol-version").as_deref(),
        Some("2025-11-25")
    );
    assert_eq!(seen.header(1, "mcp-method").as_deref(), Some("tools/list"));
    assert_eq!(seen.header(1, "mcp-name"), None);
    // 2026-07-28: the body's version, method and tool name, mirrored.
    assert_eq!(
        seen.header(2, "mcp-protocol-version").as_deref(),
        Some("2026-07-28")
    );
    assert_eq!(seen.header(2, "mcp-method").as_deref(), Some("tools/call"));
    assert_eq!(
        seen.header(2, "mcp-name").as_deref(),
        Some("search_messages")
    );
    assert_eq!(
        seen.header(3, "mcp-name").as_deref(),
        Some("=?base64?aMOpbGxv?="),
        "a name that isn't plain ASCII goes base64"
    );
}

#[test]
fn event_data_is_joined_and_split_events_are_whole() {
    let stream = b": keep-alive\n\nevent: message\ndata: {\"a\":\r\ndata: 1}\r\n\r\n\
                   event: other\ndata: skipped\n\nid: 7\ndata:2\n\ndata: never ended";
    // Byte by byte, so every line and event straddles a push.
    let mut parser = sse::Parser::default();
    let events: Vec<Vec<u8>> = stream.iter().flat_map(|b| parser.push(&[*b])).collect();
    assert_eq!(events, [b"{\"a\":\n1}".to_vec(), b"2".to_vec()]);
}

#[tokio::test]
async fn an_event_stream_is_relayed_event_by_event() {
    let (addr, _) = server(|request| {
        let progress = json!({ "jsonrpc": "2.0", "method": "notifications/progress",
                               "params": { "progress": 1 } });
        let body = format!(
            ": open\n\ndata: {progress}\n\ndata: {{\"jsonrpc\":\"2.0\",\r\ndata: \"id\":{},\"result\":{{}}}}\r\n\r\n",
            request["id"]
        );
        ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
    })
    .await;
    let mut bridge = bridge_to(addr);
    let (out, _) = run(&mut bridge, &lines(&[request(5, "tools/call")])).await;
    assert_eq!(out.len(), 2);
    assert_eq!(out[0]["method"], "notifications/progress");
    assert_eq!(out[1], json!({ "jsonrpc": "2.0", "id": 5, "result": {} }));
}

#[tokio::test]
async fn an_event_stream_that_ends_before_the_answer_is_an_error() {
    let (addr, _) = server(|_| {
        let body = "data: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\n\n";
        ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
    })
    .await;
    let mut bridge = bridge_to(addr);
    let (out, _) = run(&mut bridge, &lines(&[request(5, "tools/call")])).await;
    assert_eq!(out.len(), 2);
    assert_eq!(out[1]["id"], 5);
    assert_eq!(bridge_error(&out[1]).1, "unreachable");
}

#[tokio::test]
async fn a_refused_token_says_its_invalid_expired_or_revoked() {
    let (addr, _) = server(|_| {
        let body = json!({ "error": { "code": "unauthorized", "message": "Unauthorized" } });
        (StatusCode::UNAUTHORIZED, axum::Json(body)).into_response()
    })
    .await;
    let mut bridge = bridge_to(addr);
    let (out, diag) = run(&mut bridge, &lines(&[request(1, "tools/list")])).await;
    assert_eq!(out[0]["id"], 1);
    let (message, reason) = bridge_error(&out[0]);
    assert!(message.contains("invalid, expired or revoked"), "{message}");
    assert_eq!(reason, "unauthorized");
    assert_eq!(out[0]["error"]["data"]["http_status"], 401);
    assert!(diag.contains("invalid, expired or revoked"), "{diag}");
}

#[tokio::test]
async fn ai_tools_switched_off_says_so_and_other_503s_say_what_they_might_be() {
    let (addr, _) = server(|request| {
        if request["id"] == 1 {
            // The server's own body when it runs without `--mcp`.
            let body = json!({ "error": { "code": "unavailable",
                                          "message": "AI tools are switched off on this server" } });
            return (StatusCode::SERVICE_UNAVAILABLE, axum::Json(body)).into_response();
        }
        // A proxy in front of a server that's down, say.
        (StatusCode::SERVICE_UNAVAILABLE, "<html>down</html>").into_response()
    })
    .await;
    let mut bridge = bridge_to(addr);
    let input = lines(&[request(1, "tools/list"), request(2, "tools/list")]);
    let (out, _) = run(&mut bridge, &input).await;
    assert_eq!(
        bridge_error(&out[0]),
        (
            "AI tools are off on this server (HTTP 503).".to_owned(),
            "ai_tools_off".to_owned()
        )
    );
    assert_eq!(
        bridge_error(&out[1]),
        (
            "AI tools are off on this server or workspace, or the server is unavailable \
             (HTTP 503)."
                .to_owned(),
            "unavailable".to_owned()
        )
    );
    assert_eq!(out[1]["error"]["data"]["http_status"], 503);
}

#[tokio::test]
async fn a_server_that_cant_be_reached_is_an_error_for_that_request() {
    // A port nothing listens on any more.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let mut bridge = bridge_to(addr);
    let input = lines(&[
        request(1, "tools/list"),
        notification("x"),
        request(2, "ping"),
    ]);
    let (out, diag) = run(&mut bridge, &input).await;
    assert_eq!(
        out.len(),
        2,
        "one answer per request, none for the notification"
    );
    for (answer, id) in out.iter().zip([1, 2]) {
        assert_eq!(answer["id"], id);
        let (message, reason) = bridge_error(answer);
        assert!(
            message.starts_with("Couldn't reach the YAPP server"),
            "{message}"
        );
        assert_eq!(reason, "unreachable");
    }
    assert!(!diag.contains(&addr.port().to_string()), "brief: {diag}");
}

#[tokio::test]
async fn json_rpc_errors_from_the_server_are_relayed_as_they_are() {
    let (addr, _) = server(|request| {
        let body = json!({ "jsonrpc": "2.0", "id": request["id"],
                           "error": { "code": -32022, "message": "Unsupported protocol version" } });
        (StatusCode::BAD_REQUEST, axum::Json(body)).into_response()
    })
    .await;
    let mut bridge = bridge_to(addr);
    let (out, _) = run(&mut bridge, &lines(&[request(3, "tools/list")])).await;
    assert_eq!(out[0]["error"]["code"], -32022);
    assert_eq!(out[0]["id"], 3);
}

#[tokio::test]
async fn other_answers_without_json_rpc_become_errors() {
    let (addr, _) = server(|request| match request["id"].as_i64() {
        Some(1) => (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, "12")],
            "slow down",
        )
            .into_response(),
        Some(2) => (StatusCode::INTERNAL_SERVER_ERROR, "<html>oops</html>").into_response(),
        _ => StatusCode::ACCEPTED.into_response(),
    })
    .await;
    let mut bridge = bridge_to(addr);
    let input = lines(&[request(1, "a"), request(2, "b"), request(3, "c")]);
    let (out, _) = run(&mut bridge, &input).await;
    assert!(bridge_error(&out[0]).0.contains("try again in 12 s"));
    assert_eq!(out[0]["error"]["data"]["retry_after_s"], 12);
    assert_eq!(bridge_error(&out[1]).1, "http");
    assert_eq!(out[1]["error"]["data"]["http_status"], 500);
    assert_eq!(bridge_error(&out[2]).1, "no_answer");
}

#[tokio::test]
async fn no_redirect_is_followed() {
    let (elsewhere, seen_elsewhere) = server(echo).await;
    let (addr, _) = server(move |_| {
        let to = format!("http://{elsewhere}/v1/mcp");
        (StatusCode::TEMPORARY_REDIRECT, [(header::LOCATION, to)]).into_response()
    })
    .await;
    let mut bridge = bridge_to(addr);
    let (out, _) = run(&mut bridge, &lines(&[request(1, "tools/list")])).await;
    assert_eq!(bridge_error(&out[0]).1, "redirect");
    assert_eq!(out[0]["error"]["data"]["http_status"], 307);
    assert_eq!(seen_elsewhere.count(), 0, "the token went nowhere else");
}

#[tokio::test]
async fn answers_over_16_mib_are_dropped() {
    let (addr, _) = server(|request| {
        let padding = " ".repeat(MAX_ANSWER_BYTES);
        let body = format!(
            r#"{{"jsonrpc":"2.0","id":{},"result":{{}}}}{padding}"#,
            request["id"]
        );
        let kind = match request["method"].as_str() {
            Some("stream") => "text/event-stream",
            _ => "application/json",
        };
        ([(header::CONTENT_TYPE, kind)], body).into_response()
    })
    .await;
    let mut bridge = bridge_to(addr);
    let (out, _) = run(
        &mut bridge,
        &lines(&[request(1, "whole"), request(2, "stream")]),
    )
    .await;
    assert_eq!(out.len(), 2);
    for answer in &out {
        assert_eq!(bridge_error(answer).1, "too_large");
    }
}

#[test]
fn plain_http_goes_only_to_this_computer() {
    let endpoint = |s: &str| endpoint::of(&Url::parse(s).unwrap());
    for ok in [
        "https://chat.example.org",
        "https://chat.example.org/",
        "http://127.0.0.1:7171",
        "http://127.8.9.10",
        "http://localhost:7171",
        "http://[::1]:7171",
        "http://LOCALHOST:7171",
        "http://127.1:7171",
    ] {
        assert!(endpoint(ok).is_ok(), "{ok}");
    }
    assert_eq!(
        endpoint("http://127.1:7171").unwrap().as_str(),
        "http://127.0.0.1:7171/v1/mcp",
        "short forms are the loopback address they stand for"
    );
    assert_eq!(
        endpoint("https://chat.example.org/").unwrap().as_str(),
        "https://chat.example.org/v1/mcp"
    );
    assert_eq!(
        endpoint("https://example.org/yapp/").unwrap().as_str(),
        "https://example.org/yapp/v1/mcp"
    );
    for refused in [
        "http://chat.example.org",
        "http://192.168.1.10:7171",
        "http://100.64.0.1",
        "http://localhost.example.org",
        "http://[::ffff:127.0.0.1]",
        "ftp://chat.example.org",
        "http://localhost.:7171",
        "http://foo.localhost",
        "http://0.0.0.0:7171",
        "http://[::]:7171",
        "http://me:secret@127.0.0.1:7171",
        "https://me:secret@chat.example.org",
        "https://chat.example.org/?x=1",
    ] {
        let err = endpoint(refused).unwrap_err().to_string();
        assert!(!err.contains("secret"), "{err}");
    }
}

#[test]
fn the_token_comes_from_the_environment_or_a_private_file_and_is_never_shown() {
    use std::ffi::OsString;
    let os = |s: &str| Some(OsString::from(s));
    let token = McpToken::from_sources(os(&format!("  {TOKEN}\n")), None).unwrap();
    assert_eq!(format!("{token:?}"), "McpToken(<redacted>)");
    assert!(token.bearer().is_sensitive());

    let errors = [
        McpToken::from_sources(None, None).unwrap_err(),
        McpToken::from_sources(os(TOKEN), os("/nowhere")).unwrap_err(),
        // A session token pasted by mistake: refused, and not repeated.
        McpToken::from_sources(os(&format!("yapp_s_{TOKEN_TAIL}")), None).unwrap_err(),
        McpToken::from_sources(os(&format!("{TOKEN} trailing")), None).unwrap_err(),
    ];
    for e in errors {
        assert!(!format!("{e:#}").contains(TOKEN_TAIL), "{e:#}");
    }

    let dir = std::env::temp_dir().join(format!("yapp-cli-mcp-token-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("token");
    std::fs::write(&file, format!("{TOKEN}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        let e = McpToken::from_sources(None, Some(file.clone().into())).unwrap_err();
        assert!(format!("{e:#}").contains("chmod 600"), "{e:#}");
        assert!(!format!("{e:#}").contains(TOKEN_TAIL));
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let from_file = McpToken::from_sources(None, Some(file.into())).unwrap();
    assert!(from_file == token);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A server that answers every POST with an event stream of keep-alives and nothing else.
async fn keep_alive_server() -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let mut request = vec![0; 64 * 1024];
                let _ = socket.read(&mut request).await;
                let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
                            transfer-encoding: chunked\r\n\r\n";
                if socket.write_all(head.as_bytes()).await.is_err() {
                    return;
                }
                let ping = ": ping\n\n";
                let chunk = format!("{:x}\r\n{ping}\r\n", ping.len());
                while socket.write_all(chunk.as_bytes()).await.is_ok() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            });
        }
    });
    addr
}

#[tokio::test]
async fn a_request_still_unanswered_at_the_deadline_gets_a_timeout_error() {
    let addr = keep_alive_server().await;
    let mut bridge = bridge_to(addr).with_deadline(Duration::from_millis(300));
    let started = std::time::Instant::now();
    let input = lines(&[request(1, "tools/call"), request(2, "tools/call")]);
    let (out, diag) = run(&mut bridge, &input).await;
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(out.len(), 2, "each request gets its own: {out:?}");
    for (answer, id) in out.iter().zip([1, 2]) {
        assert_eq!(answer["id"], id);
        assert_eq!(bridge_error(answer).1, "timeout");
    }
    assert!(diag.contains("didn't answer in time"), "{diag}");
}

#[tokio::test]
async fn an_odd_protocol_version_in_meta_isnt_put_in_a_header() {
    let (addr, seen) = server(|request| {
        if request["method"] == "initialize" {
            let result = json!({ "protocolVersion": "2025-11-25" });
            return axum::Json(json!({ "jsonrpc": "2.0", "id": request["id"], "result": result }))
                .into_response();
        }
        echo(request)
    })
    .await;
    let mut bridge = bridge_to(addr);
    let with_version = |id: i64, version: &str| {
        json!({ "jsonrpc": "2.0", "id": id, "method": "tools/list", "params": {
            "_meta": { "io.modelcontextprotocol/protocolVersion": version } } })
        .to_string()
    };
    let input = lines(&[
        request(1, "initialize"),
        with_version(2, &"9".repeat(33)),
        with_version(3, "2026-07-28 x"),
        with_version(4, "2026-07-28\r\nx-evil: 1"),
        with_version(5, "héllo"),
        with_version(6, &"9".repeat(32)),
    ]);
    run(&mut bridge, &input).await;
    for i in 1..=4 {
        assert_eq!(
            seen.header(i, "mcp-protocol-version"),
            None,
            "request {i}: the body's odd version is neither sent nor replaced"
        );
        assert_eq!(seen.header(i, "x-evil"), None);
    }
    assert_eq!(seen.header(5, "mcp-protocol-version"), Some("9".repeat(32)));
}

#[test]
fn mirrored_values_go_base64_unless_plain_and_are_capped() {
    let decode = |v: &str| {
        let inner = v
            .strip_prefix("=?base64?")
            .unwrap()
            .strip_suffix("?=")
            .unwrap();
        String::from_utf8(
            base64::engine::general_purpose::STANDARD
                .decode(inner)
                .unwrap(),
        )
        .unwrap()
    };
    assert_eq!(mirrored("tools/call").unwrap(), "tools/call");
    for odd in [
        "a\r\nb",
        "a\tb",
        " lead",
        "trail ",
        "=?base64?aGk=?=",
        "héllo",
    ] {
        let value = mirrored(odd).unwrap();
        let value = value.to_str().unwrap();
        assert!(value.starts_with("=?base64?"), "{odd:?} went as {value:?}");
        assert_eq!(decode(value), odd);
    }
    assert!(mirrored(&"a".repeat(1024)).is_some());
    assert!(
        mirrored(&"a".repeat(1025)).is_none(),
        "past 1 KiB, not mirrored"
    );
}

#[tokio::test]
async fn a_null_id_and_a_batch_get_the_servers_answer() {
    let (addr, _) = server(|request| {
        if !request.is_object() {
            let body = json!({ "jsonrpc": "2.0", "id": null,
                               "error": { "code": -32600, "message": "Invalid Request" } });
            return (StatusCode::BAD_REQUEST, axum::Json(body)).into_response();
        }
        echo(request)
    })
    .await;
    let mut bridge = bridge_to(addr);
    let null_id = json!({ "jsonrpc": "2.0", "id": null, "method": "ping" }).to_string();
    let batch = format!("[{},{}]", request(1, "ping"), request(2, "ping"));
    let (out, _) = run(&mut bridge, &lines(&[null_id, batch])).await;
    assert_eq!(
        out[0],
        json!({ "jsonrpc": "2.0", "id": null, "result": {} })
    );
    assert_eq!(out[1]["id"], Value::Null);
    assert_eq!(out[1]["error"]["code"], -32600);
}

#[tokio::test]
async fn an_answer_for_another_id_is_refused() {
    let (addr, _) = server(|request| {
        let id = match request["id"].as_i64() {
            Some(1) => json!(1.0),
            Some(2) => json!(99),
            // Null with an error: an id the server couldn't read, which JSON-RPC allows.
            _ => Value::Null,
        };
        let body = match id {
            Value::Null => json!({ "jsonrpc": "2.0", "id": id,
                                   "error": { "code": -32600, "message": "Invalid Request" } }),
            _ => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
        };
        axum::Json(body).into_response()
    })
    .await;
    let mut bridge = bridge_to(addr);
    let input = lines(&[request(1, "a"), request(2, "b"), request(3, "c")]);
    let (out, _) = run(&mut bridge, &input).await;
    for (answer, id) in out[..2].iter().zip([1, 2]) {
        assert_eq!(answer["id"], id, "{answer}");
        assert_eq!(bridge_error(answer).1, "mismatched_id");
    }
    assert_eq!(out[2]["id"], Value::Null);
    assert_eq!(out[2]["error"]["code"], -32600);
}

#[tokio::test]
async fn an_answer_for_another_id_in_a_stream_is_dropped() {
    let (addr, _) = server(|_| {
        let body = "data: {\"jsonrpc\":\"2.0\",\"id\":99,\"result\":{}}\n\n";
        ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
    })
    .await;
    let mut bridge = bridge_to(addr);
    let (out, diag) = run(&mut bridge, &lines(&[request(1, "tools/call")])).await;
    assert_eq!(out.len(), 1, "{out:?}");
    assert_eq!(out[0]["id"], 1);
    assert_eq!(
        bridge_error(&out[0]).1,
        "unreachable",
        "the stream ended unanswered"
    );
    assert!(diag.contains("another request"), "{diag}");
}

#[tokio::test]
async fn a_stream_of_many_events_stops_at_16_mib() {
    let (addr, _) = server(|_| {
        let progress = format!(
            "data: {}\n\n",
            json!({ "jsonrpc": "2.0", "method": "notifications/progress",
                    "params": { "message": "p".repeat(64 * 1024) } })
        );
        let body = progress.repeat(MAX_ANSWER_BYTES / progress.len() + 2);
        ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
    })
    .await;
    let mut bridge = bridge_to(addr);
    let (out, _) = run(&mut bridge, &lines(&[request(1, "tools/call")])).await;
    let (last, events) = out.split_last().unwrap();
    assert!(
        events.len() > 200,
        "events went through until the cap: {}",
        events.len()
    );
    assert!(
        events
            .iter()
            .all(|e| e["method"] == "notifications/progress")
    );
    assert_eq!(last["id"], 1);
    assert_eq!(bridge_error(last).1, "too_large");
}
