//! `yapp-panel run` against a real server, with a shell script as the maker's program and Bob's app
//! pressing its buttons.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::task::JoinHandle;
use url::Url;
use yapp_bot::{BotToken, Client, Error, WENT_WRONG};
use yapp_client_core::interactions::WidgetButton;
use yapp_client_core::panels::PanelKey;
use yapp_client_core::{ClientConfig, ClientHandle, ConnectionState, TokenStore};
use yapp_domain::ChannelId;
use yapp_protocol::apps::{InstallAppResponse, RegisterAppResponse};
use yapp_protocol::making::MadePanelResponse;
use yapp_protocol::panels::PanelAnswer;
use yapp_protocol::widgets::WidgetNode;
use yapp_server::app::{AppState, Config, RunningServer, spawn};
use yapp_server::auth::hash_password;
use yapp_server::testing::{Seeded, insert_channel, seed_basic_with_hash, server_pool};

use super::computer::Computer;
use super::folder::Panel;
use super::link::{Folder, Link};
use super::program::Program;
use super::run::{Times, serve};
use crate::{Output, http};

pub const PW: &str = "pw-app-run-123";
const T: Duration = Duration::from_secs(20);
/// How often to look whether the app is on again.
const LOOK: Duration = Duration::from_millis(200);

/// A server with Thursday installed, whose program runs from `folder`.
pub struct Env {
    pub srv: RunningServer,
    pool: PgPool,
    pub s: Seeded,
    pub http: reqwest::Client,
    pub alice: String,
    pub bob: ClientHandle,
    pub app: InstallAppResponse,
    pub folder: tempfile::TempDir,
    _data: tempfile::TempDir,
    said: Arc<Mutex<Vec<String>>>,
    pub times: Times,
}

impl Env {
    /// Thursday may do `scopes`, and `script` answers for it, every `every`.
    async fn new(pool: PgPool, scopes: &[&str], every: &str, script: &str) -> Env {
        let widget =
            "[[widgets]]\nid = \"thursday\"\nslot = \"channel.panel\"\ntitle = \"Thursday\"\n";
        let toml = format!("run = [\"sh\", \"panel.sh\"]\nevery = \"{every}\"\n");
        let files = [("panel.toml", toml.as_str()), ("panel.sh", script)];
        Env::with(pool, scopes, widget, &files).await
    }

    /// The same with `has` in its manifest, and `files` in its folder.
    pub async fn with(pool: PgPool, scopes: &[&str], has: &str, files: &[(&str, &str)]) -> Env {
        let s = seed_basic_with_hash(&pool, &hash_password(PW).unwrap()).await;
        let state = AppState::with_config(server_pool(&pool), Config::default());
        let srv = spawn(state, "127.0.0.1:0".parse().unwrap()).await.unwrap();
        let origin = origin(&srv);
        let http = http::client(T).unwrap();
        sqlx::query("UPDATE users SET instance_admin = true WHERE username = 'alice'")
            .execute(&pool)
            .await
            .unwrap();
        let login = json!({ "username": "alice", "password": PW });
        let alice = ask(&http, &origin, "POST", "", "/v1/sessions", login).await;
        let alice = alice["token"].as_str().unwrap().to_owned();
        let manifest = format!(
            "manifest = 1\nid = \"com.example.thursday\"\nname = \"Thursday\"\n\
             version = \"1.0.0\"\nhost_api = \"^1\"\nscopes = {scopes:?}\n{has}"
        );
        let manifest = json!({ "manifest": manifest });
        let app = ask(&http, &origin, "POST", &alice, "/v1/apps", manifest).await;
        let app: RegisterAppResponse = serde_json::from_value(app).unwrap();
        let install = json!({ "app_id": app.app.id, "version": "1.0.0", "scopes": scopes, "proof": { "password": PW } });
        let path = format!("/v1/workspaces/{}/apps", s.ws_a);
        let app = ask(&http, &origin, "POST", &alice, &path, install).await;

        let folder = tempfile::Builder::new()
            .prefix("a panel é")
            .tempdir()
            .unwrap();
        for (name, text) in files {
            std::fs::write(folder.path().join(name), text).unwrap();
        }
        let data = tempfile::tempdir().unwrap();
        let bob = sign_in(&origin, data.path(), "bob").await;
        Env {
            srv,
            pool,
            s,
            http,
            alice,
            bob,
            app: serde_json::from_value(app).unwrap(),
            folder,
            _data: data,
            said: Arc::default(),
            times: Times {
                look: LOOK,
                ..Times::default()
            },
        }
    }

