//! `yapp-cli mcp` end to end: the real binary, run as an AI tool's config runs it
//! (`yapp-cli` with `["mcp"]`, `YAPP_SERVER` and `YAPP_MCP_TOKEN` in its environment),
//! against the real server with `--mcp` on. A handshake, the tool list and tool calls in
//! both MCP revisions; then the token revoked, and refused. Neither stdout nor stderr
//! ever shows the token.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::io::AsyncWriteExt as _;
use yapp_protocol::ai_tokens::AiTokenCreatedResponse;
use yapp_protocol::http::LoginResponse;
use yapp_server::app::{AppState, Config, spawn};
use yapp_server::auth::hash_password;
use yapp_server::testing::{seed_basic_with_hash, server_pool};

const PW: &str = "pw-e2e-123";

/// Plain HTTP to the test server, as an admin's app would make the token.
fn http() -> reqwest::Client {
    let tls = yapp_client_core::tls_client_config(&[]).unwrap();
    reqwest::Client::builder()
        .tls_backend_preconfigured((*tls).clone())
        .no_proxy()
        .build()
        .unwrap()
}

async fn login(http: &reqwest::Client, base: &str, user: &str) -> String {
    let r = http
        .post(format!("{base}/v1/sessions"))
        .header("content-type", "application/json")
        .body(json!({ "username": user, "password": PW }).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    serde_json::from_slice::<LoginResponse>(&r.bytes().await.unwrap())
        .unwrap()
        .token
}

/// What one run of the bridge printed: stdout's lines as JSON, and stderr.
struct Ran {
    answers: Vec<Value>,
    stderr: String,
}

/// Run `yapp-cli mcp` with `input` on stdin until it ends.
async fn bridge(base: &str, token: &str, input: &[Value]) -> Ran {
    bridge_with(base, token, input, &[]).await
}

/// [`bridge`], with `env` added to its environment.
async fn bridge_with(base: &str, token: &str, input: &[Value], env: &[(&str, &str)]) -> Ran {
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_yapp-cli"))
        .arg("mcp")
        .envs(env.iter().copied())
        .env("YAPP_SERVER", base)
        .env("YAPP_MCP_TOKEN", token)
        .env_remove("YAPP_MCP_TOKEN_FILE")
        .env_remove("RUST_LOG")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for message in input {
        stdin
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
    }
    drop(stdin); // The end of stdin: the bridge stops.
    let output = tokio::time::timeout(Duration::from_secs(60), child.wait_with_output())
        .await
        .expect("the bridge stops at the end of stdin")
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{stderr}");
    let secret = token.trim_start_matches("yapp_mcp_");
    assert!(!stdout.contains(secret), "the token on stdout");
    assert!(!stderr.contains(secret), "the token on stderr");
    let answers = stdout
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|_| panic!("not JSON-RPC: {l}")))
        .collect();
    Ran { answers, stderr }
}

