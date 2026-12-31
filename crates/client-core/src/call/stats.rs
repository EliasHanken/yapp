//! How a call is doing (M2a slice 5): the numbers an engine measures, sampled about
//! once a second while a call is up, and a plain [`CallQuality`] read from them. Screen
//! shares' video is measured too ([`ShareVideo`], M2b), but [`CallQuality`] is about
//! the voice only.
//!
//! Sampling lives with the call in the driver: it starts when a call comes up, and ends
//! with it (hang-up, leaving, moving, shutting down), so nothing samples a call that's
//! gone. A sample that differs from the last is announced with
//! [`ClientEvent::CallStatsChanged`]; one that doesn't, isn't.

use std::time::Duration;

use tokio::time::Instant;
use yapp_domain::UserId;

use super::cut_off::{CutOffs, Unheard};
use super::{BoxFuture, Call, CallError, CallPath};
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

/// Where [`CallQuality`] draws its lines: (good up to, fair up to), inclusive.
///
/// Round trip to the media server, from ITU-T G.114 (05/2003), which puts one-way
/// mouth-to-ear delay below 150 ms as fine for nearly everyone and above 400 ms as
/// unacceptable. Your voice reaches someone through the media server: half your round
/// trip, then half theirs. With both on links alike that is about one round trip, before
/// buffering and coding add to it; so these are the least the delay is.
const ROUND_TRIP: (Duration, Duration) = (Duration::from_millis(150), Duration::from_millis(400));
/// Loss of what you hear, as a share. Good up to 1%, the target in Cisco's voice
/// guidance (Enterprise QoS Solution Reference Network Design Guide, "Voice"). Fair up
/// to 5%: our judgment of where Opus's loss concealment and in-band FEC (RFC 6716,
/// 2.1.7) stop hiding it well.
const LOSS: (f32, f32) = (0.01, 0.05);
/// Jitter of what you hear. Good up to 30 ms, the same Cisco guidance's target. Fair up
/// to twice that: our judgment of where the jitter buffer's added delay is heard.
const JITTER: (Duration, Duration) = (Duration::from_millis(30), Duration::from_millis(60));

/// After so many samples in a row to which nothing at all came, the connection is dead: three
/// seconds. While someone is heard, something comes several times a second, silences included.
const QUIET: u32 = 3;
/// The same while nobody is, as when you're alone or they're all muted: then there's only the
/// two ends asking each other whether they're there, every 2 to 2.5 s, and one of those may be
/// lost on the way.
const QUIET_WHEN_IDLE: u32 = 6;

/// How often a call is sampled, at most: a sample starts this long after the last ended.
const SAMPLE_EVERY: Duration = Duration::from_secs(1);
/// Past this an engine isn't answering; the last sample stands.
const SAMPLE_TIMEOUT: Duration = Duration::from_secs(2);

/// How what you hear arrives, from one person or from everyone together.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Reception {
    /// How unevenly packets arrive: RTP's interarrival jitter (RFC 3550, 6.4.1). From
    /// everyone together, the worst of them.
    pub jitter: Option<Duration>,
    /// The share of packets lost since the last sample, from 0 to 1.
    pub loss: Option<f32>,
    /// Audio received, in bits per second, since the last sample.
    pub bitrate: Option<u32>,
    /// How long audio played since the last sample waited in this device's jitter
    /// buffer, on average (webrtc-stats' `jitterBufferDelay` over
    /// `jitterBufferEmittedCount`). `None` when nothing played since: someone muted.
    pub jitter_buffer: Option<Duration>,
}

impl Reception {
    /// How well it arrives, by loss and jitter; `None` while neither is measured.
    pub(super) fn quality(&self) -> Option<CallQuality> {
        self.loss
            .map(|v| rate(v, LOSS))
            .max(self.jitter.map(|v| rate(v, JITTER)))
    }
}

/// What became of the frames your microphone sent through a neural network noise
/// suppressor ([`super::NoiseSuppression::Strong`]), which runs beside the audio and
/// can be late with a frame. A late frame goes out filled in from what the microphone
/// captured, turned down to the suppressor's level: heard as a short blur in speech at
/// worst, but many in a row mean the machine can't keep up.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NoiseFrames {
    /// Handed to the model, in 10 ms frames.
    pub frames: u64,
    /// Not back within the few milliseconds the engine waits for each, with the model
    /// free for it: counted against the model.
    pub late: u64,
    /// Not back either, but excused: right behind a frame that wasn't (the model still
    /// busy with that one), or among the first after the model (re)started.
    pub bursts: u64,
    /// That went out filled in: late or excused.
    pub stood_in: u64,
}

