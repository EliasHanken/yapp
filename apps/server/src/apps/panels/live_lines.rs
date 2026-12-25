//! Lines that come live (`lines.live.v1`, docs/plans/2026-12-25-lines-and-charts.md, section 3):
//! who looks at a live sheet of a panel's page, what its bot sends for it, and who hears it.
//!
//! - **Never stored**: a page is, and in backups too, so live lines are never on one. The newest
//!   are held in memory while somebody looks ([`super::watched`]), and nothing of them is logged.
//! - **Who may look**: who sees the page and may manage channels, or everyone who sees it once
//!   someone who may manage channels opened them ([`open`]): never the bot, or its manifest. It's
//!   asked for all of them at once: with every line, before it's passed on, and whenever
//!   something changed ([`recheck`], [`look_again`]).
//! - **Those who look see each other**; the panel's other readers and the bot don't.
//! - **The bot hears** that somebody looks, or nobody any more, on its gateway connection
//!   ([`crate::apps::gateway`]).
//! - **Nobody's chat suffers**: a line is left out for a device that's behind
//!   ([`Hub::publish_if_room`](crate::hub::Hub::publish_if_room)), which asks for it later.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use serde::Deserialize;
use sqlx::PgConnection;
use uuid::Uuid;
use yapp_app_content::page;
use yapp_app_content::text;
use yapp_app_manifest::{Scope, is_name};
use yapp_domain::{ChannelId, InstallationId, SessionId, UserId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::AuditAction;
use yapp_protocol::live_lines::{LinesAnswer, LinesPart, OpenLinesRequest};
use yapp_protocol::panels::PanelDto;

use super::lookers::Place;
use super::telling::tell;
use super::watched::{Device, SheetAt};
use super::{Placed, turn};
use crate::app::AppState;
use crate::apps::api::{count, require};
use crate::apps::bot::BotPrincipal;
use crate::apps::limits::Use;
use crate::authz::readable_predicate;
use crate::error::AppError;
use crate::hub::Audience;
use crate::standing;

/// How often those who stopped asking are looked for.
const SWEEP_EVERY: Duration = Duration::from_secs(5);

/// The live sheet `sheet` of a panel.
fn sheet_at(place: Place, sheet: &str) -> Result<SheetAt, AppError> {
    // Whatever a path says: the database takes no NUL.
    if !is_name(&place.panel) || text::custom(sheet).is_err() {
        return Err(AppError::NotFound);
    }
    let sheet = sheet.to_owned();
    Ok(SheetAt { place, sheet })
}

// ---- People ----

/// The lines an app has: up to number `after` of `run`.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Has {
    run: Option<u64>,
    #[serde(default)]
    after: u64,
}

/// `GET …/panels/{installation}/{panel_id}/lines/{sheet}`: `person` looks at it on `device` for
/// a while, and gets what's held after what they have.
pub async fn look(
    state: &AppState,
    (person, device): Device,
    place: Place,
    sheet: &str,
    has: Has,
) -> Result<LinesAnswer, AppError> {
    let at = sheet_at(place, sheet)?;
    let asked = [(person, at.clone())];
    let mut conn = state.pool.acquire().await?;
    let [(_, sight)] = each_sees(&mut conn, asked).await?[..] else {
        return Err(AppError::NotFound);
    };
    drop(conn);
    match sight {
        Sight::NoSheet => return Err(AppError::NotFound),
        Sight::Closed => {
            end(state, &at, &HashSet::from([person]));
            return Ok(LinesAnswer::NotForYou);
        }
        Sight::Open => {}
    }
    if !watching(state, &at).contains(&person) {
        // Each time someone comes the others hear it, and maybe the bot.
        state.limit_change(person)?;
    }
    let Ok(new) = state.watched.look(&at, (person, device), Instant::now()) else {
        return Ok(LinesAnswer::Full);
    };
    if new {
        // What changed while they came in was told to those who looked already: once more, now
        // that they're among them.
        if let Err(e) = hold_to(state, |one| *one == at).await {
            end(state, &at, &HashSet::from([person]));
            return Err(e);
        }
        came_or_went(state, &at);
    }
    let watching = watching(state, &at);
    if !watching.contains(&person) {
        return Ok(LinesAnswer::NotForYou);
    }
    let (run, parts) = (state.watched)
        .held(&at, has.run, has.after)
        .ok_or(AppError::NotFound)?;
    Ok(LinesAnswer::Live {
        run,
        parts,
        watching,
    })
}

