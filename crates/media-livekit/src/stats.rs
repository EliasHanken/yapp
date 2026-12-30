//! A call's numbers, from libwebrtc's stats (the W3C's webrtc-stats) to client-core's
//! [`MeasuredStats`].
//!
//! - Round trip: the ICE candidate pair in use (`currentRoundTripTime`, from STUN
//!   consent checks), else RTCP's (`remote-inbound-rtp`'s `roundTripTime`).
//! - What you hear: each `inbound-rtp` audio stream, put to a person by the track it
//!   feeds (`trackIdentifier` is that track's id). Jitter as RTP reports it; loss,
//!   bitrate and the jitter buffer's delay (`jitterBufferDelay` over
//!   `jitterBufferEmittedCount`) from how the totals moved since the last sample.
//! - The path: the media server's, or a direct connection's beside it: [`direct`].
//! - Whether the connection is alive: all that came over it, sound or not ([`Arrived`]).
//! - What you send: the `outbound-rtp` audio streams' bytes, and their codec.
//! - Screen shares' video, sent and received: [`share`].
//!
//! libwebrtc leaves out what it hasn't measured, and the SDK reads a missing field as
//! zero: so each value is only taken when its own count says it was measured (responses
//! to consent checks, RTCP round trips, packets received), and rates need a sample
//! before.

pub(crate) mod direct;
pub(crate) mod share;

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use livekit::webrtc::stats::RtcStats;
use yapp_client_core::call::{CallPath, MeasuredPerson, MeasuredShare, MeasuredStats, Reception};

/// Totals from the last sample, which the next one's rates are taken against.
#[derive(Debug, Clone, Default)]
pub(crate) struct Totals {
    at: Option<Instant>,
    /// Bytes of audio sent, all streams together.
    sent: Option<u64>,
    /// Each audio stream heard, by SSRC.
    heard: HashMap<u32, Heard>,
    arrived: Arrived,
    video: share::VideoTotals,
    /// Others' cameras received.
    cameras: share::VideoTotals,
}

#[derive(Debug, Clone, Copy)]
struct Heard {
    bytes: u64,
    packets: u64,
    /// RTP's cumulative count, which duplicates can make go down.
    lost: i64,
    /// Seconds audio waited in the jitter buffer, summed over every sample it emitted,
    /// and how many samples that was.
    buffered: f64,
    emitted: u64,
}

/// One sample from each peer connection's stats (`lists`, publisher first), with
/// Others' cameras received, measured as shares are, with `owners` naming who sends
/// each camera track (by its id); and their totals, kept in `totals` for the next.
/// Call before [`measure`], with the same `before`.
pub(crate) fn cameras(
    lists: &[&[RtcStats]],
    owners: &HashMap<String, String>,
    before: &Totals,
    now: Instant,
) -> (Vec<MeasuredShare>, share::VideoTotals) {
    let elapsed = before
        .at
        .map(|at| now.saturating_duration_since(at))
        .filter(|e| !e.is_zero());
    // Inbound only: what you send is no camera of others'.
    let inbound: Vec<&RtcStats> = lists
        .iter()
        .flat_map(|list| list.iter())
        .filter(|s| matches!(s, RtcStats::InboundRtp(_)))
        .collect();
    let (_, cameras, totals) = share::measure(&inbound, owners, &before.cameras, elapsed);
    (cameras, totals)
}

impl Totals {
    /// Others' cameras' totals, from [`cameras`].
    pub(crate) fn set_cameras(&mut self, cameras: share::VideoTotals) {
        self.cameras = cameras;
    }
}