/// A screen share's video as it is sent or received. What isn't measured (yet) is
/// `None`, never zero.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ShareVideo {
    /// Video sent or received, in bits per second, since the last sample.
    pub bitrate: Option<u32>,
    /// Frames sent (yours) or decoded (others'), per second, since the last sample.
    pub frame_rate: Option<f32>,
    /// The size of the last frame sent or decoded, in pixels.
    pub size: Option<(u32, u32)>,
    /// Frames sent or decoded since the share began.
    pub frames: Option<u64>,
    /// Frames lost along the way since the share began. Yours: captured but never
    /// encoded (the encoder skips frames when short of time or bandwidth). Others':
    /// received but never shown (the decoder dropped them). Frames whose packets were
    /// lost on the network count on neither side.
    pub dropped: Option<u64>,
    /// Others' only: how it copes with what the network loses, since the share began.
    pub recovery: Option<ShareRecovery>,
}

/// How a share received copes with loss, in totals since it began: what was lost, what
/// was asked for again, and how often the picture froze. Shows why a share stalls.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ShareRecovery {
    /// Packets lost on the way.
    pub packets_lost: u64,
    /// Lost packets asked for again (NACKs).
    pub nacks: u64,
    /// Fresh keyframes asked for, when what came couldn't be decoded (PLIs).
    pub keyframes_asked: u64,
    /// Keyframes decoded.
    pub keyframes: u64,
    /// Times the picture froze, and for how long in all.
    pub freezes: u64,
    pub frozen: Duration,
    /// Repair packets (FlexFEC) received, from which lost packets are rebuilt without
    /// asking again, and their bytes: what the repairs cost.
    pub repairs: u64,
    pub repair_bytes: u64,
}

/// A call's numbers as an engine measures them, with people by the media server's name.
/// What it can't measure (yet: the first sample has nothing to compare with) is `None`,
/// never zero.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeasuredStats {
    /// To the media server and back; while they're heard directly, to the other person
    /// and back.
    pub round_trip: Option<Duration>,
    /// To the media server and back, whichever way is heard.
    pub server_round_trip: Option<Duration>,
    /// Which way what you hear comes, if the engine knows.
    pub path: Option<CallPath>,
    /// All that has come from the other end so far, sound or not: packets, its answers whether
    /// it's there, and its asking whether you are. It only ever grows while the connection is
    /// the same one, and never for long without, however quiet the call. `None`: not known.
    pub arrived: Option<u64>,
    /// Audio sent, in bits per second, since the last sample.
    pub sent_bitrate: Option<u32>,
    /// What you hear, from everyone together.
    pub received: Reception,
    /// The audio codec sent with, as its media type names it, such as "opus".
    pub codec: Option<String>,
    /// Your microphone's frames through the noise suppression model, if it ran.
    pub noise_frames: Option<NoiseFrames>,
    /// What you hear, from each person.
    pub people: Vec<MeasuredPerson>,
    /// Your screen share's video, while you share.
    pub share_sent: Option<ShareVideo>,
    /// Others' screen shares you receive (only those you watch), by their name.
    pub shares: Vec<MeasuredShare>,
    /// Others' cameras subscribed to, drawn or paused, by their name.
    pub cameras: Vec<MeasuredShare>,
}

/// One screen share you receive, with its sharer as an engine names them.
#[derive(Debug, Clone, PartialEq)]
pub struct MeasuredShare {
    /// For our rooms, a user id.
    pub identity: String,
    pub video: ShareVideo,
}

/// What you hear from one person, as an engine names them.
#[derive(Debug, Clone, PartialEq)]
pub struct MeasuredPerson {
    /// For our rooms, a user id.
    pub identity: String,
    /// The packets of their voice received so far, while there should be some: `None` while
    /// they're muted, or you've silenced them, or it isn't known.
    pub voice: Option<u64>,
    /// The bytes received so far of all else they send: their camera, their shares, and the
    /// shares' sound. While more comes, their connection isn't gone, whatever their voice does.
    pub besides_voice: u64,
    pub reception: Reception,
}

