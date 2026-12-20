//! Typing indicators (`typing.v1`): a client says someone is typing in a channel and the
//! channel's other readers are told. Nothing is stored. Each person is announced at most
//! once per [`REPEAT`] in a channel; clients show it for a few seconds after. Not in a
//! one-to-one conversation with a block between the two.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use yapp_domain::{ChannelId, UserId};

use crate::app::AppState;
use crate::authz;
use crate::error::AppError;

/// How often one person's typing in one channel is passed on at most.
pub const REPEAT: Duration = Duration::from_secs(3);

/// When each person's typing was last passed on, per channel.
#[derive(Default)]
pub struct Throttle {
    last: Mutex<HashMap<(UserId, ChannelId), Instant>>,
}

/// Above this many entries, the stale ones are dropped.
const PRUNE_ABOVE: usize = 4096;

impl Throttle {
    /// Whether `user` typing in `channel` at `now` should be passed on (and if so,
    /// note it).
    pub fn pass(&self, user: UserId, channel: ChannelId, now: Instant) -> bool {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = last.get(&(user, channel))
            && now.duration_since(*at) < REPEAT
        {
            return false;
        }
        if last.len() > PRUNE_ABOVE {
            last.retain(|_, at| now.duration_since(*at) < REPEAT);
        }
        last.insert((user, channel), now);
        true
    }
}

/// `user` is typing in `channel`: tell its other readers, unless they were just told.
pub async fn started(state: &AppState, user: UserId, channel: ChannelId) -> Result<(), AppError> {
    let mut conn = state.pool.acquire().await?;
    if !authz::can_post(&mut conn, user, channel).await? {
        return Err(authz::refusal(&mut conn, user, channel).await);
    }
    // A blocked one-to-one conversation takes no messages, so no typing either.
    if crate::blocks::blocks_direct(&mut conn, user, channel).await? {
        return Ok(());
    }
    if state.typing.pass(user, channel, Instant::now()) {
        state.hub.typing(channel, user);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn once_per_repeat_per_person_and_channel() {
        let t = Throttle::default();
        let (alice, bob, ch, other) = (
            UserId::new(),
            UserId::new(),
            ChannelId::new(),
            ChannelId::new(),
        );
        let now = Instant::now();
        assert!(t.pass(alice, ch, now));
        assert!(!t.pass(alice, ch, now + Duration::from_secs(1)));
        assert!(t.pass(bob, ch, now), "someone else");
        assert!(t.pass(alice, other, now), "another channel");
        assert!(t.pass(alice, ch, now + REPEAT));
    }
}
