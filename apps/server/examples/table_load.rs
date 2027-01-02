//! What games' tables cost a server (docs/plans/2026-12-25-networked-games.md, "Measured"):
//! people who walk at tables, or say as much as they can, while two others chat. The server
//! runs on its own, so its processor time is its own:
//!
//! ```sh
//! DATABASE_URL=postgres://… yapp-server serve --migrate --bind 127.0.0.1:7455 &
//! DATABASE_URL=postgres://… cargo run --release -p yapp-server --example table_load -- \
//!     --server 127.0.0.1:7455 --pid $! --walk 20 --people 10
//! ```
//!
//! With `--program` the game has a program of its own, as an app has: who walks tells it, and
//! fifteen times a second it says where everybody is.
//!
//! Only for a throwaway database: it puts made-up people in it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use clap::Parser;
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use uuid::Uuid;
use yapp_domain::{AppId, ChannelId, ProgramTableId, UserId, Username, WorkspaceId};
use yapp_protocol::apps::{InstallAppResponse, RegisterAppResponse};
use yapp_protocol::game_program::{ProgramHears, ProgramSays};
use yapp_protocol::game_seats::GameSeatResponse;
use yapp_protocol::game_tables::TableHello;
use yapp_server::auth::{create_session, hash_password};
use yapp_server::testing::{add_member, insert_channel, insert_user, insert_workspace};
use yapp_web_game::link::talk::LONGEST_SAY;

/// The owner's, which adding the app asks for.
const PW: &str = "pw-table-load-123";

#[derive(Parser)]
struct Args {
    #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
    database_url: String,
    #[arg(long)]
    server: SocketAddr,
    /// The server's process.
    #[arg(long)]
    pid: u32,
    /// Tables of people who walk, and how many are at each.
    #[arg(long, default_value_t = 0)]
    walk: usize,
    #[arg(long, default_value_t = 10)]
    people: usize,
    /// How long what a walker says of each step is, in bytes, and how often in milliseconds.
    #[arg(long, default_value_t = 57)]
    size: usize,
    #[arg(long, default_value_t = 50)]
    step: u64,
    /// Tables of sixteen who say 16 KB whenever they may.
    #[arg(long, default_value_t = 0)]
    full: usize,
    /// The game has a program, which those who walk talk to.
    #[arg(long)]
    program: bool,
    #[arg(long, default_value_t = 300)]
    seconds: u64,
}

const APP: &str = "resume.v1,directory.v1,games.together.v1,games.table.v1,games.program.v1";
/// How often a program says where everybody is.
const GATHERS: Duration = Duration::from_millis(66);
/// Two chat, a line this often: less than the server lets anyone send.
const CHATS: Duration = Duration::from_millis(600);

#[derive(Default)]
struct Counts {
    said: AtomicU64,
    /// What the program heard.
    told: AtomicU64,
    heard: AtomicU64,
    bytes: AtomicU64,
    closed: AtomicU64,
    counts: AtomicBool,
}

impl Counts {
    fn add(&self, to: &AtomicU64, more: usize) {
        if self.counts.load(Relaxed) {
            to.fetch_add(more as u64, Relaxed);
        }
    }
}

struct Load {
    args: Args,
    pool: PgPool,
    http: reqwest::Client,
    workspace: WorkspaceId,
    game: Uuid,
    counts: Arc<Counts>,
    app: Option<AppId>,
}