/// How your call is doing: what [`ClientHandle::call_stats`] gives. Values not measured
/// are `None`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CallStats {
    /// To the media server and back; while they're heard directly, to the other person
    /// and back.
    pub round_trip: Option<Duration>,
    /// To the media server and back, whichever way is heard: what others are told, since
    /// each hears you their own way.
    pub server_round_trip: Option<Duration>,
    /// Which way what you hear comes, if known.
    pub path: Option<CallPath>,
    /// Whether anything still comes from the other end.
    pub contact: CallContact,
    /// Audio sent, in bits per second.
    pub sent_bitrate: Option<u32>,
    /// What you hear, from everyone together.
    pub received: Reception,
    /// The audio codec sent with, such as "opus".
    pub codec: Option<String>,
    /// Your microphone's frames through the noise suppression model, if it ran.
    pub noise_frames: Option<NoiseFrames>,
    /// What you hear from each person, by user id order.
    pub people: Vec<PersonStats>,
    /// Your screen share's video, while you share.
    pub share_sent: Option<ShareVideo>,
    /// Others' screen shares you receive (only those you watch), by user id order.
    pub shares: Vec<ShareStats>,
    /// Others' cameras subscribed to, drawn or paused (a paused one receives nothing),
    /// by user id order.
    pub cameras: Vec<ShareStats>,
}

/// One screen share you receive in your call.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShareStats {
    /// Who shares it.
    pub user: UserId,
    pub video: ShareVideo,
}

/// What you hear from one person in your call.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PersonStats {
    pub user: UserId,
    /// Nothing of their voice comes any more, though it should and other things do.
    pub cut_off: bool,
    /// Nothing of it came since the last sample, though it should have. That may be your own
    /// connection.
    pub missed: bool,
    pub reception: Reception,
}

/// Whether a call's connection is alive, by what comes over it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CallContact {
    /// Not measured, or not yet.
    #[default]
    Unknown,
    Alive,
    /// Nothing at all comes any more: you hear nobody, and nobody hears you.
    Dead,
}

/// Follows a call's [`CallContact`] from sample to sample. It counts samples, not time: after the
/// computer slept, or was too busy to look, nothing was looked at either.
#[derive(Debug, Default)]
pub(super) struct Contacts {
    arrived: Option<u64>,
    /// Samples in a row to which nothing came.
    quiet: u32,
    /// Someone was heard as something last came.
    heard: bool,
}

impl Contacts {
    fn after(&mut self, sample: &MeasuredStats) -> CallContact {
        let Some(arrived) = sample.arrived else {
            *self = Contacts::default();
            return CallContact::Unknown;
        };
        // Less than before is a new connection's, or one that gave up a way it had tried: that
        // shows life once it grows.
        if self
            .arrived
            .replace(arrived)
            .is_none_or(|before| before < arrived)
        {
            self.heard = sample.received.bitrate.is_some_and(|bits| bits > 0);
            self.quiet = 0;
            return CallContact::Alive;
        }
        self.quiet = self.quiet.saturating_add(1);
        let most = if self.heard { QUIET } else { QUIET_WHEN_IDLE };
        match self.quiet >= most {
            true => CallContact::Dead,
            false => CallContact::Alive,
        }
    }
}

/// How a call sounds, roughly: what a coloured dot shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CallQuality {
    Good,
    /// Noticeable: a lag in conversation, or the odd dropout.
    Fair,
    /// Hard going: talking over each other, or words missing.
    Poor,
}

impl CallQuality {
    /// How a delay reads on the round trip's lines (`ROUND_TRIP`): a round trip, or how
    /// long someone's voice takes to reach you ([`super::PersonDelay::delay`]). For the
    /// second the lines are G.114's own, which are about one-way delay.
    pub fn of_delay(delay: Duration) -> CallQuality {
        rate(delay, ROUND_TRIP)
    }
}

impl CallStats {
    /// The worst of what round trip, loss and jitter say (the lines are drawn and
    /// sourced in this module's `ROUND_TRIP`, `LOSS` and `JITTER`); `None` while none of
    /// them is measured. On a dead connection they stand as they last were, so that says
    /// more than any of them.
    pub fn quality(&self) -> Option<CallQuality> {
        if self.contact == CallContact::Dead {
            return Some(CallQuality::Poor);
        }
        self.round_trip
            .map(CallQuality::of_delay)
            .max(self.received.quality())
    }