/// `stats` less the audio of the tracks in `sounds`, received or sent.
pub(crate) fn without_sounds(stats: Vec<RtcStats>, sounds: &HashSet<String>) -> Vec<RtcStats> {
    let sources: HashSet<String> = stats
        .iter()
        .filter_map(|s| match s {
            RtcStats::MediaSource(m) => {
                Some(m).filter(|m| sounds.contains(&m.source.track_identifier))
            }
            _ => None,
        })
        .map(|m| m.rtc.id.clone())
        .collect();
    let mut stats = stats;
    stats.retain(|s| match s {
        RtcStats::InboundRtp(heard) => !sounds.contains(&heard.inbound.track_identifier),
        RtcStats::OutboundRtp(out) => !sources.contains(&out.outbound.media_source_id),
        _ => true,
    });
    stats
}

/// `owners` naming who sends each remote track, audio or video (by its id). Returns the numbers and the
/// totals for the next sample.
pub(crate) fn measure(
    lists: &[&[RtcStats]],
    owners: &HashMap<String, String>,
    before: &Totals,
    now: Instant,
) -> (MeasuredStats, Totals) {
    let elapsed = before
        .at
        .map(|at| now.saturating_duration_since(at))
        .filter(|e| !e.is_zero());
    let mut totals = Totals {
        at: Some(now),
        arrived: Arrived::since(&before.arrived, lists),
        ..Totals::default()
    };

    let mut everyone = Tally::default();
    let mut people: HashMap<&str, Tally> = HashMap::new();
    for stats in lists.iter().flat_map(|list| list.iter()) {
        match stats {
            RtcStats::OutboundRtp(out) if out.stream.kind == "audio" => {
                *totals.sent.get_or_insert(0) += out.sent.bytes_sent;
            }
            RtcStats::InboundRtp(heard) if heard.stream.kind == "audio" => {
                let now_heard = Heard {
                    bytes: heard.inbound.bytes_received,
                    packets: heard.received.packets_received,
                    lost: heard.received.packets_lost,
                    buffered: heard.inbound.jitter_buffer_delay,
                    emitted: heard.inbound.jitter_buffer_emitted_count,
                };
                totals.heard.insert(heard.stream.ssrc, now_heard);
                let was = before.heard.get(&heard.stream.ssrc);
                let stream = Stream::of(heard.received.jitter, now_heard, was, elapsed);
                everyone.add(&stream);
                if let Some(who) = owners.get(&heard.inbound.track_identifier) {
                    people.entry(who).or_default().add(&stream);
                }
            }
            _ => {}
        }
    }

    let sent_bitrate = match (totals.sent, before.sent, elapsed) {
        (Some(now), Some(was), Some(elapsed)) if now >= was => Some(bitrate(now - was, elapsed)),
        _ => None,
    };
    let mut people: Vec<MeasuredPerson> = people
        .into_iter()
        .map(|(who, tally)| MeasuredPerson {
            identity: who.to_owned(),
            // The caller knows which voices should come ([`voice_packets`]).
            voice: None,
            besides_voice: 0,
            reception: tally.reception(),
        })
        .collect();
    people.sort_by(|a, b| a.identity.cmp(&b.identity));
    let all: Vec<&RtcStats> = lists.iter().flat_map(|list| list.iter()).collect();
    let (share_sent, shares, video) = share::measure(&all, owners, &before.video, elapsed);
    totals.video = video;
    let to_server = lists.iter().find_map(|list| round_trip(list));
    let measured = MeasuredStats {
        round_trip: to_server,
        server_round_trip: to_server,
        path: Some(CallPath::Relay),
        arrived: totals.arrived.known(),
        sent_bitrate,
        received: everyone.reception(),
        codec: lists.iter().find_map(|list| codec(list)),
        // Not from libwebrtc: the call adds it (`crate::call`).
        noise_frames: None,
        people,
        share_sent,
        shares,
        // Measured apart ([`cameras`]).
        cameras: Vec::new(),
    };
    (measured, totals)
}

/// Of each person the packets that came of their voice so far, from the tracks in `voices`,
/// which name whose each is (by its id).
pub(crate) fn voice_packets(
    lists: &[&[RtcStats]],
    voices: &HashMap<String, String>,
) -> HashMap<String, u64> {
    let mut packets = HashMap::new();
    for stats in lists.iter().flat_map(|list| list.iter()) {
        if let RtcStats::InboundRtp(heard) = stats
            && let Some(who) = voices.get(&heard.inbound.track_identifier)
        {
            *packets.entry(who.clone()).or_insert(0) += heard.received.packets_received;
        }
    }
    packets
}