/// Seconds of processor time the server took so far, and its memory in MB.
fn used(pid: u32) -> (f64, f64) {
    // A container has no `ps`, but Linux says it itself: in hundredths, and in pages of 4 KB.
    if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        let (_, after_name) = stat.rsplit_once(')').unwrap();
        let after_name: Vec<_> = after_name.split_whitespace().collect();
        let number = |n: usize| after_name[n].parse::<f64>().unwrap();
        return ((number(11) + number(12)) / 100.0, number(21) / 256.0);
    }
    let ps = Command::new("ps")
        .args(["-o", "time=,rss=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let said = String::from_utf8(ps.stdout).unwrap();
    let mut parts = said.split_whitespace();
    let time = parts.next().expect("the server runs");
    let time = time.replace('-', ":");
    let units = [1.0, 60.0, 3600.0, 86400.0];
    let time = time.rsplit(':').zip(units);
    let time = time.map(|(n, unit)| n.parse::<f64>().unwrap() * unit).sum();
    let memory: f64 = parts.next().unwrap().parse().unwrap();
    (time, memory / 1024.0)
}

impl Load {
    fn url(&self, scheme: &str, path: &str) -> String {
        format!("{scheme}://{}{path}", self.args.server)
    }

    /// Somebody new, signed in, whose app is connected: their token, and when each chat line
    /// they're told of came.
    async fn person(&self) -> (String, mpsc::UnboundedReceiver<(String, Instant)>) {
        let name = format!("p{}", &Uuid::new_v4().simple().to_string()[..12]);
        let user: UserId = insert_user(&self.pool, &name, "!").await;
        add_member(&self.pool, self.workspace, user, "member").await;
        let (token, _) = create_session(&self.pool, user, None).await.unwrap();
        let url = self.url("ws", "/v1/gateway");
        let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        let features: Vec<_> = APP.split(',').collect();
        let hello = json!({ "t": "hello", "d": {
            "protocol": 1, "token": token, "features": features, "resume": {}, "revisions": {},
        }});
        ws.send(Message::text(hello.to_string())).await.unwrap();
        let (tell, told) = mpsc::unbounded_channel();
        let (ready, is_ready) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let mut ready = Some(ready);
            while let Some(Ok(frame)) = ws.next().await {
                let Message::Text(text) = frame else { continue };
                if text.contains("\"ready\"") {
                    ready.take().map(|ready| ready.send(()));
                }
                if text.contains("message.created") {
                    let _ = tell.send((text.to_string(), Instant::now()));
                }
            }
        });
        is_ready.await.expect("the app is let in");
        (token, told)
    }

    /// `people` at a new table, who say `line` every `step`, or as soon as they may.
    async fn table(&self, people: usize, line: String, step: Duration) {
        let name = format!("c{}", &Uuid::new_v4().simple().to_string()[..12]);
        let channel = insert_channel(&self.pool, self.workspace, &name, "public").await;
        for n in 0..people {
            let (token, told) = self.person().await;
            if let Some(app) = self.app {
                let path = format!("/v1/workspaces/{}/apps/{app}/player", self.workspace);
                let yes = self.http.put(self.url("http", &path)).bearer_auth(&token);
                let yes = yes.header("Yapp-Features", APP).send().await.unwrap();
                yes.error_for_status().unwrap();
            }
            let (counts, line) = (self.counts.clone(), line.clone());
            let ws = self.sit(&token, channel).await;
            // Not all in the same moment.
            let first = tokio::time::Instant::now() + step * n as u32 / people as u32;
            tokio::spawn(async move {
                let _told = told;
                let (mut to, mut from) = ws.split();
                let says = async {
                    let mut step = tokio::time::interval_at(first, step);
                    loop {
                        step.tick().await;
                        if to.send(Message::text(line.clone())).await.is_err() {
                            return;
                        }
                        counts.add(&counts.said, 1);
                    }
                };
                let hears = async {
                    while let Some(Ok(frame)) = from.next().await {
                        if let Message::Text(text) = frame {
                            counts.add(&counts.heard, text.split('\n').count());
                            counts.add(&counts.bytes, text.len());
                        }
                    }
                };
                tokio::join!(says, hears);
                counts.closed.fetch_add(1, Relaxed);
            });
        }
    }

    async fn sit(
        &self,
        token: &str,
        channel: ChannelId,
    ) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>
    {
        let sits = self.http.put(self.url("http", "/v1/games/seat"));
        let sits = sits.bearer_auth(token).header("Yapp-Features", APP);
        let sits = sits.json(&json!({ "channel_id": channel, "game_id": self.game }));
        let seat = sits.send().await.unwrap().error_for_status().unwrap();
        let seat: GameSeatResponse = seat.json().await.unwrap();
        let hello = TableHello {
            protocol: 1,
            token: token.to_owned(),
            table: seat.seat.table.expect("a table"),
            page: None,
        };
        let url = self.url("ws", "/v1/games/table");
        let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        ws.send(Message::text(hello.to_line())).await.unwrap();
        ws
    }

    /// The game gets an app, whose program connects and serves for as long as it's let.
    async fn gets_a_program(&mut self, owner: UserId) {
        let name = sqlx::query_scalar("SELECT username FROM users WHERE id = $1");
        let name: String = name
            .bind(owner.as_uuid())
            .fetch_one(&self.pool)
            .await
            .unwrap();
        let name = Username::parse(&name).unwrap();
        let admin = yapp_server::invites::set_instance_admin(&self.pool, &name, true);
        assert!(admin.await.unwrap());
        let (token, _) = create_session(&self.pool, owner, None).await.unwrap();
        let id = format!(
            "com.example.l{}",
            &Uuid::new_v4().simple().to_string()[..12]
        );
        let asks = async |path: &str, body: Value| {
            let asks = self.http.post(self.url("http", path)).bearer_auth(&token);
            let r = asks.json(&body).send().await.unwrap();
            r.error_for_status().unwrap()
        };
        let manifest = format!(
            "manifest = 1\nid = \"{id}\"\nname = \"Load\"\nversion = \"1.0.0\"\n\
             host_api = \"^1\"\nscopes = [\"games\"]\n"
        );
        let app = asks("/v1/apps", json!({ "manifest": manifest })).await;
        let app = app.json::<RegisterAppResponse>().await.unwrap().app.id;
        let path = format!("/v1/workspaces/{}/apps", self.workspace);
        let adds = json!({ "app_id": app, "version": "1.0.0", "scopes": ["games"], "proof": { "password": PW } });
        let added = asks(&path, adds).await;
        let added: InstallAppResponse = added.json().await.unwrap();
        sqlx::query("UPDATE games SET app_id = $2 WHERE id = $1")
            .bind(self.game)
            .bind(app.as_uuid())
            .execute(&self.pool)
            .await
            .unwrap();
        self.app = Some(app);
        let mut comes = self
            .url("ws", "/v1/bot/games")
            .into_client_request()
            .unwrap();
        let bearer = format!("Bearer {}", added.token).parse().unwrap();
        comes.headers_mut().insert("authorization", bearer);
        let (ws, _) = tokio_tungstenite::connect_async(comes).await.unwrap();
        let counts = self.counts.clone();
        tokio::spawn(async move {
            let (mut to, mut from) = ws.split();
            // Where everybody was last. It goes on hearing while it waits to be heard, or it
            // would be cut off once it says more than it may.
            let news: Mutex<HashMap<ProgramTableId, BTreeMap<u8, Value>>> = Mutex::default();
            let hears = async {
                while let Some(Ok(frame)) = from.next().await {
                    let Message::Text(text) = frame else { continue };
                    for line in text.split('\n') {
                        if let Ok(ProgramHears::Say { table, from, m }) = serde_json::from_str(line)
                        {
                            let mut news = news.lock().unwrap();
                            news.entry(table).or_default().insert(from, m);
                            counts.add(&counts.told, 1);
                        }
                    }
                }
            };
            let says = async {
                let mut every = tokio::time::interval(GATHERS);
                every.set_missed_tick_behavior(MissedTickBehavior::Delay);
                loop {
                    every.tick().await;
                    let tables: Vec<_> = news.lock().unwrap().keys().copied().collect();
                    for table in tables {
                        let m = news.lock().unwrap().remove(&table);
                        let now = ProgramSays::Now { table, m };
                        let now = serde_json::to_string(&now).unwrap();
                        if to.send(Message::text(now)).await.is_err() {
                            return;
                        }
                    }
                }
            };
            tokio::select! {
                () = hears => {}
                () = says => {}
            }
            counts.closed.fetch_add(1, Relaxed);
        });
    }

    /// Chat for as long as asked: how long each line took from being sent to being there.
    async fn chat(&self) -> Vec<Duration> {
        let channel = insert_channel(&self.pool, self.workspace, "chat", "public").await;
        let (says, _own) = self.person().await;
        let (_, mut hears) = self.person().await;
        let mut took = Vec::new();
        let mut every = tokio::time::interval(CHATS);
        let end = Instant::now() + Duration::from_secs(self.args.seconds);
        while Instant::now() < end {
            every.tick().await;
            let line = Uuid::new_v4().to_string();
            let url = self.url("http", &format!("/v1/channels/{channel}/messages"));
            let post = self.http.post(url).bearer_auth(&says);
            let post = post.json(&json!({ "client_message_id": Uuid::new_v4(), "body": line }));
            let start = Instant::now();
            let (sent, came) = tokio::join!(post.send(), async {
                loop {
                    let next = tokio::time::timeout(Duration::from_secs(20), hears.recv());
                    let (text, at) = next.await.expect("it came").unwrap();
                    if text.contains(&line) {
                        return at;
                    }
                }
            });
            sent.unwrap().error_for_status().unwrap();
            took.push(came - start);
        }
        took.sort();
        took
    }
}

