//! Whether the media server receives a track you send, by its own word.
//!
//! What the SDK holds for published says nothing of that. It publishes in two steps, and
//! if a full reconnect comes in between (0.13, and still in 0.15), it told the session
//! before of the track and sends it in the new one: the server drops what comes, nobody
//! gets it, and nothing says so. Our copy tells the new one too (`third_party/README.md`);
//! this stays for whatever else has a track go unheard of. It can't find one that was given
//! another's place ([`crate::announcing`]), as the server does receive that. But the server reports on every stream it receives,
//! about once a second (RTCP receiver reports), and never on one it drops.
//!
//! When in doubt, a track is left alone: taking out one that works silences somebody. No
//! report says nothing by itself, as a stalled connection brings none either, while the
//! packets still count as sent. So it isn't received only if the server demonstrably
//! answers and demonstrably doesn't get it: see [`Unanswered`].
//!
//! A track can also have no line to the server at all, as the SDK never offered it one.
//! Nothing is sent then, as when it's muted, but a muted track has its line.
//!
//! Publishing the same track again doesn't put it right: LiveKit (1.14) has kept what came
//! unasked, and takes that for the track announced now, dead or not ([`crate::announcing`]).
//! A new track of the same source has an id of its own.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use livekit::prelude::Room;
use livekit::webrtc::stats::RtcStats;

/// How often the numbers are looked at. Longer than the pause between two packets of a
/// microphone's silence (400 ms), so that one that sends always has sent more.
const EVERY: Duration = Duration::from_millis(500);

/// After so many looks with more sent, a report is overdue: two seconds.
const OVERDUE: u32 = 4;

/// So many times it answered while a report was overdue: it doesn't receive the track. One
/// stall of the connection makes for one at most, as the report comes right after it.
const ANSWERS: u32 = 2;

/// So many looks without an answer: the connection stalls. It's asked every 2.5 s at least.
const STALLED: u32 = 7;

/// So many looks in a row with nothing sent: it's muted, and there's nothing to learn.
const IDLE: u32 = 4;

/// So many looks in a row without a line, and an answer meanwhile, so it isn't the
/// connection: an offer takes a moment. With no line nobody gets it, so it's not worth
/// waiting for more.
const LINELESS: u32 = 4;

/// How long the numbers may take: libwebrtc gives no answer at all if it's closed meanwhile.
const ASKING: Duration = Duration::from_secs(2);

/// What has been sent of a track in this session, when the server last reported on it, and
/// how often it `answered` whether the connection still works (ICE's checks): that proves
/// both ways, which packets that come from it wouldn't.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Numbers {
    packets: u64,
    pub(crate) reported: Option<i64>,
    answered: u64,
    /// The server was offered it.
    pub(crate) offered: bool,
    /// It's to be sent, and the connection has no line for it.
    pub(crate) lineless: bool,
}

impl Numbers {
    /// From the stats of what you send, for the track with libwebrtc's id `track`.
    pub(crate) fn of(stats: &[RtcStats], track: &str) -> Numbers {
        let sources: Vec<_> = stats
            .iter()
            .filter_map(|stat| match stat {
                RtcStats::MediaSource(source) if source.source.track_identifier == track => {
                    Some(&source.rtc.id)
                }
                _ => None,
            })
            .collect();
        let is_source = |id: &String| sources.contains(&id);
        let streams: Vec<_> = stats
            .iter()
            .filter_map(|stat| match stat {
                RtcStats::OutboundRtp(out) if is_source(&out.outbound.media_source_id) => Some(out),
                _ => None,
            })
            .collect();
        let reports = stats.iter().filter_map(|stat| match stat {
            RtcStats::RemoteInboundRtp(report)
                if (streams.iter()).any(|out| out.rtc.id == report.remote_inbound.local_id) =>
            {
                Some(report.rtc.timestamp)
            }
            _ => None,
        });
        Numbers {
            packets: streams.iter().map(|out| out.sent.packets_sent).sum(),
            reported: reports.max(),
            answered: answers(stats),
            offered: !streams.is_empty(),
            lineless: !sources.is_empty() && streams.is_empty(),
        }
    }
}

