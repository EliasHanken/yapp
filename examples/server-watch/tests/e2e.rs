//! Server watch end to end: the real server, a Postgres test database, the manifest beside
//! this crate, and a pretend thing to watch that answers over HTTP. People use it through
//! the HTTP API, as the app does.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio::runtime::Runtime;
use yapp_bot::{BotToken, Client};
use yapp_domain::ChannelId;
use yapp_protocol::apps::{InstallAppResponse, InstallationDto, RegisterAppResponse};
use yapp_protocol::http::{CreateChannelResponse, HistoryResponse, LoginResponse, MessageDto};
use yapp_protocol::inbox::InboxResponse;
use yapp_protocol::interactions::ComponentDto;
use yapp_protocol::version::{FEATURES_HEADER, app_features};
use yapp_protocol::widgets::WidgetNode;
use yapp_server::app::{AppState, Config, RunningServer, spawn};
use yapp_server::apps::delivery::DeliveryConfig;
use yapp_server::testing::{Seeded, seed_basic_with_hash, server_pool};

const PW: &str = "pw-server-watch-e2e";
const MANIFEST: &str = include_str!("../yapp-app.toml");
/// Long enough for a bot that waits five seconds before it tries YAPP again.
const SOON: Duration = Duration::from_secs(15);

/// Something to watch. It answers what it's told to, or takes no calls.
struct Mossgate {
    url: String,
    answer: Arc<Mutex<Option<String>>>,
}

impl Mossgate {
    async fn new() -> Mossgate {
        let door = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", door.local_addr().unwrap());
        let answer = Arc::new(Mutex::new(None::<String>));
        let says = answer.clone();
        tokio::spawn(async move {
            while let Ok((mut caller, _)) = door.accept().await {
                let Some(body) = says.lock().unwrap().clone() else {
                    continue;
                };
                let _ = caller.read(&mut [0; 4096]).await;
                let head = "HTTP/1.1 200 OK\r\nConnection: close";
                let page = format!("{head}\r\nContent-Length: {}\r\n\r\n{body}", body.len());
                let _ = caller.write_all(page.as_bytes()).await;
            }
        });
        Mossgate { url, answer }
    }

    fn is(&self, state: &str) {
        let rows = json!([{ "title": "Players", "value": "3 of 12" }]);
        let answer = json!({ "state": state, "rows": rows });
        *self.answer.lock().unwrap() = Some(answer.to_string());
    }

    fn is_out_of_reach(&self) {
        *self.answer.lock().unwrap() = None;
    }
}

struct World {
    server: Option<RunningServer>,
    address: SocketAddr,
    pool: PgPool,
    http: reqwest::Client,
    s: Seeded,
    alice: String,
    app: InstallationDto,
    token: String,
    /// Where only alice, bob and the bot are.
    control_room: ChannelId,
    mossgate: Mossgate,
    /// A runtime of its own, so ending it ends all of the bot, as a crash does.
    bot: Option<Runtime>,
}

async fn serve(pool: &PgPool, address: SocketAddr) -> RunningServer {
    let config = Config {
        delivery: DeliveryConfig {
            poll: Duration::from_millis(50),
            ..DeliveryConfig::default()
        },
        ..Config::default()
    };
    let state = AppState::with_config(server_pool(pool), config);
    spawn(state, address).await.unwrap()
}

