//! A call's numbers while there is a direct connection beside the room. Someone's voice
//! comes both ways then: only the way that is heard counts as what you hear. What you send
//! goes both ways, and all of it is sent.

use std::collections::HashMap;
use std::net::Ipv6Addr;
use std::time::Duration;

use livekit::webrtc::stats::{IceCandidateType, RtcStats};
use yapp_client_core::call::{CallPath, MeasuredStats};

use crate::direct::Measured;

/// The connection they're heard by.
pub(crate) struct Heard {
    round_trip: Option<Duration>,
    same_network: bool,
}

/// Adds the voices `direct` carries to `lists`, the room's, less those that aren't heard,
/// and to `owners` whose track is whose. Gives back the connection if they're heard by it.
pub(crate) fn add(
    mut direct: Measured,
    lists: &mut Vec<Vec<RtcStats>>,
    owners: &mut HashMap<String, String>,
) -> Option<Heard> {
    let heard = direct.heard.then(|| Heard {
        round_trip: super::round_trip(&direct.stats),
        same_network: is_one_network(&direct.stats),
    });
    if direct.heard {
        let theirs = |stats: &RtcStats| match voice(stats) {
            Some(track) => owners.get(track) == Some(&direct.identity),
            None => false,
        };
        for list in lists.iter_mut() {
            list.retain(|stats| !theirs(stats));
        }
    } else {
        direct.stats.retain(|stats| voice(stats).is_none());
    }
    // The way it goes was read above, and isn't the way to the server. What came by it still
    // counts while they're heard by it.
    direct.stats.retain(|stats| {
        use RtcStats::{CandidatePair, Codec, InboundRtp, OutboundRtp};
        match stats {
            CandidatePair(_) => direct.heard,
            stats => matches!(stats, InboundRtp(_) | OutboundRtp(_) | Codec(_)),
        }
    });
    owners.insert(direct.track, direct.identity);
    lists.push(direct.stats);
    heard
}

impl Heard {
    /// Corrects `measured`, which knows of the room only.
    pub(crate) fn correct(self, measured: &mut MeasuredStats) {
        measured.round_trip = self.round_trip;
        measured.path = Some(CallPath::Direct {
            same_network: self.same_network,
        });
    }
}

/// The track of a voice that is received.
fn voice(stats: &RtcStats) -> Option<&str> {
    match stats {
        RtcStats::InboundRtp(inbound) if inbound.stream.kind == "audio" => {
            Some(&inbound.inbound.track_identifier)
        }
        _ => None,
    }
}

/// Whether both ends of the pair in use are addresses the devices have themselves, and not
/// two that find each other over the internet, as IPv6 ones can.
fn is_one_network(list: &[RtcStats]) -> bool {
    let in_use = list.iter().find_map(|stats| match stats {
        RtcStats::Transport(t) => Some(t.transport.selected_candidate_pair_id.as_str()),
        _ => None,
    });
    let ends = list.iter().find_map(|stats| match stats {
        RtcStats::CandidatePair(pair) if Some(pair.rtc.id.as_str()) == in_use => Some([
            pair.candidate_pair.local_candidate_id.as_str(),
            pair.candidate_pair.remote_candidate_id.as_str(),
        ]),
        _ => None,
    });
    let own = |id: &str| {
        list.iter().find_map(|stats| {
            let (rtc, candidate) = match stats {
                RtcStats::LocalCandidate(c) => (&c.rtc, &c.local_candidate),
                RtcStats::RemoteCandidate(c) => (&c.rtc, &c.remote_candidate),
                _ => return None,
            };
            let host = matches!(candidate.candidate_type, Some(IceCandidateType::Host));
            (rtc.id == id && host).then_some(candidate.address.as_str())
        })
    };
    let Some([Some(ours), Some(theirs)]) = ends.map(|ends| ends.map(own)) else {
        return false;
    };
    match (public_network(ours), public_network(theirs)) {
        (Some(ours), Some(theirs)) => ours == theirs,
        _ => true,
    }
}

