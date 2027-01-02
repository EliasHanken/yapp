//! `yapp-agent setup` against a real server, with a made-up Claude Code.

use std::fs;
use std::io::{Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use crate::made_up_console::{Console, Home, OURS, words};
use serde_json::{Value, json};
use sqlx::PgPool;
use yapp_agent::config::Config;
use yapp_agent::own::Own;
use yapp_bot::{BotToken, Client};
use yapp_domain::ChannelId;
use yapp_server::app::{AppState, Config as Settings, RunningServer, spawn};
use yapp_server::auth::hash_password;
use yapp_server::testing::{seed_basic_with_hash, server_pool};

pub const PW: &str = "pw-agent-setup-123";

/// The ids of the pages called `title`.
pub async fn called(pool: &PgPool, title: &str) -> Vec<String> {
    let ids = sqlx::query_scalar(
        "SELECT d.id::text FROM workspace_docs d \
         JOIN workspace_doc_versions v ON v.doc_id = d.id AND v.version = d.version \
         WHERE v.title = $1",
    );
    ids.bind(title).fetch_all(pool).await.unwrap()
}

/// A server with an agent of Alice's, and Alice's own computer.
pub struct Env {
    server: RunningServer,
    pub alice: String,
    /// Alice's session, and the workspace.
    pub session: String,
    pub ws: String,
    /// Its two channels, one that everybody reads and one of Alice's.
    pub general: String,
    pub private: String,
    pub home: Home,
    /// The agent's bot.
    pub bot: String,
    token: PathBuf,
}

impl Env {
    pub async fn new(pool: &PgPool) -> Env {
        let seeded = seed_basic_with_hash(pool, &hash_password(PW).unwrap()).await;
        let settings = Settings {
            docs: true,
            mcp: true,
            ..Settings::default()
        };
        let state = AppState::with_config(server_pool(pool), settings);
        let server = spawn(state, "127.0.0.1:0".parse().unwrap()).await.unwrap();
        for change in [
            "UPDATE users SET instance_admin = true WHERE username = 'alice'",
            "UPDATE workspaces SET ai_tools_enabled = true",
        ] {
            sqlx::query(change).execute(pool).await.unwrap();
        }
        let login = json!({ "username": "alice", "password": PW });
        let at = format!("http://{}", server.addr);
        let session = ask(&at, "", "/v1/sessions", &login).await;
        let home = Home::short();
        let mut env = Env {
            server,
            alice: seeded.alice.to_string(),
            session: session["token"].as_str().unwrap().to_owned(),
            ws: seeded.ws_a.to_string(),
            general: seeded.a_general.to_string(),
            private: seeded.a_private.to_string(),
            token: home.path.join("token.txt"),
            home,
            bot: String::new(),
        };
        env.agent("Atlas").await;
        env
    }

    pub fn at(&self) -> String {
        format!("http://{}", self.server.addr)
    }

    /// The same, for what goes between the two.
    pub fn address(&self) -> std::net::SocketAddr {
        self.server.addr
    }

    /// How many agents do something in the channel, by what people are told.
    pub fn agents_at_work(&self) -> usize {
        let general = ChannelId::from_uuid(self.general.parse().unwrap());
        self.server.state().hub.agents_doing_in(general).len()
    }

    /// A new code for the agent that's there.
    pub async fn code(&self) -> String {
        let anew = format!("/v1/agents/{}/link", self.bot);
        let link = self.ask(&anew, &json!({ "password": PW })).await;
        link["code"].as_str().unwrap().to_owned()
    }

    /// Alice makes an agent, as `yapp-cli agent new` does. From here on it's the one to set up.
    pub async fn agent(&mut self, name: &str) {
        let made = json!({ "name": name, "password": PW,
            "scopes": ["docs:read", "docs:write", "messages:read", "messages:write"] });
        let agents = format!("/v1/workspaces/{}/agents", self.ws);
        let made = self.ask(&agents, &made).await;
        self.bot = made["agent"]["bot"]["id"].as_str().unwrap().to_owned();
        let trade = json!({ "code": made["link"]["code"], "computer": "ATTIC" });
        self.keep(&self.ask("/v1/app-links", &trade).await["token"]);
    }

    pub async fn ask(&self, path: &str, body: &Value) -> Value {
        self.ask_as(&self.session, path, body).await
    }

    pub async fn ask_as(&self, session: &str, path: &str, body: &Value) -> Value {
        let at = format!("http://{}", self.server.addr);
        ask(&at, session, path, body).await
    }

    pub async fn look(&self, path: &str) -> Value {
        let at = format!("http://{}{path}", self.server.addr);
        send("GET", &at, &self.session, None).await
    }

    /// Alice's page, with this in it: its id.
    pub async fn page(&self, title: &str, text: &str) -> String {
        let docs = format!("/v1/workspaces/{}/docs", self.ws);
        let page = json!({ "title": title, "text": text });
        self.ask(&docs, &page).await["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// Alice lets the agent into `page`: `may` is `read` or `write`.
    pub async fn let_in(&self, page: &str, may: &str) {
        let at = format!("http://{}/v1/agents/{}/places", self.server.addr, self.bot);
        let place = json!({ "doc_id": page, "may": may });
        send("PUT", &at, &self.session, Some(&place)).await;
    }

    /// The agent's own way to the server.
    pub fn client(&self) -> Client {
        let token = BotToken::from_file(&self.token).unwrap();
        Client::new(&format!("http://{}", self.server.addr), token).unwrap()
    }

    /// The page as Alice sees it.
    pub async fn reads(&self, page: &str) -> Value {
        let at = format!("http://{}/v1/docs/{page}", self.server.addr);
        send("GET", &at, &self.session, None).await
    }

    /// The page called `title`, once it says `part`: its id, and all of it.
    pub async fn once_it_says(&self, pool: &PgPool, title: &str, part: &str) -> (String, Value) {
        let mut last = None;
        for _ in 0..200 {
            let ids = called(pool, title).await;
            assert!(ids.len() < 2, "one page for a job");
            if let Some(id) = ids.into_iter().next() {
                let page = self.reads(&id).await;
                if page["text"].as_str().unwrap().contains(part) {
                    return (id, page);
                }
                last = Some(page);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("it never said {part}: {last:?}");
    }

    /// Alice's agent `name` as she sees it, with what she may choose.
    #[cfg(target_os = "macos")]
    pub async fn offer(&self, name: &str) -> Value {
        let at = format!(
            "http://{}/v1/workspaces/{}/agents",
            self.server.addr, self.ws
        );
        let all = send("GET", &at, &self.session, None).await;
        let mut all = all["agents"].as_array().unwrap().iter();
        let its = all.find(|one| one["bot"]["username"] == name);
        its.unwrap().clone()
    }

    /// Alice deletes `page`.
    pub async fn deletes(&self, page: &str) {
        let at = format!("http://{}/v1/docs/{page}", self.server.addr);
        let http = panel_helper::http::client(Duration::from_secs(20)).unwrap();
        let answer = http.delete(at).bearer_auth(&self.session).send().await;
        assert!(answer.unwrap().status().is_success());
    }

    /// Alice says who sees `page`: everybody in the community, or those of `people` by their ids.
    pub async fn is_seen_by(&self, page: &str, everyone: bool, people: &[String]) {
        let at = format!("http://{}/v1/docs/{page}/access", self.server.addr);
        let now = send("GET", &at, &self.session, None).await;
        let new = json!({ "from": now["version"], "everyone": everyone, "people": people });
        send("PUT", &at, &self.session, Some(&new)).await;
    }

    /// Alice writes `text` in place of all that `page` says.
    pub async fn writes(&self, page: &str, text: &str) {
        let now = self.reads(page).await;
        let new = json!({ "title": now["title"], "text": text, "version": now["version"],
            "number": now["number"] });
        let at = format!("http://{}/v1/docs/{page}", self.server.addr);
        send("PUT", &at, &self.session, Some(&new)).await;
    }

    /// Somebody's session.
    pub async fn sign_in(&self, name: &str) -> String {
        let login = json!({ "username": name, "password": PW });
        let session = self.ask_as("", "/v1/sessions", &login).await;
        session["token"].as_str().unwrap().to_owned()
    }

    /// Put `token` in the file that `setup` is told of.
    fn keep(&self, token: &Value) {
        fs::write(&self.token, token.as_str().unwrap()).unwrap();
        fs::set_permissions(&self.token, fs::Permissions::from_mode(0o600)).unwrap();
    }

    /// The token of a bot in the community that's nobody's agent.
    async fn bots_token(&self) -> Value {
        let manifest = "manifest = 1\nid = \"com.example.bot\"\nname = \"Bot\"\n\
            version = \"1.0.0\"\nhost_api = \"^1\"\nscopes = [\"members:read\"]\n";
        let app = self.ask("/v1/apps", &json!({ "manifest": manifest })).await;
        let install = json!({ "app_id": app["app"]["id"], "version": "1.0.0",
            "scopes": ["members:read"], "proof": { "password": PW } });
        let apps = format!("/v1/workspaces/{}/apps", self.ws);
        self.ask(&apps, &install).await["token"].clone()
    }

    /// `setup` in `folder`, with `typed_in` on the keyboard.
    pub async fn setup(&self, folder: &Path, typed_in: &str) -> Output {
        typed(self.to_set_up(folder), typed_in.to_owned()).await
    }

    pub fn to_set_up(&self, folder: &Path) -> Command {
        let mut run = self.home.terminal(OURS);
        run.args(["setup", "--runs", "cargo test *"]);
        run.arg("--server")
            .arg(format!("http://{}", self.server.addr));
        run.arg("--folder")
            .arg(folder)
            .arg("--token-file")
            .arg(&self.token)
            .arg("--channel")
            .arg(format!("yapp://channel/127.0.0.1/{}", self.general));
        run
    }

    fn written(&self) -> Vec<PathBuf> {
        let agents = fs::read_dir(self.home.agents());
        agents
            .map(|all| all.map(|one| one.unwrap().path()).collect())
            .unwrap_or_default()
    }
}

/// What `run` says, with `answers` on the keyboard.
pub async fn typed(mut run: Command, answers: String) -> Output {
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

/// What `run` says, if `meanwhile` happens once it asks `question`, and `answer` comes only then.
pub async fn typed_after(
    mut run: Command,
    question: &'static str,
    meanwhile: impl FnOnce() + Send + 'static,
    answer: &'static str,
) -> Output {
    run.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let run = tokio::task::spawn_blocking(move || {
        let mut run = run.spawn().unwrap();
        let (mut said, mut byte) = (Vec::new(), [0]);
        let out = run.stdout.as_mut().unwrap();
        while !said.ends_with(question.as_bytes()) {
            assert_eq!(out.read(&mut byte).unwrap(), 1, "it never asked");
            said.extend(byte);
        }
        meanwhile();
        let mut input = run.stdin.take().unwrap();
        input.write_all(answer.as_bytes()).unwrap();
        drop(input);
        let mut ended = run.wait_with_output().unwrap();
        ended.stdout.splice(0..0, said);
        ended
    });
    let ended = tokio::time::timeout(Duration::from_secs(60), run).await;
    ended.unwrap().unwrap()
}

async fn ask(at: &str, token: &str, path: &str, body: &Value) -> Value {
    send("POST", &format!("{at}{path}"), token, Some(body)).await
}

async fn send(method: &str, at: &str, token: &str, body: Option<&Value>) -> Value {
    let http = panel_helper::http::client(Duration::from_secs(20)).unwrap();
    let request = match method {
        "GET" => http.get(at),
        "PUT" => http.put(at),
        _ => http.post(at),
    };
    let request = request.bearer_auth(token);
    let request = match body {
        Some(body) => request
            .header("content-type", "application/json")
            .body(body.to_string()),
        None => request,
    };
    let answer = request.send().await.unwrap();
    let (status, answer) = (answer.status(), answer.bytes().await.unwrap());
    assert!(
        status.is_success(),
        "{at}: {status} {}",
        String::from_utf8_lossy(&answer)
    );
    serde_json::from_slice(&answer).unwrap()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn after_a_typed_yes_the_agent_can_be_started(pool: PgPool) {
    let env = Env::new(&pool).await;
    let shop = env.home.shop();
    let out = env.setup(&shop, "yes\n").await;
    let said = words(&out);
    assert!(out.status.success(), "{said}");
    // What it will be is shown before the yes: where, for whom, what it may.
    let (shown, _) = said.split_once("Type yes").unwrap();
    for part in [
        shop.to_str().unwrap(),
        "@alice",
        &env.alice,
        &env.general,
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
    let again = words(&env.setup(&shop, "no\n").await);
    assert!(
        again.contains("This replaces") && again.contains("Nothing was set up"),
        "{again}"
    );
}

/// Each before anything is written.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_setup_refuses_leaves_nothing_behind(pool: PgPool) {
    let env = Env::new(&pool).await;
    let shop = env.home.shop();
    let refused = async |folder: &Path, typed: &str, why: &str| {
        let out = env.setup(folder, typed).await;
        assert!(
            !out.status.success() && words(&out).contains(why),
            "{why}: {}",
            words(&out)
        );
        assert_eq!(env.written(), Vec::<PathBuf>::new(), "{why}");
    };
    for typed in ["", "\n", "y\n", "no\n"] {
        refused(&shop, typed, "Nothing was set up").await;
    }
    refused(&env.home.path, "yes\n", "your home folder").await;

    env.home.claude_is("2.1.340 (Claude Code)");
    refused(&shop, "yes\n", "2.1.341").await;
    env.home.claude_is("something else");
    refused(&shop, "yes\n", "doesn't say its version").await;
    env.home.claude_is("2.1.341 (Claude Code)");

    fs::create_dir(shop.join(".claude")).unwrap();
    fs::write(shop.join(".claude/settings.local.json"), "{}").unwrap();
    refused(&shop, "yes\n", "settings of its own").await;
    fs::remove_dir_all(shop.join(".claude")).unwrap();

    fs::set_permissions(&env.token, fs::Permissions::from_mode(0o644)).unwrap();
    refused(&shop, "yes\n", "can be read by others").await;
    let holds_it = env.token.parent().unwrap().join("agents/holds-it");
    fs::create_dir(&holds_it).unwrap();
    let inside = holds_it.join("token.txt");
    fs::copy(&env.token, &inside).unwrap();
    let env = Env {
        token: inside,
        ..env
    };
    let out = env.setup(&holds_it, "yes\n").await;
    assert!(
        words(&out).contains("lies in the agent's folder"),
        "{}",
        words(&out)
    );
    assert_eq!(env.written(), Vec::<PathBuf>::new());
}

/// One it can't read is one it would never hear in.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_channel_that_it_cant_read_is_refused(pool: PgPool) {
    let mut env = Env::new(&pool).await;
    env.general = env.private.clone();
    let said = words(&env.setup(&env.home.shop(), "yes\n").await);
    assert!(said.contains("no such channel"), "{said}");
    env.general = "general".into();
    let said = words(&env.setup(&env.home.shop(), "yes\n").await);
    assert!(said.contains("isn't a channel's link"), "{said}");
    assert_eq!(env.written(), Vec::<PathBuf>::new());
}

/// Whose orders would it take? The server names an owner for an agent alone.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_bot_that_is_nobodys_agent_is_refused(pool: PgPool) {
    let env = Env::new(&pool).await;
    env.keep(&env.bots_token().await);
    let said = words(&env.setup(&env.home.shop(), "yes\n").await);
    assert!(said.contains("isn't an agent of somebody's"), "{said}");
    assert_eq!(env.written(), Vec::<PathBuf>::new());
}

/// Without a word on the command line, it asks for each thing.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_isnt_given_is_asked(pool: PgPool) {
    let env = Env::new(&pool).await;
    let mut run = env.home.terminal(OURS);
    run.arg("setup")
        .env("HTTPS_PROXY", "http://mira:pw@proxy.example");
    let (shop, token) = (env.home.shop(), &env.token);
    let answers = [
        &shop.display().to_string(),
        &format!("http://{}", env.server.addr),
        &token.display().to_string(),
        &env.general,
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
    let mut run = home.terminal(OURS);
    let path = format!(
        "{}:/usr/bin:/bin:{}",
        home.path.join("bin").display(),
        shop.display()
    );
    run.env("PATH", path).args(["setup", "--folder"]).arg(&shop);
    let said = words(&run.output().unwrap());
    assert!(said.contains("On the PATH of this terminal is"), "{said}");
    let within = shop.join("yapp-agent");
    // By a program of its own, for the same reason as in `makes_program`.
    let copied = Command::new("cp").arg(OURS).arg(&within).status().unwrap();
    assert!(copied.success());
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
