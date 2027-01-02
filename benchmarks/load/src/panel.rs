//! `panel`: everyone has the same panel open while its bot changes the page every 3 seconds.
//!
//! The first seeded user, who owns the workspace, registers an app with a panel, installs it
//! and shows the panel in `hot`. Everyone then does what the app does: fetches the page,
//! which tells the server that they look; on `panel.changed` waits a random 0 to 700 ms and
//! fetches it again; and asks again every minute. Measured, all on one clock:
//!
//! - `put_ack`: the bot sends a page → it's answered;
//! - `sent_to_told`: the bot sends a page → `panel.changed` on each reader's socket;
//! - `fetch`: a reader asks for the page → they have all of it;
//! - `sent_to_shown`: the bot sends a page → each reader has it, their random wait included.
//!
//! At the end everyone must have the last page (`behind` must be 0).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use futures_util::{SinkExt, StreamExt};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use yapp_domain::{ChannelId, WorkspaceId};
use yapp_load::stats::Latencies;
use yapp_protocol::apps::{InstallAppResponse, RegisterAppResponse};
use yapp_protocol::gateway::{ClientFrame, Hello, ServerFrame};
use yapp_protocol::http::ListWorkspacesResponse;
use yapp_protocol::panels::SetPanelResponse;
use yapp_protocol::version::{PANELS, PROTOCOL_VERSION, app_features};

use super::{Args, Sampler, gateway_url, host_info, ws_config};

const CHANGES_EVERY: Duration = Duration::from_secs(3);
/// What the app waits before it fetches, at most.
const SPREAD_MS: u64 = 700;
const ASKS_AGAIN: Duration = Duration::from_secs(60);
/// The page: so many blocks of so many rows, and how long a row's note is, so that it comes
/// to just under the 24 KB a page may be.
const BLOCKS: usize = 3;
const ROWS: usize = 48;
const NOTE: usize = 40;

const MANIFEST: &str = r#"
manifest = 1
id = "load00000.board"
name = "Board"
version = "1.0.0"
host_api = "^1.1"
scopes = ["widgets"]
[[widgets]]
id = "board"
slot = "channel.panel"
title = "Board"
"#;

/// Of the first seeded user (`seed --profile load`).
const OWNERS_PASSWORD: &str = "password-load00000-dev";

/// Someone who calls the API with a token.
#[derive(Clone)]
struct Caller {
    http: reqwest::Client,
    base: String,
    token: String,
}

impl Caller {
    async fn ask(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<reqwest::Response> {
        let mut ask = (self.http.request(method, format!("{}{path}", self.base)))
            .bearer_auth(&self.token)
            .header("yapp-features", PANELS);
        if let Some(body) = body {
            ask = ask.json(&body);
        }
        Ok(ask.send().await?)
    }

    async fn done(&self, method: Method, path: &str, body: Value) -> Result<reqwest::Response> {
        let answer = self.ask(method, path, Some(body)).await?;
        let status = answer.status();
        if !status.is_success() {
            bail!("{path}: {status} {}", answer.text().await?);
        }
        Ok(answer)
    }

    /// The workspace and its channel `hot`.
    async fn hot(&self) -> Result<(WorkspaceId, ChannelId)> {
        let answer = self.ask(Method::GET, "/v1/workspaces", None).await?;
        let all: ListWorkspacesResponse = answer.error_for_status()?.json().await?;
        (all.workspaces.iter())
            .find_map(|w| {
                let hot = w.channels.iter().find(|c| c.name == "hot")?;
                Some((w.id, hot.id))
            })
            .context("no hot channel (seed --profile load?)")
    }
}

/// The app's bot, and where its panel is for a bot and for a person.
struct Panel {
    bot: Caller,
    for_bot: String,
    for_people: String,
}

/// Register the app as `owner`, install it and show its panel in `hot`.
async fn set_up(owner: &Caller) -> Result<Panel> {
    let (workspace, hot) = owner.hot().await?;
    let register = json!({ "manifest": MANIFEST });
    let app: RegisterAppResponse = owner
        .done(Method::POST, "/v1/apps", register)
        .await?
        .json()
        .await?;
    let install = json!({ "app_id": app.app.id, "version": "1.0.0", "scopes": ["widgets"], "proof": { "password": OWNERS_PASSWORD } });
    let path = format!("/v1/workspaces/{workspace}/apps");
    let installed: InstallAppResponse = owner
        .done(Method::POST, &path, install)
        .await?
        .json()
        .await?;
    let id = installed.installation.id;
    let panels = format!("/v1/channels/{hot}/panels");
    let add = json!({ "installation_id": id, "panel_id": "board", "state": "shown" });
    owner.done(Method::POST, &panels, add).await?;
    Ok(Panel {
        bot: Caller {
            token: installed.token,
            ..owner.clone()
        },
        for_bot: format!("/v1/bot/channels/{hot}/panels/board"),
        for_people: format!("{panels}/{id}/board"),
    })
}

/// A page of nearly 24 KB, another one each `turn`.
fn page(turn: usize) -> Value {
    let row = |n: usize| {
        json!({ "id": format!("r{n:03}"), "lead": (n + 1).to_string(),
            "title": format!("Player number {n:03}"), "note": "ø".repeat(NOTE),
            "value": format!("{:05}", (n * 37 + turn * 11) % 100_000) })
    };
    let block = |b: usize| {
        let rows: Vec<Value> = (b * ROWS..(b + 1) * ROWS).map(row).collect();
        json!({ "type": "rows", "rows": rows })
    };
    let blocks: Vec<Value> = (0..BLOCKS).map(block).collect();
    json!({ "content": blocks })
}

/// What one reader saw.
#[derive(Default)]
struct Seen {
    /// Each `rev` they were told of, and when.
    told: Vec<(u64, Instant)>,
    /// Each `rev` they had, and since when.
    had: Vec<(u64, Instant)>,
    fetches: Latencies,
    bytes: u64,
    /// Their connection ended before they were asked to stop.
    dropped: bool,
}

struct Reader {
    caller: Caller,
    path: String,
    seen: Seen,
}

impl Reader {
    async fn fetch(&mut self) -> Result<()> {
        let has = self.seen.had.last().map(|(rev, _)| *rev);
        let path = match has {
            Some(rev) => format!("{}?rev={rev}", self.path),
            None => self.path.clone(),
        };
        let asked = Instant::now();
        let answer = self.caller.ask(Method::GET, &path, None).await?;
        let body = answer.error_for_status()?.bytes().await?;
        let now = Instant::now();
        (self.seen.fetches).record_us((now - asked).as_micros() as u64);
        self.seen.bytes += body.len() as u64;
        let answer: Value = serde_json::from_slice(&body)?;
        let rev = answer["rev"].as_u64().context("no rev")?;
        if has != Some(rev) {
            self.seen.had.push((rev, now));
        }
        Ok(())
    }