    /// Alice adds the panel to `channel`.
    async fn add(&self, channel: ChannelId, state: &str) {
        let panel = json!({ "installation_id": self.app.installation.id,
            "panel_id": "thursday", "state": state });
        let path = format!("/v1/channels/{channel}/panels");
        ask(
            &self.http,
            &origin(&self.srv),
            "POST",
            &self.alice,
            &path,
            panel,
        )
        .await;
    }

    /// Start the helper.
    pub async fn run(&self) -> JoinHandle<Error> {
        let link = Link {
            server: origin(&self.srv),
            installation_id: self.app.installation.id,
            name: "Thursday".into(),
            maker: self.s.alice,
            computer: String::new(),
            computer_id: None,
            kept: None,
        };
        let token = BotToken::new(self.app.token.clone()).unwrap();
        let client = Client::new(link.server.as_str(), token).unwrap();
        self.start(client, link).await
    }

    /// Start it for `link`.
    pub async fn start(&self, client: Client, link: Link) -> JoinHandle<Error> {
        let panel = Panel::in_folder(self.folder.path()).unwrap();
        let program = Program::find(panel.run, self.folder.path()).await.unwrap();
        let game = match panel.game {
            Some(run) => Some(Program::find(run, self.folder.path()).await.unwrap()),
            None => None,
        };
        let said = Arc::clone(&self.said);
        let out: Output = Arc::new(move |text| said.lock().unwrap().push(text));
        let (how, times) = ((panel.kind, panel.every), self.times);
        tokio::spawn(async move { serve(client, (program, game), how, &link, out, times).await })
    }

    /// The words on Bob's page.
    async fn page(&self, channel: ChannelId) -> String {
        let key = PanelKey {
            installation: self.app.installation.id,
            panel: "thursday".into(),
        };
        words(&self.bob, channel, &key).await
    }

    async fn shows(&self, channel: ChannelId, words: &str) {
        eventually(words, async || self.page(channel).await == words).await;
    }

    async fn press(&self, custom_id: &str) {
        let key = PanelKey {
            installation: self.app.installation.id,
            panel: "thursday".into(),
        };
        press(&self.bob, self.s.a_general, &key, custom_id).await;
    }

    /// Bob is told `words`, alone.
    pub async fn told(&self, words: &str) {
        eventually(words, async || {
            told(&self.bob, self.s.a_general).contains(words)
        })
        .await;
    }

    /// What's in the general channel's chat.
    pub async fn chat(&self) -> Vec<String> {
        sqlx::query_scalar("SELECT body FROM messages WHERE channel_id::text = $1 ORDER BY seq")
            .bind(self.s.a_general.to_string())
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }

    pub fn said(&self) -> String {
        self.said.lock().unwrap().join("\n")
    }

    /// What the script wrote to `file`.
    pub fn wrote(&self, file: &str) -> String {
        std::fs::read_to_string(self.folder.path().join(file)).unwrap_or_default()
    }
}

/// `who`'s app, with its files in `data`, once it's connected: what a panel tells one person
/// alone goes only to the apps that are connected at that moment.
pub async fn sign_in(origin: &Url, data: &Path, who: &str) -> ClientHandle {
    let mut config = ClientConfig::new(origin.clone(), data.to_owned());
    config.token_store = TokenStore::File;
    let app = ClientHandle::login(config, who, PW, None).await.unwrap();
    eventually("connected", async || {
        app.connection() == ConnectionState::Online
    })
    .await;
    app
}

/// The words on the page `who` sees.
async fn words(who: &ClientHandle, channel: ChannelId, key: &PanelKey) -> String {
    let content = match who.panel(channel, key, None).await {
        Ok(PanelAnswer::Page { content, .. }) => content,
        _ => Vec::new(),
    };
    let words = content.iter();
    let words = words.filter_map(|node| match node {
        WidgetNode::Text { text, .. } => Some(text.as_str()),
        _ => None,
    });
    words.collect::<Vec<_>>().join("\n")
}

