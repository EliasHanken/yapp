//! Screen shares' video, from libwebrtc's stats (M2b):
//!
//! - Yours: the `outbound-rtp` video stream (a share is our only video) while it is
//!   active, and the `media-source` that feeds it. Frames captured but never encoded
//!   are its drops.
//! - Others': each `inbound-rtp` video stream, put to its sharer by the track it feeds,
//!   as audio is. libwebrtc's `framesDropped` are its drops.
//!
//! Rates come from how the totals moved since the last sample, as for audio.

use std::collections::HashMap;
use std::time::Duration;

use livekit::webrtc::stats::RtcStats;
use yapp_client_core::call::{MeasuredShare, ShareRecovery, ShareVideo};

/// A video stream's totals at a sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Moved {
    bytes: u64,
    frames: u64,
}

/// Video totals from the last sample.
#[derive(Debug, Clone, Default)]
pub(crate) struct VideoTotals {
    sent: Option<Moved>,
    /// Each share received, by SSRC.
    received: HashMap<u32, Moved>,
}

/// Your share's video, others' shares received, and the totals for the next sample.
pub(super) fn measure(
    stats: &[&RtcStats],
    owners: &HashMap<String, String>,
    before: &VideoTotals,
    elapsed: Option<Duration>,
) -> (Option<ShareVideo>, Vec<MeasuredShare>, VideoTotals) {
    let mut totals = VideoTotals::default();
    // Frames captured, by the id of the video source they came from.
    let sources: HashMap<&str, u64> = stats
        .iter()
        .filter_map(|s| match s {
            RtcStats::MediaSource(source) if source.source.kind == "video" => {
                Some((source.rtc.id.as_str(), u64::from(source.video.frames)))
            }
            _ => None,
        })
        .collect();
    let mut sent = None;
    let mut shares = Vec::new();
    for stat in stats {
        match stat {
            // A sender stays in the stats once its share stopped: inactive, or without
            // a source. Only the one with a source is sending.
            RtcStats::OutboundRtp(out) if out.stream.kind == "video" && out.outbound.active => {
                let Some(captured) = sources.get(out.outbound.media_source_id.as_str()) else {
                    continue;
                };
                let now = Moved {
                    bytes: out.sent.bytes_sent,
                    frames: u64::from(out.outbound.frames_sent),
                };
                totals.sent = Some(now);
                let encoded = u64::from(out.outbound.frames_encoded);
                sent = Some(ShareVideo {
                    dropped: (*captured > 0).then(|| captured.saturating_sub(encoded)),
                    ..video(
                        now,
                        before.sent,
                        elapsed,
                        (out.outbound.frame_width, out.outbound.frame_height),
                    )
                });
            }
            RtcStats::InboundRtp(seen) if seen.stream.kind == "video" => {
                let now = Moved {
                    bytes: seen.inbound.bytes_received,
                    frames: u64::from(seen.inbound.frames_decoded),
                };
                totals.received.insert(seen.stream.ssrc, now);
                let Some(who) = owners.get(&seen.inbound.track_identifier) else {
                    continue;
                };
                let was = before.received.get(&seen.stream.ssrc).copied();
                let size = (seen.inbound.frame_width, seen.inbound.frame_height);
                let measured = video(now, was, elapsed, size);
                let inbound = &seen.inbound;
                let recovery = (seen.received.packets_received > 0).then(|| ShareRecovery {
                    packets_lost: u64::try_from(seen.received.packets_lost).unwrap_or(0),
                    nacks: u64::from(inbound.nack_count),
                    keyframes_asked: u64::from(inbound.pli_count),
                    keyframes: u64::from(inbound.key_frames_decoded),
                    freezes: u64::from(inbound.freeze_count),
                    frozen: Duration::try_from_secs_f64(inbound.total_freeze_duration)
                        .unwrap_or_default(),
                    repairs: inbound.fec_packets_received,
                    repair_bytes: inbound.fec_bytes_received,
                });
                shares.push(MeasuredShare {
                    identity: who.clone(),
                    video: ShareVideo {
                        dropped: measured.frames.map(|_| u64::from(inbound.frames_dropped)),
                        recovery,
                        ..measured
                    },
                });
            }
            _ => {}
        }
    }
    shares.sort_by(|a, b| a.identity.cmp(&b.identity));
    (sent, shares, totals)
}

