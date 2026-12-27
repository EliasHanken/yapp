//! Lines that come live (`lines.live.v1`, docs/plans/2026-12-25-lines-and-charts.md, section 3):
//! who looks at a live sheet of a panel's page, what its bot sends for it, and who hears it.
//!
//! - **Never stored**: a page is, and in backups too, so live lines are never on one. The newest
//!   are held in memory while somebody looks ([`super::watched`]), and nothing of them is logged.
//! - **Who may look**: who sees the page and may manage channels, or everyone who sees it once
//!   someone who may manage channels opened that sheet ([`open_lines`]): never the bot, or its manifest. It's
//!   asked for all of them at once: with every line, before it's passed on, and whenever
//!   something changed ([`recheck`], [`look_again`]).
//! - **Those who look see each other**; the panel's other readers and the bot don't.
//! - **The bot hears** that somebody looks, or nobody any more, on its gateway connection
//!   ([`crate::apps::gateway`]).
//! - **Nobody's chat suffers**: a line is left out for a device that's behind
//!   ([`Hub::publish_if_room`](crate::hub::Hub::publish_if_room)), which asks for it later.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

use serde::Deserialize;
use sqlx::PgConnection;
use uuid::Uuid;
use yapp_app_content::page;
use yapp_app_content::text;
use yapp_app_manifest::{Scope, is_name};
use yapp_domain::{ChannelId, InstallationId, SessionId, UserId, WorkspaceId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::AuditAction;
use yapp_protocol::live_lines::{LinesAnswer, OpenLinesRequest};
use yapp_protocol::panels::PanelDto;

use super::lookers::Place;
use super::telling::tell;
use super::watched::{Device, LiveSheet, Refused, SheetAt};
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
/// The most sheets of one panel that are open to everyone (`app_panels_open_sheets`).
const OPEN: usize = 20;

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
    state.limit_looks(person)?;
    let at = sheet_at(place, sheet)?;
    let asking = state.watched.asks(&at, (person, device));
    let out = || end_those(state, |who, sheet| who == person && sheet.at == at);
    let (community, sheet, mut sight) = match find(state, person, &at).await? {
        Some((community, sheet, sight)) if sight != Sight::NoSheet => (community, sheet, sight),
        _ => {
            out();
            return Err(AppError::NotFound);
        }
    };
    if sight == Sight::Closed {
        out();
        return Ok(LinesAnswer::NotForYou);
    }
    if !looks(state, &sheet, person) {
        // Each time someone comes the others hear it, and maybe the bot.
        state.limit_change(person)?;
    }
    match (state.watched).look(&asking, &sheet, community, Instant::now()) {
        Ok(false) => {}
        Ok(true) => {
            // What changed while they came in was told to those who looked already: once more,
            // now that they're among them.
            let now = hold_to(state, |one| *one == sheet).await;
            sight = Sight::of(&now.inspect_err(|_| out())?, person);
            came_or_went(state, &sheet);
        }
        Err(Refused::Full) => return Ok(LinesAnswer::Full),
        Err(Refused::TurnedAway) => return Err(AppError::Conflict("you turned away from it")),
    }
    let all = matches!(sight, Sight::Sees { manages: true, .. });
    let answer = (state.watched).answer(&sheet, person, (has.run, has.after), all);
    Ok(answer.unwrap_or(LinesAnswer::NotForYou))
}

/// The sheet that's there now, if its panel is: in which community, and how it is to `person`.
async fn find(
    state: &AppState,
    person: UserId,
    at: &SheetAt,
) -> Result<Option<(WorkspaceId, LiveSheet, Sight)>, AppError> {
    let mut conn = state.pool.acquire().await?;
    let panels = Placed::each(&mut conn, HashSet::from([&at.place])).await?;
    let Some(panel) = panels.get(&at.place) else {
        return Ok(None);
    };
    let (community, sheet) = (panel.to.workspace, panel.sheet(&at.sheet));
    let seen = each_sees(&mut conn, &panels, vec![(person, sheet.clone())]).await?;
    Ok(Some((community, sheet, Sight::of(&seen, person))))
}

fn looks(state: &AppState, sheet: &LiveSheet, person: UserId) -> bool {
    let watching = state.watched.watching(sheet);
    watching.is_some_and(|watching| watching.people.contains(&person))
}

/// `DELETE` there: they turned away on `device`.
pub fn leave(state: &AppState, device: SessionId, place: Place, sheet: &str) {
    if let Ok(turned_from) = sheet_at(place, sheet) {
        leave_those(state, device, |at| *at == turned_from);
    }
}