/// `who` presses a button of the panel `key`.
async fn press(who: &ClientHandle, channel: ChannelId, key: &PanelKey, custom_id: &str) {
    let button = WidgetButton {
        channel,
        installation: key.installation,
        widget: key.panel.clone(),
        custom_id: custom_id.into(),
        row: None,
    };
    who.press_widget(button, "Thursday", custom_id)
        .await
        .unwrap();
}

/// What only `who` reads in `channel`.
pub fn told(who: &ClientHandle, channel: ChannelId) -> String {
    let cards = who.answer_cards(channel, true);
    let words = cards.iter().map(|card| card.message.body.as_str());
    words.collect::<Vec<_>>().join("\n")
}

pub fn origin(srv: &RunningServer) -> Url {
    Url::parse(&format!("http://{}", srv.addr)).unwrap()
}

pub async fn ask(
    http: &reqwest::Client,
    origin: &Url,
    method: &str,
    token: &str,
    path: &str,
    body: Value,
) -> Value {
    let r = http
        .request(method.parse().unwrap(), origin.join(path).unwrap())
        .bearer_auth(token)
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{path}: {}", r.status());
    serde_json::from_slice(&r.bytes().await.unwrap()).unwrap_or(Value::Null)
}

pub async fn eventually(what: &str, check: impl AsyncFn() -> bool) {
    let started = Instant::now();
    while !check().await {
        assert!(started.elapsed() < T, "never: {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Reads its line into `$asked`; `page <words>` answers with a page that has a button for each
/// press these tests do. `$more` goes in the answer beside it.
const PAGE: &str = r#"
read -r asked
page() {
  printf '{"page": {"content": [{"type": "text", "text": "%s"}' "$1"
  for b in in slow post both bad; do
    printf ', {"type": "button", "custom_id": "%s", "label": "%s"}' $b $b
  done
  printf ']}%s}\n' "$more"
}
pressed() { case "$asked" in *'"button":"'"$1"'"'*) true ;; *) false ;; esac }
"#;

/// Two press at the same moment, and the program reads its notes, takes its time and writes
/// them: both count, and each page is there before its answer.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_program_never_runs_twice_at_the_same_moment(pool: PgPool) {
    let script = format!(
        "{PAGE}
        n=$(cat notes 2>/dev/null || echo 0)
        if pressed in; then
            sleep 0.6; n=$((n + 1)); echo $n > notes; more=', \"say\": \"You are number '$n'\"'
        fi
        page \"$n in\""
    );
    let env = Env::new(pool, &["widgets"], "10s", &script).await;
    let channel = env.s.a_general;
    env.add(channel, "shown").await;
    let running = env.run().await;
    env.shows(channel, "0 in").await;
    tokio::join!(env.press("in"), env.press("in"));
    env.told("You are number 1").await;
    env.told("You are number 2").await;
    assert_eq!(env.page(channel).await, "2 in");
    assert!(
        env.said().contains("press \"in\": answered in"),
        "{}",
        env.said()
    );
    assert!(!env.said().to_lowercase().contains("bob"), "{}", env.said());
    assert!(!env.said().contains("number"), "{}", env.said());
    running.abort();
}

/// The page shows what the game's program keeps, out of the same folder, and the game isn't let to
/// any table until somebody names its app. Both end with the helper.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn one_helper_keeps_a_game_and_its_panel(pool: PgPool) {
    let toml = "run = ['sh', 'panel.sh']\nevery = '10s'\n[game]\nrun = ['sh', 'game.sh']\n";
    let page = format!("{PAGE} page \"$(cat best 2>/dev/null)\"");
    let game = "trap 'echo saved > notes; exit' TERM; echo 'Mira 12' > best
        while :; do sleep 0.05; done";
    let files = [
        ("panel.toml", toml),
        ("panel.sh", page.as_str()),
        ("game.sh", game),
    ];
    let widget = "[[widgets]]\nid = \"thursday\"\nslot = \"channel.panel\"\ntitle = \"Thursday\"\n";
    let mut env = Env::with(pool, &["widgets", "games"], widget, &files).await;
    env.times.game.not_there = LOOK;
    let running = env.run().await;
    eventually("the game's notes", async || {
        env.wrote("best") == "Mira 12\n"
    })
    .await;
    env.add(env.s.a_general, "shown").await;
    env.shows(env.s.a_general, "Mira 12").await;
    eventually("why it's at no table", async || {
        env.said().contains("names the app in the game's note")
    })
    .await;
    let path = format!("/v1/installations/{}/disable", env.app.installation.id);
    let origin = origin(&env.srv);
    ask(&env.http, &origin, "POST", &env.alice, &path, Value::Null).await;
    eventually("it ends in its own time", async || {
        env.wrote("notes") == "saved\n"
    })
    .await;
    running.abort();
}

