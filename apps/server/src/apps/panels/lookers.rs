//! Who looks at which panel, so that a new page is told to them alone
//! ([`super::telling`]). In memory: a restart forgets it, and each app asks again within a
//! minute.
//!
//! It says nothing of what they may see: someone may lose that while they look, so it's asked
//! again whenever they're told something.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use yapp_domain::{ChannelId, InstallationId, SessionId, UserId};

use crate::apps::bot::BotPrincipal;

/// Someone who asked for a page looks at it for this long. Their app asks again every minute
/// while it's on screen.
pub(super) const LOOKS_FOR: Duration = Duration::from_secs(90);

/// A panel in a channel.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Place {
    pub channel: ChannelId,
    pub installation: InstallationId,
    pub panel: String,
}

impl Place {
    /// `bot`'s own panel in `channel`.
    pub(super) fn of(bot: &BotPrincipal, channel: ChannelId, panel: &str) -> Place {
        Place {
            channel,
            installation: bot.installation,
            panel: panel.to_owned(),
        }
    }
}

/// The devices that look at each panel.
#[derive(Debug, Default)]
pub struct Lookers(Mutex<Looking>);

#[derive(Debug, Default)]
struct Looking {
    at: HashMap<Place, Looked>,
    swept: Option<Instant>,
}

#[derive(Debug, Default)]
struct Looked {
    /// Whose device it is, and when it last asked.
    by: HashMap<SessionId, (UserId, Instant)>,
    /// When they were last told of a new page.
    told: Option<Instant>,
    /// They will be, with whatever is on it by then.
    due: bool,
}

impl Looked {
    fn forget_gone(&mut self, now: Instant) {
        (self.by).retain(|_, (_, asked)| now.saturating_duration_since(*asked) < LOOKS_FOR);
    }
}

impl Lookers {
    fn lock(&self) -> MutexGuard<'_, Looking> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// `user` looks at `place` on their device `session`, from `now`.
    ///
    /// This is where those who stopped looking are forgotten, too: nothing is added elsewhere,
    /// so without a new look there's nothing more to forget than there was.
    pub(super) fn look(&self, place: Place, (user, session): (UserId, SessionId), now: Instant) {
        let mut looking = self.lock();
        let swept = *looking.swept.get_or_insert(now);
        if now.saturating_duration_since(swept) >= LOOKS_FOR {
            looking.swept = Some(now);
            looking.at.retain(|_, looked| {
                looked.forget_gone(now);
                looked.due || !looked.by.is_empty()
            });
        }
        let looked = looking.at.entry(place).or_default();
        looked.by.insert(session, (user, now));
    }

    /// `place` has a new page: how long to wait before those who look are told, `every` so
    /// often at most. `None` if nobody looks, or they'll be told already.
    pub(super) fn changed(&self, place: &Place, now: Instant, every: Duration) -> Option<Duration> {
        let mut looking = self.lock();
        let looked = looking.at.get_mut(place)?;
        looked.forget_gone(now);
        if looked.due || looked.by.is_empty() {
            return None;
        }
        looked.due = true;
        let since = |told| now.saturating_duration_since(told);
        Some((looked.told).map_or(Duration::ZERO, |told| every.saturating_sub(since(told))))
    }

    /// Those who look at `place` `now`, to tell them: a change after this is told anew.
    pub(super) fn to_tell(&self, place: &Place, now: Instant) -> Vec<(UserId, SessionId)> {
        let mut looking = self.lock();
        let Some(looked) = looking.at.get_mut(place) else {
            return Vec::new();
        };
        looked.forget_gone(now);
        looked.due = false;
        looked.told = Some(now);
        (looked.by.iter())
            .map(|(session, (user, _))| (*user, *session))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVERY: Duration = Duration::from_secs(3);

    fn place(panel: &str) -> Place {
        Place {
            channel: ChannelId::new(),
            installation: InstallationId::new(),
            panel: panel.into(),
        }
    }

    fn after(start: Instant, seconds: u64) -> Instant {
        start + Duration::from_secs(seconds)
    }

    #[test]
    fn changes_are_told_every_three_seconds_and_the_last_one_always() {
        let (lookers, start, here) = (Lookers::default(), Instant::now(), place("scores"));
        assert_eq!(lookers.changed(&here, start, EVERY), None, "nobody looks");
        let device = (UserId::new(), SessionId::new());
        lookers.look(here.clone(), device, start);
        assert_eq!(lookers.changed(&here, start, EVERY), Some(Duration::ZERO));
        assert_eq!(lookers.changed(&here, start, EVERY), None, "told already");
        assert_eq!(lookers.to_tell(&here, start), [device]);
        let wait = lookers.changed(&here, after(start, 1), EVERY);
        assert_eq!(wait, Some(Duration::from_secs(2)));
        assert_eq!(lookers.changed(&here, after(start, 2), EVERY), None);
        assert_eq!(lookers.to_tell(&here, after(start, 3)), [device]);
        let wait = lookers.changed(&here, after(start, 60), EVERY);
        assert_eq!(wait, Some(Duration::ZERO));
        assert_eq!(lookers.changed(&place("other"), start, EVERY), None);
    }

    #[test]
    fn a_device_looks_for_ninety_seconds_after_it_asked() {
        let (lookers, start, here) = (Lookers::default(), Instant::now(), place("scores"));
        let (ada, bo) = (UserId::new(), UserId::new());
        let (phone, laptop) = ((ada, SessionId::new()), (bo, SessionId::new()));
        lookers.look(here.clone(), phone, start);
        lookers.look(here.clone(), laptop, start);
        lookers.look(here.clone(), laptop, after(start, 60));
        assert_eq!(lookers.to_tell(&here, after(start, 89)).len(), 2);
        assert_eq!(lookers.to_tell(&here, after(start, 90)), [laptop]);
        assert_eq!(lookers.changed(&here, after(start, 150), EVERY), None);
        // Panels nobody looks at any more are forgotten.
        lookers.look(place("other"), phone, after(start, 200));
        assert_eq!(lookers.lock().at.len(), 1);
    }
}