/// Of each person the bytes that came of what's in `tracks`, which name whose each is (by its
/// id). Bytes and not packets: the media server sends empty ones on its own to find out how
/// much gets through.
pub(crate) fn bytes_of(
    lists: &[&[RtcStats]],
    tracks: &HashMap<String, String>,
) -> HashMap<String, u64> {
    let mut bytes = HashMap::new();
    for stats in lists.iter().flat_map(|list| list.iter()) {
        if let RtcStats::InboundRtp(received) = stats
            && let Some(who) = tracks.get(&received.inbound.track_identifier)
        {
            *bytes.entry(who.clone()).or_insert(0) += received.inbound.bytes_received;
        }
    }
    bytes
}

/// One audio stream heard, since the last sample.
struct Stream {
    jitter: Option<f64>,
    /// Bytes received, and over how long; `None` without a sample before.
    bytes: Option<(u64, Duration)>,
    /// Packets lost and expected; `None` without a sample before.
    packets: Option<(u64, u64)>,
    /// Seconds waited in the jitter buffer, summed over the samples emitted, and how
    /// many; `None` without a sample before.
    buffered: Option<(f64, u64)>,
}

impl Stream {
    fn of(jitter: f64, now: Heard, was: Option<&Heard>, elapsed: Option<Duration>) -> Stream {
        // A stream that started over (its totals went down) is new: no rate yet.
        let was = was.filter(|was| now.bytes >= was.bytes && now.packets >= was.packets);
        let bytes = was.zip(elapsed).map(|(was, e)| (now.bytes - was.bytes, e));
        let packets = was.map(|was| {
            let lost = u64::try_from(now.lost - was.lost).unwrap_or(0);
            (lost, lost + (now.packets - was.packets))
        });
        let buffered = was
            .filter(|was| now.emitted >= was.emitted && now.buffered >= was.buffered)
            .map(|was| (now.buffered - was.buffered, now.emitted - was.emitted));
        Stream {
            jitter: (now.packets > 0).then_some(jitter),
            bytes,
            packets,
            buffered,
        }
    }
}

/// Streams heard, added up: from one person or from everyone.
#[derive(Default)]
struct Tally {
    jitter: Option<f64>,
    bits_per_second: Option<f64>,
    /// Packets lost and expected.
    packets: Option<(u64, u64)>,
    /// Seconds waited in the jitter buffer, summed over the samples emitted, and how many.
    buffered: Option<(f64, u64)>,
}

impl Tally {
    fn add(&mut self, stream: &Stream) {
        if let Some(jitter) = stream.jitter {
            self.jitter = Some(self.jitter.map_or(jitter, |worst| worst.max(jitter)));
        }
        if let Some((bytes, elapsed)) = stream.bytes {
            let rate = bytes as f64 * 8.0 / elapsed.as_secs_f64();
            *self.bits_per_second.get_or_insert(0.0) += rate;
        }
        if let Some((lost, expected)) = stream.packets {
            let sum = self.packets.get_or_insert((0, 0));
            *sum = (sum.0 + lost, sum.1 + expected);
        }
        if let Some((waited, emitted)) = stream.buffered {
            let sum = self.buffered.get_or_insert((0.0, 0));
            *sum = (sum.0 + waited, sum.1 + emitted);
        }
    }

    fn reception(&self) -> Reception {
        Reception {
            jitter: self.jitter.and_then(seconds),
            loss: self
                .packets
                .filter(|(_, expected)| *expected > 0)
                .map(|(lost, expected)| (lost as f64 / expected as f64) as f32),
            bitrate: self.bits_per_second.map(|b| b.round() as u32),
            // Nothing played since the last sample (someone muted): nothing to say.
            jitter_buffer: self
                .buffered
                .filter(|(_, emitted)| *emitted > 0)
                .and_then(|(waited, emitted)| seconds(waited / emitted as f64)),
        }
    }
}