/// `session` is over: nobody looks at anything on that device any more.
pub fn session_over(state: &AppState, session: SessionId) {
    leave_those(state, session, |_| true);
}

fn leave_those(state: &AppState, device: SessionId, which: impl Fn(&SheetAt) -> bool) {
    for sheet in state.watched.leave(device, which, Instant::now()) {
        came_or_went(state, &sheet);
    }
}

/// `PUT` there: `actor` opens the live sheet to everyone who reads the channel, or closes it.
/// Whoever may not look any more is out when this returns. What was sent before it was opened
/// stays with those who manage channels ([`Watched::turned`](super::watched::Watched::turned)).
pub async fn open_lines(
    state: &AppState,
    actor: UserId,
    place: Place,
    sheet: &str,
    OpenLinesRequest { everyone }: OpenLinesRequest,
) -> Result<PanelDto, AppError> {
    let at = sheet_at(place, sheet)?;
    let SheetAt { place, sheet } = at.clone();
    let mut tx = state.pool.begin().await?;
    turn(&mut tx, actor, place.channel).await?;
    let placed = Placed::one(&mut tx, place.channel, place.installation, &place.panel).await?;
    let mut placed = placed.ok_or(AppError::NotFound)?;
    if placed.open_sheets.contains(&sheet) == everyone {
        return Ok(placed.dto());
    }
    let on_page = live_sheets(&mut tx, vec![placed.placement]).await?;
    let title = |sheet: &String| on_page.get(&(placed.placement, sheet.clone()));
    let action = if everyone {
        if title(&sheet).is_none() {
            return Err(AppError::NotFound);
        }
        // Not those that its page doesn't have any more: they'd have to be opened again.
        placed.open_sheets.retain(|open| title(open).is_some());
        if placed.open_sheets.len() >= OPEN {
            return Err(AppError::Conflict(
                "20 of this panel's sheets are open to everyone, and that's the most",
            ));
        }
        placed.open_sheets.push(sheet.clone());
        AuditAction::PanelLinesOpened
    } else {
        placed.open_sheets.retain(|open| *open != sheet);
        AuditAction::PanelLinesClosed
    };
    sqlx::query("UPDATE app_panels SET open_sheets = $2 WHERE placement = $1")
        .bind(placed.placement)
        .bind(&placed.open_sheets)
        .execute(&mut *tx)
        .await?;
    let title = title(&sheet).unwrap_or(&sheet);
    placed
        .record_of(&mut tx, actor, action, Some(title))
        .await?;
    // Before anyone can see that it's open.
    state.watched.turned(&at);
    tx.commit().await?;
    hold_or_end(state, |one| one.at.place == place).await;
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
    let turn = state.watched.turn(&at).ok_or(NOBODY)?;
    let lines = page::read_lines(&sent.lines).map_err(AppError::InvalidPage)?;
    count(state, bot, Use::SheetLines(at.key(), size(bytes)))?;
    let seen = hold_to(state, |one| one.at == at).await?;
    let may = (seen.iter())
        .filter_map(|(person, sheet, sight)| Some((*person, sheet, sight.open()?)))
        .collect::<Vec<_>>();
    // All of them look at the panel that's there now.
    let (_, sheet, open) = *may.first().ok_or(NOBODY)?;
    let added = (state.watched)
        .add(sheet, (turn, open), sent.start, sent.skipped, lines)
        .map_err(|_| NOBODY)?;
    // Whoever came since was asked too, but may have lost it since: they see the gap, and ask.
    let may: HashSet<UserId> = may.iter().map(|(person, ..)| *person).collect();
    let mut devices = added.watching.devices;
    devices.retain(|(person, _)| may.contains(person));
    let SheetAt { place, sheet } = at;
    let frame = ServerFrame::PanelLines {
        channel_id: channel,
        installation_id: place.installation,
        panel_id: place.panel,
        sheet,
        run: added.run,
        part: added.part,
        watching_rev: added.watching.rev,
    };
    (state.hub).publish_if_room(channel, &devices, &frame, Audience::LiveLines);
    Ok(())
}

fn size(bytes: usize) -> u32 {
    u32::try_from(bytes).unwrap_or(u32::MAX)
}

// ---- Who looks, and still may ----

