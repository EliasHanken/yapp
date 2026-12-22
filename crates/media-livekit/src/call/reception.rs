//! Whether the media server receives your microphone, by its own word.
//!
//! What the SDK holds for published says nothing of that. It publishes in two steps, and
//! if a full reconnect comes in between (0.13, and still in 0.15), it told the session
//! before of the track and sends it in the new one: the server drops what comes, nobody
//! hears you, and nothing says so. But the server reports on every stream it receives,
//! about once a second (RTCP receiver reports), and never on one it drops.

use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::time::Duration;

use livekit::webrtc::stats::RtcStats;

/// How often the numbers are looked at. Longer than the pause between two packets of
/// silence (400 ms), so that a microphone that sends always has sent more.
const EVERY: Duration = Duration::from_millis(500);

/// So many looks with more sent and no report: it isn't received. Four seconds, so that a
/// few reports lost on the way don't look like it.
const UNANSWERED: u32 = 8;

/// So many looks in a row with nothing sent: it's muted, and there's nothing to learn.
const IDLE: u32 = 4;

/// What has been sent of your microphone in this session, and when the server last
/// reported on it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Numbers {
    packets: u64,
    reported: Option<i64>,
}

impl Numbers {
    /// From the stats of what you send.
    pub(super) fn of(stats: &[RtcStats]) -> Numbers {
        let mut sent = Numbers::default();
        for stat in stats {
            match stat {
                RtcStats::OutboundRtp(out) if out.stream.kind == "audio" => {
                    sent.packets += out.sent.packets_sent;
                }
                RtcStats::RemoteInboundRtp(report) if report.stream.kind == "audio" => {
                    sent.reported = sent.reported.max(Some(report.rtc.timestamp));
                }
                _ => {}
            }
        }
        sent
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reception {
    Received,
    NotReceived,
    /// Too little was sent to tell, or there's nothing to look at any more.
    Unknown,
}

/// Look at the numbers until they tell; `None` from `sent` ends it. `unanswered` counts
/// the looks with more sent and no report, and is kept by the caller: held to talk, a
/// microphone sends a moment at a time.
pub(super) async fn watch<N: Future<Output = Option<Numbers>>>(
    sent: impl Fn() -> N,
    unanswered: &AtomicU32,
) -> Reception {
    let Some(first) = sent().await else {
        return Reception::Unknown;
    };
    let (mut before, mut idle) = (first, 0);
    while idle < IDLE {
        tokio::time::sleep(EVERY).await;
        let Some(now) = sent().await else {
            return Reception::Unknown;
        };
        // Not just any report: one from before says nothing of now.
        if now.reported != first.reported {
            unanswered.store(0, SeqCst);
            return Reception::Received;
        }
        if now.packets == before.packets {
            idle += 1;
        } else {
            idle = 0;
            unanswered.fetch_add(1, SeqCst);
        }
        if unanswered.load(SeqCst) >= UNANSWERED {
            unanswered.store(0, SeqCst);
            return Reception::NotReceived;
        }
        before = now;
    }
    Reception::Unknown
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use livekit::webrtc::stats::{OutboundRtpStats, RemoteInboundRtpStats, dictionaries as d};
    use tokio::time::Instant;

    use super::*;

    /// What `watch` finds of a microphone that stands as `at` says after each look, and
    /// how long that took.
    async fn found(
        unanswered: &AtomicU32,
        at: impl Fn(u64) -> Option<(u64, Option<i64>)>,
    ) -> (Reception, Duration) {
        let (looks, from) = (Cell::new(0), Instant::now());
        let sent = || {
            let look = looks.replace(looks.get() + 1);
            let now = at(look).map(|(packets, reported)| Numbers { packets, reported });
            std::future::ready(now)
        };
        (watch(sent, unanswered).await, from.elapsed())
    }

    #[tokio::test(start_paused = true)]
    async fn one_the_server_reports_on_is_received() {
        let reported = |look| Some((look * 25, (look >= 2).then_some(7)));
        let (reception, took) = found(&AtomicU32::new(0), reported).await;
        assert_eq!(reception, Reception::Received);
        assert_eq!(took, EVERY * 2);
    }

    #[tokio::test(start_paused = true)]
    async fn one_that_sends_and_is_never_reported_on_isnt() {
        // Two packets a look: as little as silence sends.
        let (reception, took) = found(&AtomicU32::new(0), |look| Some((look * 2, None))).await;
        assert_eq!(reception, Reception::NotReceived);
        assert_eq!(took, Duration::from_secs(4));
        let old_report = |look| Some((look * 2, Some(7)));
        assert_eq!(
            found(&AtomicU32::new(0), old_report).await.0,
            Reception::NotReceived,
            "a report from before says nothing of now"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_muted_one_says_nothing_and_isnt_watched_for_long() {
        let (reception, took) = found(&AtomicU32::new(0), |_| Some((25, None))).await;
        assert_eq!(reception, Reception::Unknown);
        assert_eq!(took, EVERY * IDLE);
    }

    #[tokio::test(start_paused = true)]
    async fn held_to_talk_a_moment_at_a_time_it_adds_up() {
        let unanswered = AtomicU32::new(0);
        let a_second = |look: u64| Some((look.min(2) * 25, None));
        let mut found_out = Vec::new();
        for _ in 0..4 {
            found_out.push(found(&unanswered, a_second).await.0);
        }
        let unknown = Reception::Unknown;
        assert_eq!(
            found_out,
            [unknown, unknown, unknown, Reception::NotReceived]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_reconnect_meanwhile_ends_it() {
        let gone = |look| (look < 3).then_some((look * 25, None));
        assert_eq!(found(&AtomicU32::new(0), gone).await.0, Reception::Unknown);
    }

    #[test]
    fn only_audio_counts() {
        let stream = |kind: &str| d::RtpStreamStats {
            kind: kind.into(),
            ..Default::default()
        };
        let out = |kind, packets_sent| {
            RtcStats::OutboundRtp(OutboundRtpStats {
                stream: stream(kind),
                sent: d::SentRtpStreamStats {
                    packets_sent,
                    ..Default::default()
                },
                ..Default::default()
            })
        };
        let report = |kind, timestamp| {
            RtcStats::RemoteInboundRtp(RemoteInboundRtpStats {
                stream: stream(kind),
                rtc: d::RtcStats {
                    timestamp,
                    ..Default::default()
                },
                ..Default::default()
            })
        };
        let sent = |packets, reported| Numbers { packets, reported };
        assert_eq!(
            Numbers::of(&[out("audio", 3), out("video", 90), report("video", 5)]),
            sent(3, None)
        );
        assert_eq!(
            Numbers::of(&[out("audio", 3), report("audio", 5)]),
            sent(3, Some(5))
        );
    }
}
