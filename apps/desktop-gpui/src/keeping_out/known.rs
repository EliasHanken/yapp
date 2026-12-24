//! Who is kept out of a channel, for the menus of people there: nobody is told when that
//! changes, so each menu asks again as it opens, and shows what was last said meanwhile.

use time::OffsetDateTime;
use yapp_client_core::ClientHandle;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::channel_bans::{ChannelBanDto, KEEP_OUT_MAX_MINUTES, KEEP_OUT_MIN_MINUTES};

/// How long someone is kept out, and why.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Term {
    /// `None`: until they're let back in.
    pub(super) until: Option<OffsetDateTime>,
    pub(super) reason: String,
}

impl Term {
    fn of(ban: &ChannelBanDto) -> Term {
        Term {
            until: ban.until,
            reason: ban.reason.clone(),
        }
    }

    /// What's left of it at `now`, in the minutes the server takes: `None` once it's over,
    /// `Some(None)` for no end. One about to end lasts the shortest there is.
    pub(super) fn left(&self, now: OffsetDateTime) -> Option<Option<u32>> {
        let Some(until) = self.until else {
            return Some(None);
        };
        let seconds = (until - now).whole_seconds();
        let minutes = u32::try_from(seconds).ok()?.div_ceil(60);
        (minutes > 0).then(|| Some(minutes.clamp(KEEP_OUT_MIN_MINUTES, KEEP_OUT_MAX_MINUTES)))
    }
}

/// What kept someone out right before that was changed: what Undo brings back.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Before {
    Nothing,
    This(Term),
    /// It couldn't be asked, so there's nothing to say what Undo would do.
    Unknown,
}

impl Before {
    /// Ask, as the last thing before the change: the menu may have been open for long.
    pub(super) async fn of(client: &ClientHandle, channel: ChannelId, user: UserId) -> Before {
        // What someone else changes between this answer and the change itself is missed.
        match client.channel_bans(channel).await {
            Ok(bans) => match bans.iter().find(|ban| ban.user.id == user) {
                Some(ban) => Before::This(Term::of(ban)),
                None => Before::Nothing,
            },
            Err(e) => {
                log::warn!("asking what Undo would bring back: {e}");
                Before::Unknown
            }
        }
    }
}

/// The people kept out of one channel, as the server last said.
#[derive(Default)]
pub(crate) struct KeptOutHere {
    channel: Option<ChannelId>,
    bans: Vec<ChannelBanDto>,
    /// How many times it was asked: an answer to an earlier one comes too late.
    asks: u64,
}

impl KeptOutHere {
    /// Start asking about `channel`. What's known of another is dropped.
    pub(crate) fn ask(&mut self, channel: ChannelId) -> u64 {
        if self.channel.replace(channel) != Some(channel) {
            self.bans.clear();
        }
        self.asks += 1;
        self.asks
    }

    /// The answer to the ask with this `number`; whether it's news.
    pub(crate) fn arrived(&mut self, number: u64, bans: Vec<ChannelBanDto>) -> bool {
        let news = number == self.asks && self.bans != bans;
        if news {
            self.bans = bans;
        }
        news
    }

    /// What keeps `user` out of `channel` now, as far as is known.
    pub(crate) fn term(&self, channel: ChannelId, user: UserId) -> Option<Term> {
        let mut bans = self.bans.iter().filter(|_| self.channel == Some(channel));
        let ban = bans.find(|ban| ban.user.id == user)?;
        let term = Term::of(ban);
        term.left(OffsetDateTime::now_utc()).map(|_| term)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use time::Duration;
    use yapp_protocol::http::UserDto;

    use super::*;

    pub(crate) fn a_ban(user: &UserDto, until: Option<OffsetDateTime>) -> ChannelBanDto {
        ChannelBanDto {
            user: user.clone(),
            banned_by: None,
            reason: "spam".into(),
            at: OffsetDateTime::now_utc(),
            until,
        }
    }

    #[test]
    fn a_term_is_put_back_for_as_long_as_was_left() {
        let now = OffsetDateTime::now_utc();
        let left = |seconds: i64| {
            let until = Some(now + Duration::seconds(seconds));
            let reason = String::new();
            Term { until, reason }.left(now)
        };
        assert_eq!(left(3_600), Some(Some(60)));
        assert_eq!(left(3_601), Some(Some(61)));
        assert_eq!(left(30), Some(Some(KEEP_OUT_MIN_MINUTES)));
        assert_eq!(left(0), None);
        assert_eq!(left(-5), None);
        let endless = Term {
            until: None,
            reason: String::new(),
        };
        assert_eq!(endless.left(now), Some(None));
    }

    #[test]
    fn only_the_last_answer_about_the_channel_counts() {
        let bob = crate::shell_fixture::person("Bob");
        let (plans, lobby) = (ChannelId::new(), ChannelId::new());
        let mut here = KeptOutHere::default();
        let first = here.ask(plans);
        let second = here.ask(plans);
        assert!(here.arrived(second, vec![a_ban(&bob, None)]));
        assert!(!here.arrived(first, Vec::new()), "too late");
        assert!(here.term(plans, bob.id).is_some());
        assert_eq!(here.term(lobby, bob.id), None);
        let over = OffsetDateTime::now_utc() - Duration::seconds(1);
        let third = here.ask(plans);
        here.arrived(third, vec![a_ban(&bob, Some(over))]);
        assert_eq!(here.term(plans, bob.id), None, "it ended by itself");
        here.ask(lobby);
        here.ask(plans);
        assert_eq!(here.term(plans, bob.id), None, "asked again from nothing");
    }
}