impl World {
    async fn new(pool: PgPool) -> World {
        // Shown only when a test fails.
        let _ = tracing_subscriber::fmt()
            .with_env_filter("yapp_bot=debug,yapp_server_watch=debug,yapp_server=warn")
            .with_test_writer()
            .try_init();
        let hash = yapp_server::auth::hash_password(PW).unwrap();
        let s = seed_basic_with_hash(&pool, &hash).await;
        let server = serve(&pool, "127.0.0.1:0".parse().unwrap()).await;
        let address = server.addr;
        let name = yapp_domain::Username::parse("alice").unwrap();
        let made = yapp_server::invites::set_instance_admin(&pool, &name, true).await;
        assert!(made.unwrap());
        let http = http();
        let alice = login(&http, address, "alice").await;

        let call = async |method: reqwest::Method, path: String, body: Value| {
            let req = http.request(method, format!("http://{address}{path}"));
            let r = req.bearer_auth(&alice).json(&body).send().await.unwrap();
            assert!(
                r.status().is_success(),
                "{path}: {}",
                r.text().await.unwrap()
            );
            r
        };
        use reqwest::Method;
        let body = json!({ "manifest": MANIFEST });
        let r = call(Method::POST, "/v1/apps".to_owned(), body).await;
        let app: RegisterAppResponse = r.json().await.unwrap();
        let manifest = yapp_app_manifest::Manifest::from_toml(MANIFEST).unwrap();
        let scopes: Vec<String> = manifest.scopes().iter().map(|s| s.to_string()).collect();
        let body = json!({ "app_id": app.app.id, "version": manifest.version().to_string(),
                           "scopes": scopes, "proof": { "password": PW } });
        let r = call(
            Method::POST,
            format!("/v1/workspaces/{}/apps", s.ws_a),
            body,
        )
        .await;
        let installed: InstallAppResponse = r.json().await.unwrap();

        let body = json!({ "name": "control-room", "kind": "private" });
        let r = call(
            Method::POST,
            format!("/v1/workspaces/{}/channels", s.ws_a),
            body,
        )
        .await;
        let made: CreateChannelResponse = r.json().await.unwrap();
        let control_room = made.channel.id;
        for who in [s.bob, installed.installation.bot.id] {
            let path = format!("/v1/channels/{control_room}/members/{who}");
            call(Method::PUT, path, json!({})).await;
        }

        let mossgate = Mossgate::new().await;
        mossgate.is("up");
        let mut world = World {
            server: Some(server),
            address,
            pool,
            http: http.clone(),
            s,
            alice: alice.clone(),
            app: installed.installation,
            token: installed.token,
            control_room,
            mossgate,
            bot: None,
        };
        world.start_bot();
        world
    }

    fn start_bot(&mut self) {
        let config = format!(
            "every = 1\nadmins = [\"alice\"]\n[[watch]]\nid = \"mossgate\"\n\
             name = \"Mossgate\"\nurl = \"{}\"\ntell = [\"bob\"]\n",
            self.mossgate.url
        );
        let config = yapp_server_watch::config::Config::from_toml(&config).unwrap();
        let token = BotToken::new(self.token.clone()).unwrap();
        let client = Client::new(&format!("http://{}", self.address), token).unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.spawn(async move {
            let bot = yapp_server_watch::bot(client, config).await.unwrap();
            let options = yapp_bot::gateway::Options {
                min_backoff: Duration::from_millis(20),
                ..Default::default()
            };
            yapp_bot::gateway::run(Arc::new(bot), options).await
        });
        self.bot = Some(runtime);
    }

    fn stop_bot(&mut self) {
        self.bot.take().unwrap().shutdown_background();
    }

    async fn stop_server(&mut self) {
        self.server.take().unwrap().shutdown().await.unwrap();
    }

    /// On the same address, as after an update.
    async fn start_server(&mut self) {
        self.server = Some(serve(&self.pool, self.address).await);
    }

