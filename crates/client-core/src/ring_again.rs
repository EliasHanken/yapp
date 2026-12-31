//! Ringing one person of the call you're in again (`calls.again.v1`, ADR-0013). The server
//! decides whether they are rung, and leaves them in peace in between; what's here is for an
//! app to show how it stands and not to offer what would be turned down.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use yapp_domain::{ChannelId, UserId};
use yapp_protocol::calls::{REST_DECLINED, RINGS_FOR};

use crate::client::ClientHandle;
use crate::declines::Word;
use crate::error::{ClientError, Result};

/// Whether the server rings someone again, as it said on connecting.
#[derive(Default)]
pub(crate) struct RingsAgain(AtomicBool);

impl RingsAgain {
    pub(crate) fn connected(&self, server: bool) {
        self.0.store(server, Ordering::Relaxed);
    }
}

impl ClientHandle {
    /// Whether the server can ring one person of a call again: offer it only then.
    pub fn server_rings_again(&self) -> bool {
        self.shared.rings_again.0.load(Ordering::Relaxed)
    }

    /// Ring `user` again in the call you're in in `channel`: only them, on all their devices.
    /// That it's done doesn't say that it reached them. Too soon after their last ring, or
    /// after they declined, it's refused with
    /// [`RateLimitKind::Rings`](yapp_protocol::http::RateLimitKind::Rings).
    pub async fn ring_again(&self, channel: ChannelId, user: UserId) -> Result<()> {
        if !self.server_rings_again() {
            return Err(ClientError::ServerOutdated);
        }
        Ok(self.shared.api.ring_again(channel, user).await?)
    }

    /// Since when each person whom someone in the call you're in in `channel` rang again is
    /// rung, unless they declined or came in since; not people you've blocked. Known, and
    /// changing, as [`Self::declined_in`] is. How long they ring is [`RINGS_FOR`].
    pub fn rung_again_in(&self, channel: ChannelId) -> Vec<(UserId, Instant)> {
        let said = self.last_words(channel).into_iter();
        let rung = said.filter(|said| matches!(said.word, Word::RungAgain { .. }));
        rung.map(|said| (said.user, said.at)).collect()
    }

    /// Until when the server leaves `user` in peace after what was said of them last in that
    /// call, as far as this device was told: none if nothing was.
    pub fn in_peace_until(&self, channel: ChannelId, user: UserId) -> Option<Instant> {
        let mut said = self.last_words(channel).into_iter();
        let said = said.find(|said| said.user == user)?;
        let rest = match said.word {
            Word::RungAgain { rest } => RINGS_FOR + rest,
            Word::Declined => REST_DECLINED,
        };
        Some(said.at + rest)
    }

    /// As if the server rang people again, or didn't, for tests of what's drawn.
    #[doc(hidden)]
    pub fn pretend_rings_again(&self, server: bool) {
        self.shared.rings_again.connected(server);
    }

    /// As if someone in the call in `channel` had rung `user` again at `at`, to leave them
    /// in peace for `rest` after it, for tests of what's drawn.
    #[doc(hidden)]
    pub fn pretend_rung_again(
        &self,
        channel: ChannelId,
        user: UserId,
        at: Instant,
        rest: Duration,
    ) {
        crate::declines::rung_again(&self.shared, channel, user, at, rest);
    }
}

/// The longest pause we take a server's word for: more than any it asks for.
const LONGEST_REST: Duration = Duration::from_secs(60 * 60);

/// How long someone is left in peace, as a server said it. One that says too much can't end
/// the app: a moment that far away is none.
pub(crate) fn rest(said: u64) -> Duration {
    Duration::from_secs(said).min(LONGEST_REST)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pause_without_end_is_an_hour() {
        assert_eq!(rest(10), Duration::from_secs(10));
        assert_eq!(rest(0), Duration::ZERO);
        assert_eq!(rest(u64::MAX), LONGEST_REST);
        assert!(
            Instant::now()
                .checked_add(RINGS_FOR + rest(u64::MAX))
                .is_some()
        );
    }
}