/// `DELETE` there: they turned away on `device`.
pub fn leave(state: &AppState, device: SessionId, place: Place, sheet: &str) {
    if let Ok(at) = sheet_at(place, sheet)
        && state.watched.leave(&at, device, Instant::now())
    {
        came_or_went(state, &at);
    }
}

/// `PUT …/panels/{installation}/{panel_id}/lines`: `actor` opens the panel's live lines to
/// everyone who reads the channel, or closes them. Whoever may not look any more is out when
/// this returns.
pub async fn open_lines(
    state: &AppState,
    actor: UserId,
    place: Place,
    OpenLinesRequest { everyone }: OpenLinesRequest,
) -> Result<PanelDto, AppError> {
    let mut tx = state.pool.begin().await?;
    turn(&mut tx, actor, place.channel).await?;
    let placed = Placed::one(&mut tx, place.channel, place.installation, &place.panel).await?;
    let mut placed = placed.ok_or(AppError::NotFound)?;
    if placed.lines_for_everyone == everyone {
        return Ok(placed.dto());
    }
    sqlx::query(
        "UPDATE app_panels SET lines_for_everyone = $4 \
         WHERE channel_id = $1 AND installation_id = $2 AND panel_id = $3",
    )
    .bind(place.channel.as_uuid())
    .bind(place.installation.as_uuid())
    .bind(&place.panel)
    .bind(everyone)
    .execute(&mut *tx)
    .await?;
    placed.lines_for_everyone = everyone;
    let action = match everyone {
        true => AuditAction::PanelLinesOpened,
        false => AuditAction::PanelLinesClosed,
    };
    placed.record(&mut tx, actor, action).await?;
    tx.commit().await?;
    hold_or_end(state, |at| at.place == place).await;
    // It's in the panel's entry of everyone's list.
    let why = placed.why.take();
    tell(state, std::slice::from_ref(&placed));
    placed.why = why;
    Ok(placed.dto())
}

// ---- Bots ----

/// [`SendLinesRequest`](yapp_protocol::live_lines::SendLinesRequest) with its lines as they came,
/// so that all that's wrong with them can be told, line by line.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sent {
    #[serde(default)]
    start: bool,
    #[serde(default)]
    skipped: u32,
    lines: serde_json::Value,
}

/// `POST /v1/bot/channels/{id}/panels/{panel_id}/lines/{sheet}`: `sent`, of so many `bytes`, goes
/// to those who look, if they still may. Counted already ([`Use::Lines`]), before it was read.
pub async fn send(
    state: &AppState,
    bot: &BotPrincipal,
    channel: ChannelId,
    (panel, sheet): (&str, &str),
    sent: Sent,
    bytes: usize,
) -> Result<(), AppError> {
    const NOBODY: AppError = AppError::Conflict("nobody is looking at this sheet");
    require(bot, Scope::Widgets)?;
    let at = sheet_at(Place::of(bot, channel, panel), sheet)?;
    // Also if there's no such sheet: nothing is read for a bot that goes on to nobody.
    if !state.watched.is_watched(&at) {
        return Err(NOBODY);
    }
    let lines = page::read_lines(&sent.lines).map_err(AppError::InvalidPage)?;
    count(state, bot, Use::SheetLines(at.key(), size(bytes)))?;
    let may = hold_to(state, |one| *one == at).await?;
    let added = (state.watched)
        .add(&at, sent.start, sent.skipped, lines)
        .map_err(|_| NOBODY)?;
    // Whoever came since was asked too, but may have lost it since: they see the gap, and ask.
    let mut devices = added.devices;
    devices.retain(|(person, _)| may.contains(person));
    let frame = lines_frame(&at, added.run, added.part);
    (state.hub).publish_if_room(channel, &devices, &frame, Audience::LiveLines);
    Ok(())
}

fn size(bytes: usize) -> u32 {
    u32::try_from(bytes).unwrap_or(u32::MAX)
}