/// Each channel has a page of its own. One that's there when the helper starts isn't
/// greeted, one that comes later is, once.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn only_a_channel_that_comes_later_is_greeted(pool: PgPool) {
    let script = format!(
        "{PAGE}
        echo \"$asked\" >> asked
        case \"$asked\" in *'\"why\":\"added\"'*) more=', \"post\": \"Hello!\"' ;; esac
        page Hi"
    );
    let env = Env::new(pool, &["widgets", "messages:write"], "1m", &script).await;
    let other = insert_channel(&env.pool, env.s.ws_a, "bikes", "public").await;
    env.add(other, "shown").await;
    let running = env.run().await;
    eventually("the first page", async || !env.page(other).await.is_empty()).await;
    assert!(env.said().contains("It's in 1 channel."), "{}", env.said());
    env.add(env.s.a_general, "shown").await;
    eventually("Hello!", async || {
        env.chat().await.contains(&"Hello!".to_owned())
    })
    .await;
    let asked = env.wrote("asked");
    let asked: Vec<Value> = asked
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        asked[0],
        json!({ "why": "time", "channel": other, "maker": env.s.alice })
    );
    assert_eq!(
        asked[1],
        json!({ "why": "added", "channel": env.s.a_general, "maker": env.s.alice })
    );

    // The next start greets nobody.
    running.abort();
    let before = asked.len();
    let running = env.run().await;
    eventually("both again", async || {
        env.wrote("asked").lines().count() >= before + 2
    })
    .await;
    let asked = env.wrote("asked");
    let again = asked.lines().skip(before);
    assert!(
        again.clone().all(|line| line.contains("\"time\"")),
        "{asked}"
    );
    running.abort();
}

/// Whoever pressed gets the same words as from any bot, the page stays, and only this window
/// says why.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_press_the_program_fails_at_is_told_kindly(pool: PgPool) {
    let script = format!(
        "{PAGE}
        if pressed bad; then echo 'KeyError: lift' >&2; exit 1; fi
        if pressed slow; then echo 'no JSON'; exit; fi
        page 'All fine'"
    );
    let env = Env::new(pool, &["widgets"], "1m", &script).await;
    let channel = env.s.a_general;
    env.add(channel, "shown").await;
    let running = env.run().await;
    env.shows(channel, "All fine").await;
    env.press("bad").await;
    env.told(WENT_WRONG).await;
    let said = env.said();
    assert!(
        said.contains("press \"bad\": The program ended with an error"),
        "{said}"
    );
    assert!(said.contains("KeyError: lift"), "{said}");
    env.press("slow").await;
    eventually("no JSON", async || env.said().contains("isn't JSON")).await;
    assert_eq!(env.page(channel).await, "All fine");
    running.abort();
}

