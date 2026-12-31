//! Per-user rate limits, and a record of who hits them (M1 slice 9) so instance admins
//! can spot abuse or a limit set too low. The record is in memory only: recent hits since
//! the server started, bounded.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use time::OffsetDateTime;
use yapp_domain::UserId;
use yapp_protocol::http::RateLimitKind;

/// Hits kept at most; the oldest go first.
pub const MAX_HITS: usize = 500;
/// Repeats closer than this to the last are counted in one entry.
pub const MERGE_WITHIN: Duration = Duration::from_secs(60);

/// The key prefix a kind of limit counts under.
pub fn key_prefix(kind: RateLimitKind) -> &'static str {
    match kind {
        RateLimitKind::Messages => "user",
        RateLimitKind::Uploads => "upload",
        RateLimitKind::Presence => "presence",
        RateLimitKind::Search => "search",
        RateLimitKind::NewConversations => "dm",
        RateLimitKind::Reactions => "reaction",
        RateLimitKind::Gifs => "gif",
        RateLimitKind::Calls => "call",
        RateLimitKind::Voice => "voice",
        RateLimitKind::VoicePings => "voice_ping",
        RateLimitKind::CallSignals => "call_signal",
        RateLimitKind::Interactions => "interaction",
        RateLimitKind::Votes => "vote",
        RateLimitKind::ForumPosts => "forum_post",
        RateLimitKind::Reports => "report",
        RateLimitKind::SlowMode => "slow_mode",
        RateLimitKind::CrashReports => "crash_report",
        RateLimitKind::CallAnswers => "call_answer",
        RateLimitKind::Export => "export",
        RateLimitKind::Webhooks => "webhook",
        RateLimitKind::Apps => "apps",
        RateLimitKind::FriendRequests => "friend_request",
        RateLimitKind::VoiceHost => "voice_host",
        RateLimitKind::Rooms => "room",
        RateLimitKind::Waves => "wave",
        RateLimitKind::Sounds => "sound",
        RateLimitKind::Roles => "role",
        RateLimitKind::Asides => "aside",
        RateLimitKind::Games => "game",
        RateLimitKind::Rings => "ring",
        RateLimitKind::CallReactions => "call_reaction",
        RateLimitKind::ServerBusy => "server_busy",
        RateLimitKind::Unknown => "other",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub user: UserId,
    pub kind: RateLimitKind,
    pub count: u32,
    pub first_at: OffsetDateTime,
    pub last_at: OffsetDateTime,
}

#[derive(Default)]
pub struct HitLog {
    hits: Mutex<VecDeque<Hit>>,
}

impl HitLog {
    pub fn record(&self, user: UserId, kind: RateLimitKind, at: OffsetDateTime) {
        let mut hits = self.lock();
        let last = hits
            .iter_mut()
            .rev()
            .find(|h| h.user == user && h.kind == kind);
        if let Some(hit) = last
            && at - hit.last_at <= MERGE_WITHIN
        {
            hit.count = hit.count.saturating_add(1);
            hit.last_at = at;
            return;
        }
        if hits.len() == MAX_HITS {
            hits.pop_front();
        }
        hits.push_back(Hit {
            user,
            kind,
            count: 1,
            first_at: at,
            last_at: at,
        });
    }

    /// Newest first.
    pub fn recent(&self) -> Vec<Hit> {
        self.lock().iter().rev().cloned().collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<Hit>> {
        self.hits.lock().unwrap_or_else(|p| p.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeats_merge_and_the_log_stays_bounded() {
        let log = HitLog::default();
        let (a, b) = (UserId::new(), UserId::new());
        let t = OffsetDateTime::UNIX_EPOCH;
        let s = |n| t + time::Duration::seconds(n);
        log.record(a, RateLimitKind::Messages, s(0));
        log.record(a, RateLimitKind::Messages, s(30));
        log.record(a, RateLimitKind::Search, s(31));
        log.record(b, RateLimitKind::Messages, s(32));
        log.record(a, RateLimitKind::Messages, s(200));
        let recent = log.recent();
        let seen: Vec<(UserId, RateLimitKind, u32)> =
            recent.iter().map(|h| (h.user, h.kind, h.count)).collect();
        assert_eq!(
            seen,
            vec![
                (a, RateLimitKind::Messages, 1),
                (b, RateLimitKind::Messages, 1),
                (a, RateLimitKind::Search, 1),
                (a, RateLimitKind::Messages, 2),
            ]
        );
        assert_eq!((recent[3].first_at, recent[3].last_at), (s(0), s(30)));
        for i in 0..(MAX_HITS as i64 + 10) {
            log.record(UserId::new(), RateLimitKind::Uploads, s(1000 + i));
        }
        assert_eq!(log.recent().len(), MAX_HITS);
    }
}