#[tokio::main]
async fn main() {
    let args = Args::parse();
    let pool = PgPool::connect(&args.database_url).await.unwrap();
    let workspace = insert_workspace(&pool, "Load").await;
    let owner = insert_user(
        &pool,
        &format!("o{}", &Uuid::new_v4().simple().to_string()[..12]),
        &hash_password(PW).unwrap(),
    )
    .await;
    add_member(&pool, workspace, owner, "owner").await;
    let game = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO games (id, name, maker, version, licence, kind, by_keyboard, package, \
             size, digest) VALUES ($1, $2, 'Load', '1', 'MIT', 'web', true, $3, 1, $4)",
    )
    .bind(game)
    .bind(format!("Load {game}"))
    .bind(Uuid::now_v7())
    .bind("0f".repeat(32))
    .execute(&pool)
    .await
    .unwrap();
    let tls =
        rustls::ClientConfig::builder_with_provider(Arc::new(yapp_server::tls::crypto_provider()));
    let tls = tls.with_safe_default_protocol_versions().unwrap();
    let tls = tls.with_root_certificates(rustls::RootCertStore::empty());
    let tls = tls.with_no_client_auth();
    let mut load = Load {
        http: reqwest::Client::builder()
            .tls_backend_preconfigured(tls)
            .build()
            .unwrap(),
        counts: Arc::default(),
        workspace,
        game,
        app: None,
        pool,
        args,
    };
    let step = r#"{"x":103.25,"y":21.5,"z":-48.75,"r":1.57,"a":"walk""#;
    let fill = "x".repeat(load.args.size.saturating_sub(step.len() + 7));
    let walks = match load.args.program {
        true => format!(r#"{{"say":{{"to":"program","m":{step},"f":"{fill}"}}}}}}"#),
        false => format!(r#"{{"now":{{"m":{step},"f":"{fill}"}}}}}}"#),
    };
    if load.args.program {
        load.gets_a_program(owner).await;
    }
    for _ in 0..load.args.walk {
        load.table(
            load.args.people,
            walks.clone(),
            Duration::from_millis(load.args.step),
        )
        .await;
    }
    let large = "x".repeat(LONGEST_SAY - 2);
    let large = format!(r#"{{"say":{{"to":"all","m":"{large}"}}}}"#);
    for _ in 0..load.args.full {
        load.table(16, large.clone(), Duration::from_millis(100))
            .await;
    }
    // Until all have come, and what could go at once is gone.
    tokio::time::sleep(Duration::from_secs(5)).await;
    let counts = &load.counts;
    counts.counts.store(true, Relaxed);
    let (start, before) = (Instant::now(), used(load.args.pid));
    let took = load.chat().await;
    let (seconds, after) = (start.elapsed().as_secs_f64(), used(load.args.pid));
    counts.counts.store(false, Relaxed);
    let a_second = |n: &AtomicU64| n.load(Relaxed) as f64 / seconds;
    let at = |part: f64| took[((took.len() - 1) as f64 * part) as usize].as_secs_f64() * 1000.0;
    println!(
        "{} tables of {} who say {} bytes every {} ms, {} full ones, {seconds:.0} s: {:.1} % of one core, {:.0} MB; \
         said {:.0}, their program heard {:.0}, heard {:.0} lines and {:.0} KB a second, {} connections closed; \
         {} chat lines: half within {:.1} ms, 95 % within {:.1}, 99 % within {:.1}, the slowest {:.1}",
        load.args.walk,
        load.args.people,
        load.args.size,
        load.args.step,
        load.args.full,
        (after.0 - before.0) / seconds * 100.0,
        after.1,
        a_second(&counts.said),
        a_second(&counts.told),
        a_second(&counts.heard),
        a_second(&counts.bytes) / 1024.0,
        counts.closed.load(Relaxed),
        took.len(),
        at(0.5),
        at(0.95),
        at(0.99),
        at(1.0),
    );
}
