//! `yapp-cli agent` end to end: the real binary against the real server. An agent made on the
//! command line reads the one page its owner let it into, with the token that's in its folder.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

use serde_json::{Value, json};
use sqlx::PgPool;
use yapp_server::app::{AppState, Config, spawn};
use yapp_server::auth::hash_password;
use yapp_server::testing::{seed_basic_with_hash, server_pool};

const PW: &str = "pw-e2e-123";

/// Plain HTTP to the test server.
fn http() -> reqwest::Client {
    let tls = yapp_client_core::tls_client_config(&[]).unwrap();
    reqwest::Client::builder()
        .tls_backend_preconfigured((*tls).clone())
        .no_proxy()
        .build()
        .unwrap()
}

/// What's in `ask`'s answer.
async fn json_of(ask: reqwest::RequestBuilder) -> Value {
    let r = ask.send().await.unwrap();
    let (status, text) = (r.status(), r.text().await.unwrap());
    assert!(status.is_success(), "{status}: {text}");
    serde_json::from_str(&text).unwrap()
}

fn with(ask: reqwest::RequestBuilder, body: &Value) -> reqwest::RequestBuilder {
    ask.header("content-type", "application/json")
        .body(body.to_string())
}

struct Cli<'a> {
    base: &'a str,
    data: &'a Path,
}

impl Cli<'_> {
    /// Whether it worked, and all it printed.
    async fn run(&self, args: &[&str]) -> (bool, String) {
        let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_yapp-cli"))
            .args(["--server", self.base, "--wait-s", "5", "--data-dir"])
            .arg(self.data.join("alice"))
            .args(args)
            .current_dir(self.data)
            // What a computer keeps to know itself goes here too.
            .env("HOME", self.data)
            .env("XDG_DATA_HOME", self.data)
            .env("LOCALAPPDATA", self.data)
            .env("YAPP_PASSWORD", PW)
            .env_remove("RUST_LOG")
            .kill_on_drop(true)
            .output()
            .await
            .unwrap();
        let said = [output.stdout, output.stderr].concat();
        (output.status.success(), String::from_utf8(said).unwrap())
    }

    async fn ok(&self, args: &[&str]) -> String {
        let (worked, said) = self.run(args).await;
        assert!(worked, "{args:?}: {said}");
        said
    }
}

#[sqlx::test(migrations = "../server/migrations")]
async fn an_agent_reads_the_one_page_it_was_let_into(pool: PgPool) {
    let s = seed_basic_with_hash(&pool, &hash_password(PW).unwrap()).await;
    let on = sqlx::query("UPDATE workspaces SET ai_tools_enabled = true");
    on.execute(&pool).await.unwrap();
    let config = Config {
        docs: true,
        mcp: true,
        ..Config::default()
    };
    let state = AppState::with_config(server_pool(&pool), config);
    let server = spawn(state, "127.0.0.1:0".parse().unwrap()).await.unwrap();
    let base = format!("http://{}", server.addr);
    let dir = tempfile::tempdir().unwrap();
    let cli = Cli {
        base: &base,
        data: dir.path(),
    };
    cli.ok(&["login", "alice"]).await;

    let http = http();
    let login = json!({ "username": "alice", "password": PW });
    let login = json_of(with(http.post(format!("{base}/v1/sessions")), &login)).await;
    let alice = login["token"].as_str().unwrap();
    let mut twice = String::new();
    for title in ["Checkout", "Salaries", "Twice", "Twice"] {
        let docs = format!("{base}/v1/workspaces/{}/docs", s.ws_a);
        let page = json!({ "title": title, "text": format!("In {title}") });
        let made = json_of(with(http.post(docs).bearer_auth(alice), &page)).await;
        twice = made["id"].as_str().unwrap().to_owned();
    }

    let made = cli
        .ok(&["agent", "new", "Atlas", "workspace a", "--dir", "atlas"])
        .await;
    let kept = dir.path().join("atlas/.yapp/bot-token");
    let token = std::fs::read_to_string(&kept).unwrap();
    let token = token.trim();
    assert!(made.contains("made Atlas (@"), "{made}");
    assert!(!made.contains(token), "a token is never printed");
    // Not over another bot's.
    let (worked, said) = cli
        .run(&["agent", "new", "Forge", "Workspace A", "--dir", "atlas"])
        .await;
    assert!(!worked && said.contains("another bot's"), "{said}");
    assert_eq!(std::fs::read_to_string(&kept).unwrap().trim(), token);

    let reads = || async {
        let docs = http.get(format!("{base}/v1/bot/docs")).bearer_auth(token);
        let docs = json_of(docs).await;
        let docs = docs["docs"].as_array().unwrap().iter();
        let titles = docs.map(|d| d["title"].as_str().unwrap().to_owned());
        titles.collect::<Vec<_>>()
    };
    assert!(reads().await.is_empty());
    let said = cli.ok(&["agent", "let-in", "atlas", "checkout"]).await;
    assert!(said.contains("Atlas reads \"Checkout\" now"), "{said}");
    assert_eq!(reads().await, ["Checkout"]);

    for (args, why) in [
        (["atlas", "Twice"], "say which by its id"),
        (["atlas", "Nowhere"], "no page called"),
        (["forge", "Checkout"], "no agent called"),
    ] {
        let (worked, said) = cli.run(&["agent", "let-in", args[0], args[1]]).await;
        assert!(!worked && said.contains(why), "{args:?}: {said}");
    }
    // One of two with the same title, by its id; and out again, by a link.
    cli.ok(&["agent", "let-in", "atlas", &twice]).await;
    assert_eq!(reads().await, ["Checkout", "Twice"]);
    cli.ok(&[
        "agent",
        "take-out",
        "atlas",
        &format!("https://example.org/{twice}"),
    ])
    .await;
    cli.ok(&["agent", "take-out", "@Atlas", "Checkout"]).await;
    assert!(reads().await.is_empty());

    // Linked anew, in its own folder alone: the token before is no good.
    let (worked, said) = cli.run(&["agent", "link", "atlas"]).await;
    assert!(worked, "a folder of nobody's: {said}");
    let here = std::fs::read_to_string(dir.path().join(".yapp/bot-token")).unwrap();
    let old = http.get(format!("{base}/v1/bot/me")).bearer_auth(token);
    assert_eq!(old.send().await.unwrap().status(), 401);
    let new = http
        .get(format!("{base}/v1/bot/me"))
        .bearer_auth(here.trim());
    assert_eq!(new.send().await.unwrap().status(), 200);
    cli.ok(&["agent", "link", "atlas", "--dir", "atlas"]).await;
    assert_ne!(std::fs::read_to_string(&kept).unwrap().trim(), token);
    cli.ok(&["agent", "new", "Forge", "Workspace A", "--dir", "forge"])
        .await;
    let (worked, said) = cli.run(&["agent", "link", "forge", "--dir", "atlas"]).await;
    assert!(!worked && said.contains("another bot's"), "{said}");
}