    /// Look at the panel until `stop`, as the app does. `ready` hears once they do.
    async fn look(
        mut self,
        ready: tokio::sync::mpsc::UnboundedSender<()>,
        mut stop: watch::Receiver<bool>,
    ) -> Result<Seen> {
        let url = gateway_url(&self.caller.base);
        let (mut ws, _) =
            tokio_tungstenite::connect_async_with_config(url, Some(ws_config()), false).await?;
        let features = app_features().into_iter().chain([PANELS]);
        let hello = ClientFrame::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            token: self.caller.token.clone(),
            features: features.map(str::to_owned).collect(),
            resume: BTreeMap::new(),
            revisions: Default::default(),
        });
        ws.send(WsMessage::Text(serde_json::to_string(&hello)?.into()))
            .await?;
        // When to fetch next: every minute, or a moment after a new page was told.
        let mut next: Option<tokio::time::Instant> = None;
        let never = tokio::time::Instant::now() + Duration::from_secs(86_400);
        loop {
            tokio::select! {
                _ = stop.changed() => break,
                () = tokio::time::sleep_until(next.unwrap_or(never)) => {
                    self.fetch().await?;
                    next = Some(tokio::time::Instant::now() + ASKS_AGAIN);
                }
                frame = ws.next() => {
                    let Some(Ok(frame)) = frame else {
                        self.seen.dropped = true;
                        break;
                    };
                    let WsMessage::Text(text) = frame else { continue };
                    match ServerFrame::decode(&text) {
                        Ok(Some(ServerFrame::Ready(_))) => {
                            self.fetch().await?;
                            next = Some(tokio::time::Instant::now() + ASKS_AGAIN);
                            let _ = ready.send(());
                        }
                        Ok(Some(ServerFrame::PanelChanged { rev, .. })) => {
                            self.seen.told.push((rev, Instant::now()));
                            let wait = Duration::from_millis(fastrand::u64(0..=SPREAD_MS));
                            let soon = tokio::time::Instant::now() + wait;
                            next = Some(next.map_or(soon, |at| at.min(soon)));
                        }
                        _ => {}
                    }
                }
            }
        }
        let _ = ws.close(None).await;
        Ok(self.seen)
    }
}

/// A page the server took: its `rev`, and when it was sent.
struct Sent {
    rev: u64,
    at: Instant,
}