/// A post needs its box ticked; while the panel is only tried, nobody else reads it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_post_goes_to_the_chat_only_if_it_may(pool: PgPool) {
    let script = format!(
        "{PAGE}
        if pressed post; then more=', \"post\": \"Eight are in\"'; fi
        if pressed in; then more=', \"post\": \"Nine are in\"'; page 'Nine'; exit; fi
        if pressed both; then more=', \"say\": \"See you!\", \"post\": \"Bob is in\"'; fi
        page 'Who is in'"
    );
    let env = Env::new(pool, &["widgets", "messages:write"], "1m", &script).await;
    let channel = env.s.a_general;
    env.add(channel, "shown").await;
    let running = env.run().await;
    env.shows(channel, "Who is in").await;
    env.press("post").await;
    eventually("Eight", async || {
        env.chat().await.contains(&"Eight are in".into())
    })
    .await;
    env.press("both").await;
    env.told("See you!").await;
    eventually("Bob", async || {
        env.chat().await.contains(&"Bob is in".into())
    })
    .await;

    let posts = env.chat().await.len();
    sqlx::query("UPDATE app_versions SET scopes = '{widgets}'")
        .execute(&env.pool)
        .await
        .unwrap();
    // The page is sent all the same.
    env.press("in").await;
    env.shows(channel, "Nine").await;
    let box_name = "\"Write messages in the chat\"";
    eventually(box_name, async || env.said().contains(box_name)).await;
    assert_eq!(env.chat().await.len(), posts);
    running.abort();
}

/// Nobody but its maker reads what it would post, until it's shown to everyone.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_panel_thats_only_tried_posts_nothing(pool: PgPool) {
    let script = format!("{PAGE} more=', \"post\": \"Eight are in\"'; page 'Who is in'");
    let env = Env::new(pool, &["widgets", "messages:write"], "1d", &script).await;
    let channel = env.s.a_general;
    env.add(channel, "trying").await;
    let running = env.run().await;
    let why = "only you see this panel yet";
    eventually(why, async || env.said().contains(why)).await;
    assert_eq!(env.chat().await, Vec::<String>::new());

    let (app, origin) = (env.app.installation.id, origin(&env.srv));
    let path = format!("/v1/channels/{channel}/panels/{app}/thursday");
    let shown = json!({ "state": "shown" });
    ask(&env.http, &origin, "PATCH", &env.alice, &path, shown).await;
    env.press("post").await;
    eventually("Eight", async || env.chat().await == ["Eight are in"]).await;
    running.abort();
}

/// Its token was given to another computer: the helper ends, and doesn't try again.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_token_that_was_taken_back_ends_it(pool: PgPool) {
    let env = Env::new(pool, &["widgets"], "1m", &format!("{PAGE} page Hi")).await;
    env.add(env.s.a_general, "shown").await;
    let running = env.run().await;
    env.shows(env.s.a_general, "Hi").await;
    let path = format!("/v1/installations/{}/token", env.app.installation.id);
    let origin = origin(&env.srv);
    ask(
        &env.http,
        &origin,
        "POST",
        &env.alice,
        &path,
        json!({ "proof": { "password": PW } }),
    )
    .await;
    let ended = tokio::time::timeout(T, running).await.unwrap().unwrap();
    assert!(super::link::is_refused(&ended), "{ended}");
}

/// All of it, from "Make your own" to a page: the code on it links the folder, once. Until its
/// box is ticked a `post` stays out of the chat, and who made the panel is told why.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_code_from_the_page_starts_a_panel(pool: PgPool) {
    let script = format!(
        "{PAGE}
        case \"$asked\" in *'\"maker\":\"'$(cat maker)'\"'*) page=\"Alice's\" ;; esac
        if pressed post; then more=', \"post\": \"Eight are in\"'; page Eight; exit; fi
        page \"$page\""
    );
    let env = Env::new(pool, &["widgets"], "10s", &script).await;
    std::fs::write(env.folder.path().join("maker"), env.s.alice.to_string()).unwrap();
    let (channel, at) = (env.s.a_general, origin(&env.srv));
    let path = format!("/v1/channels/{channel}/panels/make");
    let mine = json!({ "name": "Mine", "proof": { "password": PW } });
    let made = ask(&env.http, &at, "POST", &env.alice, &path, mine).await;
    let made: MadePanelResponse = serde_json::from_value(made).unwrap();
    let key = PanelKey {
        installation: made.installation_id,
        panel: made.panel_id,
    };

    let held = Folder::hold(env.folder.path(), Computer::somewhere()).unwrap();
    let wrong = held.link_to(&at, "K7QM-4M2B").await.unwrap_err();
    let link = held.link_to(&at, &made.link.code).await.unwrap();
    assert_eq!((link.name.as_str(), link.maker), ("Mine", env.s.alice));
    let used = held.link_to(&at, &made.link.code).await.unwrap_err();
    assert_eq!(used.to_string(), wrong.to_string());

    let running = env.start(held.client(&link).unwrap(), link).await;
    let path = format!(
        "/v1/channels/{channel}/panels/{}/{}",
        key.installation, key.panel
    );
    let shown = json!({ "state": "shown" });
    ask(&env.http, &at, "PATCH", &env.alice, &path, shown).await;
    let page = async || words(&env.bob, channel, &key).await;
    eventually("the page", async || page().await == "Alice's").await;

    let data = tempfile::tempdir().unwrap();
    let alice = sign_in(&at, data.path(), "alice").await;
    // Bob can't do anything about the box, so Bob isn't asked to.
    press(&env.bob, channel, &key, "post").await;
    let why = "tick \"Write messages in the chat\"";
    eventually(why, async || env.said().contains(why)).await;
    press(&alice, channel, &key, "post").await;
    eventually("Alice is told", async || {
        told(&alice, channel).contains(why)
    })
    .await;
    assert_eq!(told(&env.bob, channel), "");
    assert_eq!(page().await, "Eight");
    assert_eq!(env.chat().await, Vec::<String>::new());
    running.abort();
}