    async fn get<T: serde::de::DeserializeOwned>(&self, token: &str, path: &str) -> T {
        let req = self.http.get(format!("http://{}{path}", self.address));
        let req = req.header(FEATURES_HEADER, app_features().join(", "));
        let r = req.bearer_auth(token).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::OK, "{path}");
        r.json().await.unwrap()
    }

    async fn use_bot(&self, token: &str, channel: ChannelId, body: Value) {
        let path = format!("http://{}/v1/channels/{channel}/interactions", self.address);
        let req = self.http.post(path).bearer_auth(token).json(&body);
        assert_eq!(req.send().await.unwrap().status(), StatusCode::ACCEPTED);
    }

    /// `/watch mossgate`.
    async fn watch(&self, token: &str, channel: ChannelId) {
        let options = json!([{ "name": "what", "value": "mossgate" }]);
        let body = json!({ "type": "command", "installation_id": self.app.id,
                           "name": "watch", "text": "mossgate", "options": options });
        self.use_bot(token, channel, body).await;
    }

    /// The bot's messages in `channel`.
    async fn said(&self, channel: ChannelId) -> Vec<MessageDto> {
        let path = format!("/v1/channels/{channel}/messages?limit=50");
        let page: HistoryResponse = self.get(&self.alice, &path).await;
        let mut messages = page.messages;
        messages.retain(|m| m.author.id == self.app.bot.id);
        messages
    }

    /// Wait until the bot's only message in the control room starts with `body`.
    async fn shows(&self, body: &str) -> MessageDto {
        let deadline = tokio::time::Instant::now() + SOON;
        loop {
            let said = self.said(self.control_room).await;
            assert!(said.len() <= 1, "more than one message: {said:?}");
            if let Some(message) = said.first().filter(|m| m.body.starts_with(body)) {
                return message.clone();
            }
            let late = tokio::time::Instant::now() > deadline;
            assert!(!late, "wanted {body:?}, there is {said:?}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Put its message up in the control room. The bot may still be connecting: what it
    /// never saw expires after three seconds, so it's asked again.
    async fn put_up(&self) -> MessageDto {
        for _ in 0..5 {
            self.watch(&self.alice, self.control_room).await;
            for _ in 0..40 {
                if let Some(message) = self.said(self.control_room).await.pop() {
                    return message;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        panic!("/watch put nothing up");
    }
}

impl Drop for World {
    fn drop(&mut self) {
        if let Some(bot) = self.bot.take() {
            bot.shutdown_background();
        }
    }
}

async fn login(http: &reqwest::Client, address: SocketAddr, user: &str) -> String {
    let req = http.post(format!("http://{address}/v1/sessions"));
    let req = req.json(&json!({ "username": user, "password": PW }));
    let answer: LoginResponse = req.send().await.unwrap().json().await.unwrap();
    answer.token
}

fn http() -> reqwest::Client {
    let tls = yapp_bot::tls::client_config().unwrap();
    reqwest::Client::builder()
        .tls_backend_preconfigured(rustls::ClientConfig::clone(&tls))
        .build()
        .unwrap()
}

fn nodes(message: &MessageDto) -> &[WidgetNode] {
    let card = message.components.iter().find_map(|c| match c {
        ComponentDto::Card(card) => Some(&card.content[..]),
        _ => None,
    });
    card.expect("a card")
}

fn button(message: &MessageDto) -> Option<&str> {
    message.components.iter().find_map(|c| match c {
        ComponentDto::Button(b) => Some(b.custom_id.as_str()),
        _ => None,
    })
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn one_message_tells_it_all_from_down_to_well_again(pool: PgPool) {
    let w = World::new(pool).await;
    let bob = login(&w.http, w.address, "bob").await;
    let first = w.put_up().await;
    let up = w.shows("**Mossgate** is up.").await;
    let players =
        |n: &WidgetNode| matches!(n, WidgetNode::KeyValue { rows } if rows[0].value == "3 of 12");
    assert!(nodes(&up).iter().any(players), "{:?}", nodes(&up));
    assert_eq!(button(&up), None);

    w.mossgate.is("down");
    let down = w.shows("**Mossgate** is down. @bob").await;
    let inbox: InboxResponse = w.get(&bob, "/v1/inbox").await;
    let told: Vec<_> = inbox.items.iter().map(|i| i.message.id).collect();
    assert_eq!(told, [first.id], "bob is told, once");

    let press = json!({ "type": "button", "message_id": down.id,
                        "custom_id": button(&down).unwrap() });
    w.use_bot(&bob, w.control_room, press).await;
    let deadline = tokio::time::Instant::now() + SOON;
    let taken = loop {
        let now = w.shows("**Mossgate** is down.").await;
        if !now.body.contains('@') {
            break now;
        }
        assert!(tokio::time::Instant::now() < deadline, "{now:?}");
    };
    let on_it = |n: &WidgetNode| matches!(n, WidgetNode::People { ids, .. } if *ids == [w.s.bob]);
    assert!(nodes(&taken).iter().any(on_it), "{:?}", nodes(&taken));

    w.mossgate.is("up");
    let back = w.shows("**Mossgate** is up.").await;
    let gone = |n: &WidgetNode| matches!(n, WidgetNode::Text { text, .. } if text.starts_with("It was down for"));
    assert!(nodes(&back).iter().any(gone), "{:?}", nodes(&back));
    assert_eq!(button(&back), None);

    // The next time is news again.
    let inbox: InboxResponse = w.get(&bob, "/v1/inbox").await;
    assert!(inbox.items.is_empty(), "nothing needs bob now");
    w.mossgate.is_out_of_reach();
    let silent = w.shows("I can't reach **Mossgate**").await;
    assert_eq!(silent.id, first.id, "the same message all along");
    let inbox: InboxResponse = w.get(&bob, "/v1/inbox").await;
    assert_eq!(inbox.items.len(), 1, "bob is told again");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn it_goes_on_after_the_bot_or_yapp_was_away(pool: PgPool) {
    let mut w = World::new(pool).await;
    let first = w.put_up().await;
    w.shows("**Mossgate** is up.").await;

    w.stop_bot();
    w.mossgate.is("down");
    w.start_bot();
    let down = w.shows("**Mossgate** is down.").await;
    assert_eq!(down.id, first.id);

    // It came back while YAPP was off, which is shown when YAPP is on again.
    w.stop_server().await;
    w.mossgate.is("up");
    tokio::time::sleep(Duration::from_secs(3)).await;
    w.start_server().await;
    let up = w.shows("**Mossgate** is up.").await;
    assert_eq!(up.id, first.id);

    // A bot that starts while YAPP is off waits for it.
    w.stop_bot();
    w.stop_server().await;
    w.start_bot();
    w.mossgate.is("trouble");
    tokio::time::sleep(Duration::from_secs(1)).await;
    w.start_server().await;
    let trouble = w.shows("**Mossgate** is up, but something's wrong.").await;
    assert_eq!(trouble.id, first.id);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn only_its_admins_put_it_up_and_deleted_is_deleted(pool: PgPool) {
    let w = World::new(pool).await;
    let bob = login(&w.http, w.address, "bob").await;
    let first = w.put_up().await;
    // Bob isn't named in its settings, and for alice it's up elsewhere already.
    w.watch(&bob, w.s.a_general).await;
    w.watch(&w.alice, w.s.a_general).await;

    let path = format!("/v1/channels/{}/messages/{}", w.control_room, first.id);
    let req = w.http.delete(format!("http://{}{path}", w.address));
    let r = req.bearer_auth(&w.alice).send().await.unwrap();
    assert!(r.status().is_success());
    w.mossgate.is("down");
    tokio::time::sleep(Duration::from_secs(3)).await;
    let left = w.said(w.control_room).await;
    assert!(left.iter().all(|m| m.id == first.id), "{left:?}");
    assert!(w.said(w.s.a_general).await.is_empty());

    // Now it's nowhere, bob still can't, and alice can.
    w.watch(&bob, w.s.a_general).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(w.said(w.s.a_general).await.is_empty());
    w.watch(&w.alice, w.s.a_general).await;
    let deadline = tokio::time::Instant::now() + SOON;
    while w.said(w.s.a_general).await.is_empty() {
        assert!(tokio::time::Instant::now() < deadline, "nothing new put up");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