/// A stream's video from its totals `now` and at the last sample (`was`), `elapsed`
/// ago. A stream that started over (its totals went down) has no rates yet.
fn video(
    now: Moved,
    was: Option<Moved>,
    elapsed: Option<Duration>,
    size: (u32, u32),
) -> ShareVideo {
    let was = was.filter(|was| now.bytes >= was.bytes && now.frames >= was.frames);
    let moved = was.zip(elapsed).map(|(was, e)| {
        let seconds = e.as_secs_f64();
        let bitrate = ((now.bytes - was.bytes) as f64 * 8.0 / seconds).round() as u32;
        let frame_rate = ((now.frames - was.frames) as f64 / seconds) as f32;
        (bitrate, frame_rate)
    });
    let shown = now.frames > 0;
    ShareVideo {
        bitrate: moved.map(|m| m.0),
        frame_rate: moved.map(|m| m.1),
        size: (shown && size.0 > 0 && size.1 > 0).then_some(size),
        frames: shown.then_some(now.frames),
        dropped: None,
        recovery: None,
    }
}

#[cfg(test)]
mod tests {
    use livekit::webrtc::stats::dictionaries as d;
    use livekit::webrtc::stats::{InboundRtpStats, MediaSourceStats, OutboundRtpStats};

    use super::*;

    fn rtc(id: &str) -> d::RtcStats {
        d::RtcStats {
            id: id.into(),
            timestamp: 0,
        }
    }

    /// Your share: frames captured, encoded and sent, and bytes sent.
    fn sharing(captured: u32, encoded: u32, sent: u32, bytes: u64) -> [RtcStats; 2] {
        [
            RtcStats::MediaSource(MediaSourceStats {
                rtc: rtc("SV2"),
                source: d::MediaSourceStats {
                    track_identifier: "TR_screen".into(),
                    kind: "video".into(),
                },
                video: d::VideoSourceStats {
                    width: 1280,
                    height: 720,
                    frames: captured,
                    frames_per_second: 30.0,
                },
                ..Default::default()
            }),
            RtcStats::OutboundRtp(OutboundRtpStats {
                rtc: rtc("OT2"),
                stream: d::RtpStreamStats {
                    ssrc: 2,
                    kind: "video".into(),
                    ..Default::default()
                },
                sent: d::SentRtpStreamStats {
                    packets_sent: bytes / 1_000,
                    bytes_sent: bytes,
                },
                outbound: d::OutboundRtpStreamStats {
                    media_source_id: "SV2".into(),
                    active: true,
                    frame_width: 1280,
                    frame_height: 720,
                    frames_encoded: encoded,
                    frames_sent: sent,
                    ..Default::default()
                },
            }),
        ]
    }

    /// A share received on `track`: frames decoded and dropped, and bytes received.
    fn watching(ssrc: u32, track: &str, decoded: u32, dropped: u32, bytes: u64) -> RtcStats {
        RtcStats::InboundRtp(InboundRtpStats {
            rtc: rtc(&format!("IT{ssrc}")),
            stream: d::RtpStreamStats {
                ssrc,
                kind: "video".into(),
                ..Default::default()
            },
            inbound: d::InboundRtpStreamStats {
                track_identifier: track.into(),
                bytes_received: bytes,
                frames_decoded: decoded,
                frames_dropped: dropped,
                frame_width: 1920,
                frame_height: 1080,
                ..Default::default()
            },
            ..Default::default()
        })
    }

    fn owners() -> HashMap<String, String> {
        HashMap::from([("TR_alice".to_owned(), "alice".to_owned())])
    }

    fn refs(stats: &[RtcStats]) -> Vec<&RtcStats> {
        stats.iter().collect()
    }

    #[test]
    fn your_share_has_rates_from_how_its_totals_moved_and_drops_from_frames_not_encoded() {
        let first = sharing(30, 30, 30, 100_000);
        let (sent, _, totals) = measure(&refs(&first), &owners(), &VideoTotals::default(), None);
        let sent = sent.expect("sharing");
        assert_eq!(
            (sent.bitrate, sent.frame_rate),
            (None, None),
            "nothing before"
        );
        assert_eq!(sent.size, Some((1280, 720)));
        assert_eq!((sent.frames, sent.dropped), (Some(30), Some(0)));

        let later = sharing(90, 87, 87, 600_000);
        let two_s = Some(Duration::from_secs(2));
        let (sent, _, _) = measure(&refs(&later), &owners(), &totals, two_s);
        let sent = sent.unwrap();
        assert_eq!(sent.bitrate, Some(2_000_000), "500 kB in 2 s");
        assert_eq!(sent.frame_rate, Some(28.5), "57 frames in 2 s");
        assert_eq!((sent.frames, sent.dropped), (Some(87), Some(3)));
    }

