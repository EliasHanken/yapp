//! `yapp-agent setup` against a real server, with a made-up Claude Code.

use std::fs;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use crate::made_up_console::{Console, Home, OURS, words};
use serde_json::{Value, json};
use sqlx::PgPool;
use yapp_agent::config::Config;
use yapp_agent::own::Own;
use yapp_server::app::{AppState, Config as Settings, RunningServer, spawn};
use yapp_server::auth::hash_password;
use yapp_server::testing::{seed_basic_with_hash, server_pool};

const PW: &str = "pw-agent-setup-123";

/// A server with a bot of Alice's, and Alice's own computer.
struct Env {
    server: RunningServer,
    alice: String,
    home: Home,
    token: PathBuf,
}

impl Env {
    async fn new(pool: &PgPool, scopes: &[&str]) -> Env {
        let seeded = seed_basic_with_hash(pool, &hash_password(PW).unwrap()).await;
        let state = AppState::with_config(server_pool(pool), Settings::default());
        let server = spawn(state, "127.0.0.1:0".parse().unwrap()).await.unwrap();
        let admin = "UPDATE users SET instance_admin = true WHERE username = 'alice'";
        sqlx::query(admin).execute(pool).await.unwrap();
        let at = format!("http://{}", server.addr);
        let login = json!({ "username": "alice", "password": PW });
        let session = ask(&at, "", "/v1/sessions", &login).await;
        let session = session["token"].as_str().unwrap();
        let manifest = format!(
            "manifest = 1\nid = \"com.example.atlas\"\nname = \"Atlas\"\nversion = \"1.0.0\"\n\
             host_api = \"^1\"\nscopes = {scopes:?}\n"
        );
        let app = ask(&at, session, "/v1/apps", &json!({ "manifest": manifest })).await;
        let install = json!({ "app_id": app["app"]["id"], "version": "1.0.0", "scopes": scopes });
        let path = format!("/v1/workspaces/{}/apps", seeded.ws_a);
        let installed = ask(&at, session, &path, &install).await;
        let home = Home::new();
        let token = home.path.join("token.txt");
        fs::write(&token, installed["token"].as_str().unwrap()).unwrap();
        fs::set_permissions(&token, fs::Permissions::from_mode(0o600)).unwrap();
        let alice = seeded.alice.to_string();
        Env {
            server,
            alice,
            home,
            token,
        }
    }

    /// `setup` for `owner` in `folder`, with `typed_in` on the keyboard.
    async fn setup(&self, folder: &Path, owner: &str, typed_in: &str) -> Output {
        let mut run = self.home.terminal(OURS);
        run.args(["setup", "--owner", owner, "--runs", "cargo test *"]);
        run.arg("--server")
            .arg(format!("http://{}", self.server.addr));
        run.arg("--folder")
            .arg(folder)
            .arg("--token-file")
            .arg(&self.token);
        typed(run, typed_in.to_owned()).await
    }

    fn written(&self) -> Vec<PathBuf> {
        let agents = fs::read_dir(self.home.agents());
        agents
            .map(|all| all.map(|one| one.unwrap().path()).collect())
            .unwrap_or_default()
    }
}

/// What `run` says, with `answers` on the keyboard.
async fn typed(mut run: Command, answers: String) -> Output {
    run.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let run = tokio::task::spawn_blocking(move || {
        let mut run = run.spawn().unwrap();
        // It may have ended before it read any.
        let _ = run.stdin.take().unwrap().write_all(answers.as_bytes());
        run.wait_with_output().unwrap()
    });
    let ended = tokio::time::timeout(Duration::from_secs(60), run).await;
    ended.unwrap().unwrap()
}