/// What `users` may do, or read, changed: whoever may not look at a sheet any more is out now.
/// `users` may be a whole workspace; nothing is read if none of them looks at anything.
pub async fn recheck(state: &AppState, users: &[UserId]) {
    let users: HashSet<UserId> = users.iter().copied().collect();
    let theirs = state.watched.who(|person, _| users.contains(&person));
    let sheets: HashSet<LiveSheet> = (theirs.into_iter()).map(|(_, sheet)| sheet).collect();
    if !sheets.is_empty() {
        hold_or_end(state, |sheet| sheets.contains(sheet)).await;
    }
}

/// These panels, or their pages, changed: the same for whoever looks at their sheets. Returns at
/// once.
pub(super) fn look_again(state: &AppState, places: impl IntoIterator<Item = Place>) {
    let places: HashSet<Place> = places.into_iter().collect();
    if state
        .watched
        .who(|_, sheet| places.contains(&sheet.at.place))
        .is_empty()
    {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move { hold_or_end(&state, |one| places.contains(&one.at.place)).await });
}

/// The panel that was `placed` is gone: whoever looked is out now, and nothing stays held.
pub(super) fn gone(state: &AppState, placed: &Placed) {
    end_those(state, |_, sheet| sheet.placement == placed.placement);
    state.watched.forget(placed.placement);
}

/// [`hold_to`], failing closed: those we can't vouch for are out too, and their apps ask again.
async fn hold_or_end(state: &AppState, which: impl Fn(&LiveSheet) -> bool + Sync) {
    if let Err(e) = hold_to(state, &which).await {
        tracing::warn!(error = %e, "looking again at who may follow live lines failed");
        end_those(state, |_, sheet| which(sheet));
    }
}

/// Hold everyone who looks at the sheets `which` picks to what the database says now: whoever
/// may not is out. How it is to each of them.
async fn hold_to(
    state: &AppState,
    which: impl Fn(&LiveSheet) -> bool + Sync,
) -> Result<Vec<Seen>, AppError> {
    let asked = state.watched.who(|_, sheet| which(sheet));
    if asked.is_empty() {
        return Ok(Vec::new());
    }
    let mut conn = state.pool.acquire().await?;
    let places = asked.iter().map(|(_, sheet)| &sheet.at.place).collect();
    let panels = Placed::each(&mut conn, places).await?;
    let seen = each_sees(&mut conn, &panels, asked).await?;
    drop(conn);
    let over = seen.iter().filter(|(.., sight)| sight.open().is_none());
    end_each(
        state,
        over.map(|(person, sheet, _)| (*person, sheet.clone())),
    );
    Ok(seen)
}

/// Those that `which` picks don't look any more.
fn end_those(state: &AppState, which: impl Fn(UserId, &LiveSheet) -> bool) {
    end_each(state, state.watched.who(which));
}

/// These don't look at those sheets any more: they hear it, and so do those who still do.
fn end_each(state: &AppState, over: impl IntoIterator<Item = (UserId, LiveSheet)>) {
    let mut sheets: HashMap<LiveSheet, HashSet<UserId>> = HashMap::new();
    for (person, sheet) in over {
        sheets.entry(sheet).or_default().insert(person);
    }
    for (sheet, people) in &sheets {
        let Some(ended) = state.watched.end(sheet, people, Instant::now()) else {
            continue;
        };
        // Not who still looks. No line comes after it to show that it's missing, so it isn't
        // left out if there's no room.
        let frame = watching_frame(&sheet.at, Vec::new(), ended.rev);
        let channel = sheet.at.place.channel;
        (state.hub).publish_to_devices(channel, &ended.devices, &frame, Audience::LiveLines);
        came_or_went(state, sheet);
    }
}

/// Someone came to `sheet` or went: those who look hear who does now, and its bot whether anyone
/// does.
fn came_or_went(state: &AppState, sheet: &LiveSheet) {
    let at = &sheet.at;
    if let Some(now) = state.watched.watching(sheet) {
        let frame = watching_frame(at, now.people, now.rev);
        let channel = at.place.channel;
        (state.hub).publish_if_room(channel, &now.devices, &frame, Audience::LiveLines);
    }
    state.bot_gateways.watching_changed(at.place.installation);
}

fn watching_frame(at: &SheetAt, watching: Vec<UserId>, watching_rev: u64) -> ServerFrame {
    ServerFrame::PanelWatching {
        channel_id: at.place.channel,
        installation_id: at.place.installation,
        panel_id: at.place.panel.clone(),
        sheet: at.sheet.clone(),
        watching,
        watching_rev,
    }
}

/// Somebody, a live sheet, and how it is to them.
type Seen = (UserId, LiveSheet, Sight);

