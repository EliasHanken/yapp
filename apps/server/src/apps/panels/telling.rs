//! What open apps are told of panels. Two frames, both only a word to ask again:
//!
//! - `panels.changed`: which panels a channel has changed, or whether they run. To everyone
//!   subscribed to the channel; of a trial, to the one trying it alone.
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
use yapp_protocol::panels::{PanelGone, PanelWent};

use super::lookers::Place;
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
pub fn tell(state: &AppState, panels: &[Placed]) {
    let changed = |channel_id, went| ServerFrame::PanelsChanged { channel_id, went };
    let mut shown: BTreeMap<ChannelId, Vec<PanelWent>> = BTreeMap::new();
    for panel in panels {
        let went = panel.why.map(|why| PanelWent {
            installation_id: panel.to.installation,
            panel_id: panel.panel_id.clone(),
            why,
        });
        match (panel.trying, panel.added_by) {
            (false, _) => shown.entry(panel.channel).or_default().extend(went),
            (true, Some(person)) => {
                let frame = changed(panel.channel, went.into_iter().collect());
                (state.hub).publish_to_one(panel.channel, person, &frame, Audience::Panels);
            }
            // Whoever tried it has no account any more.
            (true, None) => {}
        }
    }
    for (channel, went) in shown {
        (state.hub).publish_to(channel, &changed(channel, went), Audience::Panels);
    }
}

/// [`tell`] of `panels` that are gone, for this reason.
pub fn tell_gone(state: &AppState, mut panels: Vec<Placed>, why: PanelGone) {
    for panel in &mut panels {
        panel.why = Some(why);
    }
    tell(state, &panels);
}

/// The panel at `place` has another page than before: those who look are told, now or once
/// they may be again. Returns at once.
pub(super) fn page_changed(state: &AppState, place: Place) {
    let every = state.config.panel_told_every;
    let Some(wait) = state.panel_lookers.changed(&place, Instant::now(), every) else {
        return;
    };
    let state = state.clone();
    tokio::spawn(async move {
        tokio::time::sleep(wait).await;
        if let Err(e) = tell_lookers(&state, &place).await {
            tracing::warn!(error = %e, "telling of a panel's new page failed");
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

/// Those whose channels changed, from one or more words of the hub's.
#[derive(Default)]
struct Moved {
    anywhere: HashSet<UserId>,
    there: HashSet<(UserId, ChannelId)>,
}

impl Moved {
    fn add(&mut self, moved: AccessMoved) {
        match moved.channels {
            None => self.anywhere.extend(moved.users),
            Some(channels) => {
                for user in moved.users {
                    self.there
                        .extend(channels.iter().map(|channel| (user, *channel)));
                }
            }
        }
    }

    fn users(&self) -> Vec<Uuid> {
        let there = self.there.iter().map(|(user, _)| user);
        let users: HashSet<&UserId> = self.anywhere.iter().chain(there).collect();
        users.into_iter().map(|user| user.as_uuid()).collect()
    }

    fn has(&self, panel: &Placed) -> bool {
        let bot = panel.bot.id;
        self.anywhere.contains(&bot) || self.there.contains(&(bot, panel.channel))
    }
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
            let mut moved = Moved::default();
            moved.add(first);
            while let Ok(another) = moves.try_recv() {
                moved.add(another);
            }
            if let Err(e) = tell_moved(&state, &moved).await {
                tracing::warn!(error = %e, "telling of panels whose bot moved failed");
            }
        }
    });
}

/// Most of them are people, who have no panels.
async fn tell_moved(state: &AppState, moved: &Moved) -> Result<(), AppError> {
    let mut conn = state.pool.acquire().await?;
    let rows: Vec<Row> = sqlx::query_as(OF_BOTS)
        .bind(moved.users())
        .fetch_all(&mut *conn)
        .await?;
    let mut panels = placed(&mut conn, rows).await?;
    drop(conn);
    panels.retain(|panel| moved.has(panel));
    tell(state, &panels);
    Ok(())
}