async fn ask(at: &str, token: &str, path: &str, body: &Value) -> Value {
    let http = panel_helper::http::client(Duration::from_secs(20)).unwrap();
    let request = http.post(format!("{at}{path}")).bearer_auth(token);
    let request = request
        .header("content-type", "application/json")
        .body(body.to_string());
    let answer = request.send().await.unwrap();
    let (status, answer) = (answer.status(), answer.bytes().await.unwrap());
    assert!(
        status.is_success(),
        "{path}: {status} {}",
        String::from_utf8_lossy(&answer)
    );
    serde_json::from_slice(&answer).unwrap()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn after_a_typed_yes_the_agent_can_be_started(pool: PgPool) {
    let env = Env::new(&pool, &["members:read"]).await;
    let shop = env.home.shop();
    let out = env.setup(&shop, "@Alice", "yes\n").await;
    let said = words(&out);
    assert!(out.status.success(), "{said}");
    // What it will be is shown before the yes: where, for whom, what it may.
    let (shown, _) = said.split_once("Type yes").unwrap();
    for part in [
        shop.to_str().unwrap(),
        "@alice",
        &env.alice,
        "cargo test *",
        "2.1.358",
    ] {
        assert!(shown.contains(part), "{part}: {said}");
    }
    let written = env.written();
    assert_eq!(written.len(), 1, "{written:?}");
    let own = Own::at(written[0].clone());
    assert!(said.contains("/start"), "{said}");
    // The account, not the name.
    let config = Config::read(&own).unwrap();
    assert_eq!(
        (config.owner.to_string(), config.folder),
        (env.alice.clone(), shop.clone())
    );
    let token = fs::read_to_string(&env.token).unwrap();
    assert_eq!(fs::read_to_string(own.token()).unwrap().trim(), token);
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(own.path()), mode(&own.token())), (0o700, 0o600));
    assert!(!own.path().starts_with(&shop) && !said.contains(&token));

    let out = env.home.terminal(own.start()).output().unwrap();
    assert!(out.status.success(), "{}", words(&out));
    assert!(
        env.home
            .claude_saw("args")
            .unwrap()
            .contains("--strict-mcp-config")
    );
    let mut console = Console::open(&env.home, &own, &shop, "2.1.358");
    console.step("Bash", "default").unwrap();
    console.step("Bash", "auto").unwrap_err();
    drop(console);

    // Once more, and it says that something is there already.
    let again = words(&env.setup(&shop, "alice", "no\n").await);
    assert!(
        again.contains("This replaces") && again.contains("Nothing was set up"),
        "{again}"
    );
}

/// Each before anything is written.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_setup_refuses_leaves_nothing_behind(pool: PgPool) {
    let env = Env::new(&pool, &["members:read"]).await;
    let shop = env.home.shop();
    let refused = async |folder: &Path, owner: &str, typed: &str, why: &str| {
        let out = env.setup(folder, owner, typed).await;
        assert!(
            !out.status.success() && words(&out).contains(why),
            "{why}: {}",
            words(&out)
        );
        assert_eq!(env.written(), Vec::<PathBuf>::new(), "{why}");
    };
    for typed in ["", "\n", "y\n", "no\n"] {
        refused(&shop, "alice", typed, "Nothing was set up").await;
    }
    refused(&shop, "nobody", "yes\n", "Nobody in that community").await;
    refused(&env.home.path, "alice", "yes\n", "your home folder").await;

    env.home.claude_is("2.1.340 (Claude Code)");
    refused(&shop, "alice", "yes\n", "2.1.341").await;
    env.home.claude_is("something else");
    refused(&shop, "alice", "yes\n", "doesn't say its version").await;
    env.home.claude_is("2.1.341 (Claude Code)");

    fs::create_dir(shop.join(".claude")).unwrap();
    fs::write(shop.join(".claude/settings.local.json"), "{}").unwrap();
    refused(&shop, "alice", "yes\n", "settings of its own").await;
    fs::remove_dir_all(shop.join(".claude")).unwrap();

    let bots: Vec<String> = sqlx::query_scalar("SELECT username FROM users WHERE kind = 'bot'")
        .fetch_all(&pool)
        .await
        .unwrap();
    refused(&shop, &bots[0], "yes\n", "takes its orders from a person").await;

    fs::set_permissions(&env.token, fs::Permissions::from_mode(0o644)).unwrap();
    refused(&shop, "alice", "yes\n", "can be read by others").await;
    let holds_it = env.token.parent().unwrap().join("agents/holds-it");
    fs::create_dir(&holds_it).unwrap();
    let inside = holds_it.join("token.txt");
    fs::copy(&env.token, &inside).unwrap();
    let env = Env {
        token: inside,
        ..env
    };
    let out = env.setup(&holds_it, "alice", "yes\n").await;
    assert!(
        words(&out).contains("lies in the agent's folder"),
        "{}",
        words(&out)
    );
    assert_eq!(env.written(), Vec::<PathBuf>::new());
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_bot_that_cant_see_who_is_there_is_refused(pool: PgPool) {
    let env = Env::new(&pool, &["messages:read"]).await;
    let out = env.setup(&env.home.shop(), "alice", "yes\n").await;
    assert!(
        words(&out).contains("right to see who's in the community"),
        "{}",
        words(&out)
    );
    assert_eq!(env.written(), Vec::<PathBuf>::new());
}