fn bitrate(bytes: u64, elapsed: Duration) -> u32 {
    (bytes as f64 * 8.0 / elapsed.as_secs_f64()).round() as u32
}

fn seconds(s: f64) -> Option<Duration> {
    Duration::try_from_secs_f64(s).ok()
}

/// What came over the connections, by every pair of addresses they tried.
#[derive(Debug, Clone, Default)]
struct Arrived {
    /// All of it so far. A pair that is given up takes its own count along, so the sum over
    /// the pairs there are can fall while plenty comes.
    all: u64,
    /// Each pair's count, by its connection's place among the lists and its id.
    pairs: HashMap<(usize, String), u64>,
}

impl Arrived {
    /// Packets, whatever is in them, the answers to our checks, and the other end's checks.
    fn since(before: &Arrived, lists: &[&[RtcStats]]) -> Arrived {
        let mut now = Arrived {
            all: before.all,
            pairs: HashMap::new(),
        };
        for (place, list) in lists.iter().enumerate() {
            for stats in list.iter() {
                let RtcStats::CandidatePair(pair) = stats else {
                    continue;
                };
                let of = &pair.candidate_pair;
                let count = of.packets_received + of.responses_received + of.requests_received;
                let id = (place, pair.rtc.id.clone());
                let was = before.pairs.get(&id).copied().unwrap_or(0);
                now.all += count.saturating_sub(was);
                now.pairs.insert(id, count);
            }
        }
        now
    }

    /// `None` while there's no connection to count for.
    fn known(&self) -> Option<u64> {
        (!self.pairs.is_empty()).then_some(self.all)
    }
}

/// To the media server and back: the candidate pair in use, once a consent check was
/// answered; else RTCP's, once measured.
fn round_trip(list: &[RtcStats]) -> Option<Duration> {
    let in_use: Vec<&str> = list
        .iter()
        .filter_map(|s| match s {
            RtcStats::Transport(t) => Some(t.transport.selected_candidate_pair_id.as_str()),
            _ => None,
        })
        .collect();
    let pair = list.iter().find_map(|s| match s {
        RtcStats::CandidatePair(pair)
            if in_use.contains(&pair.rtc.id.as_str())
                && pair.candidate_pair.responses_received > 0 =>
        {
            seconds(pair.candidate_pair.current_round_trip_time)
        }
        _ => None,
    });
    pair.or_else(|| {
        list.iter().find_map(|s| match s {
            RtcStats::RemoteInboundRtp(r) if r.remote_inbound.round_trip_time_measurements > 0 => {
                seconds(r.remote_inbound.round_trip_time)
            }
            _ => None,
        })
    })
}

/// The codec audio is sent with, else the one it's heard with: "opus" for
/// "audio/opus".
fn codec(list: &[RtcStats]) -> Option<String> {
    let codec_of = |id: &str| {
        list.iter().find_map(|s| match s {
            RtcStats::Codec(c) if c.rtc.id == id => {
                let mime = &c.codec.mime_type;
                let name = mime.split_once('/').map_or(mime.as_str(), |(_, name)| name);
                (!name.is_empty()).then(|| name.to_ascii_lowercase())
            }
            _ => None,
        })
    };
    let sent = list.iter().find_map(|s| match s {
        RtcStats::OutboundRtp(out) if out.stream.kind == "audio" => codec_of(&out.stream.codec_id),
        _ => None,
    });
    sent.or_else(|| {
        list.iter().find_map(|s| match s {
            RtcStats::InboundRtp(heard) if heard.stream.kind == "audio" => {
                codec_of(&heard.stream.codec_id)
            }
            _ => None,
        })
    })
}

#[cfg(test)]
mod tests {
    use livekit::webrtc::stats::dictionaries as d;
    use livekit::webrtc::stats::{
        CandidatePairStats, CodecStats, InboundRtpStats, OutboundRtpStats, RemoteInboundRtpStats,
        TransportStats,
    };

