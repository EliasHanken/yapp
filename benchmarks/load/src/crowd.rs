//! `crowd`: a community on a lively evening, to see how many people one server carries.
//!
//! Everyone is in one workspace of public channels, so everyone hears of everything, which
//! is what costs. Each person does what the app does, on average as often as the constants
//! below say, times `--pace`. Every person has connections and (on Linux) an address of
//! their own, as people do. Then everyone loses the internet at once and comes back.
//!
//! - `send_ack`: a message is sent → it's saved and answered;
//! - `send_to_everyone`: a message is sent → each of the others has it;
//! - `join_ack`: someone joins a call → they're in it, as far as our server goes;
//! - `open`: an app begins to connect → it's connected and has all it asks for then
//!   ([`ASKED_ON_CONNECTING`]).
//!
//! No sound or picture is sent: that goes through LiveKit, not our server.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use futures_util::{SinkExt, StreamExt};
use reqwest::Method;
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::handshake::client::generate_key;
use tokio_tungstenite::tungstenite::protocol::Role;
use uuid::Uuid;
use yapp_domain::{ChannelId, Seq};
use yapp_load::deliveries::Deliveries;
use yapp_load::stats::Latencies;
use yapp_protocol::gateway::{ClientFrame, Hello, ServerFrame};
use yapp_protocol::http::{CreateChannelResponse, ListWorkspacesResponse, MessageDto};
use yapp_protocol::version::{PROTOCOL_VERSION, app_features};

use super::{Args, host_info, now_ns, parse_field, wait_until, ws_config};

/// Each person writes this often, half of it in the busiest channel, typing first.
const WRITES_EVERY: f64 = 30.0;
/// Each person closes and opens the app this often.
const OPENS_EVERY: f64 = 600.0;
/// Each of those who are ever in a call, or at a game, comes or goes this often.
const HOPS_EVERY: f64 = 300.0;
/// One in so many goes in and out of calls, one in so many of games, and one in so many has
/// the busiest channel in front of them, and so marks it as read.
const CALLERS: usize = 4;
const PLAYERS: usize = 10;
const LOOKERS: usize = 3;
/// People to a voice channel, at most.
const ROOM: usize = 10;
/// Public channels beside `hot`.
const OTHERS: usize = 9;
/// As the app does them: marks gathered, and the round trip told in a call.
const MARKS_EVERY: Duration = Duration::from_millis(750);
const PINGS_EVERY: Duration = Duration::from_secs(5);
/// What the app asks for once it's connected, after the list of channels, which it asks for
/// just before and again just after: as seen in a proxy's log when client-core connected
/// to 0.0.8 (`yapp-cli tail`). Someone's own profile is left out.
const ASKED_ON_CONNECTING: [&str; 11] = [
    "/v1/account/blocks",
    "/v1/account/threads",
    "/v1/dms/requests",
    "/v1/events",
    "/v1/events",
    "/v1/friends",
    "/v1/games",
    "/v1/inbox",
    "/v1/reminders",
    "/v1/scheduled",
    "/v1/workspaces",
];
/// The app's wait before it connects again: at most this, doubled for every failure.
const RECONNECT_BASE_MS: u64 = 250;
const RECONNECT_CAP_MS: u64 = 30_000;
/// Longest a person waits for all to be well again after losing the internet.
const BACK_WITHIN: Duration = Duration::from_secs(60);

struct Person {
    n: usize,
    http: reqwest::Client,
    base: String,
    token: String,
    /// The newest message seen in each channel, and all of them.
    cursor: Mutex<BTreeMap<ChannelId, Seq>>,
    got: Mutex<Deliveries<ChannelId>>,
    delays: Mutex<Latencies>,
    in_call: AtomicBool,
    at_game: AtomicBool,
    /// Connected, with everything the app needs.
    open: AtomicBool,
}