/// How a live sheet is to somebody.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sight {
    /// They don't see the page, or it has no such live sheet.
    NoSheet,
    /// Its lines are only for those who may manage channels.
    Closed,
    /// They may look: as one of those, or as it's `open` to everyone.
    Sees { manages: bool, open: bool },
}

impl Sight {
    fn of(seen: &[Seen], person: UserId) -> Sight {
        let theirs = seen.iter().find(|(who, ..)| *who == person);
        theirs.map_or(Sight::NoSheet, |(.., sight)| *sight)
    }

    /// Whether the sheet is open to everyone, if they may look at it.
    fn open(self) -> Option<bool> {
        match self {
            Sight::Sees { open, .. } => Some(open),
            Sight::NoSheet | Sight::Closed => None,
        }
    }
}

/// How each sheet is to who's `asked` about it, in their order: read for all of them at once.
/// `panels` are those the sheets are on.
async fn each_sees(
    conn: &mut PgConnection,
    panels: &HashMap<Place, Placed>,
    asked: Vec<(UserId, LiveSheet)>,
) -> Result<Vec<Seen>, AppError> {
    let on_page = live_sheets(conn, panels.values().map(|p| p.placement).collect()).await?;
    let rights = rights(
        conn,
        (asked.iter())
            .map(|(person, sheet)| (*person, sheet.at.place.channel))
            .collect(),
    )
    .await?;
    let sight = |person: UserId, sheet: &LiveSheet| {
        let at = &sheet.at;
        // By the placement: another panel in the same place has other sheets.
        let on_page = on_page.contains_key(&(sheet.placement, at.sheet.clone()));
        let panel = panels.get(&at.place).filter(|p| p.open_to(person));
        let rights = rights.get(&(person, at.place.channel));
        let (Some(panel), Some(rights), true) = (panel, rights, on_page) else {
            return Sight::NoSheet;
        };
        let open = panel.open_sheets.contains(&at.sheet);
        match (rights.reads, rights.manages) {
            (false, _) => Sight::NoSheet,
            (true, false) if !open => Sight::Closed,
            (true, manages) => Sight::Sees { manages, open },
        }
    };
    let seen = asked.into_iter().map(|(person, sheet)| {
        let sight = sight(person, &sheet);
        (person, sheet, sight)
    });
    Ok(seen.collect())
}

/// The live sheets on the pages of these panels, each with its title.
async fn live_sheets(
    conn: &mut PgConnection,
    placements: Vec<Uuid>,
) -> Result<HashMap<(Uuid, String), String>, AppError> {
    let read: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT p.placement, sheet->>'id', sheet->>'title' FROM app_panels p, \
           jsonb_path_query(p.content, \
             '$[*] ? (@.type == \"lines\").sheets[*] ? (@.live == true)') AS sheet \
         WHERE p.placement = ANY($1)",
    )
    .bind(placements)
    .fetch_all(conn)
    .await?;
    let sheets = read.into_iter();
    Ok(sheets
        .map(|(placement, sheet, title)| ((placement, sheet), title))
        .collect())
}

/// What somebody may in a channel.
struct Rights {
    reads: bool,
    manages: bool,
}

/// What each of these may in that channel, if there still is one.
async fn rights(
    conn: &mut PgConnection,
    asked: BTreeSet<(UserId, ChannelId)>,
) -> Result<HashMap<(UserId, ChannelId), Rights>, AppError> {
    const SQL: &str = concat!(
        "SELECT asked.person, asked.channel, coalesce(",
        readable_predicate!("asked.person"),
        ", false) AS reads, EXISTS (SELECT 1 FROM memberships m \
           WHERE m.workspace_id = c.workspace_id AND m.user_id = asked.person AND ",
        standing::holds!("m", "'manage_channels'"),
        ") AS manages FROM unnest($1::uuid[], $2::uuid[]) AS asked(person, channel) \
         JOIN channels c ON c.id = asked.channel"
    );
    let (people, channels): (Vec<Uuid>, Vec<Uuid>) = (asked.iter())
        .map(|(person, channel)| (person.as_uuid(), channel.as_uuid()))
        .unzip();
    let read: Vec<(Uuid, Uuid, bool, bool)> = sqlx::query_as(SQL)
        .bind(people)
        .bind(channels)
        .fetch_all(conn)
        .await?;
    let rights = read.into_iter().map(|(person, channel, reads, manages)| {
        let who = (UserId::from_uuid(person), ChannelId::from_uuid(channel));
        (who, Rights { reads, manages })
    });
    Ok(rights.collect())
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
            for sheet in state.watched.sweep(Instant::now()) {
                came_or_went(&state, &sheet);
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