    #[test]
    fn a_share_stopped_is_no_longer_yours() {
        let mut stopped = sharing(90, 90, 90, 300_000);
        if let RtcStats::OutboundRtp(out) = &mut stopped[1] {
            out.outbound.active = false;
        }
        let (sent, _, _) = measure(&refs(&stopped), &owners(), &VideoTotals::default(), None);
        assert_eq!(sent, None, "inactive");

        let detached = sharing(90, 90, 90, 300_000);
        let (sent, _, _) = measure(
            &refs(&detached[1..]),
            &owners(),
            &VideoTotals::default(),
            None,
        );
        assert_eq!(sent, None, "its source gone");
    }

    #[test]
    fn a_share_received_is_put_to_its_sharer_with_the_decoders_drops() {
        let first = [watching(9, "TR_alice", 60, 1, 200_000)];
        let (_, shares, totals) = measure(&refs(&first), &owners(), &VideoTotals::default(), None);
        assert_eq!(shares.len(), 1);
        assert_eq!(shares[0].identity, "alice");
        assert_eq!(shares[0].video.bitrate, None);
        assert_eq!(shares[0].video.size, Some((1920, 1080)));
        assert_eq!(shares[0].video.dropped, Some(1));

        let later = [
            watching(9, "TR_alice", 120, 2, 450_000),
            watching(11, "TR_not_known", 5, 0, 1_000),
        ];
        let one_s = Some(Duration::from_secs(1));
        let (sent, shares, _) = measure(&refs(&later), &owners(), &totals, one_s);
        assert_eq!(sent, None, "not sharing");
        assert_eq!(shares.len(), 1, "only shares whose sharer is known");
        let video = shares[0].video;
        assert_eq!(video.bitrate, Some(2_000_000));
        assert_eq!(video.frame_rate, Some(60.0));
        assert_eq!((video.frames, video.dropped), (Some(120), Some(2)));
    }

    /// How a share received copes with loss: packets lost, retransmissions and fresh
    /// keyframes asked for, keyframes decoded, freezes (shown when a share stalls), and
    /// the repair packets that came with it.
    #[test]
    fn a_share_received_says_how_it_recovers_from_loss() {
        let mut seen = watching(9, "TR_alice", 60, 0, 200_000);
        if let RtcStats::InboundRtp(rtp) = &mut seen {
            rtp.received.packets_received = 180;
            rtp.received.packets_lost = 40;
            rtp.inbound.nack_count = 25;
            rtp.inbound.pli_count = 3;
            rtp.inbound.key_frames_decoded = 2;
            rtp.inbound.freeze_count = 1;
            rtp.inbound.total_freeze_duration = 1.5;
            rtp.inbound.fec_packets_received = 45;
            rtp.inbound.fec_bytes_received = 54_000;
        }
        let (_, shares, _) = measure(&refs(&[seen]), &owners(), &VideoTotals::default(), None);
        assert_eq!(
            shares[0].video.recovery,
            Some(ShareRecovery {
                packets_lost: 40,
                nacks: 25,
                keyframes_asked: 3,
                keyframes: 2,
                freezes: 1,
                frozen: Duration::from_millis(1500),
                repairs: 45,
                repair_bytes: 54_000,
            })
        );
        let (sent, _, _) = measure(
            &refs(&sharing(30, 30, 30, 100_000)),
            &owners(),
            &VideoTotals::default(),
            None,
        );
        assert_eq!(sent.unwrap().recovery, None, "only shares received");
    }

    #[test]
    fn a_share_not_decoded_yet_measures_nothing() {
        let none = [watching(9, "TR_alice", 0, 0, 0)];
        let (_, shares, _) = measure(&refs(&none), &owners(), &VideoTotals::default(), None);
        assert_eq!(shares[0].video, ShareVideo::default());
    }

    #[test]
    fn a_share_that_started_over_has_no_rate_until_the_next_sample() {
        let (_, _, totals) = measure(
            &refs(&sharing(300, 300, 300, 1_000_000)),
            &owners(),
            &VideoTotals::default(),
            None,
        );
        let again = sharing(30, 30, 30, 100_000);
        let one_s = Some(Duration::from_secs(1));
        let (sent, _, _) = measure(&refs(&again), &owners(), &totals, one_s);
        assert_eq!(sent.unwrap().bitrate, None);
    }
}