fn lines_frame(at: &SheetAt, run: u64, part: LinesPart) -> ServerFrame {
    ServerFrame::PanelLines {
        channel_id: at.place.channel,
        installation_id: at.place.installation,
        panel_id: at.place.panel.clone(),
        sheet: at.sheet.clone(),
        run,
        part,
    }
}

// ---- Who looks, and still may ----

/// What `users` may do, or read, changed: whoever may not look at a sheet any more is out now.
/// `users` may be a whole workspace; nothing is read if none of them looks at anything.
pub async fn recheck(state: &AppState, users: &[UserId]) {
    let users: HashSet<UserId> = users.iter().copied().collect();
    let theirs = state.watched.who(|_| true).into_iter();
    let sheets: HashSet<SheetAt> = theirs
        .filter(|(person, _)| users.contains(person))
        .map(|(_, at)| at)
        .collect();
    if !sheets.is_empty() {
        hold_or_end(state, |at| sheets.contains(at)).await;
    }
}

/// These panels, or their pages, changed: the same for whoever looks at their sheets. Returns at
/// once.
pub(super) fn look_again(state: &AppState, places: impl IntoIterator<Item = Place>) {
    let places: HashSet<Place> = places.into_iter().collect();
    if state
        .watched
        .who(|at| places.contains(&at.place))
        .is_empty()
    {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move { hold_or_end(&state, |at| places.contains(&at.place)).await });
}

/// [`hold_to`], failing closed: those we can't vouch for are out too, and their apps ask again.
async fn hold_or_end(state: &AppState, which: impl Fn(&SheetAt) -> bool + Sync) {
    let Err(e) = hold_to(state, &which).await else {
        return;
    };
    tracing::warn!(error = %e, "looking again at who may follow live lines failed");
    let mut sheets: HashMap<SheetAt, HashSet<UserId>> = HashMap::new();
    for (person, at) in state.watched.who(which) {
        sheets.entry(at).or_default().insert(person);
    }
    for (at, people) in &sheets {
        end(state, at, people);
    }
}

/// Hold everyone who looks at the sheets `which` picks to what the database says now: whoever
/// may not is out. Those who may.
async fn hold_to(
    state: &AppState,
    which: impl Fn(&SheetAt) -> bool + Sync,
) -> Result<HashSet<UserId>, AppError> {
    let asked = state.watched.who(which);
    if asked.is_empty() {
        return Ok(HashSet::new());
    }
    let mut conn = state.pool.acquire().await?;
    let seen = each_sees(&mut conn, asked).await?;
    drop(conn);
    let mut may = HashSet::new();
    let mut over: HashMap<SheetAt, HashSet<UserId>> = HashMap::new();
    for ((person, at), sight) in seen {
        if sight == Sight::Open {
            may.insert(person);
        } else {
            over.entry(at).or_default().insert(person);
        }
    }
    for (at, people) in &over {
        end(state, at, people);
    }
    Ok(may)
}

/// `people` don't look at `at` any more: they hear it, and so do those who still do.
fn end(state: &AppState, at: &SheetAt, people: &HashSet<UserId>) {
    let gone = state.watched.end(at, people, Instant::now());
    if gone.is_empty() {
        return;
    }
    // Not who still looks.
    let frame = watching_frame(at, Vec::new());
    (state.hub).publish_if_room(at.place.channel, &gone, &frame, Audience::LiveLines);
    came_or_went(state, at);
}

/// Someone came to `at` or went: those who look hear who does now, and its bot whether anyone
/// does.
fn came_or_went(state: &AppState, at: &SheetAt) {
    let frame = watching_frame(at, watching(state, at));
    let devices = state.watched.devices(at);
    (state.hub).publish_if_room(at.place.channel, &devices, &frame, Audience::LiveLines);
    state.bot_gateways.watching_changed(at.place.installation);
}

fn watching(state: &AppState, at: &SheetAt) -> Vec<UserId> {
    let who = state.watched.who(|one| one == at);
    who.into_iter().map(|(person, _)| person).collect()
}

