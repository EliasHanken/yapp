//! `yapp-load`: drive a YAPP server with real gateway connections and paced posts.
//!
//! Every client connects with the seeded session tokens (`yapp-server seed --profile load
//! --emit-tokens FILE`), resumes from the channels' current seq (so old history is not
//! replayed), and records every `message_created` it receives. Senders post
//! `load n=<nonce> t=<unix ns>` and retry with the same client message id until acked,
//! as a real client's outbox does. Sender and receivers share this host's clock, so:
//!
//! - `post_ack`: HTTP post → 201/200, first attempts only;
//! - `send_to_delivery`: the body's send time → receipt on each member's socket;
//! - `commit_to_delivery`: the message's `created_at` → receipt. `created_at` is Postgres
//!   `now()`, i.e. the inserting transaction's start on the database's clock (here the
//!   Docker VM, synced to the host), so this slightly over-states commit → delivery and
//!   inherits any VM clock offset.
//!
//! At the end, every connected member must have received every acked seq of its
//! channels, and no send may be stored twice: `lost` and `duplicates` (one nonce
//! under two seqs, i.e. a double commit) must be 0. `wire_redeliveries` counts the
//! same seq arriving again on one socket; the protocol allows it while a resume
//! replay overlaps live delivery (the server registers for live messages before
//! replaying, ADR-0004) and clients dedupe by seq, so it is reported, not failed.

mod crowd;
mod panel;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use clap::{Parser, ValueEnum};
use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use tokio::sync::{Mutex, Semaphore, watch};
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use uuid::Uuid;
use yapp_domain::{ChannelId, ClientMessageId, Seq};
use yapp_load::deliveries::Deliveries;
use yapp_load::stats::Latencies;
use yapp_protocol::gateway::{ClientFrame, Hello, MAX_FRAME_BYTES, ServerFrame};
use yapp_protocol::http::{ListWorkspacesResponse, MessageDto, PostMessageRequest};
use yapp_protocol::version::{PROTOCOL_VERSION, app_features};

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Debug)]
#[serde(rename_all = "snake_case")]
#[value(rename_all = "snake_case")]
enum Scenario {
    /// Every user posts to its 10-member private channel; 200 msg/s in aggregate.
    Small,
    /// Everyone is in `hot`; 20 msg/s there (each message fans out to every client).
    Hot,
    /// `small` traffic; mid-run every client drops and reconnects at the same moment.
    ReconnectBurst,
    /// `small` plus 10 extra sessions that never read their socket.
    SlowConsumer,
    /// `small`; mid-run `--restart-cmd` kills and restarts the server.
    Restart,
    /// `small`; mid-run 10 users each leave their private channel (the server path an
    /// admin's removal takes too). The server closes their connections at once, and
    /// they learn on reconnecting that the channel is gone. Measures leaving → socket
    /// closed and → `channel_unavailable`, and fails if anything from the channel
    /// arrives after that.
    Revoke,
    /// `small`, while user 0 (friends with every other seeded user, who all share the
    /// `Load` workspace with them too: the plan's worst case of a 1,000-member workspace
    /// and 1,000 friends) changes their status every second. Measures the change's HTTP
    /// ack (which reads the watcher list) and change → `presence.updated` on every other
    /// socket, and fails if a change misses anyone.
    PresenceFriends,
    /// Everyone looks at one panel whose bot changes its 24 KB page every 3 seconds
    /// (`panel.rs`). No messages. Run it with `--connections 200`.
    Panel,
    /// A community on a lively evening: writing, calls, games, apps opened, then everyone
    /// losing the internet at once (`crowd.rs`). As many people as `--connections` says.
    Crowd,
}

#[derive(Parser)]
#[command(name = "yapp-load", version, about = "YAPP server load generator")]
struct Args {
    /// e.g. http://127.0.0.1:7181 (loopback only: tokens are sent in cleartext).
    #[arg(long)]
    server: String,
    /// Session tokens, one per line (from `yapp-server seed --profile load`).
    #[arg(long)]
    tokens: PathBuf,
    #[arg(long, value_enum)]
    scenario: Scenario,
    /// Traffic duration, e.g. 60s or 2m.
    #[arg(long, default_value = "60s", value_parser = parse_duration)]
    duration: Duration,
    #[arg(long)]
    out: PathBuf,
    /// Server pid for RSS/CPU sampling.
    #[arg(long)]
    server_pid: Option<u32>,
    /// File holding the server pid, re-read every sample (the `restart` scenario changes it).
    #[arg(long)]
    server_pid_file: Option<PathBuf>,
    /// Shell command that kills and restarts the server (`restart` scenario).
    #[arg(long)]
    restart_cmd: Option<String>,
    /// A `small` result to compare against (`slow_consumer`: p95 within +20%).
    #[arg(long)]
    baseline: Option<PathBuf>,
    /// Gateway connections (one per token, in token order).
    #[arg(long, default_value_t = 1000)]
    connections: usize,
    /// `crowd`: how many times as lively as an ordinary evening (`crowd.rs`).
    #[arg(long, default_value_t = 1.0)]
    pace: f64,
    /// `crowd`: speak TLS and trust only this certificate authority (PEM), for a server
    /// behind a proxy with a certificate of its own. Still this computer only.
    #[arg(long)]
    ca: Option<PathBuf>,
    /// `crowd`: programs whose CPU to add up, by name, with commas between.
    #[arg(long, value_delimiter = ',')]
    watch: Vec<String>,
}