    use super::*;

    fn rtc(id: &str) -> d::RtcStats {
        d::RtcStats {
            id: id.into(),
            timestamp: 0,
        }
    }

    /// An audio stream heard on `track`: its totals and jitter (s).
    fn heard(ssrc: u32, track: &str, bytes: u64, packets: u64, lost: i64, jitter: f64) -> RtcStats {
        RtcStats::InboundRtp(InboundRtpStats {
            rtc: rtc(&format!("IT{ssrc}")),
            stream: d::RtpStreamStats {
                ssrc,
                kind: "audio".into(),
                codec_id: "CIT111".into(),
                ..Default::default()
            },
            received: d::ReceivedRtpStreamStats {
                packets_received: packets,
                packets_lost: lost,
                jitter,
            },
            inbound: d::InboundRtpStreamStats {
                track_identifier: track.into(),
                bytes_received: bytes,
                ..Default::default()
            },
        })
    }

    /// [`heard`], with the jitter buffer's running totals: seconds waited, summed over
    /// the samples emitted, and how many.
    fn heard_buffered(ssrc: u32, track: &str, packets: u64, waited: f64, emitted: u64) -> RtcStats {
        let RtcStats::InboundRtp(mut stats) = heard(ssrc, track, packets * 100, packets, 0, 0.0)
        else {
            unreachable!()
        };
        stats.inbound.jitter_buffer_delay = waited;
        stats.inbound.jitter_buffer_emitted_count = emitted;
        RtcStats::InboundRtp(stats)
    }

    /// While one of someone's tracks takes the place of another, both count. One that isn't
    /// among the voices, such as someone's who is muted, doesn't.
    #[test]
    fn a_persons_voice_is_counted_over_all_its_tracks() {
        let list = [
            heard(1, "before", 100, 10, 0, 0.0),
            heard(2, "after", 100, 3, 0, 0.0),
            heard(3, "muted", 100, 7, 0, 0.0),
        ];
        let voices = [("before", "ada"), ("after", "ada")];
        let voices = voices.map(|(track, who)| (track.to_owned(), who.to_owned()));
        let packets = voice_packets(&[&list[..2], &list[2..]], &voices.into());
        assert_eq!(packets, HashMap::from([("ada".to_owned(), 13)]));
    }

    #[test]
    fn what_comes_of_someone_besides_their_voice_is_counted_together() {
        let list = [
            heard(1, "camera", 5_000, 10, 0, 0.0),
            heard(2, "share", 300, 3, 0, 0.0),
            heard(3, "voice", 100, 7, 0, 0.0),
        ];
        let tracks = [("camera", "ada"), ("share", "ada")];
        let tracks = tracks.map(|(track, who)| (track.to_owned(), who.to_owned()));
        let bytes = bytes_of(&[&list[..1], &list[1..]], &tracks.into());
        assert_eq!(bytes, HashMap::from([("ada".to_owned(), 5_300)]));
    }

    fn sent(bytes: u64) -> RtcStats {
        RtcStats::OutboundRtp(OutboundRtpStats {
            rtc: rtc("OT1"),
            stream: d::RtpStreamStats {
                ssrc: 1,
                kind: "audio".into(),
                codec_id: "COT111".into(),
                ..Default::default()
            },
            sent: d::SentRtpStreamStats {
                packets_sent: bytes / 100,
                bytes_sent: bytes,
            },
            ..Default::default()
        })
    }

    fn codec(id: &str, mime: &str) -> RtcStats {
        RtcStats::Codec(CodecStats {
            rtc: rtc(id),
            codec: d::CodecStats {
                mime_type: mime.into(),
                ..Default::default()
            },
        })
    }