    /// Our rooms name people by user id; anyone else isn't someone we can show. `unheard` are
    /// those who should have been heard.
    fn of(measured: MeasuredStats, unheard: &Unheard) -> CallStats {
        let mut people: Vec<PersonStats> = measured
            .people
            .into_iter()
            .filter_map(|p| {
                Some(PersonStats {
                    user: p.identity.parse().ok()?,
                    cut_off: unheard.cut_off.contains(&p.identity),
                    missed: unheard.missed.contains(&p.identity),
                    reception: p.reception,
                })
            })
            .collect();
        people.sort_by_key(|p| p.user);
        let ours = |measured: Vec<MeasuredShare>| {
            let mut ours: Vec<ShareStats> = measured
                .into_iter()
                .filter_map(|s| {
                    Some(ShareStats {
                        user: s.identity.parse().ok()?,
                        video: s.video,
                    })
                })
                .collect();
            ours.sort_by_key(|s| s.user);
            ours
        };
        let shares = ours(measured.shares);
        let cameras = ours(measured.cameras);
        CallStats {
            round_trip: measured.round_trip,
            server_round_trip: measured.server_round_trip,
            path: measured.path,
            contact: CallContact::Unknown,
            sent_bitrate: measured.sent_bitrate,
            received: measured.received,
            codec: measured.codec,
            noise_frames: measured.noise_frames,
            people,
            share_sent: measured.share_sent,
            shares,
            cameras,
        }
    }
}

/// Where `value` falls between `(good, fair)`, both inclusive.
fn rate<T: PartialOrd>(value: T, (good, fair): (T, T)) -> CallQuality {
    if value <= good {
        CallQuality::Good
    } else if value <= fair {
        CallQuality::Fair
    } else {
        CallQuality::Poor
    }
}

/// Samples a call about once a second. Owned by the call it samples, so dropping that
/// call ends the sampling.
pub(super) struct Sampler {
    contacts: Contacts,
    contact: CallContact,
    cut_offs: CutOffs,
    next: Instant,
    pending: Option<BoxFuture<'static, Result<MeasuredStats, String>>>,
}

/// What a [`Sampler`] has for the driver.
pub(super) enum Sampling {
    /// Time to sample: [`Sampler::start`] it.
    Due,
    /// Boxed: a sample is much larger than `Due`, and comes once a second.
    Done(Box<Result<MeasuredStats, String>>),
}

impl Sampler {
    pub(super) fn new() -> Self {
        Sampler {
            contacts: Contacts::default(),
            contact: CallContact::Unknown,
            cut_offs: CutOffs::default(),
            next: Instant::now() + SAMPLE_EVERY,
            pending: None,
        }
    }

    /// Whether the call's connection is alive, as of the last sample.
    pub(super) fn contact(&self) -> CallContact {
        self.contact
    }

    /// The engine has connected anew: what was seen before says nothing of that.
    pub(super) fn connected_anew(&mut self) {
        self.contacts = Contacts::default();
        self.contact = CallContact::Unknown;
        self.cut_offs = CutOffs::default();
    }

    /// Resolves when a sample is due, or one under way is done. Cancel-safe: a sample
    /// under way stays under way.
    pub(super) async fn next(&mut self) -> Sampling {
        let Some(pending) = self.pending.as_mut() else {
            tokio::time::sleep_until(self.next).await;
            return Sampling::Due;
        };
        let result = pending.await;
        self.pending = None;
        self.next = Instant::now() + SAMPLE_EVERY;
        Sampling::Done(Box::new(result))
    }

    /// Ask `call` for its numbers now.
    pub(super) fn start(&mut self, call: &dyn Call) {
        let asked = call.stats();
        self.pending = Some(Box::pin(async move {
            match tokio::time::timeout(SAMPLE_TIMEOUT, asked).await {
                Ok(result) => result.map_err(|e: CallError| e.to_string()),
                Err(_) => Err("the engine took too long".into()),
            }
        }));
    }
}

/// A call came up: it has stats, none measured yet.
pub(super) fn began(sh: &Shared) {
    set(sh, Some(CallStats::default()));
}

/// The call ended: no stats.
pub(super) fn ended(sh: &Shared) {
    set(sh, None);
}