fn parse_duration(s: &str) -> Result<Duration, String> {
    let (num, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len()));
    let n: u64 = num.parse().map_err(|_| format!("bad duration {s:?}"))?;
    match unit {
        "" | "s" => Ok(Duration::from_secs(n)),
        "m" => Ok(Duration::from_secs(n * 60)),
        "ms" => Ok(Duration::from_millis(n)),
        _ => Err(format!("bad duration unit in {s:?}")),
    }
}

fn now_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

const SMALL_RATE: f64 = 200.0;
const HOT_RATE: f64 = 20.0;
const SLOW_CONSUMERS: usize = 10;
const BACKOFF_MIN: Duration = Duration::from_millis(250);
const BACKOFF_MAX: Duration = Duration::from_secs(5);
const DRAIN_TIMEOUT: Duration = Duration::from_secs(15);
const POST_GIVE_UP: Duration = Duration::from_secs(60);
/// Users who leave their private channel in the `revoke` scenario (users 0..10, each in
/// a different channel).
const REVOKED: usize = 10;
/// How often user 0 changes their status in the `presence_friends` scenario: half the
/// rate limit a status change shares with posting (20 per 10 s).
const PRESENCE_EVERY: Duration = Duration::from_secs(1);

struct User {
    token: String,
    private: ChannelId,
    hot: ChannelId,
    /// Channel → latest seq at setup (resume cursor, so history is not replayed).
    start: BTreeMap<ChannelId, Seq>,
}

#[derive(Default)]
struct ClientState {
    cursor: BTreeMap<ChannelId, Seq>,
    got: Deliveries<ChannelId>,
    resets: u64,
    send_to_delivery: Latencies,
    commit_to_delivery: Latencies,
    /// Generation of the last `ready` (bumped by the reconnect burst).
    ready_generation: u64,
    connects: u64,
    /// `revoke`: the channel being left and when the request went out.
    revoke_started: Option<(ChannelId, Instant)>,
    /// Leaving → this user's socket closed (delivery stops here).
    revoke_closed: Option<Duration>,
    /// Leaving → `channel_unavailable` after reconnecting (includes the reconnect wait).
    revoke_latency: Option<Duration>,
    /// Channels this socket was told are no longer available.
    unavailable: HashSet<ChannelId>,
    /// Messages from such a channel that arrived after it was unavailable (must be 0).
    leaks: u64,
    /// `presence_friends`: when each `presence.updated` for the watched user arrived, and
    /// what it said.
    presence_at: Vec<(u64, yapp_domain::Status)>,
}