    /// The transport and the candidate pair it uses, with a round trip (s) once
    /// `responses` came back.
    fn path(round_trip: f64, responses: u64) -> [RtcStats; 2] {
        [
            RtcStats::Transport(TransportStats {
                rtc: rtc("T01"),
                transport: d::TransportStats {
                    selected_candidate_pair_id: "CP1".into(),
                    ..Default::default()
                },
            }),
            RtcStats::CandidatePair(CandidatePairStats {
                rtc: rtc("CP1"),
                candidate_pair: d::CandidatePairStats {
                    nominated: true,
                    current_round_trip_time: round_trip,
                    responses_received: responses,
                    ..Default::default()
                },
            }),
        ]
    }

    #[test]
    fn whatever_comes_over_a_connection_counts_as_arrived() {
        let pair = |id: &str, packets, answers, checks| {
            RtcStats::CandidatePair(CandidatePairStats {
                rtc: rtc(id),
                candidate_pair: d::CandidatePairStats {
                    packets_received: packets,
                    responses_received: answers,
                    requests_received: checks,
                    ..Default::default()
                },
            })
        };
        let mut totals = Totals::default();
        let mut after = |lists: &[&[RtcStats]]| {
            let (stats, now) = measure(lists, &HashMap::new(), &totals, Instant::now());
            totals = now;
            stats.arrived
        };
        assert_eq!(after(&[&[]]), None, "no connection yet");
        let (sent, heard) = (pair("CP1", 0, 2, 0), pair("CP1", 200, 3, 4));
        assert_eq!(after(&[std::slice::from_ref(&sent), &[heard]]), Some(209));
        let given_up = [pair("CP2", 5, 0, 0)];
        assert_eq!(after(&[&[sent], &given_up]), Some(214), "never less");
    }

    fn rtcp_round_trip(round_trip: f64, measurements: u64) -> RtcStats {
        RtcStats::RemoteInboundRtp(RemoteInboundRtpStats {
            rtc: rtc("RI1"),
            stream: d::RtpStreamStats {
                kind: "audio".into(),
                ..Default::default()
            },
            remote_inbound: d::RemoteInboundRtpStreamStats {
                round_trip_time: round_trip,
                round_trip_time_measurements: measurements,
                ..Default::default()
            },
            ..Default::default()
        })
    }

