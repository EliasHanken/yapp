//! "Sending…" under a message that takes long to go. Most are gone well within half a second, and
//! saying it for a few milliseconds reads as a flicker. One that waits for Undo Send isn't late
//! before that's over: the note with its Undo says so meanwhile, and the row looks sent.
//!
//! When it's said is settled as the row is drawn for the first time, and told from then on by the
//! time everything moves by. The line makes room for itself, and the words' colour goes with it.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{Context, Window};
use yapp_client_core::cache::{DeliveryState, MessageView};

use crate::message_list::now_ms;
use crate::motion::{COLOUR, LEAVING, Moving, ROOM};
use crate::shell::Shell;

#[cfg(test)]
mod tests;

/// How long a message, or a reaction, may be on its way before its row says so.
pub(crate) const GRACE_MS: i64 = 500;
/// A clock that was set back may put the end of the wait years off.
const AT_MOST: Duration = Duration::from_secs(60);

/// The messages drawn since their channel was opened that weren't sent yet, by their local id.
#[derive(Default)]
pub(crate) struct StillSending(HashMap<i64, Waiting>);

struct Waiting {
    says_at: Instant,
    says: bool,
    line: Moving,
    grey: Moving,
}

/// How a row shows that it's still being sent.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Look {
    pub(crate) says: bool,
    /// How much of the line is there, and how grey the words are: 0 to 1.
    pub(crate) line: f32,
    pub(crate) grey: f32,
    moves: bool,
}

/// How long until `row` says it's still being sent, when the clock says `now_ms`.
fn says_in(row: &MessageView, now_ms: i64) -> Duration {
    let begins = row.held_until_ms.unwrap_or(row.created_at_ms);
    let says_at = begins.saturating_add(GRACE_MS);
    let left = u64::try_from(says_at.saturating_sub(now_ms)).unwrap_or(0);
    Duration::from_millis(left).min(AT_MOST)
}

impl StillSending {
    /// Another channel is open: what was drawn so far stands still when it's drawn again.
    pub(crate) fn forget(&mut self) {
        self.0.clear();
    }

    /// How `row` looks at `now`, and if it's new here and doesn't say it yet, how long until then.
    fn look(
        &mut self,
        row: &MessageView,
        now_ms: i64,
        now: Instant,
        still: bool,
    ) -> (Look, Option<Duration>) {
        let id = row.local_id;
        let waits = match row.state {
            DeliveryState::Pending => true,
            DeliveryState::Sent => false,
            // They have a line of their own, in its place.
            DeliveryState::Failed { .. } | DeliveryState::Held => {
                self.0.remove(&id);
                return (Look::default(), None);
            }
        };
        let mut says_in_while = None;
        if waits && !self.0.contains_key(&id) {
            let left = says_in(row, now_ms);
            let says = left.is_zero();
            says_in_while = (!says).then_some(left);
            let stands = Moving::share(f32::from(u8::from(says)), now);
            let waiting = Waiting {
                says_at: now + left,
                says,
                line: stands,
                grey: stands,
            };
            self.0.insert(id, waiting);
        }
        let Some(row) = self.0.get_mut(&id) else {
            return (Look::default(), None);
        };
        let look = row.at(waits, now, still);
        if !waits && !look.moves {
            self.0.remove(&id);
        }
        (look, says_in_while)
    }
}

impl Waiting {
    fn at(&mut self, waits: bool, now: Instant, still: bool) -> Look {
        let says = waits && now >= self.says_at;
        let goal = f32::from(u8::from(says));
        if still {
            self.line.stand(goal, now);
            self.grey.stand(goal, now);
        } else if says != self.says {
            self.line.go(goal, if says { ROOM } else { LEAVING }, now);
            self.grey.go(goal, COLOUR, now);
        }
        self.says = says;
        Look {
            says,
            line: self.line.at(now).clamp(0.0, 1.0),
            grey: self.grey.at(now).clamp(0.0, 1.0),
            moves: self.line.moves(now) || self.grey.moves(now),
        }
    }
}

impl Shell {
    /// How `row`, which is being drawn, shows that it's still being sent. It's drawn again when
    /// that changes.
    pub(crate) fn still_sending(
        &mut self,
        row: &MessageView,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Look {
        let (now, still) = (cx.background_executor().now(), cx.reduce_motion());
        let (look, says_in) = self.still_sending.look(row, now_ms(), now, still);
        if look.moves {
            window.request_animation_frame();
        }
        if let Some(wait) = says_in {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
        look
    }
}