/// The network (its first 64 bits) of an IPv6 `address` that is the whole internet's.
fn public_network(address: &str) -> Option<[u16; 4]> {
    let address: Ipv6Addr = address.parse().ok()?;
    let [a, b, c, d, ..] = address.segments();
    (a & 0xe000 == 0x2000).then_some([a, b, c, d])
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use livekit::webrtc::stats::dictionaries as d;
    use livekit::webrtc::stats::{
        CandidatePairStats, InboundRtpStats, LocalCandidateStats, OutboundRtpStats,
        RemoteCandidateStats, TransportStats,
    };

    use super::*;
    use crate::stats::{Totals, measure};

    fn rtc(id: &str) -> d::RtcStats {
        d::RtcStats {
            id: id.into(),
            ..Default::default()
        }
    }

    fn sent(bytes: u64) -> RtcStats {
        let mut out = OutboundRtpStats::default();
        out.stream.kind = "audio".into();
        out.sent.bytes_sent = bytes;
        RtcStats::OutboundRtp(out)
    }

    /// Someone's voice, with `packets` received.
    fn voice(ssrc: u32, track: &str, packets: u64) -> RtcStats {
        let mut inbound = InboundRtpStats::default();
        inbound.stream.kind = "audio".into();
        inbound.stream.ssrc = ssrc;
        inbound.inbound.track_identifier = track.into();
        inbound.inbound.bytes_received = packets * 100;
        inbound.received.packets_received = packets;
        RtcStats::InboundRtp(inbound)
    }

    /// The pair in use, `round_trip` seconds long, from an address of `ours` to `theirs`.
    fn way(round_trip: f64, ours: IceCandidateType, theirs: IceCandidateType) -> Vec<RtcStats> {
        let mut transport = TransportStats {
            rtc: rtc("T"),
            ..Default::default()
        };
        transport.transport.selected_candidate_pair_id = "CP".into();
        let mut pair = CandidatePairStats {
            rtc: rtc("CP"),
            ..Default::default()
        };
        pair.candidate_pair.local_candidate_id = "L".into();
        pair.candidate_pair.remote_candidate_id = "R".into();
        pair.candidate_pair.current_round_trip_time = round_trip;
        pair.candidate_pair.responses_received = 1;
        let mut local = LocalCandidateStats {
            rtc: rtc("L"),
            ..Default::default()
        };
        local.local_candidate.candidate_type = Some(ours);
        let mut remote = RemoteCandidateStats {
            rtc: rtc("R"),
            ..Default::default()
        };
        remote.remote_candidate.candidate_type = Some(theirs);
        vec![
            RtcStats::Transport(transport),
            RtcStats::CandidatePair(pair),
            RtcStats::LocalCandidate(local),
            RtcStats::RemoteCandidate(remote),
        ]
    }

    /// A call through a server 40 ms away, with ada heard `heard` directly, 2 ms away.
    fn measured(heard: bool, server: Vec<RtcStats>) -> MeasuredStats {
        use IceCandidateType::Host;
        let mut stats = way(0.002, Host, Host);
        stats.extend([sent(10), voice(9, "direct", 7)]);
        let direct = Measured {
            stats,
            identity: "ada".into(),
            track: "direct".into(),
            heard,
        };
        let mut lists = vec![server, vec![voice(5, "room", 50)]];
        let mut owners = HashMap::from([("room".to_owned(), "ada".to_owned())]);
        let heard = add(direct, &mut lists, &mut owners);
        let lists: Vec<_> = lists.iter().map(Vec::as_slice).collect();
        let (mut measured, totals) = measure(&lists, &owners, &Totals::default(), Instant::now());
        assert_eq!(totals.heard.len(), 1, "one of the two ways");
        assert_eq!(measured.people.len(), 1);
        if let Some(heard) = heard {
            heard.correct(&mut measured);
        }
        measured
    }

    fn server() -> Vec<RtcStats> {
        way(0.04, IceCandidateType::Srflx, IceCandidateType::Host)
    }

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn heard_directly_the_way_between_you_two_is_shown_and_the_servers_kept() {
        let stats = measured(true, server());
        assert_eq!(stats.path, Some(CallPath::Direct { same_network: true }));
        assert_eq!(stats.round_trip, Some(2 * MS));
        assert_eq!(stats.server_round_trip, Some(40 * MS));
    }

    #[test]
    fn heard_through_the_server_a_connection_beside_it_changes_nothing() {
        let stats = measured(false, server());
        assert_eq!(stats.path, Some(CallPath::Relay));
        assert_eq!(stats.round_trip, Some(40 * MS));
    }

    #[test]
    fn the_way_between_you_two_is_never_taken_for_the_way_to_the_server() {
        for heard in [true, false] {
            assert_eq!(measured(heard, Vec::new()).server_round_trip, None);
        }
    }

    #[test]
    fn what_comes_straight_from_them_shows_life_only_while_theyre_heard_by_it() {
        assert_eq!(measured(true, server()).arrived, Some(2), "either way");
        assert_eq!(measured(true, Vec::new()).arrived, Some(1), "no server");
        assert_eq!(measured(false, server()).arrived, Some(1), "the server's");
    }

    #[test]
    fn one_network_means_both_addresses_are_the_devices_own() {
        use IceCandidateType::{Host, Prflx};
        assert!(is_one_network(&way(0.0, Host, Host)));
        assert!(!is_one_network(&way(0.0, Host, Prflx)));
        assert!(!is_one_network(&way(0.0, Prflx, Host)));
        assert!(!is_one_network(&[]));
    }

    #[test]
    fn two_ipv6_addresses_are_one_network_only_with_the_same_start() {
        let between = |ours: &str, theirs: &str| {
            let mut stats = way(0.0, IceCandidateType::Host, IceCandidateType::Host);
            for stats in &mut stats {
                match stats {
                    RtcStats::LocalCandidate(c) => c.local_candidate.address = ours.into(),
                    RtcStats::RemoteCandidate(c) => c.remote_candidate.address = theirs.into(),
                    _ => {}
                }
            }
            is_one_network(&stats)
        };
        assert!(between("2001:db8:1:2::a", "2001:db8:1:2::b"));
        assert!(!between("2001:db8:1:2::a", "2001:db8:9:2::b"));
        assert!(
            between("fd7a:115c:a1e0::1", "fd7a:115c:a1e0:7::2"),
            "Tailscale's"
        );
        assert!(between("192.168.1.4", "192.168.1.9"));
    }
}