    fn owners(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(track, who)| ((*track).to_owned(), (*who).to_owned()))
            .collect()
    }

    fn ms(ms: u64) -> Option<Duration> {
        Some(Duration::from_millis(ms))
    }

    #[test]
    fn a_first_sample_has_no_rates_yet() {
        let mut publisher = vec![sent(4_000), codec("COT111", "audio/opus")];
        publisher.extend(path(0.042, 3));
        let subscriber = vec![heard(7, "TR_bob", 8_000, 100, 0, 0.004)];
        let (stats, _) = measure(
            &[&publisher, &subscriber],
            &owners(&[("TR_bob", "bob")]),
            &Totals::default(),
            Instant::now(),
        );
        assert_eq!(stats.round_trip, ms(42));
        assert_eq!(stats.codec.as_deref(), Some("opus"));
        assert_eq!(stats.received.jitter, ms(4));
        assert_eq!(stats.sent_bitrate, None, "nothing to compare with");
        assert_eq!(stats.received.bitrate, None);
        assert_eq!(stats.received.loss, None);
    }

    #[test]
    fn rates_come_from_how_the_totals_moved() {
        let start = Instant::now();
        let owners = owners(&[("TR_bob", "bob")]);
        let (_, totals) = measure(
            &[&[sent(4_000), heard(7, "TR_bob", 8_000, 100, 2, 0.004)]],
            &owners,
            &Totals::default(),
            start,
        );
        let (stats, _) = measure(
            &[&[sent(8_000), heard(7, "TR_bob", 16_000, 199, 3, 0.006)]],
            &owners,
            &totals,
            start + Duration::from_secs(2),
        );
        assert_eq!(stats.sent_bitrate, Some(16_000), "4000 bytes in 2 s");
        assert_eq!(stats.received.bitrate, Some(32_000));
        assert_eq!(stats.received.loss, Some(0.01), "1 lost of 100 sent");
        assert_eq!(stats.received.jitter, ms(6));
        assert_eq!(
            stats.people,
            vec![MeasuredPerson {
                identity: "bob".into(),
                voice: None,
                besides_voice: 0,
                reception: stats.received,
            }]
        );
    }

    #[test]
    fn what_isnt_measured_is_none_not_zero() {
        let (empty, _) = measure(&[&[]], &HashMap::new(), &Totals::default(), Instant::now());
        assert_eq!(
            empty,
            MeasuredStats {
                path: Some(CallPath::Relay),
                ..MeasuredStats::default()
            },
            "only the path, which a LiveKit room always has"
        );

        // Fields libwebrtc left out read as zero: no consent check answered yet, no
        // RTCP round trip yet, no packet received yet.
        let mut unmeasured = path(0.0, 0).to_vec();
        unmeasured.push(rtcp_round_trip(0.0, 0));
        unmeasured.push(heard(7, "TR_bob", 0, 0, 0, 0.0));
        unmeasured.push(codec("CIT111", ""));
        let (stats, _) = measure(
            &[&unmeasured],
            &owners(&[("TR_bob", "bob")]),
            &Totals::default(),
            Instant::now(),
        );
        assert_eq!(stats.round_trip, None);
        assert_eq!(stats.received.jitter, None);
        assert_eq!(stats.codec, None);
    }

    #[test]
    fn the_round_trip_falls_back_to_rtcps() {
        let (stats, _) = measure(
            &[&[rtcp_round_trip(0.08, 4)]],
            &HashMap::new(),
            &Totals::default(),
            Instant::now(),
        );
        assert_eq!(stats.round_trip, ms(80));
        // A pair answered on loopback can round-trip in no measurable time: still measured.
        let (stats, _) = measure(
            &[&path(0.0, 5)],
            &HashMap::new(),
            &Totals::default(),
            Instant::now(),
        );
        assert_eq!(stats.round_trip, Some(Duration::ZERO));
    }

    #[test]
    fn everyone_together_and_each_person() {
        let start = Instant::now();
        let owners = owners(&[("TR_bob", "bob"), ("TR_carol", "carol")]);
        let at = |bob: (u64, u64, i64), carol: (u64, u64, i64), stranger: u64| {
            vec![
                heard(7, "TR_bob", bob.0, bob.1, bob.2, 0.002),
                heard(8, "TR_carol", carol.0, carol.1, carol.2, 0.020),
                // A track that is no one's we know: counted together, not as a person.
                heard(9, "TR_gone", stranger, stranger / 100, 0, 0.001),
            ]
        };
        let (_, totals) = measure(
            &[&at((1_000, 10, 0), (1_000, 10, 0), 1_000)],
            &owners,
            &Totals::default(),
            start,
        );
        let (stats, _) = measure(
            &[&at((5_000, 50, 0), (3_000, 50, 10), 2_000)],
            &owners,
            &totals,
            start + Duration::from_secs(1),
        );
        let bitrate = |who: &str| {
            let person = stats.people.iter().find(|p| p.identity == who).unwrap();
            person.reception.bitrate
        };
        assert_eq!(stats.people.len(), 2);
        assert_eq!(bitrate("bob"), Some(32_000));
        assert_eq!(bitrate("carol"), Some(16_000));
        assert_eq!(stats.received.bitrate, Some(56_000), "all three together");
        assert_eq!(stats.received.jitter, ms(20), "the worst");
        // 10 lost of the 100 sent since (40 + 40 + 10 received).
        assert_eq!(stats.received.loss, Some(0.1));
    }

    #[test]
    fn the_sound_of_a_share_is_no_part_of_how_good_the_call_is() {
        let start = Instant::now();
        let owners = owners(&[("TR_bob", "bob")]);
        let sounds = HashSet::from(["TR_game".to_owned(), "TR_mine".to_owned()]);
        let at = |voice: u64, game: u64| {
            let own_sound = RtcStats::MediaSource(livekit::webrtc::stats::MediaSourceStats {
                rtc: rtc("SA2"),
                source: d::MediaSourceStats {
                    track_identifier: "TR_mine".into(),
                    kind: "audio".into(),
                },
                ..Default::default()
            });
            let mut sent_sound = sent(game);
            if let RtcStats::OutboundRtp(out) = &mut sent_sound {
                out.outbound.media_source_id = "SA2".into();
            }
            let all = vec![
                heard(7, "TR_bob", voice, voice / 100, 0, 0.002),
                heard(8, "TR_game", game, game / 100, game as i64 / 100, 0.2),
                sent(voice),
                own_sound,
                sent_sound,
            ];
            without_sounds(all, &sounds)
        };
        let (_, totals) = measure(&[&at(1_000, 1_000)], &owners, &Totals::default(), start);
        let later = start + Duration::from_secs(1);
        let (stats, _) = measure(&[&at(5_000, 90_000)], &owners, &totals, later);
        assert_eq!(stats.received.bitrate, Some(32_000), "bob's voice");
        assert_eq!(stats.received.loss, Some(0.0));
        assert_eq!(stats.received.jitter, ms(2));
        assert_eq!(stats.sent_bitrate, Some(32_000), "yours");
    }

    #[test]
    fn the_jitter_buffer_is_how_long_audio_waited_since_the_last_sample() {
        let start = Instant::now();
        let owners = owners(&[("TR_bob", "bob"), ("TR_carol", "carol")]);
        // 48 kHz: one second of audio is 48 000 samples.
        let (first, totals) = measure(
            &[&[
                heard_buffered(7, "TR_bob", 50, 1_000.0, 48_000),
                heard_buffered(8, "TR_carol", 50, 500.0, 48_000),
            ]],
            &owners,
            &Totals::default(),
            start,
        );
        assert_eq!(
            first.people[0].reception.jitter_buffer, None,
            "no sample before"
        );
        assert_eq!(first.path, Some(CallPath::Relay), "LiveKit always relays");
        let (stats, totals) = measure(
            &[&[
                // A second more, which waited 30 ms on average.
                heard_buffered(7, "TR_bob", 100, 1_000.0 + 0.030 * 48_000.0, 96_000),
                // Muted: nothing came out of the buffer.
                heard_buffered(8, "TR_carol", 50, 500.0, 48_000),
            ]],
            &owners,
            &totals,
            start + Duration::from_secs(1),
        );
        let buffer = |who: &str| {
            let person = stats.people.iter().find(|p| p.identity == who).unwrap();
            person.reception.jitter_buffer
        };
        assert_eq!(buffer("bob").map(|d| d.as_micros()), Some(30_000));
        assert_eq!(buffer("carol"), None, "silent: nothing to measure");
        assert_eq!(
            stats.received.jitter_buffer.map(|d| d.as_micros()),
            Some(30_000),
            "everyone together"
        );
        // A stream whose totals went down started over: no reading this time.
        let (restarted, _) = measure(
            &[&[heard_buffered(7, "TR_bob", 101, 1.0, 960)]],
            &owners,
            &totals,
            start + Duration::from_secs(2),
        );
        assert_eq!(restarted.people[0].reception.jitter_buffer, None);
    }

    #[test]
    fn a_stream_that_started_over_has_no_rate_until_the_next_sample() {
        let start = Instant::now();
        let (_, totals) = measure(
            &[&[sent(9_000), heard(7, "TR_bob", 9_000, 90, 0, 0.0)]],
            &HashMap::new(),
            &Totals::default(),
            start,
        );
        let (stats, _) = measure(
            &[&[sent(100), heard(7, "TR_bob", 100, 1, 0, 0.0)]],
            &HashMap::new(),
            &totals,
            start + Duration::from_secs(1),
        );
        assert_eq!(stats.sent_bitrate, None);
        assert_eq!(stats.received.bitrate, None);
        assert_eq!(stats.received.loss, None);
    }
}