/// Over the path in use; the others tried on connecting carry nothing.
fn answers(stats: &[RtcStats]) -> u64 {
    let in_use = |id: &str| {
        stats.iter().any(|stat| match stat {
            RtcStats::Transport(way) => way.transport.selected_candidate_pair_id == id,
            _ => false,
        })
    };
    let answers = stats.iter().filter_map(|stat| match stat {
        RtcStats::CandidatePair(pair) if in_use(&pair.rtc.id) => {
            Some(pair.candidate_pair.responses_received)
        }
        _ => None,
    });
    answers.sum()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reception {
    Received,
    /// It's sent, and the server never says so.
    NotReceived,
    /// It isn't sent at all, for want of a line.
    NotSent,
    /// Too little was sent to tell, or there's nothing to look at any more.
    Unknown,
}

/// What speaks for the server not receiving a track, in one connection to it. Kept from
/// one [`watch`] to the next: held to talk, a microphone sends a moment at a time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Unanswered {
    /// The looks with more sent and no report, since the last of `answers`.
    looks: u32,
    /// How often the server answered with a report overdue.
    answers: u32,
}

impl Unanswered {
    #[cfg(test)]
    pub(crate) fn almost() -> Self {
        Unanswered {
            looks: OVERDUE,
            answers: ANSWERS - 1,
        }
    }

    fn look(&mut self, sent_more: bool, answered: bool) {
        self.looks += u32::from(sent_more);
        if answered && self.looks >= OVERDUE {
            self.looks = 0;
            self.answers += 1;
        }
    }
}

/// What `room` counts of what's sent; `None` if it can't say, or not in time.
pub(crate) async fn numbers_of(room: &Room) -> Option<Vec<RtcStats>> {
    in_time(room.get_stats())
        .await?
        .ok()
        .map(|stats| stats.publisher_stats)
}

/// What's `asked` of libwebrtc, unless it takes too long.
pub(crate) async fn in_time<T>(asked: impl Future<Output = T>) -> Option<T> {
    tokio::time::timeout(ASKING, asked).await.ok()
}