/// A sample came in from `sampler`; a failed one leaves the last standing, and doesn't say that
/// the connection is alive.
pub(super) fn sampled(sh: &Shared, sampler: &mut Sampler, sample: Result<MeasuredStats, String>) {
    match sample {
        Ok(mut measured) => {
            for person in &mut measured.people {
                let id = person.identity.parse::<UserId>().ok();
                let seat = id.and_then(|user| sh.voice.of(user));
                // To others only: their voice is kept from you, and comes again after.
                if seat.is_some_and(|seat| seat.aside.is_some_and(|aside| aside.talking)) {
                    person.voice = None;
                }
            }
            sampler.contact = sampler.contacts.after(&measured);
            let unheard = sampler.cut_offs.after(&measured);
            let stats = CallStats {
                contact: sampler.contact,
                ..CallStats::of(measured, &unheard)
            };
            set(sh, Some(stats));
        }
        Err(e) => {
            if sampler.contact == CallContact::Alive {
                sampler.contact = CallContact::Unknown;
            }
            tracing::debug!(error = %e, "couldn't measure the call");
        }
    }
}

fn set(sh: &Shared, stats: Option<CallStats>) {
    if sh.calls.set_stats(stats) {
        let _ = sh.events.send(ClientEvent::CallStatsChanged);
    }
}

