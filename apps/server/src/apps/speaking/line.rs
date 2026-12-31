//! What a bot hears of voice rooms on its gateway connection ([`crate::apps::gateway`]): how it is
//! now in each room it may play in, and why a place of its ended. Nothing of it is kept.

use std::collections::BTreeMap;

use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, watch};
use yapp_domain::{ChannelId, InstallationId};
use yapp_protocol::bot_gateway::BotServerFrame;
use yapp_protocol::bot_voice::PlaceEnded;

use crate::app::AppState;
use crate::apps::bot::BotPrincipal;
use crate::error::AppError;
use crate::hub::EndedPlace;

/// What a bot's connection listens to, and what the bot heard last.
pub(in crate::apps) struct Line {
    /// Where it may play may have changed.
    changed: watch::Receiver<()>,
    /// Who is in a room, or listens there, may have.
    moved: watch::Receiver<()>,
    ended: broadcast::Receiver<EndedPlace>,
    /// Each room it may play in: whether anyone is there, and listens to it.
    told: BTreeMap<ChannelId, (bool, bool)>,
}

/// What there may be to tell.
pub(in crate::apps) enum News {
    /// It may play elsewhere.
    Rooms,
    /// Somebody came, left, listens or stopped.
    Moved,
    Ended(ChannelId, PlaceEnded),
}

impl Line {
    pub(in crate::apps) fn new(state: &AppState) -> Line {
        let mut changed = state.speaking_changed.subscribe();
        // It hears at once how it is.
        changed.mark_changed();
        Line {
            changed,
            moved: state.hub.on_rooms_moved(),
            ended: state.hub.on_places_ended(),
            told: BTreeMap::new(),
        }
    }

    /// Waits for news of `installation`'s bot. Given up on, it loses none.
    pub(in crate::apps) async fn news(&mut self, installation: InstallationId) -> News {
        loop {
            tokio::select! {
                Ok(()) = self.changed.changed() => return News::Rooms,
                Ok(()) = self.moved.changed() => return News::Moved,
                ended = self.ended.recv() => match ended {
                    Ok((whose, room, why)) if whose == installation => {
                        return News::Ended(room, why);
                    }
                    Ok(_) | Err(RecvError::Lagged(_)) => {}
                    // Only once the server is gone.
                    Err(RecvError::Closed) => std::future::pending().await,
                },
            }
        }
    }

    /// `news` as `bot` is told it: only what's another than it heard last.
    pub(in crate::apps) async fn frames(
        &mut self,
        state: &AppState,
        bot: &BotPrincipal,
        news: News,
    ) -> Vec<BotServerFrame> {
        let rooms: Vec<ChannelId> = match news {
            News::Ended(channel_id, why) => {
                return vec![BotServerFrame::VoiceEnded { channel_id, why }];
            }
            News::Moved => self.told.keys().copied().collect(),
            News::Rooms => match plays_in(state, bot).await {
                Ok(rooms) => rooms,
                Err(e) => {
                    // It's looked at again soon.
                    tracing::warn!(error = %e, "looking where a bot may play failed");
                    return Vec::new();
                }
            },
        };
        let now = state.hub.heard_in(bot.user.id, &rooms);
        let now: BTreeMap<_, _> = rooms.into_iter().zip(now).collect();
        let over = self.told.keys().filter(|room| !now.contains_key(room));
        let over = over.map(|room| frame(*room, None));
        let new = now
            .iter()
            .filter(|(room, is)| self.told.get(room) != Some(is));
        let new = new.map(|(room, is)| frame(*room, Some(*is)));
        let frames = over.chain(new).collect();
        self.told = now;
        frames
    }
}

/// How it is in `room`; `None` if the bot may not play there any more.
fn frame(room: ChannelId, is: Option<(bool, bool)>) -> BotServerFrame {
    let (anyone, listened) = is.unwrap_or_default();
    BotServerFrame::VoiceRoom {
        channel_id: room,
        allowed: is.is_some(),
        anyone,
        listened,
    }
}

async fn plays_in(state: &AppState, bot: &BotPrincipal) -> Result<Vec<ChannelId>, AppError> {
    let mut conn = state.pool.acquire().await?;
    let rooms = super::rooms_of(&mut conn, bot).await?.into_iter();
    let plays = rooms.filter(|(_, look)| look.plays());
    Ok(plays.map(|(room, _)| room).collect())
}
