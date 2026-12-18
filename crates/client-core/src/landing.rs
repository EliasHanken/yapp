//! Where to open first after signing up with a link that names a channel (beta slice
//! 4). The channel is opened only once the workspace list has been stored here, so it's
//! held here if it still exists, and only soon after signing up, so it never takes
//! someone somewhere long after they've started looking around.

use std::time::{Duration, Instant};

use yapp_domain::ChannelId;

/// How long after signing up the landing channel may still be opened.
pub(crate) const WAIT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Landing {
    channel: ChannelId,
    since: Instant,
}

/// What to do with a landing now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// The workspace list hasn't arrived yet: ask again later.
    Wait,
    /// Open it, once.
    Open(ChannelId),
    /// Too late: forget it.
    Drop,
}

impl Landing {
    pub(crate) fn new(channel: ChannelId, since: Instant) -> Landing {
        Landing { channel, since }
    }

    /// `listed`: the workspace list has been stored since signing up.
    pub(crate) fn step(&self, listed: bool, now: Instant) -> Step {
        if now.saturating_duration_since(self.since) >= WAIT {
            Step::Drop
        } else if listed {
            Step::Open(self.channel)
        } else {
            Step::Wait
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_waits_for_the_workspace_list() {
        let (ch, t0) = (ChannelId::new(), Instant::now());
        let l = Landing::new(ch, t0);
        assert_eq!(l.step(false, t0 + Duration::from_secs(1)), Step::Wait);
        assert_eq!(l.step(true, t0 + Duration::from_secs(2)), Step::Open(ch));
    }

    #[test]
    fn it_never_opens_late() {
        let (ch, t0) = (ChannelId::new(), Instant::now());
        let l = Landing::new(ch, t0);
        assert_eq!(l.step(true, t0 + WAIT), Step::Drop);
        assert_eq!(l.step(false, t0 + WAIT * 3), Step::Drop);
    }
}
