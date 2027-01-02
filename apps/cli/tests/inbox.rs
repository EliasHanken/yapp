//! `yapp-cli inbox` end to end: the real binary against the real server, listing what
//! needs alice, finishing it and putting it back, and what it says when it can't.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

use serde_json::Value;
use sqlx::PgPool;
use yapp_server::app::{AppState, spawn};
use yapp_server::auth::hash_password;
use yapp_server::testing::{seed_basic_with_hash, server_pool};

const PW: &str = "pw-e2e-123";

struct Cli<'a> {
    base: &'a str,
    data: &'a Path,
    wait_s: &'a str,
}

/// What one run printed, and its exit code.
struct Ran {
    code: Option<i32>,
    out: String,
    err: String,
}

impl Cli<'_> {
    async fn run(&self, user: &str, args: &[&str]) -> Ran {
        self.run_logging(None, user, args).await
    }

    /// With `RUST_LOG` as `log`.
    async fn run_logging(&self, log: Option<&str>, user: &str, args: &[&str]) -> Ran {
        let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_yapp-cli"))
            .args(["--server", self.base, "--wait-s", self.wait_s])
            .arg("--data-dir")
            .arg(self.data.join(user))
            .args(args)
            .env("YAPP_PASSWORD", PW)
            .env_remove("RUST_LOG")
            .envs(log.map(|log| ("RUST_LOG", log)))
            .kill_on_drop(true)
            .output()
            .await
            .unwrap();
        Ran {
            code: output.status.code(),
            out: String::from_utf8(output.stdout).unwrap(),
            err: String::from_utf8(output.stderr).unwrap(),
        }
    }

    async fn ok(&self, user: &str, args: &[&str]) -> String {
        let ran = self.run(user, args).await;
        assert_eq!(ran.code, Some(0), "{args:?}: {}{}", ran.out, ran.err);
        ran.out
    }

    async fn inbox(&self) -> Value {
        serde_json::from_str(&self.ok("alice", &["inbox", "--json"]).await).unwrap()
    }
}

#[sqlx::test(migrations = "../server/migrations")]
async fn activity_is_listed_finished_and_put_back(pool: PgPool) {
    seed_basic_with_hash(&pool, &hash_password(PW).unwrap()).await;
    let state = AppState::new(server_pool(&pool));
    let server = spawn(state, "127.0.0.1:0".parse().unwrap()).await.unwrap();
    let base = format!("http://{}", server.addr);
    let dir = tempfile::tempdir().unwrap();
    let cli = Cli {
        base: &base,
        data: dir.path(),
        wait_s: "5",
    };
    cli.ok("alice", &["login", "alice"]).await;
    cli.ok("bob", &["login", "bob"]).await;
    let nothing = cli.ok("alice", &["inbox"]).await;
    assert_eq!(nothing, "Nothing needs you.\n");

    let general = "Workspace A/general";
    cli.ok("bob", &["send", general, "@alice pick\na cover?"])
        .await;
    let shown = cli.ok("alice", &["inbox"]).await;
    assert!(shown.starts_with("For you: 1\n\nNEW\n* "), "{shown}");
    assert!(
        shown.contains("mentioned you · Workspace A/general"),
        "{shown}"
    );
    assert!(
        shown.contains("\n    @alice pick\n    a cover?\n"),
        "{shown}"
    );

    let inbox = cli.inbox().await;
    assert_eq!(
        (&inbox["number"], &inbox["new"][0]["kind"]),
        (&1.into(), &"mention".into())
    );
    let id = inbox["new"][0]["id"].as_str().unwrap().to_owned();
    cli.ok("alice", &["inbox", "done", &id]).await;
    assert_eq!(cli.inbox().await["number"], 0);
    let again = cli.run("alice", &["inbox", "done", &id]).await;
    assert_eq!(again.code, Some(1));
    assert!(
        again.err.contains("nothing that needs you has the id"),
        "{}",
        again.err
    );
    cli.ok("alice", &["inbox", "back", &id]).await;
    assert_eq!(cli.inbox().await["number"], 1);

    // Without a connection: what was there last, and what you finish waits. Each run waits for
    // the server as long as it may, and it's gone.
    server.shutdown().await.unwrap();
    let cli = Cli { wait_s: "1", ..cli };
    let shown = cli.run("alice", &["inbox"]).await;
    assert_eq!(shown.code, Some(0), "{}", shown.err);
    assert!(shown.err.contains("offline"), "{}", shown.err);
    assert!(shown.out.contains("mentioned you"), "{}", shown.out);
    let done = cli.run("alice", &["inbox", "done", &id]).await;
    assert_eq!(done.code, Some(2), "{}", done.err);
    assert!(done.err.contains("saved"), "{}", done.err);
    let shown = cli.run("alice", &["inbox"]).await;
    assert_eq!(shown.out, "Nothing needs you.\n");
}

/// Everything asked for, by the longest names, and still no token: at `trace` the WebSocket
/// library writes out what it sends.
#[sqlx::test(migrations = "../server/migrations")]
async fn no_log_level_writes_what_goes_over_the_web_socket(pool: PgPool) {
    seed_basic_with_hash(&pool, &hash_password(PW).unwrap()).await;
    let state = AppState::new(server_pool(&pool));
    let server = spawn(state, "127.0.0.1:0".parse().unwrap()).await.unwrap();
    let base = format!("http://{}", server.addr);
    let dir = tempfile::tempdir().unwrap();
    let cli = Cli {
        base: &base,
        data: dir.path(),
        wait_s: "5",
    };
    cli.ok("alice", &["login", "alice"]).await;
    let all = "trace,tungstenite::handshake::client=trace,tungstenite::protocol::frame=trace";
    let ran = cli.run_logging(Some(all), "alice", &["inbox"]).await;
    assert_eq!(ran.code, Some(0), "{}", ran.out);
    // Compared without printing any of it: a failure here would write out the token.
    let lines = || ran.err.lines().filter(|line| line.contains("TRACE"));
    assert!(lines().count() > 0, "nothing is logged at trace");
    let of_it = lines().filter(|line| line.contains("tungstenite")).count();
    assert_eq!(of_it, 0, "lines of the WebSocket library");
    server.shutdown().await.unwrap();
}