fn watching_frame(at: &SheetAt, watching: Vec<UserId>) -> ServerFrame {
    ServerFrame::PanelWatching {
        channel_id: at.place.channel,
        installation_id: at.place.installation,
        panel_id: at.place.panel.clone(),
        sheet: at.sheet.clone(),
        watching,
    }
}

/// How a live sheet is to somebody.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sight {
    /// They don't see the page, or it has no such live sheet.
    NoSheet,
    /// Its lines are only for those who may manage channels.
    Closed,
    Open,
}

/// How each sheet is to who's `asked` about it, in their order: read for all of them at once.
async fn each_sees(
    conn: &mut PgConnection,
    asked: impl IntoIterator<Item = (UserId, SheetAt)>,
) -> Result<Vec<((UserId, SheetAt), Sight)>, AppError> {
    // Whether they read the channel; the sheet is on the page, live; and they may manage
    // channels, or everyone may look.
    const SQL: &str = concat!(
        "SELECT (",
        readable_predicate!("asked.person"),
        ") AND jsonb_path_exists(p.content, \
           '$[*] ? (@.type == \"lines\").sheets[*] ? (@.id == $id && @.live == true)', \
           jsonb_build_object('id', asked.sheet)) IS TRUE, \
         p.lines_for_everyone OR EXISTS (SELECT 1 FROM memberships m \
           WHERE m.workspace_id = c.workspace_id AND m.user_id = asked.person AND ",
        standing::holds!("m", "'manage_channels'"),
        ") FROM unnest($1::uuid[], $2::uuid[], $3::uuid[], $4::text[], $5::text[]) \
           WITH ORDINALITY AS asked(person, channel, installation, panel, sheet, place) \
         LEFT JOIN channels c ON c.id = asked.channel \
         LEFT JOIN app_panels p ON p.channel_id = c.id \
           AND p.installation_id = asked.installation AND p.panel_id = asked.panel \
         ORDER BY asked.place"
    );
    let asked: Vec<(UserId, SheetAt)> = asked.into_iter().collect();
    let places: HashSet<&Place> = asked.iter().map(|(_, at)| &at.place).collect();
    let panels = Placed::each(conn, places).await?;
    let ids = |of: fn(&(UserId, SheetAt)) -> Uuid| asked.iter().map(of).collect::<Vec<Uuid>>();
    let names = |of: fn(&SheetAt) -> &String| {
        let names = asked.iter().map(|(_, at)| of(at).clone());
        names.collect::<Vec<String>>()
    };
    let read: Vec<(Option<bool>, Option<bool>)> = sqlx::query_as(SQL)
        .bind(ids(|(person, _)| person.as_uuid()))
        .bind(ids(|(_, at)| at.place.channel.as_uuid()))
        .bind(ids(|(_, at)| at.place.installation.as_uuid()))
        .bind(names(|at| &at.place.panel))
        .bind(names(|at| &at.sheet))
        .fetch_all(conn)
        .await?;
    let sights: Vec<Sight> = (asked.iter().zip(read))
        .map(|((person, at), (there, may))| {
            let sees = panels.get(&at.place).is_some_and(|p| p.open_to(*person));
            match (sees && there == Some(true), may == Some(true)) {
                (false, _) => Sight::NoSheet,
                (true, false) => Sight::Closed,
                (true, true) => Sight::Open,
            }
        })
        .collect();
    Ok(asked.into_iter().zip(sights).collect())
}

/// Until shutdown, forget those who stopped asking, and what nobody looks at.
pub fn spawn_sweeper(state: AppState) {
    tokio::spawn(async move {
        let mut look = tokio::time::interval(SWEEP_EVERY);
        look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = state.shutdown.cancelled() => return,
                _ = look.tick() => {}
            }
            for at in state.watched.sweep(Instant::now()) {
                came_or_went(&state, &at);
            }
        }
    });
}

/// The sheets of `installation`'s bot that somebody looks at, as its connection tells them.
pub(in crate::apps) fn looked_at(
    state: &AppState,
    installation: InstallationId,
) -> HashSet<(ChannelId, String, String)> {
    let sheets = state.watched.of(installation).into_iter();
    sheets
        .map(|at| (at.place.channel, at.place.panel, at.sheet))
        .collect()
}