/// Look at the numbers until they tell; `None` from `sent` ends it.
pub(crate) async fn watch<N: Future<Output = Option<Numbers>>>(
    sent: impl Fn() -> N,
    unanswered: &Mutex<Unanswered>,
) -> Reception {
    let Some(first) = sent().await else {
        return Reception::Unknown;
    };
    let count = || unanswered.lock().unwrap_or_else(PoisonError::into_inner);
    let (mut before, mut idle, mut quiet) = (first, 0, 0);
    let (mut lineless, mut connected) = (0, false);
    while idle < IDLE {
        tokio::time::sleep(EVERY).await;
        let Some(now) = sent().await else {
            return Reception::Unknown;
        };
        // Not just any report: one from before says nothing of now.
        if now.reported != first.reported {
            *count() = Unanswered::default();
            return Reception::Received;
        }
        let (sent_more, answered) = (
            now.packets != before.packets,
            now.answered > before.answered,
        );
        (lineless, connected) = match now.lineless {
            true => (lineless + 1, connected || answered),
            false => (0, false),
        };
        if lineless >= LINELESS && connected {
            return Reception::NotSent;
        }
        idle = if sent_more || now.lineless {
            0
        } else {
            idle + 1
        };
        quiet = if answered { 0 } else { quiet + 1 };
        before = now;
        let mut count = count();
        if quiet >= STALLED {
            *count = Unanswered::default();
            continue;
        }
        count.look(sent_more, answered);
        if count.answers >= ANSWERS {
            *count = Unanswered::default();
            return Reception::NotReceived;
        }
    }
    Reception::Unknown
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use livekit::webrtc::stats::{
        CandidatePairStats, MediaSourceStats, OutboundRtpStats, RemoteInboundRtpStats,
        TransportStats, dictionaries as d,
    };
    use tokio::time::Instant;

    use super::*;

    /// How a microphone stands at one look.
    type At = (u64, Option<i64>, u64);

    fn unanswered() -> Mutex<Unanswered> {
        Mutex::default()
    }

    /// The server's answers up to `look`, as seldom as it's asked: every 2.5 s.
    fn answers(look: u64) -> u64 {
        look / 5
    }

    /// What `watch` finds of a microphone that stands as `at` says after each look, and
    /// how long that took; `None` if it's still looking after a minute.
    async fn found(
        unanswered: &Mutex<Unanswered>,
        at: impl Fn(u64) -> Option<At>,
    ) -> (Option<Reception>, Duration) {
        let (looks, from) = (Cell::new(0), Instant::now());
        let sent = || {
            let look = looks.replace(looks.get() + 1);
            let now = at(look).map(|(packets, reported, answered)| Numbers {
                packets,
                reported,
                answered,
                offered: true,
                lineless: false,
            });
            std::future::ready(now)
        };
        let found = tokio::time::timeout(Duration::from_secs(60), watch(sent, unanswered));
        (found.await.ok(), from.elapsed())
    }

    #[tokio::test(start_paused = true)]
    async fn one_the_server_reports_on_is_received() {
        let reported = |look| Some((look * 25, (look >= 2).then_some(7), answers(look)));
        let (reception, took) = found(&unanswered(), reported).await;
        assert_eq!(reception, Some(Reception::Received));
        assert_eq!(took, EVERY * 2);
    }

    #[tokio::test(start_paused = true)]
    async fn one_that_sends_and_is_never_reported_on_isnt() {
        // Two packets a look: as little as silence sends.
        let ignored = |look| Some((look * 2, None, answers(look)));
        let (reception, took) = found(&unanswered(), ignored).await;
        assert_eq!(reception, Some(Reception::NotReceived));
        assert_eq!(took, Duration::from_secs(5));
        let old_report = |look| Some((look * 2, Some(7), answers(look)));
        assert_eq!(
            found(&unanswered(), old_report).await.0,
            Some(Reception::NotReceived),
            "a report from before says nothing of now"
        );
    }

    /// Packets count as sent all through a stall, and nothing comes back.
    #[tokio::test(start_paused = true)]
    async fn a_server_that_doesnt_answer_at_all_says_nothing_of_the_microphone() {
        let stalled = |look| Some((look * 25, None, 3));
        assert_eq!(found(&unanswered(), stalled).await.0, None, "still looking");
    }

    /// However long that is, and whenever it begins before the first report.
    #[tokio::test(start_paused = true)]
    async fn a_microphone_is_left_alone_through_a_stall() {
        for begins in 0..=3 {
            for lasts in 1..=20 {
                let ends = begins + lasts;
                let through = |look: u64| {
                    let reported = look >= ends + 3;
                    let answered = match look {
                        _ if look < begins => answers(look),
                        _ if look < ends => answers(begins),
                        // Asked more often until it's well again.
                        _ => answers(begins) + 1 + look - ends,
                    };
                    Some((look * 25, reported.then_some(7), answered))
                };
                let (reception, _) = found(&unanswered(), through).await;
                let why = format!("{lasts} looks long, from {begins}");
                assert_eq!(reception, Some(Reception::Received), "{why}");
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_muted_one_says_nothing_and_isnt_watched_for_long() {
        let muted = |look| Some((25, None, answers(look)));
        let (reception, took) = found(&unanswered(), muted).await;
        assert_eq!(reception, Some(Reception::Unknown));
        assert_eq!(took, EVERY * IDLE);
    }

    /// Nothing is sent of it, muted or not; an offer on its way may still give it a line.
    #[tokio::test(start_paused = true)]
    async fn one_without_a_line_isnt_sent() {
        let without = |lines_at: u64, answers: fn(u64) -> u64| {
            let looks = Cell::new(0);
            move || {
                let look = looks.replace(looks.get() + 1);
                std::future::ready(Some(Numbers {
                    lineless: look < lines_at,
                    reported: (look > lines_at + 2).then_some(7),
                    answered: answers(look),
                    ..Numbers::default()
                }))
            }
        };
        let from = Instant::now();
        let never = watch(without(99, answers), &unanswered()).await;
        assert_eq!(never, Reception::NotSent);
        assert_eq!(from.elapsed(), Duration::from_millis(2500));
        let soon = watch(without(3, answers), &unanswered()).await;
        assert_eq!(soon, Reception::Received);
        let stalled = watch(without(30, |_| 3), &unanswered()).await;
        assert_eq!(stalled, Reception::Received, "after a stall");
    }

    #[tokio::test(start_paused = true)]
    async fn numbers_that_never_come_arent_waited_for() {
        let from = Instant::now();
        assert_eq!(in_time(std::future::pending::<()>()).await, None);
        assert_eq!(from.elapsed(), ASKING);
    }

    #[tokio::test(start_paused = true)]
    async fn held_to_talk_a_moment_at_a_time_it_adds_up() {
        let unanswered = unanswered();
        let a_second = |look: u64| Some((look.min(2) * 25, None, answers(look)));
        let mut said = 0;
        while found(&unanswered, a_second).await.0 == Some(Reception::Unknown) {
            said += 1;
        }
        assert_eq!(said, 3, "found out the fourth time");
    }

    /// Why it's counted anew for another connection: with the next answer, a microphone
    /// that works is taken for one that isn't received.
    #[tokio::test(start_paused = true)]
    async fn almost_enough_takes_no_more_than_an_answer() {
        let works = |look| Some((look * 25, (look >= 3).then_some(7), look));
        let almost = Mutex::new(Unanswered::almost());
        let (reception, took) = found(&almost, works).await;
        assert_eq!(reception, Some(Reception::NotReceived));
        assert_eq!(took, EVERY);
        let (reception, _) = found(&unanswered(), works).await;
        assert_eq!(reception, Some(Reception::Received));
    }

    #[tokio::test(start_paused = true)]
    async fn a_reconnect_meanwhile_ends_it() {
        let gone = |look| (look < 3).then_some((look * 25, None, answers(look)));
        let (reception, _) = found(&unanswered(), gone).await;
        assert_eq!(reception, Some(Reception::Unknown));
    }

    #[test]
    fn only_the_tracks_own_streams_count() {
        let rtc = |id: &str, timestamp| d::RtcStats {
            id: id.into(),
            timestamp,
        };
        let source = |id: &str, track: &str| {
            RtcStats::MediaSource(MediaSourceStats {
                rtc: rtc(id, 0),
                source: d::MediaSourceStats {
                    track_identifier: track.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
        };
        let out = |id: &str, source: &str, packets_sent| {
            RtcStats::OutboundRtp(OutboundRtpStats {
                rtc: rtc(id, 0),
                sent: d::SentRtpStreamStats {
                    packets_sent,
                    ..Default::default()
                },
                outbound: d::OutboundRtpStreamStats {
                    media_source_id: source.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
        };
        let report = |out: &str, timestamp| {
            RtcStats::RemoteInboundRtp(RemoteInboundRtpStats {
                rtc: rtc("a report", timestamp),
                remote_inbound: d::RemoteInboundRtpStreamStats {
                    local_id: out.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
        };
        let stats = [
            source("s1", "microphone"),
            source("s2", "camera"),
            out("microphone's", "s1", 3),
            out("small", "s2", 20),
            out("large", "s2", 70),
            // Left behind by a track taken out.
            out("nobody's", "", 500),
            report("nobody's", 9),
            report("small", 5),
            report("large", 6),
        ];
        let sent = |packets, reported| Numbers {
            packets,
            reported,
            offered: packets > 0,
            ..Numbers::default()
        };
        assert_eq!(Numbers::of(&stats, "microphone"), sent(3, None));
        assert_eq!(Numbers::of(&stats, "camera"), sent(90, Some(6)));
        assert_eq!(Numbers::of(&stats, "another"), sent(0, None));
        let share = Numbers::of(&[source("s1", "share")], "share");
        assert!(share.lineless && !share.offered, "to be sent, over nothing");
    }

    #[test]
    fn only_answers_over_the_path_in_use_count() {
        let rtc = |id: &str| d::RtcStats {
            id: id.into(),
            timestamp: 0,
        };
        let path = |id: &str, responses_received| {
            RtcStats::CandidatePair(CandidatePairStats {
                rtc: rtc(id),
                candidate_pair: d::CandidatePairStats {
                    responses_received,
                    ..Default::default()
                },
            })
        };
        let in_use = RtcStats::Transport(TransportStats {
            rtc: rtc("transport"),
            transport: d::TransportStats {
                selected_candidate_pair_id: "taken".into(),
                ..Default::default()
            },
        });
        let stats = [path("tried", 40), path("taken", 3), in_use];
        assert_eq!(Numbers::of(&stats, "microphone").answered, 3);
    }
}