impl ClientHandle {
    /// How your call is doing; `None` when no call is up. Changes come with
    /// [`ClientEvent::CallStatsChanged`], at most about once a second.
    pub fn call_stats(&self) -> Option<CallStats> {
        self.shared.calls.stats()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(ms: u64) -> Option<Duration> {
        Some(Duration::from_millis(ms))
    }

    fn ours(measured: MeasuredStats) -> CallStats {
        CallStats::of(measured, &Unheard::default())
    }

    fn quality(
        round_trip: Option<Duration>,
        loss: Option<f32>,
        jitter: Option<Duration>,
    ) -> Option<CallQuality> {
        CallStats {
            round_trip,
            received: Reception {
                jitter,
                loss,
                bitrate: None,
                jitter_buffer: None,
            },
            ..CallStats::default()
        }
        .quality()
    }

    #[test]
    fn nothing_measured_says_nothing() {
        assert_eq!(quality(None, None, None), None);
    }

    /// What comes of a sample each second: all that `arrived` until then, with sound or not.
    fn contacts(samples: &[(Option<u64>, bool)]) -> Vec<CallContact> {
        let mut contacts = Contacts::default();
        let sample = |(arrived, sound): &(Option<u64>, bool)| {
            contacts.after(&MeasuredStats {
                arrived: *arrived,
                received: Reception {
                    bitrate: Some(if *sound { 30_000 } else { 0 }),
                    ..Reception::default()
                },
                ..MeasuredStats::default()
            })
        };
        samples.iter().map(sample).collect()
    }

    #[test]
    fn a_call_nothing_comes_from_any_more_is_dead_in_three_seconds() {
        use CallContact::{Alive, Dead};
        let talking = [(Some(10), true), (Some(60), true)];
        let silence = [(Some(60), false); 4];
        let after = contacts(&[&talking[..], &silence, &[(Some(61), true)]].concat());
        assert_eq!(after, [Alive, Alive, Alive, Alive, Dead, Dead, Alive]);
    }

    /// Everyone is muted, or you're alone: only every third second or so something comes, and
    /// it may be lost once.
    #[test]
    fn a_quiet_call_isnt_dead() {
        let comes = |second: u64| Some(10 + second / 3 - u64::from(second / 3 == 5));
        let samples: Vec<_> = (0..40).map(|second| (comes(second), false)).collect();
        assert!(contacts(&samples).iter().all(|c| *c == CallContact::Alive));
        let silence = contacts(&[(Some(1), false); 7]);
        assert_eq!(silence[5..], [CallContact::Alive, CallContact::Dead]);
    }

    #[test]
    fn a_connection_made_anew_is_alive_and_one_that_isnt_measured_unknown() {
        let after = contacts(&[(Some(900), true), (Some(3), true), (None, false)]);
        assert_eq!(
            after,
            [CallContact::Alive, CallContact::Alive, CallContact::Unknown]
        );
        let never = contacts(&[(None, false); 9]);
        assert!(never.iter().all(|c| *c == CallContact::Unknown));
    }

    #[test]
    fn a_dead_call_is_poor_whatever_was_measured_last() {
        let stats = CallStats {
            round_trip: ms(1),
            contact: CallContact::Dead,
            ..CallStats::default()
        };
        assert_eq!(stats.quality(), Some(CallQuality::Poor));
    }

    #[test]
    fn round_trip_follows_g114() {
        assert_eq!(quality(ms(150), None, None), Some(CallQuality::Good));
        assert_eq!(quality(ms(151), None, None), Some(CallQuality::Fair));
        assert_eq!(quality(ms(400), None, None), Some(CallQuality::Fair));
        assert_eq!(quality(ms(401), None, None), Some(CallQuality::Poor));
        let of = |v| CallQuality::of_delay(Duration::from_millis(v));
        assert_eq!(
            [of(150), of(151), of(400), of(401)],
            [
                CallQuality::Good,
                CallQuality::Fair,
                CallQuality::Fair,
                CallQuality::Poor
            ],
            "a delay reads on the same lines"
        );
    }

    #[test]
    fn loss_up_to_one_percent_is_good_and_past_five_poor() {
        assert_eq!(quality(None, Some(0.0), None), Some(CallQuality::Good));
        assert_eq!(quality(None, Some(0.01), None), Some(CallQuality::Good));
        assert_eq!(quality(None, Some(0.011), None), Some(CallQuality::Fair));
        assert_eq!(quality(None, Some(0.05), None), Some(CallQuality::Fair));
        assert_eq!(quality(None, Some(0.051), None), Some(CallQuality::Poor));
    }

    #[test]
    fn jitter_up_to_30_ms_is_good_and_past_60_poor() {
        assert_eq!(quality(None, None, ms(30)), Some(CallQuality::Good));
        assert_eq!(quality(None, None, ms(31)), Some(CallQuality::Fair));
        assert_eq!(quality(None, None, ms(60)), Some(CallQuality::Fair));
        assert_eq!(quality(None, None, ms(61)), Some(CallQuality::Poor));
    }

    #[test]
    fn the_worst_one_decides() {
        assert_eq!(quality(ms(20), Some(0.0), ms(5)), Some(CallQuality::Good));
        assert_eq!(quality(ms(20), Some(0.03), ms(5)), Some(CallQuality::Fair));
        assert_eq!(quality(ms(500), Some(0.0), ms(5)), Some(CallQuality::Poor));
    }

    #[test]
    fn people_are_ours_only_in_user_order() {
        let (a, b) = (UserId::new(), UserId::new());
        let (first, second) = if a < b { (a, b) } else { (b, a) };
        let heard = |identity: String, bitrate| MeasuredPerson {
            identity,
            voice: None,
            besides_voice: 0,
            reception: Reception {
                bitrate: Some(bitrate),
                ..Reception::default()
            },
        };
        let stats = ours(MeasuredStats {
            people: vec![
                heard(second.to_string(), 2),
                heard("egress-bot".into(), 3),
                heard(first.to_string(), 1),
            ],
            ..MeasuredStats::default()
        });
        let people: Vec<_> = stats
            .people
            .iter()
            .map(|p| (p.user, p.reception.bitrate))
            .collect();
        assert_eq!(people, vec![(first, Some(1)), (second, Some(2))]);
    }

    #[test]
    fn shares_received_are_ours_only_in_user_order() {
        let (a, b) = (UserId::new(), UserId::new());
        let (first, second) = if a < b { (a, b) } else { (b, a) };
        let share = |identity: String, frames| MeasuredShare {
            identity,
            video: ShareVideo {
                frames: Some(frames),
                ..ShareVideo::default()
            },
        };
        let sent = ShareVideo {
            bitrate: Some(1_000_000),
            ..ShareVideo::default()
        };
        let stats = ours(MeasuredStats {
            share_sent: Some(sent),
            shares: vec![
                share(second.to_string(), 2),
                share("recorder-bot".into(), 3),
                share(first.to_string(), 1),
            ],
            ..MeasuredStats::default()
        });
        assert_eq!(stats.share_sent, Some(sent));
        let shares: Vec<_> = stats
            .shares
            .iter()
            .map(|s| (s.user, s.video.frames))
            .collect();
        assert_eq!(shares, vec![(first, Some(1)), (second, Some(2))]);
    }
}
