//! Whose channels changed, told to whoever listens: every way someone gains or loses a
//! channel comes through the hub, so this is the one place to hear of all of them. It names
//! people, not what they read now: a listener asks the database.
//!
//! A bot has another way: it's kept out of a channel with whoever holds its token
//! ([`crate::channel_bans`]). That changes nothing the hub knows, so those who change it tell
//! ([`crate::apps::panels::Whose::Keeper`]).

use tokio::sync::mpsc;
use yapp_domain::{ChannelId, UserId};

use super::Hub;

/// What `users` read may have changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessMoved {
    pub users: Vec<UserId>,
    /// In these channels; `None` if it may be any.
    pub channels: Option<Vec<ChannelId>>,
}

impl Hub {
    /// Tell `moved` from now on whenever what someone reads may have changed.
    pub fn on_access_move(&self, moved: mpsc::UnboundedSender<AccessMoved>) {
        *self.access_moves.lock().unwrap_or_else(|p| p.into_inner()) = Some(moved);
    }

    pub(super) fn access_moved(&self, users: &[UserId], channels: Option<&[ChannelId]>) {
        if users.is_empty() || channels.is_some_and(<[ChannelId]>::is_empty) {
            return;
        }
        if let Some(tx) = &*self.access_moves.lock().unwrap_or_else(|p| p.into_inner()) {
            let _ = tx.send(AccessMoved {
                users: users.to_vec(),
                channels: channels.map(<[ChannelId]>::to_vec),
            });
        }
    }
}