struct Shared {
    base: String,
    acked: Mutex<HashMap<ChannelId, HashSet<i64>>>,
    post_ack: Mutex<Latencies>,
    posts_ok: AtomicU64,
    posts_retried: AtomicU64,
    posts_failed: AtomicU64,
    rate_limited: AtomicU64,
    ready: AtomicUsize,
    /// Users no longer posting to their private channel (`revoke`).
    revoked: Box<[std::sync::atomic::AtomicBool]>,
    /// `presence_friends`: whose status changes, as everyone else's sockets record.
    watched: Option<yapp_domain::UserId>,
    /// `presence_friends`: when the first change went out (ns; 0 before). Earlier frames
    /// (user 0 coming online as everyone connected) aren't one of the changes.
    presence_since: AtomicU64,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let base = args.server.trim_end_matches('/').to_string();
    let url = reqwest::Url::parse(&base).context("--server")?;
    let loopback = match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(d)) => d == "localhost",
        None => false,
    };
    let scheme = if args.ca.is_some() { "https" } else { "http" };
    if url.scheme() != scheme || !loopback {
        bail!("--server must be {scheme} on this computer: this tool is never for another's");
    }
    let tokens: Vec<String> = std::fs::read_to_string(&args.tokens)
        .context("reading --tokens")?
        .lines()
        .filter(|l| !l.is_empty())
        .take(args.connections)
        .map(str::to_string)
        .collect();
    if tokens.len() < args.connections {
        bail!(
            "{} tokens for {} connections",
            tokens.len(),
            args.connections
        );
    }
    if args.scenario == Scenario::Crowd {
        return crowd::run(&args, base, tokens).await;
    }
    if args.ca.is_some() {
        bail!("only the crowd scenario speaks TLS");
    }
    let http = http_client(None)?.build()?;
    if args.scenario == Scenario::Panel {
        return panel::run(&args, http, base, tokens).await;
    }

    eprintln!("setup: {} users", tokens.len());
    let users = Arc::new(setup_users(&http, &base, tokens).await?);
    let watched = match args.scenario {
        Scenario::PresenceFriends => user_ids(&http, &base, &users[..1]).await?.pop(),
        _ => None,
    };
    let shared = Arc::new(Shared {
        base: base.clone(),
        acked: Mutex::new(HashMap::new()),
        post_ack: Mutex::new(Latencies::default()),
        posts_ok: AtomicU64::new(0),
        posts_retried: AtomicU64::new(0),
        posts_failed: AtomicU64::new(0),
        rate_limited: AtomicU64::new(0),
        ready: AtomicUsize::new(0),
        revoked: (0..users.len())
            .map(|_| std::sync::atomic::AtomicBool::new(false))
            .collect(),
        watched,
        presence_since: AtomicU64::new(0),
    });

    // Connect everyone and wait for all `ready` before traffic starts.
    let (stop_tx, stop_rx) = watch::channel(false);
    let (gen_tx, gen_rx) = watch::channel(0u64);
    let states: Vec<Arc<Mutex<ClientState>>> = users
        .iter()
        .map(|u| {
            Arc::new(Mutex::new(ClientState {
                cursor: u.start.clone(),
                ..Default::default()
            }))
        })
        .collect();
    let connect_started = Instant::now();
    // As many as the server lets one address have waiting to sign in
    // (`Config::gateways_waiting_per_address`); under the accept backlog too.
    let gate = Arc::new(Semaphore::new(64));
    let mut client_tasks = Vec::new();
    for (i, st) in states.iter().enumerate() {
        client_tasks.push(tokio::spawn(client(
            base.clone(),
            users.clone(),
            i,
            st.clone(),
            shared.clone(),
            stop_rx.clone(),
            gen_rx.clone(),
            Some(gate.clone()),
        )));
    }
    wait_until(Duration::from_secs(120), || {
        shared.ready.load(Ordering::Relaxed) >= users.len()
    })
    .await?;
    let connect_all_ms = connect_started.elapsed().as_secs_f64() * 1000.0;
    eprintln!("connected: {} in {:.0} ms", users.len(), connect_all_ms);

    let mut slow = Vec::new();
    if args.scenario == Scenario::SlowConsumer {
        for u in users.iter().take(SLOW_CONSUMERS) {
            slow.push(slow_consumer(&base, u).await?);
        }
    }

    let sampler = Sampler::start(args.server_pid, args.server_pid_file.clone());
    let rate = if args.scenario == Scenario::Hot {
        HOT_RATE
    } else {
        SMALL_RATE
    };
    let traffic_started = Instant::now();
    let sender = tokio::spawn(send_loop(
        http.clone(),
        users.clone(),
        shared.clone(),
        args.scenario,
        rate,
        args.duration,
    ));

    let mut extra = serde_json::Map::new();
    // `revoke`: per revoked user, the newest seq acked in its channel before it left.
    let mut cutoffs: HashMap<usize, i64> = HashMap::new();
    let mid = args.duration / 2;
    match args.scenario {
        Scenario::ReconnectBurst => {
            tokio::time::sleep(mid).await;
            let acked_before = shared.acked.lock().await.clone();
            let t = Instant::now();
            gen_tx.send_replace(1);
            wait_until(Duration::from_secs(120), || {
                states.iter().all(|s| {
                    s.try_lock()
                        .map(|s| s.ready_generation >= 1)
                        .unwrap_or(false)
                })
            })
            .await?;
            extra.insert(
                "reconnect_all_ready_ms".into(),
                (t.elapsed().as_secs_f64() * 1000.0).into(),
            );
            let deadline = Instant::now() + Duration::from_secs(60);
            loop {
                if missing(&users, &states, &acked_before, &HashMap::new(), false)
                    .await
                    .0
                    == 0
                {
                    break;
                }
                if Instant::now() > deadline {
                    bail!("clients did not catch up within 60 s of the reconnect burst");
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            extra.insert(
                "reconnect_all_resumed_ms".into(),
                (t.elapsed().as_secs_f64() * 1000.0).into(),
            );
        }
        Scenario::Restart => {
            let cmd = args
                .restart_cmd
                .clone()
                .context("--restart-cmd is required for restart")?;
            tokio::time::sleep(mid).await;
            let t = Instant::now();
            let status = tokio::process::Command::new("sh")
                .arg("-c")
                .arg(&cmd)
                .status()
                .await?;
            if !status.success() {
                bail!("--restart-cmd exited with {status}");
            }
            extra.insert(
                "restart_cmd_ms".into(),
                (t.elapsed().as_secs_f64() * 1000.0).into(),
            );
        }
        Scenario::Revoke => {
            if users.len() < REVOKED {
                bail!("revoke needs at least {REVOKED} connections");
            }
            let ids = user_ids(&http, &base, &users[..REVOKED]).await?;
            tokio::time::sleep(mid).await;
            let acked_now = shared.acked.lock().await.clone();
            let mut leaving = Vec::new();
            for (i, id) in ids.into_iter().enumerate() {
                let ch = users[i].private;
                shared.revoked[i].store(true, Ordering::Relaxed);
                let newest = acked_now.get(&ch).and_then(|s| s.iter().max().copied());
                cutoffs.insert(i, newest.unwrap_or(0));
                states[i].lock().await.revoke_started = Some((ch, Instant::now()));
                let url = format!("{base}/v1/channels/{}/members/{id}", ch.as_uuid());
                let req = http.delete(url).bearer_auth(&users[i].token);
                leaving.push(tokio::spawn(req.send()));
            }
            for l in leaving {
                let status = l.await??.status();
                if status != reqwest::StatusCode::NO_CONTENT {
                    bail!("leaving a channel answered {status}");
                }
            }
            let told = wait_until(Duration::from_secs(10), || {
                states.iter().take(REVOKED).all(|s| {
                    s.try_lock()
                        .map(|s| s.revoke_latency.is_some())
                        .unwrap_or(false)
                })
            })
            .await;
            let (mut latency, mut closed) = (Latencies::default(), Latencies::default());
            let mut told_count = 0usize;
            for st in states.iter().take(REVOKED) {
                let st = st.lock().await;
                if let Some(d) = st.revoke_latency {
                    told_count += 1;
                    latency.record_us(d.as_micros() as u64);
                }
                if let Some(d) = st.revoke_closed {
                    closed.record_us(d.as_micros() as u64);
                }
            }
            extra.insert(
                "revoke_to_close".into(),
                serde_json::to_value(closed.summary())?,
            );
            extra.insert("revoked".into(), REVOKED.into());
            extra.insert("revoked_told".into(), told_count.into());
            extra.insert(
                "revoke_to_unavailable".into(),
                serde_json::to_value(latency.summary())?,
            );
            if told.is_err() {
                eprintln!("only {told_count} of {REVOKED} were told within 10 s");
            }
        }
        Scenario::PresenceFriends => {
            let (sent, ack) =
                presence_changes(&http, &base, &users[0].token, args.duration, &shared).await?;
            let everyone_told = |states: &[Arc<Mutex<ClientState>>]| {
                states.iter().skip(1).all(|s| {
                    s.try_lock()
                        .map(|s| matched(&sent, &s.presence_at).1 == 0)
                        .unwrap_or(false)
                })
            };
            let _ = wait_until(Duration::from_secs(10), || everyone_told(&states)).await;
            let (mut latency, mut missing, mut extra_frames) = (Latencies::default(), 0u64, 0u64);
            for st in states.iter().skip(1) {
                let st = st.lock().await;
                let (found, lost) = matched(&sent, &st.presence_at);
                missing += lost as u64;
                extra_frames += (st.presence_at.len() - found.len()) as u64;
                for us in found {
                    latency.record_us(us);
                }
            }
            extra.insert("presence_changes".into(), sent.len().into());
            extra.insert("presence_watchers".into(), (states.len() - 1).into());
            extra.insert("presence_missing".into(), missing.into());
            extra.insert("presence_extra_frames".into(), extra_frames.into());
            extra.insert("presence_ack".into(), serde_json::to_value(ack.summary())?);
            extra.insert(
                "presence_to_delivery".into(),
                serde_json::to_value(latency.summary())?,
            );
        }
        _ => {}
    }
    sender.await??;
    let traffic_s = traffic_started.elapsed().as_secs_f64();

    // Drain: wait until every acked message reached every member (or time out).
    let acked = shared.acked.lock().await.clone();
    let drain_started = Instant::now();
    let (lost, duplicates) = loop {
        let (lost, dups) = missing(&users, &states, &acked, &cutoffs, true).await;
        if lost == 0 || drain_started.elapsed() > DRAIN_TIMEOUT {
            break (lost, dups);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let resources = sampler.stop().await;
    stop_tx.send_replace(true);
    for t in client_tasks {
        let _ = tokio::time::timeout(Duration::from_secs(5), t).await;
    }

    // How each non-reading session ended: read what the server buffered for it.
    let mut slow_outcomes: BTreeMap<String, u64> = BTreeMap::new();
    for s in slow {
        *slow_outcomes.entry(s.outcome().await).or_default() += 1;
    }

    // Aggregate.
    let mut s2d = Latencies::default();
    let mut c2d = Latencies::default();
    let (mut resets, mut connects, mut redeliveries, mut leaks) = (0u64, 0u64, 0u64, 0u64);
    for st in &states {
        let mut st = st.lock().await;
        leaks += st.leaks;
        s2d.merge(std::mem::take(&mut st.send_to_delivery));
        c2d.merge(std::mem::take(&mut st.commit_to_delivery));
        resets += st.resets;
        redeliveries += st.got.redeliveries;
        connects += st.connects;
    }
    let acked_total: usize = acked.values().map(HashSet::len).sum();
    let post_ack = shared.post_ack.lock().await.summary();
    let s2d_summary = s2d.summary();
    let mut report = serde_json::json!({
        "schema": 1,
        "scenario": args.scenario,
        "server": base,
        "connections": users.len(),
        "duration_s": traffic_s,
        "target_rate_msg_s": rate,
        "connect_all_ms": connect_all_ms,
        "posts_acked": acked_total,
        "posts_ok_first_try": shared.posts_ok.load(Ordering::Relaxed),
        "posts_retried": shared.posts_retried.load(Ordering::Relaxed),
        "posts_failed": shared.posts_failed.load(Ordering::Relaxed),
        "rate_limited": shared.rate_limited.load(Ordering::Relaxed),
        "throughput_msg_s": acked_total as f64 / traffic_s,
        "deliveries": s2d.len(),
        "deliveries_per_s": s2d.len() as f64 / traffic_s,
        "lost": lost,
        "duplicates": duplicates,
        "wire_redeliveries": redeliveries,
        "channel_resets": resets,
        "revoke_leaks": leaks,
        "gateway_connects": connects,
        "post_ack": post_ack,
        "send_to_delivery": s2d_summary,
        "commit_to_delivery": c2d.summary(),
        "server_resources": resources,
        "host": host_info(),
    });
    if let Some(obj) = report.as_object_mut() {
        obj.extend(extra);
        if !slow_outcomes.is_empty() {
            obj.insert("slow_consumers".into(), SLOW_CONSUMERS.into());
            obj.insert(
                "slow_consumer_outcomes".into(),
                serde_json::to_value(&slow_outcomes)?,
            );
        }
        if let Some(path) = &args.baseline {
            let base: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
            let before = base["send_to_delivery"]["p95_ms"].as_f64();
            let after = s2d_summary.as_ref().map(|s| s.p95_ms);
            if let (Some(b), Some(a)) = (before, after) {
                obj.insert("baseline_p95_ms".into(), b.into());
                obj.insert("p95_regression_pct".into(), ((a - b) / b * 100.0).into());
                obj.insert("p95_within_20pct".into(), (a <= b * 1.2).into());
            }
        }
    }
    let text = serde_json::to_string_pretty(&report)?;
    std::fs::write(&args.out, &text)?;
    println!("{text}");
    if lost > 0 || duplicates > 0 {
        bail!("lost {lost}, duplicates {duplicates}");
    }
    if leaks > 0 {
        bail!("{leaks} messages arrived from a channel after it was unavailable");
    }
    if args.scenario == Scenario::Revoke && report["revoked_told"].as_u64() != Some(REVOKED as u64)
    {
        bail!("not every user who left was told the channel is unavailable");
    }
    if report["presence_missing"].as_u64().is_some_and(|n| n > 0) {
        bail!(
            "{} presence changes never reached a friend",
            report["presence_missing"]
        );
    }
    Ok(())
}

fn http_client(ca: Option<&std::path::Path>) -> Result<reqwest::ClientBuilder> {
    Ok(reqwest::Client::builder()
        .tls_backend_preconfigured(tls_trusting(ca)?)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .pool_max_idle_per_host(256)
        .timeout(Duration::from_secs(15)))
}

/// A TLS configuration that trusts `ca` alone, or nothing: most of this tool only speaks
/// plain HTTP to this computer, but reqwest (built with rustls and no default provider)
/// needs one.
#[allow(deprecated)] // ring's provider; see threat model T17.
fn tls_trusting(ca: Option<&std::path::Path>) -> Result<rustls::ClientConfig> {
    use rustls::pki_types::{CertificateDer, pem::PemObject};
    let mut roots = rustls::RootCertStore::empty();
    if let Some(ca) = ca {
        roots.add(CertificateDer::from_pem_file(ca).context("reading --ca")?)?;
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    Ok(rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth())
}

async fn setup_users(http: &reqwest::Client, base: &str, tokens: Vec<String>) -> Result<Vec<User>> {
    let gate = Arc::new(Semaphore::new(32));
    let mut jobs = Vec::new();
    for token in tokens {
        let (http, base, gate) = (http.clone(), base.to_string(), gate.clone());
        jobs.push(tokio::spawn(async move {
            let _p = gate.acquire_owned().await?;
            let resp: ListWorkspacesResponse = http
                .get(format!("{base}/v1/workspaces"))
                .bearer_auth(&token)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            let chans: Vec<_> = resp
                .workspaces
                .into_iter()
                .flat_map(|w| w.channels)
                .collect();
            let hot = chans
                .iter()
                .find(|c| c.name == "hot")
                .context("no hot channel (seed --profile load?)")?;
            let private = chans
                .iter()
                .find(|c| c.name.starts_with('c'))
                .context("no private channel")?;
            Ok::<_, anyhow::Error>(User {
                hot: hot.id,
                private: private.id,
                start: chans.iter().map(|c| (c.id, c.latest_seq)).collect(),
                token,
            })
        }));
    }
    let mut users = Vec::with_capacity(jobs.len());
    for j in jobs {
        users.push(j.await??);
    }
    Ok(users)
}

/// The account ids of `users`, in order.
async fn user_ids(
    http: &reqwest::Client,
    base: &str,
    users: &[User],
) -> Result<Vec<yapp_domain::UserId>> {
    let mut ids = Vec::with_capacity(users.len());
    for u in users {
        let account: yapp_protocol::http::AccountDto = http
            .get(format!("{base}/v1/account"))
            .bearer_auth(&u.token)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        ids.push(account.user.id);
    }
    Ok(ids)
}

fn gateway_url(base: &str) -> String {
    format!("{}/v1/gateway", base.replacen("http://", "ws://", 1))
}

fn ws_config() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME_BYTES))
        .max_frame_size(Some(MAX_FRAME_BYTES))
}

/// One gateway connection, reconnecting with backoff, resuming from its cursors.
#[allow(clippy::too_many_arguments)]
async fn client(
    base: String,
    users: Arc<Vec<User>>,
    idx: usize,
    state: Arc<Mutex<ClientState>>,
    shared: Arc<Shared>,
    mut stop: watch::Receiver<bool>,
    mut generation: watch::Receiver<u64>,
    setup_gate: Option<Arc<Semaphore>>,
) {
    let user = &users[idx];
    let mut backoff = BACKOFF_MIN;
    let mut first = true;
    let mut gate = setup_gate;
    loop {
        if *stop.borrow() {
            return;
        }
        let mut permit = match &gate {
            Some(g) => g.clone().acquire_owned().await.ok(),
            None => None,
        };
        let conn = tokio_tungstenite::connect_async_with_config(
            gateway_url(&base),
            Some(ws_config()),
            false,
        )
        .await;
        let Ok((mut ws, _)) = conn else {
            drop(permit);
            let jitter = fastrand::u64(0..=backoff.as_millis() as u64);
            tokio::time::sleep(Duration::from_millis(jitter)).await;
            backoff = (backoff * 2).min(BACKOFF_MAX);
            continue;
        };
        let resume = state.lock().await.cursor.clone();
        let hello = ClientFrame::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            token: user.token.clone(),
            features: app_features().into_iter().map(str::to_owned).collect(),
            resume,
            revisions: Default::default(),
        });
        let Ok(text) = serde_json::to_string(&hello) else {
            return;
        };
        if ws.send(WsMessage::Text(text.into())).await.is_err() {
            continue;
        }
        state.lock().await.connects += 1;
        let my_gen = *generation.borrow_and_update();
        let mut reconnect_now = false;
        loop {
            tokio::select! {
                _ = stop.changed() => {
                    let _ = ws.close(None).await;
                    return;
                }
                _ = generation.changed() => {
                    // Reconnect burst: drop the socket without a close handshake.
                    reconnect_now = true;
                    break;
                }
                frame = ws.next() => {
                    let Some(Ok(frame)) = frame else { break };
                    let WsMessage::Text(text) = frame else { continue };
                    match ServerFrame::decode(&text) {
                        Ok(Some(ServerFrame::Ready(_))) => {
                            backoff = BACKOFF_MIN;
                            let mut st = state.lock().await;
                            st.ready_generation = my_gen;
                            drop(st);
                            drop(permit.take()); // setup pacing ends at `ready`
                            if first {
                                first = false;
                                shared.ready.fetch_add(1, Ordering::Relaxed);
                                gate = None; // setup pacing only
                            }
                        }
                        Ok(Some(ServerFrame::MessageCreated { message })) => {
                            on_message(&state, message).await;
                        }
                        Ok(Some(ServerFrame::ChannelReset { .. })) => state.lock().await.resets += 1,
                        Ok(Some(ServerFrame::PresenceUpdated(e))) if Some(e.user_id) == shared.watched => {
                            let (now, since) = (now_ns(), shared.presence_since.load(Ordering::Relaxed));
                            if since > 0 && now >= since {
                                state.lock().await.presence_at.push((now, e.status));
                            }
                        }
                        Ok(Some(ServerFrame::ChannelUnavailable { channel_id })) => {
                            let mut st = state.lock().await;
                            st.unavailable.insert(channel_id);
                            if let Some((ch, at)) = st.revoke_started
                                && ch == channel_id
                                && st.revoke_latency.is_none()
                            {
                                st.revoke_latency = Some(at.elapsed());
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        drop(permit);
        drop(ws);
        {
            let mut st = state.lock().await;
            if let Some((_, at)) = st.revoke_started
                && st.revoke_closed.is_none()
            {
                st.revoke_closed = Some(at.elapsed());
            }
        }
        if !reconnect_now {
            let jitter = fastrand::u64(0..=backoff.as_millis() as u64);
            tokio::time::sleep(Duration::from_millis(jitter)).await;
            backoff = (backoff * 2).min(BACKOFF_MAX);
        }
    }
}

async fn on_message(state: &Mutex<ClientState>, m: MessageDto) {
    let now = now_ns();
    // Channel messages all have a seq; only apps speaking threads get replies without.
    let Some(seq) = m.seq.map(|s| s.get()) else {
        return;
    };
    let mut st = state.lock().await;
    if st.unavailable.contains(&m.channel_id) {
        st.leaks += 1;
        return;
    }
    if !st.got.record(m.channel_id, seq, parse_field(&m.body, "n=")) {
        return;
    }
    // Advance the contiguous cursor (resume point) through everything received.
    let from = st.cursor.get(&m.channel_id).map_or(0, |s| s.get());
    let cur = st.got.contiguous(m.channel_id, from);
    if let Ok(s) = Seq::try_from(cur) {
        st.cursor.insert(m.channel_id, s);
    }
    if let Some(t) = parse_field(&m.body, "t=") {
        st.send_to_delivery.record_us(now.saturating_sub(t) / 1000);
    }
    let created = m.created_at.unix_timestamp_nanos();
    if created > 0 {
        st.commit_to_delivery
            .record_us(now.saturating_sub(created as u64) / 1000);
    }
}

/// `n=` (nonce) or `t=` (send time, unix ns) from a `load n=… t=…` body.
fn parse_field(body: &str, key: &str) -> Option<u64> {
    body.strip_prefix("load ")?
        .split_whitespace()
        .find_map(|kv| kv.strip_prefix(key))?
        .parse()
        .ok()
}

/// Missing deliveries over every client and its channels for `acked`, and the number
/// of distinct sends seen stored under two seqs (double commits). A user in `cutoffs`
/// left its private channel: only what was acked there before it left must arrive.
async fn missing(
    users: &[User],
    states: &[Arc<Mutex<ClientState>>],
    acked: &HashMap<ChannelId, HashSet<i64>>,
    cutoffs: &HashMap<usize, i64>,
    count_dups: bool,
) -> (u64, u64) {
    let mut lost = 0u64;
    let mut doubles: HashSet<(ChannelId, u64)> = HashSet::new();
    for (i, (u, st)) in users.iter().zip(states).enumerate() {
        let st = st.lock().await;
        for ch in [u.private, u.hot] {
            let Some(want) = acked.get(&ch) else { continue };
            match cutoffs.get(&i).filter(|_| ch == u.private) {
                Some(&cut) => {
                    let before: HashSet<i64> = want.iter().copied().filter(|&s| s <= cut).collect();
                    lost += st.got.missing(ch, &before);
                }
                None => lost += st.got.missing(ch, want),
            }
        }
        if count_dups {
            doubles.extend(st.got.double_commits.iter().copied());
        }
    }
    (lost, doubles.len() as u64)
}

async fn send_loop(
    http: reqwest::Client,
    users: Arc<Vec<User>>,
    shared: Arc<Shared>,
    scenario: Scenario,
    rate: f64,
    duration: Duration,
) -> Result<()> {
    let start = Instant::now();
    let period = Duration::from_secs_f64(1.0 / rate);
    let mut tick = tokio::time::interval(period);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Burst);
    let mut posts = Vec::new();
    let mut nonce = 0u64;
    while start.elapsed() < duration {
        tick.tick().await;
        nonce += 1;
        // `revoke`: those who left their private channel stop posting there.
        let mut u = fastrand::usize(..users.len());
        while shared.revoked[u].load(Ordering::Relaxed) {
            u = fastrand::usize(..users.len());
        }
        let channel = if scenario == Scenario::Hot {
            users[u].hot
        } else {
            users[u].private
        };
        posts.push(tokio::spawn(post(
            http.clone(),
            users.clone(),
            u,
            channel,
            nonce,
            shared.clone(),
        )));
    }
    for p in posts {
        p.await?;
    }
    Ok(())
}

/// `presence_friends`: each change (sent at, the status it set) paired with the first
/// frame at or after it saying that status, in order: the delays (µs) of those found,
/// and how many weren't. Frames between them (the watched user's device going idle and
/// active on its own) are left over.
fn matched(
    sent: &[(u64, yapp_domain::Status)],
    got: &[(u64, yapp_domain::Status)],
) -> (Vec<u64>, usize) {
    let (mut found, mut lost, mut next) = (Vec::new(), 0, 0);
    for (at, status) in sent {
        match got[next..].iter().position(|(t, s)| t >= at && s == status) {
            Some(i) => {
                found.push((got[next + i].0 - at) / 1000);
                next += i + 1;
            }
            None => lost += 1,
        }
    }
    (found, lost)
}

/// `presence_friends`: change `token`'s status every [`PRESENCE_EVERY`] for `duration`,
/// online and do-not-disturb by turns. Returns each change (when it was sent, in ns,
/// and the status it set) and how long each took to be acked.
async fn presence_changes(
    http: &reqwest::Client,
    base: &str,
    token: &str,
    duration: Duration,
    shared: &Shared,
) -> Result<(Vec<(u64, yapp_domain::Status)>, Latencies)> {
    let start = Instant::now();
    let mut tick = tokio::time::interval(PRESENCE_EVERY);
    let (mut sent, mut ack) = (Vec::new(), Latencies::default());
    while start.elapsed() < duration {
        tick.tick().await;
        let (presence, status) = if sent.len() % 2 == 0 {
            ("do_not_disturb", yapp_domain::Status::DoNotDisturb)
        } else {
            ("online", yapp_domain::Status::Online)
        };
        let (at, t) = (now_ns(), Instant::now());
        if sent.is_empty() {
            shared.presence_since.store(at, Ordering::Relaxed);
        }
        http.put(format!("{base}/v1/account/presence"))
            .bearer_auth(token)
            .json(&serde_json::json!({ "presence": presence }))
            .send()
            .await?
            .error_for_status()?;
        ack.record_us(t.elapsed().as_micros() as u64);
        sent.push((at, status));
    }
    Ok((sent, ack))
}

/// Post until acked, retrying network errors and 5xx with the same client message id
/// (an outbox's behaviour); honour 429 Retry-After.
async fn post(
    http: reqwest::Client,
    users: Arc<Vec<User>>,
    u: usize,
    channel: ChannelId,
    nonce: u64,
    shared: Arc<Shared>,
) {
    let req = PostMessageRequest {
        client_message_id: ClientMessageId::from_uuid(Uuid::new_v4()),
        body: format!("load n={nonce} t={}", now_ns()),
        attachment_ids: Vec::new(),
        reply_to: None,
        gif: None,
        thread_root: None,
        thread_read_seq: None,
        also_in_channel: false,
        poll: None,
        silent: false,
        way: None,
        model: None,
        effort: None,
    };
    let url = format!("{}/v1/channels/{}/messages", shared.base, channel.as_uuid());
    let started = Instant::now();
    let mut attempt = 0u32;
    loop {
        attempt += 1;
        let t = Instant::now();
        let resp = http
            .post(&url)
            .bearer_auth(&users[u].token)
            .json(&req)
            .send()
            .await;
        match resp {
            Ok(r) if r.status().is_success() => {
                if let Ok(m) = r.json::<MessageDto>().await
                    && let Some(seq) = m.seq
                {
                    shared
                        .acked
                        .lock()
                        .await
                        .entry(channel)
                        .or_default()
                        .insert(seq.get());
                    if attempt == 1 {
                        shared.posts_ok.fetch_add(1, Ordering::Relaxed);
                        shared
                            .post_ack
                            .lock()
                            .await
                            .record_us(t.elapsed().as_micros() as u64);
                    } else {
                        shared.posts_retried.fetch_add(1, Ordering::Relaxed);
                    }
                    return;
                }
            }
            Ok(r) if r.status().as_u16() == 429 => {
                shared.rate_limited.fetch_add(1, Ordering::Relaxed);
                let wait = r
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok()?.parse::<u64>().ok())
                    .unwrap_or(1);
                tokio::time::sleep(Duration::from_secs(wait.min(10))).await;
                continue;
            }
            Ok(r) if r.status().is_client_error() => {
                shared.posts_failed.fetch_add(1, Ordering::Relaxed);
                return;
            }
            _ => {}
        }
        if started.elapsed() > POST_GIVE_UP {
            shared.posts_failed.fetch_add(1, Ordering::Relaxed);
            return;
        }
        tokio::time::sleep(Duration::from_millis(100 + fastrand::u64(0..200))).await;
    }
}

/// A session that says hello and then never reads its socket.
struct SlowConsumer {
    ws: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
}

async fn slow_consumer(base: &str, u: &User) -> Result<SlowConsumer> {
    let (mut ws, _) =
        tokio_tungstenite::connect_async_with_config(gateway_url(base), Some(ws_config()), false)
            .await?;
    let hello = ClientFrame::Hello(Hello {
        protocol: PROTOCOL_VERSION,
        token: u.token.clone(),
        features: app_features().into_iter().map(str::to_owned).collect(),
        resume: u.start.clone(),
        revisions: Default::default(),
    });
    ws.send(WsMessage::Text(serde_json::to_string(&hello)?.into()))
        .await?;
    Ok(SlowConsumer { ws })
}

impl SlowConsumer {
    /// Drain what the server buffered and say how the session ended, e.g.
    /// `"open"`, `"close 1000"`, `"resync_required, close 4003"` (queue overflow) or
    /// `"eof"`. The server also closes sessions that answer no ping for its idle timeout,
    /// and a client that never reads never answers a ping.
    async fn outcome(mut self) -> String {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut resync = false;
        let prefix = |resync: bool| if resync { "resync_required, " } else { "" };
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match tokio::time::timeout(left, self.ws.next()).await {
                Err(_) => return format!("{}open", prefix(resync)),
                Ok(None) | Ok(Some(Err(_))) => return format!("{}eof", prefix(resync)),
                Ok(Some(Ok(WsMessage::Close(frame)))) => {
                    let code = frame.map_or(1005, |f| u16::from(f.code));
                    return format!("{}close {code}", prefix(resync));
                }
                Ok(Some(Ok(WsMessage::Text(t)))) => {
                    if matches!(
                        ServerFrame::decode(&t),
                        Ok(Some(ServerFrame::ResyncRequired { .. }))
                    ) {
                        resync = true;
                    }
                }
                Ok(Some(Ok(_))) => {}
            }
        }
    }
}

#[derive(Serialize)]
struct Resources {
    samples: usize,
    rss_mb_max: f64,
    rss_mb_last: f64,
    cpu_pct_mean: f64,
    cpu_pct_max: f64,
}

struct Sampler {
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<Option<Resources>>,
}

impl Sampler {
    fn start(pid: Option<u32>, pid_file: Option<PathBuf>) -> Sampler {
        let (stop, mut rx) = watch::channel(false);
        let task = tokio::spawn(async move {
            let read_pid = || -> Option<u32> {
                match &pid_file {
                    Some(f) => std::fs::read_to_string(f).ok()?.trim().parse().ok(),
                    None => pid,
                }
            };
            read_pid()?;
            let mut sys = sysinfo::System::new().ok()?;
            let mut last: Option<(u32, u64, Instant)> = None;
            let (mut rss, mut cpu) = (Vec::new(), Vec::new());
            loop {
                if let Some(p) = read_pid() {
                    let spid = sysinfo::Pid::from_u32(p);
                    sys.refresh_processes_specifics(
                        sysinfo::ProcessesToUpdate::Some(&[spid]),
                        true,
                        sysinfo::ProcessRefreshKind::nothing()
                            .with_memory()
                            .with_cpu(),
                    );
                    if let Some(proc_) = sys.process(spid) {
                        let now = Instant::now();
                        let cpu_ms = proc_.accumulated_cpu_time();
                        rss.push(proc_.memory() as f64 / 1_048_576.0);
                        if let Some((lp, lc, lt)) = last
                            && lp == p
                        {
                            let wall = now.duration_since(lt).as_secs_f64() * 1000.0;
                            if wall > 0.0 {
                                cpu.push(cpu_ms.saturating_sub(lc) as f64 / wall * 100.0);
                            }
                        }
                        last = Some((p, cpu_ms, now));
                    }
                }
                tokio::select! {
                    _ = rx.changed() => break,
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                }
            }
            let max = |v: &[f64]| v.iter().cloned().fold(0.0, f64::max);
            Some(Resources {
                samples: rss.len(),
                rss_mb_max: max(&rss),
                rss_mb_last: rss.last().copied().unwrap_or(0.0),
                cpu_pct_mean: if cpu.is_empty() {
                    0.0
                } else {
                    cpu.iter().sum::<f64>() / cpu.len() as f64
                },
                cpu_pct_max: max(&cpu),
            })
        });
        Sampler { stop, task }
    }

    async fn stop(self) -> Option<Resources> {
        self.stop.send_replace(true);
        self.task.await.ok().flatten()
    }
}

fn host_info() -> serde_json::Value {
    serde_json::json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "cpus": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0),
    })
}

async fn wait_until(limit: Duration, mut f: impl FnMut() -> bool) -> Result<()> {
    let deadline = Instant::now() + limit;
    while !f() {
        if Instant::now() > deadline {
            bail!("timed out after {limit:?}");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Ok(())
}