#[sqlx::test(migrations = "../server/migrations")]
async fn an_ai_tool_reads_through_the_bridge_until_its_token_is_revoked(pool: PgPool) {
    let s = seed_basic_with_hash(&pool, &hash_password(PW).unwrap()).await;
    let config = Config {
        mcp: true,
        ..Config::default()
    };
    let srv = spawn(
        AppState::with_config(server_pool(&pool), config),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    let base = format!("http://{}", srv.addr);
    let http = http();
    let alice = login(&http, &base, "alice").await;

    let r = http
        .put(format!("{base}/v1/workspaces/{}/ai-tools", s.ws_a))
        .bearer_auth(&alice)
        .header("content-type", "application/json")
        .body(json!({ "enabled": true }).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let r = http
        .post(format!("{base}/v1/account/ai-tokens"))
        .bearer_auth(&alice)
        .header("content-type", "application/json")
        .body(
            json!({ "workspace_id": s.ws_a, "name": "My AI", "password": PW,
                    "scopes": ["messages:read"], "private_channels": false })
            .to_string(),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    let made: AiTokenCreatedResponse = serde_json::from_slice(&r.bytes().await.unwrap()).unwrap();
    let token = made.secret.clone();

    // 2025-11-25: the handshake, then the version in the header the bridge carries.
    let initialize = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-11-25", "capabilities": {},
        "clientInfo": { "name": "e2e", "version": "1" } } });
    let initialized = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    let list = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" });
    let call = json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                       "params": { "name": "list_channels", "arguments": {} } });
    // 2026-07-28: no handshake; the bridge mirrors the body into the headers.
    let modern = json!({ "jsonrpc": "2.0", "id": "four", "method": "tools/call", "params": {
        "name": "about", "arguments": {},
        "_meta": {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": { "name": "e2e", "version": "1" },
            "io.modelcontextprotocol/clientCapabilities": {},
        } } });
    let ran = bridge(
        &base,
        &token,
        &[initialize, initialized, list, call, modern],
    )
    .await;
    let a = &ran.answers;
    assert_eq!(
        a.len(),
        4,
        "one answer per request, none for the notification: {a:?}"
    );
    assert_eq!(a[0]["id"], 1);
    assert_eq!(a[0]["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(a[1]["id"], 2);
    let tools: Vec<&str> = a[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(
        tools.contains(&"list_channels") && tools.contains(&"search_messages"),
        "{tools:?}"
    );
    assert!(
        !tools.contains(&"list_members"),
        "no members:read: {tools:?}"
    );
    assert_eq!(a[2]["id"], 3);
    assert_eq!(a[2]["result"]["isError"], false, "{}", a[2]);
    // The warning that the text is data, then the answer's JSON.
    let text = a[2]["result"]["content"][0]["text"].as_str().unwrap();
    let listed: Value = serde_json::from_str(&text[text.find('{').unwrap()..]).unwrap();
    let mut names: Vec<&str> = listed["channels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    names.sort_unstable();
    // The seed's other channel in the workspace is alice's private one.
    assert_eq!(names, ["general"], "private channels are off");
    assert_eq!(a[3]["id"], "four");
    assert_eq!(a[3]["result"]["resultType"], "complete", "{}", a[3]);
    assert_eq!(a[3]["result"]["isError"], false, "{}", a[3]);

    // Revoked: the next request is refused, and says why.
    let r = http
        .delete(format!("{base}/v1/account/ai-tokens/{}", made.token.id))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{}", r.status());
    let list = json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/list",
        "params": { "_meta": {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": {},
        } } });
    let ran = bridge(&base, &token, &[list]).await;
    assert_eq!(ran.answers.len(), 1);
    let refused = &ran.answers[0];
    assert_eq!(refused["id"], 5);
    assert_eq!(
        refused["error"]["data"]["reason"], "unauthorized",
        "{refused}"
    );
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("invalid, expired or revoked")
    );
    assert!(
        ran.stderr.contains("invalid, expired or revoked"),
        "{}",
        ran.stderr
    );

    srv.shutdown().await.unwrap();
}

#[tokio::test]
async fn proxies_in_the_environment_are_never_used() {
    // A stand-in proxy that only counts who connects to it.
    let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_url = format!("http://{}", proxy.local_addr().unwrap());
    let connected = Arc::new(AtomicUsize::new(0));
    let counted = connected.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = proxy.accept().await {
            counted.fetch_add(1, Ordering::SeqCst);
            drop(socket);
        }
    });
    // And a stand-in server that answers every request.
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", server.local_addr().unwrap());
    let router = axum::Router::new().route(
        "/v1/mcp",
        axum::routing::post(|body: axum::body::Bytes| async move {
            let request: Value = serde_json::from_slice(&body).unwrap();
            axum::Json(json!({ "jsonrpc": "2.0", "id": request["id"], "result": {} }))
        }),
    );
    tokio::spawn(async move { axum::serve(server, router).await.unwrap() });

    let proxies = [
        ("HTTP_PROXY", proxy_url.as_str()),
        ("http_proxy", proxy_url.as_str()),
        ("HTTPS_PROXY", proxy_url.as_str()),
        ("https_proxy", proxy_url.as_str()),
        ("ALL_PROXY", proxy_url.as_str()),
        ("all_proxy", proxy_url.as_str()),
        ("NO_PROXY", ""),
        ("no_proxy", ""),
    ];
    let token = "yapp_mcp_T3st0nly-n0t-a-real-t0ken_q8Zr4VxW2mKp9LdYc";
    let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    let ran = bridge_with(&base, token, &[list], &proxies).await;
    assert_eq!(
        ran.answers,
        [json!({ "jsonrpc": "2.0", "id": 1, "result": {} })]
    );
    assert_eq!(
        connected.load(Ordering::SeqCst),
        0,
        "nothing went through the proxy"
    );
}