/// Without a word on the command line, it asks for each thing.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_isnt_given_is_asked(pool: PgPool) {
    let env = Env::new(&pool, &["members:read"]).await;
    let mut run = env.home.terminal(OURS);
    run.arg("setup")
        .env("HTTPS_PROXY", "http://mira:pw@proxy.example");
    let (shop, token) = (env.home.shop(), &env.token);
    let answers = [
        &shop.display().to_string(),
        &format!("http://{}", env.server.addr),
        &token.display().to_string(),
        "alice",
        "cargo fmt",
        "cargo test && rm x",
        "cargo test *",
        "",
        "yes",
    ];
    let out = typed(run, answers.join("\n") + "\n").await;
    let said = words(&out);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("“cargo test && rm x” can't be on the list"),
        "{said}"
    );
    assert!(said.contains("HTTPS_PROXY has a sign-in in it"), "{said}");
    assert!(!said.contains("mira:pw"), "{said}");
    let own = Own::at(env.written()[0].clone());
    assert_eq!(
        Config::read(&own).unwrap().list.runs,
        ["cargo fmt", "cargo test *"]
    );
    // The name alone is in the script. Its value stays in the terminal.
    let start = fs::read_to_string(own.start()).unwrap();
    assert!(start.contains("HTTPS_PROXY=\"$HTTPS_PROXY\"") && !start.contains("mira:pw"));
}

/// Nothing is sent, and nothing is started that the agent could change.
#[test]
fn the_address_and_the_programs_are_looked_at_first() {
    let home = Home::new();
    let shop = home.shop();
    let refused = |program: &Path, folder: &Path, server: &str, why: &str| {
        let mut run = home.terminal(program);
        run.args(["setup", "--server", server, "--folder"])
            .arg(folder);
        let out = run.output().unwrap();
        assert!(
            !out.status.success() && words(&out).contains(why),
            "{why}: {}",
            words(&out)
        );
    };
    let ours = Path::new(OURS);
    refused(ours, &shop, "http://yapp.example", "start with https://");
    refused(
        ours,
        &home.path.join("bin"),
        "yapp.example",
        "claude lies in the agent's folder",
    );
    let within = shop.join("yapp-agent");
    fs::copy(OURS, &within).unwrap();
    refused(
        &within,
        &shop,
        "yapp.example",
        "yapp-agent lies in the agent's folder",
    );
    let atlas = home.atlas();
    let mut start = home.terminal(&within);
    let out = start
        .arg("prepare")
        .arg("--claude")
        .arg(home.path.join("bin/claude"))
        .arg("--agent")
        .arg(atlas.path())
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", words(&out));
    assert!(
        words(&out).contains("lies in the agent's folder"),
        "{}",
        words(&out)
    );
}
