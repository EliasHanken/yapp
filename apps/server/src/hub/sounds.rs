//! Playing a sound in a voice room (`soundboard.v1`): one at a time and so many a minute,
//! decided under the hub's lock, so of two presses at once one plays.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use yapp_domain::{ChannelId, SessionId, SoundId, UserId};
use yapp_protocol::gateway::ServerFrame;

use super::voice::Outbox;
use super::{Hub, encode};

/// A sound someone wants to play where they sit ([`Hub::play_sound`]).
#[derive(Debug, Clone, Copy)]
pub struct SoundPlayed {
    pub by: UserId,
    pub session: SessionId,
    pub room: ChannelId,
    pub sound: SoundId,
    /// How long it plays.
    pub length: Duration,
}

/// Why a sound wasn't played.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundRefused {
    /// The device doesn't hold a seat in the room.
    NotSeated,
    /// They may not speak there.
    MayNotSpeak,
    /// Another one is playing in the room, or it had as many as it may: so long until the
    /// next.
    Wait(Duration),
}

/// What was played in each room lately.
#[derive(Default)]
pub(super) struct Played {
    rooms: HashMap<ChannelId, Lately>,
}

struct Lately {
    /// When each began, oldest first.
    began: VecDeque<Instant>,
    /// When the last one is over.
    over: Instant,
}

impl Played {
    /// Count a sound of `length` beginning in `room` `now`, unless another is playing there
    /// or `max` began within `window`: then how long until one may.
    fn begin(
        &mut self,
        room: ChannelId,
        length: Duration,
        (max, window): (usize, Duration),
        now: Instant,
    ) -> Result<(), Duration> {
        let recent = |at: &Instant| now.duration_since(*at) < window;
        // Rooms long quiet go here, as nothing else would tell of them.
        self.rooms.retain(|_, lately| {
            while lately.began.front().is_some_and(|at| !recent(at)) {
                lately.began.pop_front();
            }
            !lately.began.is_empty() || lately.over > now
        });
        let lately = self.rooms.entry(room).or_insert_with(|| Lately {
            began: VecDeque::new(),
            over: now,
        });
        let silence = lately.over.saturating_duration_since(now);
        let place = match lately.began.front() {
            Some(oldest) if lately.began.len() >= max => window - now.duration_since(*oldest),
            _ => Duration::ZERO,
        };
        let wait = silence.max(place);
        if !wait.is_zero() {
            return Err(wait);
        }
        lately.began.push_back(now);
        lately.over = now + length;
        Ok(())
    }
}

impl Hub {
    /// Say in its room that `played` plays now, to the devices with a seat there that speak
    /// `soundboard.v1`: its player's too, and nobody's with a block between them. The caller
    /// checked the sound, and read what the player may do there just before. `limit` is how
    /// many a room may have in how long.
    pub fn play_sound(
        &self,
        played: SoundPlayed,
        limit: (usize, Duration),
        now: Instant,
    ) -> Result<(), SoundRefused> {
        let SoundPlayed { by, room, .. } = played;
        let mut out = Outbox::default();
        {
            let mut inner = self.write();
            match inner.seats.may_speak(by, played.session, room) {
                None => return Err(SoundRefused::NotSeated),
                Some(false) => return Err(SoundRefused::MayNotSpeak),
                Some(true) => {}
            }
            inner
                .sounds_played
                .begin(room, played.length, limit, now)
                .map_err(SoundRefused::Wait)?;
            let frame = ServerFrame::VoiceSound {
                channel_id: room,
                by,
                sound_id: played.sound,
            };
            let Some(text) = encode(&frame) else {
                return Ok(());
            };
            for (user, session) in inner.seats.devices_in(room) {
                if user == by || !inner.blocks.hidden(by, user) {
                    let conns = inner.device_conns(user, session);
                    out.deliver(conns.filter(|(_, c)| c.soundboard), &text);
                }
            }
        }
        self.finish_voice(out);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);
    const LIMIT: (usize, Duration) = (3, MINUTE);

    fn s(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[test]
    fn one_at_a_time_and_so_many_a_minute() {
        let (mut played, room, start) = (Played::default(), ChannelId::new(), Instant::now());
        let mut begin = |at: Duration| played.begin(room, s(5), LIMIT, start + at);
        assert_eq!(begin(s(0)), Ok(()));
        assert_eq!(begin(s(0)), Err(s(5)), "pressed at the same moment");
        assert_eq!(begin(s(3)), Err(s(2)), "the first plays still");
        assert_eq!(begin(s(5)), Ok(()));
        assert_eq!(begin(s(12)), Ok(()));
        assert_eq!(begin(s(14)), Err(s(46)), "three in this minute");
        assert_eq!(begin(s(59)), Err(s(1)));
        assert_eq!(begin(s(60)), Ok(()), "the first is a minute ago");
        assert_eq!(begin(s(61)), Err(s(4)), "the longer of the two waits");
    }

    #[test]
    fn rooms_count_on_their_own_and_quiet_ones_are_forgotten() {
        let (mut played, start) = (Played::default(), Instant::now());
        let (a, b) = (ChannelId::new(), ChannelId::new());
        assert_eq!(played.begin(a, s(5), LIMIT, start), Ok(()));
        assert_eq!(played.begin(b, s(5), LIMIT, start), Ok(()));
        assert_eq!(played.rooms.len(), 2);
        assert_eq!(played.begin(b, s(5), LIMIT, start + MINUTE), Ok(()));
        assert_eq!(played.rooms.len(), 1, "nothing in the first for a minute");
    }
}