/// An admin switches the app off, and on again an hour later: nobody has to come back to this
/// window.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_app_thats_switched_off_goes_on_once_its_on_again(pool: PgPool) {
    let script = format!("{PAGE} page \"$(cat words)\"");
    let env = Env::new(pool, &["widgets"], "1m", &script).await;
    let words = |words: &str| std::fs::write(env.folder.path().join("words"), words).unwrap();
    words("Before");
    env.add(env.s.a_general, "shown").await;
    let running = env.run().await;
    env.shows(env.s.a_general, "Before").await;
    let turn = async |to: &str| {
        let path = format!("/v1/installations/{}/{to}", env.app.installation.id);
        let origin = origin(&env.srv);
        ask(&env.http, &origin, "POST", &env.alice, &path, Value::Null).await;
    };
    turn("disable").await;
    let off = "Thursday is switched off in YAPP";
    eventually(off, async || env.said().contains(off)).await;
    assert!(!env.said().contains("isn't linked"), "{}", env.said());
    words("After");
    turn("enable").await;
    env.shows(env.s.a_general, "After").await;
    assert_eq!(env.said().matches(off).count(), 1, "{}", env.said());
    running.abort();
}

/// The link ends while the program is at its notes: it gets to finish them.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_program_under_way_finishes_when_the_link_ends(pool: PgPool) {
    let script = format!(
        "{PAGE}
        if pressed in; then
            echo > at-it; sleep 1.5; echo saved > notes
        fi
        page Hi"
    );
    let env = Env::new(pool, &["widgets"], "1m", &script).await;
    env.add(env.s.a_general, "shown").await;
    let running = env.run().await;
    env.shows(env.s.a_general, "Hi").await;
    let off = async {
        eventually("it's at it", async || !env.wrote("at-it").is_empty()).await;
        let path = format!("/v1/installations/{}/disable", env.app.installation.id);
        let origin = origin(&env.srv);
        ask(&env.http, &origin, "POST", &env.alice, &path, Value::Null).await;
        assert_eq!(env.wrote("notes"), "", "too late to say anything");
    };
    tokio::join!(env.press("in"), off);
    eventually("its notes", async || env.wrote("notes") == "saved\n").await;
    let off = "Thursday is switched off in YAPP";
    eventually(off, async || env.said().contains(off)).await;
    running.abort();
}

/// One helper for each folder.
#[tokio::test]
async fn a_folder_is_held_by_one() {
    let folder = tempfile::tempdir().unwrap();
    let held = Folder::hold(folder.path(), Computer::somewhere()).unwrap();
    let second = Folder::hold(folder.path(), Computer::somewhere()).unwrap_err();
    assert!(second.to_string().contains("running already"), "{second}");
    drop(held);
    // Not at once: a program that another test starts right now has the lock too, for a moment.
    let again = async || Folder::hold(folder.path(), Computer::somewhere()).is_ok();
    eventually("free again", again).await;
}