struct Crowd {
    people: Vec<Arc<Person>>,
    talk: Vec<ChannelId>,
    rooms: Vec<ChannelId>,
    game: Option<Value>,
    times: Mutex<BTreeMap<&'static str, Latencies>>,
    /// What went wrong, and how often.
    wrong: Mutex<BTreeMap<String, u64>>,
    acked: Mutex<HashMap<ChannelId, HashSet<i64>>>,
    opens: AtomicU64,
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Person {
    async fn ask(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, String> {
        let mut ask = (self.http.request(method, format!("{}{path}", self.base)))
            .bearer_auth(&self.token)
            .header("yapp-features", app_features().join(","));
        if let Some(body) = body {
            ask = ask.json(&body);
        }
        let failed = |e: reqwest::Error| if e.is_timeout() { "timeout" } else { "network" };
        let answer = ask.send().await.map_err(|e| failed(e).to_owned())?;
        if !answer.status().is_success() {
            return Err(answer.status().as_u16().to_string());
        }
        let body = answer.bytes().await.map_err(|e| failed(e).to_owned())?;
        Ok(serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    /// The gateway's socket, over this person's own connections.
    async fn socket(&self) -> Result<WebSocketStream<reqwest::Upgraded>> {
        let answer = (self.http.get(format!("{}/v1/gateway", self.base)))
            .header("connection", "Upgrade")
            .header("upgrade", "websocket")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", generate_key())
            .send()
            .await?;
        let socket = answer.error_for_status()?.upgrade().await?;
        Ok(WebSocketStream::from_raw_socket(socket, Role::Client, Some(ws_config())).await)
    }

    fn heard(&self, message: &MessageDto) {
        let Some(seq) = message.seq else { return };
        let mut got = lock(&self.got);
        if !got.record(
            message.channel_id,
            seq.get(),
            parse_field(&message.body, "n="),
        ) {
            return;
        }
        let mut cursor = lock(&self.cursor);
        let from = cursor.get(&message.channel_id).map_or(0, |s| s.get());
        if let Ok(seq) = Seq::try_from(got.contiguous(message.channel_id, from)) {
            cursor.insert(message.channel_id, seq);
        }
        if let Some(sent) = parse_field(&message.body, "t=") {
            lock(&self.delays).record_us(now_ns().saturating_sub(sent) / 1000);
        }
    }
}

impl Crowd {
    /// Ask as `person`, and note how long it took as `what`, or that it went wrong.
    async fn timed(
        &self,
        what: &'static str,
        person: &Person,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Option<Value> {
        let asked = Instant::now();
        match person.ask(method, path, body).await {
            Ok(answer) => {
                self.took(what, asked);
                Some(answer)
            }
            Err(why) => {
                self.went_wrong(format!("{what}: {why}"));
                None
            }
        }
    }

    fn took(&self, what: &'static str, since: Instant) {
        let us = since.elapsed().as_micros() as u64;
        lock(&self.times).entry(what).or_default().record_us(us);
    }

    fn went_wrong(&self, what: String) {
        *lock(&self.wrong).entry(what).or_default() += 1;
    }

    async fn write(&self, person: &Person, nonce: u64) {
        let channel = if nonce.is_multiple_of(2) {
            self.talk[0]
        } else {
            self.talk[fastrand::usize(1..self.talk.len())]
        };
        let path = format!("/v1/channels/{channel}/typing");
        self.timed("typing", person, Method::POST, &path, None)
            .await;
        let body = json!({ "client_message_id": Uuid::new_v4(),
            "body": format!("load n={nonce} t={} and then some words, as people write", now_ns()) });
        let path = format!("/v1/channels/{channel}/messages");
        let answer = self
            .timed("send_ack", person, Method::POST, &path, Some(body))
            .await;
        if let Some(seq) = answer.and_then(|a| a["seq"].as_i64()) {
            lock(&self.acked).entry(channel).or_default().insert(seq);
        }
    }

    /// Into the call if they aren't in it, otherwise out; the same for a game.
    async fn hop(&self, person: &Person, call: bool) {
        let (inside, path, what, body) = if call {
            let room = self.rooms[person.n / CALLERS % self.rooms.len()];
            let path = format!("/v1/channels/{room}/voice");
            (&person.in_call, path, "join_ack", Some(json!({})))
        } else {
            let Some(game) = &self.game else { return };
            let seat = json!({ "channel_id": self.talk[0], "game_id": game });
            let path = "/v1/games/seat".to_owned();
            (&person.at_game, path, "sit_ack", Some(seat))
        };
        if inside.load(Relaxed) {
            let path = if call { "/v1/voice" } else { "/v1/games/seat" };
            self.timed("leave_ack", person, Method::DELETE, path, None)
                .await;
            inside.store(false, Relaxed);
        } else if (self.timed(what, person, Method::PUT, &path, body).await).is_some() {
            inside.store(true, Relaxed);
        }
    }

    /// `person`'s app until `stop`: connected, and again whenever `again` changes or the
    /// connection ends.
    async fn app(
        self: Arc<Self>,
        person: Arc<Person>,
        mut again: watch::Receiver<u64>,
        mut stop: watch::Receiver<bool>,
    ) {
        let mut failures = 0u32;
        while !*stop.borrow() {
            if failures > 0 {
                let most = (RECONNECT_BASE_MS << failures.min(8)).min(RECONNECT_CAP_MS);
                tokio::time::sleep(Duration::from_millis(fastrand::u64(0..=most))).await;
            }
            again.mark_unchanged();
            let started = Instant::now();
            let ended = tokio::select! {
                _ = stop.changed() => return,
                ended = self.connected(&person, started, &mut again) => ended,
            };
            let was_open = person.open.swap(false, Relaxed);
            failures = if was_open { 1 } else { failures + 1 };
            if let Err(why) = ended {
                self.went_wrong(why);
            }
        }
    }

    /// One connection, to its end: `Ok` if `again` asked for it.
    async fn connected(
        self: &Arc<Self>,
        person: &Arc<Person>,
        started: Instant,
        again: &mut watch::Receiver<u64>,
    ) -> Result<(), String> {
        let list = person.ask(Method::GET, "/v1/workspaces", None).await;
        list.map_err(|why| format!("list: {why}"))?;
        let mut socket = (person.socket().await).map_err(|_| "gateway: refused".to_owned())?;
        let hello = ClientFrame::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            token: person.token.clone(),
            features: app_features().into_iter().map(str::to_owned).collect(),
            resume: lock(&person.cursor).clone(),
            revisions: Default::default(),
        });
        let hello = serde_json::to_string(&hello).map_err(|e| e.to_string())?;
        let gone = |_| "gateway: lost".to_owned();
        (socket.send(WsMessage::Text(hello.into())).await).map_err(gone)?;
        loop {
            let frame = tokio::select! {
                _ = again.changed() => return Ok(()),
                frame = socket.next() => frame,
            };
            let text = match frame {
                Some(Ok(WsMessage::Text(text))) => text,
                Some(Ok(WsMessage::Close(why))) => {
                    let code = why.map_or(1005, |w| u16::from(w.code));
                    return Err(format!("gateway: closed {code}"));
                }
                Some(Ok(_)) => continue,
                _ => return Err("gateway: lost".to_owned()),
            };
            match ServerFrame::decode(&text) {
                Ok(Some(ServerFrame::Ready(_))) => {
                    self.opens.fetch_add(1, Relaxed);
                    self.took("gateway_ready", started);
                    let (crowd, person) = (self.clone(), person.clone());
                    tokio::spawn(async move { crowd.fill(&person, started).await });
                }
                Ok(Some(ServerFrame::MessageCreated { message })) => person.heard(&message),
                Ok(Some(ServerFrame::ResyncRequired { .. })) => {
                    self.went_wrong("gateway: too slow for its queue".to_owned());
                }
                _ => {}
            }
        }
    }

    /// What the app asks for once it's connected.
    async fn fill(&self, person: &Person, started: Instant) {
        let asks = ASKED_ON_CONNECTING.map(|path| person.ask(Method::GET, path, None));
        for answer in futures_util::future::join_all(asks).await {
            if let Err(why) = answer {
                return self.went_wrong(format!("after connecting: {why}"));
            }
        }
        self.took("open", started);
        person.open.store(true, Relaxed);
    }

    /// Do `what` for somebody at random, `rate` times a second in all, until `end`.
    async fn paced<F: Future<Output = ()> + Send + 'static>(
        self: Arc<Self>,
        rate: f64,
        end: Instant,
        what: impl Fn(Arc<Self>, u64) -> F,
    ) {
        let mut doing = tokio::task::JoinSet::new();
        for n in 0.. {
            // Uneven, as people are.
            let wait = -(1.0 - fastrand::f64()).ln() / rate;
            let next = Instant::now() + Duration::from_secs_f64(wait);
            tokio::time::sleep_until(next.min(end).into()).await;
            if next >= end {
                break;
            }
            doing.spawn(what(self.clone(), n));
        }
        while doing.join_next().await.is_some() {}
    }

    /// Marks and pings, which run by themselves in each app.
    async fn by_itself(self: Arc<Self>, person: Arc<Person>, end: Instant) {
        let hot = self.talk[0];
        let (mut marked, mut pinged) = (None, Instant::now());
        tokio::time::sleep(MARKS_EVERY.mul_f64(fastrand::f64())).await;
        while Instant::now() < end {
            let seen = lock(&person.cursor).get(&hot).copied();
            if person.n.is_multiple_of(LOOKERS) && seen != marked {
                let path = format!("/v1/channels/{hot}/read");
                let body = Some(json!({ "seq": seen }));
                self.timed("mark_read", &person, Method::PUT, &path, body)
                    .await;
                marked = seen;
            }
            if person.in_call.load(Relaxed) && pinged.elapsed() >= PINGS_EVERY {
                pinged = Instant::now();
                let body = Some(json!({ "rtt_ms": 30 }));
                self.timed("ping", &person, Method::PUT, "/v1/voice/ping", body)
                    .await;
            }
            tokio::time::sleep(MARKS_EVERY).await;
        }
    }

    fn all_open(&self) -> bool {
        self.people.iter().all(|p| p.open.load(Relaxed))
    }

    /// What was measured since last asked.
    fn measured(&self) -> Value {
        let times = std::mem::take(&mut *lock(&self.times));
        let times: BTreeMap<_, _> = times.iter().map(|(k, v)| (k, v.summary())).collect();
        let mut delays = Latencies::default();
        for person in &self.people {
            delays.merge(std::mem::take(&mut lock(&person.delays)));
        }
        json!({ "times": times, "send_to_everyone": delays.summary(),
            "wrong": std::mem::take(&mut *lock(&self.wrong)),
            "gateway_connects": self.opens.swap(0, Relaxed) })
    }
}

/// CPU time used so far (ms) by the programs called `names`, by name.
fn used(names: &[String]) -> BTreeMap<String, u64> {
    let mut all = BTreeMap::new();
    let Ok(mut system) = sysinfo::System::new() else {
        return all;
    };
    let what = sysinfo::ProcessRefreshKind::nothing().with_cpu();
    system.refresh_processes_specifics(sysinfo::ProcessesToUpdate::All, true, what);
    for process in system.processes().values() {
        // Threads are listed too, on Linux.
        if process.thread_kind().is_some() {
            continue;
        }
        let name = process.name().to_string_lossy();
        if let Some(name) = names.iter().find(|n| **n == name) {
            *all.entry(name.clone()).or_default() += process.accumulated_cpu_time();
        }
    }
    all
}

/// Each program's CPU since `before`, in percent of one core.
fn use_since(before: &BTreeMap<String, u64>, since: Instant, names: &[String]) -> Value {
    let ms = since.elapsed().as_secs_f64() * 1000.0;
    let each = used(names).into_iter().map(|(name, cpu)| {
        let was = before.get(&name).copied().unwrap_or(0);
        (name, json!(cpu.saturating_sub(was) as f64 / ms * 100.0))
    });
    Value::Object(each.collect())
}

/// The channels a crowd uses, made by the owner if they aren't there.
async fn channels(owner: &Person, rooms: usize) -> Result<Vec<ChannelId>> {
    let failed = |e| anyhow::anyhow!("setting up: {e}");
    let list = (owner.ask(Method::GET, "/v1/workspaces", None).await).map_err(failed)?;
    let list: ListWorkspacesResponse = serde_json::from_value(list)?;
    let workspace = list.workspaces.first().context("no workspace")?;
    let hot = "hot".to_owned();
    let talk = (0..OTHERS).map(|n| (format!("talk{n}"), "text"));
    let voice = (0..rooms).map(|n| (format!("room{n}"), "voice"));
    let mut ids = Vec::new();
    for (name, medium) in std::iter::once((hot, "text")).chain(talk).chain(voice) {
        if let Some(there) = workspace.channels.iter().find(|c| c.name == name) {
            ids.push(there.id);
            continue;
        }
        let path = format!("/v1/workspaces/{}/channels", workspace.id);
        let body = json!({ "name": name, "kind": "public", "medium": medium });
        let made = (owner.ask(Method::POST, &path, Some(body)).await).map_err(failed)?;
        let made: CreateChannelResponse = serde_json::from_value(made)?;
        ids.push(made.channel.id);
    }
    Ok(ids)
}

pub async fn run(args: &Args, base: String, tokens: Vec<String>) -> Result<()> {
    let mut people = Vec::new();
    for (n, token) in tokens.into_iter().enumerate() {
        let mut http = super::http_client(args.ca.as_deref())?;
        // Every address in 127.0.0.0/8 is this computer, on Linux without setting it up.
        if cfg!(target_os = "linux") {
            let own = Ipv4Addr::new(127, 1, (n / 250) as u8, (n % 250 + 1) as u8);
            http = http.local_address(IpAddr::V4(own));
        }
        people.push(Person {
            n,
            http: http.http1_only().build()?,
            base: base.clone(),
            token,
            cursor: Mutex::default(),
            got: Mutex::default(),
            delays: Mutex::default(),
            in_call: AtomicBool::new(false),
            at_game: AtomicBool::new(false),
            open: AtomicBool::new(false),
        });
    }
    let owner = people.first().context("no tokens")?;
    let count = people.len();
    let rooms = count.div_ceil(CALLERS * ROOM);
    let talk = channels(owner, rooms).await?;
    let games = owner.ask(Method::GET, "/v1/games", None).await;
    let game = games.ok().map(|g| g["games"][0]["id"].clone());
    let list = owner.ask(Method::GET, "/v1/workspaces", None).await;
    let list: ListWorkspacesResponse =
        serde_json::from_value(list.map_err(|e| anyhow::anyhow!("listing: {e}"))?)?;
    let newest: BTreeMap<_, _> = (list.workspaces.iter().flat_map(|w| &w.channels))
        .filter(|c| talk[..=OTHERS].contains(&c.id))
        .map(|c| (c.id, c.latest_seq))
        .collect();
    for person in &people {
        *lock(&person.cursor) = newest.clone();
    }
    let crowd = Arc::new(Crowd {
        people: people.into_iter().map(Arc::new).collect(),
        talk: talk[..=OTHERS].to_vec(),
        rooms: talk[OTHERS + 1..].to_vec(),
        game: game.filter(|g| !g.is_null()),
        times: Mutex::default(),
        wrong: Mutex::default(),
        acked: Mutex::default(),
        opens: AtomicU64::new(0),
    });

    // They come in one after the other, 25 a second.
    let (stop, stopped) = watch::channel(false);
    let mut again = Vec::new();
    for person in &crowd.people {
        let (one, asked) = watch::channel(0u64);
        again.push(one);
        tokio::spawn(crowd.clone().app(person.clone(), asked, stopped.clone()));
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    let again = Arc::new(again);
    wait_until(BACK_WITHIN, || crowd.all_open()).await?;
    let mut hops = tokio::task::JoinSet::new();
    for person in &crowd.people {
        // Half of them are in a call, or at a game, as the evening begins.
        let (crowd, person) = (crowd.clone(), person.clone());
        hops.spawn(async move {
            if person.n % (2 * CALLERS) == 0 {
                crowd.hop(&person, true).await;
            }
            if person.n % (2 * PLAYERS) == 1 {
                crowd.hop(&person, false).await;
            }
        });
    }
    while hops.join_next().await.is_some() {}
    tokio::time::sleep(Duration::from_secs(1)).await;
    let coming = crowd.measured();
    eprintln!("{count} people are here");

    let (began, before) = (Instant::now(), used(&args.watch));
    let end = began + args.duration;
    let mut going = tokio::task::JoinSet::new();
    let rate = |every: f64, of: usize| of.max(1) as f64 / every * args.pace;
    going.spawn((crowd.clone()).paced(
        rate(WRITES_EVERY, count),
        end,
        move |crowd, n| async move {
            let person = crowd.people[fastrand::usize(..count)].clone();
            crowd.write(&person, n).await;
        },
    ));
    for (one_in, call) in [(CALLERS, true), (PLAYERS, false)] {
        let of = count / one_in;
        going.spawn(
            (crowd.clone()).paced(rate(HOPS_EVERY, of), end, move |crowd, _| async move {
                let n = fastrand::usize(..of.max(1)) * one_in + usize::from(!call);
                let person = crowd.people[n.min(count - 1)].clone();
                crowd.hop(&person, call).await;
            }),
        );
    }
    let opening = again.clone();
    going.spawn(
        (crowd.clone()).paced(rate(OPENS_EVERY, count), end, move |_, _| {
            let again = opening.clone();
            async move { again[fastrand::usize(..count)].send_modify(|n| *n += 1) }
        }),
    );
    for person in &crowd.people {
        going.spawn(crowd.clone().by_itself(person.clone(), end));
    }
    while going.join_next().await.is_some() {}
    let ran_s = began.elapsed().as_secs_f64();
    let machine = use_since(&before, began, &args.watch);
    let settled = wait_until(BACK_WITHIN, || crowd.all_open()).await.is_ok();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let evening = crowd.measured();
    let acked = lock(&crowd.acked).clone();
    let missing = |crowd: &Crowd| -> u64 {
        let of = |p: &Arc<Person>| -> u64 {
            let got = lock(&p.got);
            acked.iter().map(|(ch, seqs)| got.missing(*ch, seqs)).sum()
        };
        crowd.people.iter().map(of).sum()
    };

    // Everyone loses the internet at once.
    let (lost_at, before) = (Instant::now(), used(&args.watch));
    for person in &crowd.people {
        person.open.store(false, Relaxed);
    }
    for one in again.iter() {
        one.send_modify(|n| *n += 1);
    }
    let back = wait_until(BACK_WITHIN, || crowd.all_open()).await.is_ok();
    let all_back_ms = lost_at.elapsed().as_secs_f64() * 1000.0;
    let machine_back = use_since(&before, lost_at, &args.watch);
    // Whoever is thrown out again just after shows in what's measured.
    tokio::time::sleep(Duration::from_secs(3)).await;
    let coming_back = crowd.measured();
    let missing = missing(&crowd);
    stop.send_replace(true);

    let sent: usize = acked.values().map(HashSet::len).sum();
    let report = json!({
        "schema": 1,
        "scenario": args.scenario,
        "server": base,
        "people": count,
        "pace": args.pace,
        "duration_s": ran_s,
        "messages": sent,
        "messages_per_s": sent as f64 / ran_s,
        "missing": missing,
        "coming": coming,
        "evening": evening,
        "evening_cpu_pct": machine,
        "settled_after_evening": settled,
        "all_back": back,
        "all_back_ms": all_back_ms,
        "coming_back": coming_back,
        "coming_back_cpu_pct": machine_back,
        "host": host_info(),
    });
    let text = serde_json::to_string_pretty(&report)?;
    std::fs::write(&args.out, &text)?;
    println!("{text}");
    if missing > 0 {
        bail!("{missing} messages never reached somebody");
    }
    Ok(())
}