pub async fn run(
    args: &Args,
    http: reqwest::Client,
    base: String,
    tokens: Vec<String>,
) -> Result<()> {
    let caller = |token: String| Caller {
        http: http.clone(),
        base: base.clone(),
        token,
    };
    let owner = tokens.first().cloned().context("no tokens")?;
    let panel = set_up(&caller(owner)).await?;
    let first = panel.bot.done(Method::PUT, &panel.for_bot, page(0)).await?;
    drop(first);

    let (stop, stopped) = watch::channel(false);
    let (ready, mut looking) = tokio::sync::mpsc::unbounded_channel();
    let gate = Arc::new(tokio::sync::Semaphore::new(64));
    let readers: Vec<_> = (tokens.into_iter())
        .map(|token| {
            let reader = Reader {
                caller: caller(token),
                path: panel.for_people.clone(),
                seen: Seen::default(),
            };
            let (gate, ready, stopped) = (gate.clone(), ready.clone(), stopped.clone());
            tokio::spawn(async move {
                // As many at once as the server lets one address have waiting to sign in.
                let turn = gate.acquire_owned().await?;
                let (mine, mut heard) = tokio::sync::mpsc::unbounded_channel();
                let looks = reader.look(mine, stopped);
                tokio::pin!(looks);
                tokio::select! {
                    seen = &mut looks => return seen,
                    _ = heard.recv() => {}
                }
                drop(turn);
                let _ = ready.send(());
                looks.await
            })
        })
        .collect();
    let count = readers.len();
    for n in 0..count {
        tokio::time::timeout(Duration::from_secs(60), looking.recv())
            .await
            .with_context(|| format!("{n} of {count} readers look after a minute"))?;
    }
    eprintln!("{count} readers look");
    tokio::time::sleep(CHANGES_EVERY).await;

    let sampler = Sampler::start(args.server_pid, args.server_pid_file.clone());
    let started = Instant::now();
    let (mut sent, mut put_ack, mut refused) = (Vec::new(), Latencies::default(), 0u64);
    let mut ticks = tokio::time::interval(CHANGES_EVERY);
    let mut page_bytes = 0;
    while started.elapsed() < args.duration {
        ticks.tick().await;
        let body = page(sent.len() + refused as usize + 1);
        page_bytes = body["content"].to_string().len();
        let at = Instant::now();
        let answer = (panel.bot)
            .ask(Method::PUT, &panel.for_bot, Some(body))
            .await?;
        if answer.status() == StatusCode::TOO_MANY_REQUESTS {
            refused += 1;
            continue;
        }
        let answer: SetPanelResponse = answer.error_for_status()?.json().await?;
        put_ack.record_us(at.elapsed().as_micros() as u64);
        sent.push(Sent {
            rev: answer.rev,
            at,
        });
    }
    // The last one is told and fetched like the others.
    tokio::time::sleep(CHANGES_EVERY + Duration::from_secs(1)).await;
    let ran_s = started.elapsed().as_secs_f64();
    let resources = sampler.stop().await;
    stop.send_replace(true);

    let last = sent.last().context("no page was taken")?.rev;
    let (mut told, mut shown, mut fetches) = (
        Latencies::default(),
        Latencies::default(),
        Latencies::default(),
    );
    let (mut bytes, mut behind, mut dropped, mut frames) = (0u64, 0u64, 0u64, 0usize);
    for reader in readers {
        let seen = reader.await??;
        for page in &sent {
            let since = |all: &[(u64, Instant)]| {
                let first = all.iter().find(|(rev, _)| *rev >= page.rev);
                first.map(|(_, at)| at.saturating_duration_since(page.at).as_micros() as u64)
            };
            if let Some(us) = since(&seen.told) {
                told.record_us(us);
            }
            if let Some(us) = since(&seen.had) {
                shown.record_us(us);
            }
        }
        frames += seen.told.len();
        fetches.merge(seen.fetches);
        bytes += seen.bytes;
        behind += u64::from(seen.had.last().is_none_or(|(rev, _)| *rev < last));
        dropped += u64::from(seen.dropped);
    }
    let report = json!({
        "schema": 1,
        "scenario": args.scenario,
        "server": base,
        "readers": count,
        "duration_s": ran_s,
        "page_bytes": page_bytes,
        "changes": sent.len(),
        "changes_refused": refused,
        "told_frames": frames,
        "fetches": fetches.len(),
        "fetched_mb": bytes as f64 / 1_000_000.0,
        "fetched_mb_per_s": bytes as f64 / 1_000_000.0 / ran_s,
        "behind": behind,
        "dropped": dropped,
        "put_ack": put_ack.summary(),
        "sent_to_told": told.summary(),
        "fetch": fetches.summary(),
        "sent_to_shown": shown.summary(),
        "server_resources": resources,
        "host": host_info(),
    });
    let text = serde_json::to_string_pretty(&report)?;
    std::fs::write(&args.out, &text)?;
    println!("{text}");
    if behind > 0 || dropped > 0 {
        bail!("{behind} readers without the last page, {dropped} dropped");
    }
    Ok(())
}
