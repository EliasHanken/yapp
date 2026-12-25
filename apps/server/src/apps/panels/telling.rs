//! What open apps are told of panels. Two frames, both only a word to ask again:
//!
//! - `panels.changed`: which panels a channel has changed, or whether they run. To everyone
//!   subscribed to the channel, a crowd a few at a time ([`super::rounds`]); of a trial, to
//!   the one trying it alone.
//! - `panel.changed`: a panel has a new page. To the devices that look at it
//!   ([`super::lookers`]), every few seconds at most. Whether they may see it, and whether it
//!   still runs, is asked as they're told.
//!
//! What's told is read once the change is saved, never under the hub's lock.

use std::collections::{BTreeMap, HashSet};
use std::time::Instant;

use tokio::sync::mpsc;
use uuid::Uuid;
use yapp_domain::{AppId, ChannelId, InstallationId, UserId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::panels::PanelGone;

use super::live_lines::{self, look_again};
use super::lookers::Place;
use super::rounds::News;
use super::{BY_KEEPER, OF_APP, OF_BOTS, OF_INSTALLATION, Placed, Row, placed};
use crate::app::AppState;
use crate::authz;
use crate::error::AppError;
use crate::hub::{AccessMoved, Audience};

/// Whose panels may run where they didn't, or don't where they did.
#[derive(Debug, Clone, Copy)]
pub enum Whose {
    /// An app was stopped or started everywhere, or has a new version.
    App(AppId),
    /// An app was, in one workspace; or its bot has a token from someone else.
    Installation(InstallationId),
    /// This person is kept out of a channel, or isn't any more (any, if none is named), and
    /// with them each bot whose token they hold or whose app is theirs.
    Keeper(UserId, Option<ChannelId>),
}

/// Tell those who see `whose` panels how they are now. Best effort: an app that hears nothing
/// finds out when it next asks.
pub async fn tell_of(state: &AppState, whose: Whose) {
    let _reading = state.panel_rounds.reading.lock().await;
    match read(state, whose).await {
        Ok(panels) => tell(state, &panels),
        Err(e) => tracing::warn!(error = %e, ?whose, "telling of an app's panels failed"),
    }
}

async fn read(state: &AppState, whose: Whose) -> Result<Vec<Placed>, AppError> {
    let mut conn = state.pool.acquire().await?;
    let rows: Vec<Row> = match whose {
        Whose::App(app) => sqlx::query_as(OF_APP).bind(app.as_uuid()),
        Whose::Installation(id) => sqlx::query_as(OF_INSTALLATION).bind(id.as_uuid()),
        Whose::Keeper(person, channel) => sqlx::query_as(BY_KEEPER)
            .bind(person.as_uuid())
            .bind(channel.map(|channel| channel.as_uuid())),
    }
    .fetch_all(&mut *conn)
    .await?;
    placed(&mut conn, rows).await
}

/// Tell those who see `panels`, or did, that they changed: with why, where one is gone.
/// Returns at once.
pub fn tell(state: &AppState, panels: &[Placed]) {
    look_again(state, panels.iter().map(Placed::place));
    let mut shown: BTreeMap<ChannelId, News> = BTreeMap::new();
    for panel in panels {
        match (panel.trying, panel.added_by) {
            (false, _) => shown.entry(panel.channel).or_default().add(panel),
            (true, Some(person)) => {
                let mut news = News::default();
                news.add(panel);
                let frame = changed(panel.channel, news);
                (state.hub).publish_to_people(panel.channel, &[person], &frame, Audience::Panels);
            }
            // Whoever tried it has no account any more.
            (true, None) => {}
        }
    }
    for (channel, news) in shown {
        tell_everyone(state, channel, news);
    }
}

fn changed(channel_id: ChannelId, news: News) -> ServerFrame {
    ServerFrame::PanelsChanged {
        channel_id,
        went: news.went(),
    }
}

/// Tell all in `channel`, a crowd in turns.
fn tell_everyone(state: &AppState, channel: ChannelId, news: News) {
    if !state.panel_rounds.begin(channel, news) {
        return;
    }
    let (hub, rounds) = (state.hub.clone(), state.panel_rounds.clone());
    if !hub.is_crowd(channel, Audience::Panels) {
        while let Some(news) = rounds.next(channel) {
            hub.publish_to(channel, &changed(channel, news), Audience::Panels);
        }
        return;
    }
    tokio::spawn(async move {
        while let Some(news) = rounds.next(channel) {
            hub.publish_in_turns(channel, &changed(channel, news), Audience::Panels)
                .await;
        }
    });
}

/// [`tell`] of `panels` that are gone, for this reason.
pub fn tell_gone(state: &AppState, mut panels: Vec<Placed>, why: PanelGone) {
    for panel in &mut panels {
        live_lines::gone(state, panel);
        panel.why = Some(why);
    }
    tell(state, &panels);
}

/// The panel at `place` has another page than before: those who look are told, now or once
/// they may be again. Returns at once.
pub(super) fn page_changed(state: &AppState, place: Place) {
    // It may not have the live sheet any more that someone looks at.
    look_again(state, [place.clone()]);
    let every = state.config.panel_told_every;
    let Some(wait) = state.panel_lookers.changed(&place, Instant::now(), every) else {
        return;
    };
    let state = state.clone();
    tokio::spawn(async move {
        tokio::time::sleep(wait).await;
        let Err(e) = tell_lookers(&state, &place).await else {
            return;
        };
        tracing::warn!(error = %e, "telling of a panel's new page failed");
        // Once more, unless another change has it told already.
        let lookers = &state.panel_lookers;
        if let Some(wait) = lookers.changed(&place, Instant::now(), every) {
            tokio::time::sleep(wait).await;
            if let Err(e) = tell_lookers(&state, &place).await {
                tracing::warn!(error = %e, "telling of a panel's new page failed again");
            }
        }
    });
}

async fn tell_lookers(state: &AppState, place: &Place) -> Result<(), AppError> {
    let mut devices = state.panel_lookers.to_tell(place, Instant::now());
    if devices.is_empty() {
        return Ok(());
    }
    let mut conn = state.pool.acquire().await?;
    let (channel, installation) = (place.channel, place.installation);
    let Some(panel) = Placed::one(&mut conn, channel, installation, &place.panel).await? else {
        return Ok(());
    };
    devices.retain(|(person, _)| panel.open_to(*person));
    let people: Vec<UserId> = devices.iter().map(|(person, _)| *person).collect();
    let readers = authz::readers_among(&mut conn, channel, &people).await?;
    drop(conn);
    let readers: HashSet<UserId> = readers.into_iter().collect();
    devices.retain(|(person, _)| readers.contains(person));
    let frame = ServerFrame::PanelChanged {
        channel_id: channel,
        installation_id: installation,
        panel_id: panel.panel_id,
        rev: panel.rev,
    };
    (state.hub).publish_to_devices(channel, &devices, &frame, Audience::Panels);
    Ok(())
}

/// Until shutdown, tell of the panels whose bot gains or loses their channel.
pub fn spawn_listener(state: AppState) {
    let (tx, mut moves) = mpsc::unbounded_channel();
    state.hub.on_access_move(tx);
    tokio::spawn(async move {
        loop {
            let first = tokio::select! {
                first = moves.recv() => first,
                () = state.shutdown.cancelled() => return,
            };
            let Some(first) = first else { return };
            let mut moved = vec![first];
            while let Ok(another) = moves.try_recv() {
                moved.push(another);
            }
            if let Err(e) = tell_moved(&state, &moved).await {
                tracing::warn!(error = %e, "telling of panels whose bot moved failed");
            }
        }
    });
}

/// Most of them are people, who have no panels.
async fn tell_moved(state: &AppState, moved: &[AccessMoved]) -> Result<(), AppError> {
    let _reading = state.panel_rounds.reading.lock().await;
    let users: HashSet<Uuid> = (moved.iter())
        .flat_map(|m| m.users.iter().map(UserId::as_uuid))
        .collect();
    let mut conn = state.pool.acquire().await?;
    let rows: Vec<Row> = sqlx::query_as(OF_BOTS)
        .bind(users.into_iter().collect::<Vec<Uuid>>())
        .fetch_all(&mut *conn)
        .await?;
    let mut panels = placed(&mut conn, rows).await?;
    drop(conn);
    panels.retain(|panel| {
        moved.iter().any(|m| {
            let there = m.channels.as_ref();
            m.users.contains(&panel.bot.id) && there.is_none_or(|c| c.contains(&panel.channel))
        })
    });
    tell(state, &panels);
    Ok(())
}
