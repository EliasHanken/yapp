//! What two devices tell each other to connect directly, as libwebrtc writes it (SDP), cut
//! down to what a call needs. Both ways: what goes out, so that it says no more about this
//! device than it has to, and what comes in, which is untrusted input from the other
//! person and goes into libwebrtc's parser.
//!
//! Addresses are the point of it. Ours goes to the other person, and each of theirs makes
//! libwebrtc send a few packets there. So on both ways only a computer's own addresses
//! (host candidates) over UDP pass, written out anew without the rest libwebrtc says of
//! them (which kind of network it is, what it costs). Never a name to look up, this
//! computer itself, or an address of one cable only (link-local); and theirs only up to
//! [`MAX_CANDIDATES`], over all the tries of a call.

use std::collections::HashSet;
use std::net::IpAddr;

use yapp_protocol::direct_calls::{MAX_CANDIDATES, MAX_SIGNAL_BYTES};

/// Nothing listens below this but services, which are no business of a call's.
const FIRST_PORT: u16 = 1024;

/// The attributes a call's description has; others are left out.
const ATTRIBUTES: [&str; 27] = [
    "extmap",
    "extmap-allow-mixed",
    "fingerprint",
    "fmtp",
    "group",
    "ice-options",
    "ice-pwd",
    "ice-ufrag",
    "inactive",
    "max-message-size",
    "maxptime",
    "mid",
    "msid",
    "msid-semantic",
    "ptime",
    "recvonly",
    "rtcp",
    "rtcp-fb",
    "rtcp-mux",
    "rtcp-rsize",
    "rtpmap",
    "sctp-port",
    "sendonly",
    "sendrecv",
    "setup",
    "ssrc",
    "candidate",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(super) enum Unusable {
    #[error("it's too long")]
    TooLong,
    #[error("it isn't one voice and a data channel")]
    NotACall,
    #[error("it names no address to connect to")]
    NoAddress,
}

/// The addresses the other person has named in a call.
#[derive(Debug, Default)]
pub(super) struct Addresses(HashSet<IpAddr>);

impl Addresses {
    /// Whether `address` is one of theirs, or can still become one.
    fn take(&mut self, address: IpAddr) -> bool {
        self.0.contains(&address) || (self.0.len() < MAX_CANDIDATES && self.0.insert(address))
    }
}

/// `local`, as libwebrtc describes this device, with the `candidates` it found, for the
/// other person.
pub(super) fn to_send(local: &str, candidates: &[String]) -> Result<String, Unusable> {
    let mut said = Described::read(local, |_| true)?;
    for candidate in candidates {
        said.add(candidate.strip_prefix("candidate:"), |_| true);
    }
    said.can_be_reached()?;
    let text = said.text(None);
    if text.len() > MAX_SIGNAL_BYTES {
        return Err(Unusable::TooLong);
    }
    Ok(text)
}

/// `remote`, what the other person's device says, for libwebrtc here. Their `addresses`
/// are counted over a call. With it, the source (SSRC) their voice will come from.
pub(super) fn received(remote: &str, addresses: &mut Addresses) -> Result<(String, u32), Unusable> {
    if remote.len() > MAX_SIGNAL_BYTES {
        return Err(Unusable::TooLong);
    }
    let said = Described::read(remote, |address| addresses.take(address))?;
    said.can_be_reached()?;
    let opus = said.opus();
    Ok((said.text(opus.as_deref()), said.source))
}

/// A description, taken apart.
struct Described {
    /// Its lines but the candidates, without their ends.
    lines: Vec<String>,
    /// Where in `lines` the candidates go: before the data channel's part, so at the end
    /// of the voice's, whose connection everything uses (BUNDLE).
    at: usize,
    candidates: Vec<Candidate>,
    /// The one voice it announces (its SSRC). No other is listened to ([`super::path`]).
    source: u32,
}

impl Described {
    /// Reads `text`, keeping the addresses that may be used and that `take` takes.
    fn read(text: &str, mut take: impl FnMut(IpAddr) -> bool) -> Result<Described, Unusable> {
        let mut said = Described {
            lines: Vec::new(),
            at: 0,
            candidates: Vec::new(),
            source: 0,
        };
        let mut parts = Vec::new();
        let mut sources = HashSet::new();
        // Judged as it will be passed on, not as it came.
        for line in text.lines().filter_map(without_addresses) {
            if line.starts_with("m=") {
                parts.push(line.split(' ').next().unwrap_or_default().to_owned());
                said.at = said.lines.len();
            }
            if let Some(candidate) = line.strip_prefix("a=candidate:") {
                // The second part's are of a connection BUNDLE gives up.
                if parts.len() == 1 {
                    said.add(Some(candidate), &mut take);
                }
                continue;
            }
            if let Some(source) = line.strip_prefix("a=ssrc:") {
                // A voice announced anywhere else, libwebrtc might take for another one.
                let source = source.split(' ').next().and_then(|s| s.parse().ok());
                let source = source.filter(|s| *s != 0 && parts == ["m=audio"]);
                sources.insert(source.ok_or(Unusable::NotACall)?);
            }
            said.lines.push(line);
        }
        let mut lines = said.lines.iter();
        let bundled = lines.any(|line| line.starts_with("a=group:BUNDLE "));
        let one = sources.len() == 1;
        let source = sources.into_iter().next().filter(|_| one);
        if parts != ["m=audio", "m=application"] || !bundled {
            return Err(Unusable::NotACall);
        }
        said.source = source.ok_or(Unusable::NotACall)?;
        Ok(said)
    }

    /// Adds a `candidate` (what follows its name), if it may be used and `take` takes it.
    fn add(&mut self, candidate: Option<&str>, mut take: impl FnMut(IpAddr) -> bool) {
        if self.candidates.len() < MAX_CANDIDATES
            && let Some(candidate) = candidate.and_then(Candidate::read)
            && !self.candidates.contains(&candidate)
            && take(candidate.address)
        {
            self.candidates.push(candidate);
        }
    }

    fn can_be_reached(&self) -> Result<(), Unusable> {
        if self.candidates.is_empty() {
            return Err(Unusable::NoAddress);
        }
        Ok(())
    }

    /// The number Opus goes by.
    fn opus(&self) -> Option<String> {
        self.lines.iter().find_map(|line| {
            let (number, codec) = line.strip_prefix("a=rtpmap:")?.split_once(' ')?;
            let name = codec.split('/').next()?;
            name.eq_ignore_ascii_case("opus").then(|| number.to_owned())
        })
    }

    /// Written out again. With `opus`, its number, our encoder is told to send next to
    /// nothing in pauses (DTX), as it does through the media server: it goes by what the
    /// other side says it takes.
    fn text(&self, opus: Option<&str>) -> String {
        let format = opus.map(|number| format!("a=fmtp:{number} "));
        let mut text = String::new();
        let mut line = |line: &str| {
            text.push_str(line);
            text.push_str("\r\n");
        };
        for (i, said) in self.lines.iter().enumerate() {
            if i == self.at {
                for candidate in &self.candidates {
                    line(&candidate.text());
                }
            }
            match &format {
                Some(format) if said.starts_with(format) && !said.contains("usedtx=") => {
                    line(&format!("{said};usedtx=1"));
                }
                _ => line(said),
            }
        }
        text
    }
}

/// `line` with no address in it, or nothing if a call has no use for it.
fn without_addresses(line: &str) -> Option<String> {
    let (kind, value) = line.split_once('=')?;
    let plain = line.chars().all(|c| c.is_ascii_graphic() || c == ' ');
    match kind {
        _ if !plain => None,
        "c" => Some("c=IN IP4 0.0.0.0".into()),
        "o" => {
            // The name, the session and its version; then the address.
            let said: Vec<&str> = value.split(' ').take(3).collect();
            Some(format!("o={} IN IP4 127.0.0.1", said.join(" ")))
        }
        "a" => {
            let name = value.split(':').next().unwrap_or(value);
            match name {
                "rtcp" => Some("a=rtcp:9 IN IP4 0.0.0.0".into()),
                _ => ATTRIBUTES.contains(&name).then(|| line.to_owned()),
            }
        }
        "v" | "s" | "t" | "m" => Some(line.to_owned()),
        _ => None,
    }
}

/// An address of a device's own to connect to over UDP.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Candidate {
    foundation: String,
    priority: u32,
    address: IpAddr,
    port: u16,
}

impl Candidate {
    /// From what follows `a=candidate:`; `None` for any other kind, and for an address
    /// that isn't for this.
    fn read(text: &str) -> Option<Candidate> {
        let mut words = text.split(' ');
        let foundation = words.next()?;
        // RTP and RTCP go as one: component 1.
        let (component, over) = (words.next()?, words.next()?);
        let priority = words.next()?.parse().ok()?;
        // Not a name: looking one up would tell its server of you.
        let address: IpAddr = words.next()?.parse().ok()?;
        let port = words.next()?.parse().ok()?;
        let (typ, kind) = (words.next()?, words.next()?);
        let foundation_is_plain = (1..=32).contains(&foundation.len())
            && foundation.bytes().all(|b| b.is_ascii_alphanumeric());
        let usable = foundation_is_plain
            && component == "1"
            && over.eq_ignore_ascii_case("udp")
            && typ == "typ"
            && kind == "host"
            && port >= FIRST_PORT
            && is_a_devices_own(address);
        usable.then(|| Candidate {
            foundation: foundation.to_owned(),
            priority,
            address,
            port,
        })
    }

    fn text(&self) -> String {
        let Candidate {
            foundation,
            priority,
            address,
            port,
        } = self;
        format!("a=candidate:{foundation} 1 udp {priority} {address} {port} typ host")
    }
}

/// Whether `address` can be another computer's, on a network that is more than one cable.
fn is_a_devices_own(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => {
            !(v4.is_loopback()
                || v4.is_unspecified()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_broadcast()
                // 0.x.x.x: "this network".
                || v4.octets()[0] == 0)
        }
        IpAddr::V6(v6) => {
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_unicast_link_local()
                || v6.is_multicast()
                // An IPv4 address in disguise, which could be any of the above.
                || v6.to_ipv4().is_some())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: &str = "a=candidate:1 1 udp 2122260223 192.168.1.20 50123 typ host \
                        generation 0 network-id 1 network-cost 10";

    /// A description with `voice` lines in the voice's part.
    fn sdp(voice: &[&str]) -> String {
        let mut lines = vec![
            "v=0",
            "o=- 4611 2 IN IP4 192.168.1.20",
            "s=-",
            "t=0 0",
            "a=group:BUNDLE 0 1",
            "a=msid-semantic: WMS",
            "m=audio 50123 UDP/TLS/RTP/SAVPF 63 111",
            "c=IN IP4 192.168.1.20",
            "a=rtcp:50123 IN IP4 192.168.1.20",
        ];
        lines.extend(voice);
        lines.extend([
            "a=ice-ufrag:abcd",
            "a=fingerprint:sha-256 AA:BB",
            "a=mid:0",
            "a=rtpmap:111 opus/48000/2",
            "a=fmtp:111 minptime=10;useinbandfec=1",
            "a=rtpmap:63 red/48000/2",
            "a=fmtp:63 111/111",
            "a=ssrc:77 cname:x",
            "a=ssrc:77 msid:- y",
            "m=application 50124 UDP/DTLS/SCTP webrtc-datachannel",
            "c=IN IP4 192.168.1.20",
            "a=candidate:9 1 udp 1 192.168.1.20 50124 typ host",
            "a=mid:1",
            "a=sctp-port:5000",
        ]);
        lines.join("\r\n") + "\r\n"
    }

    fn take(text: &str) -> Result<String, Unusable> {
        received(text, &mut Addresses::default()).map(|(text, _)| text)
    }

    /// The candidates in `text`.
    fn candidates(text: &str) -> Vec<&str> {
        text.lines()
            .filter_map(|l| l.strip_prefix("a=candidate:"))
            .collect()
    }

    #[test]
    fn what_goes_out_names_this_devices_own_addresses_and_nothing_else() {
        let local = sdp(&["a=x-made-up:192.168.1.20"]);
        let found = [
            &HOST[2..],
            "candidate:2 1 udp 2122194687 100.101.102.103 50125 typ host generation 0",
            "candidate:3 1 udp 2122194687 fd7a:115c:a1e0::5 50126 typ host",
            // Another network's, this computer's, one cable's, and over TCP.
            "candidate:4 1 udp 1 203.0.113.9 50127 typ srflx raddr 192.168.1.20 rport 50123",
            "candidate:5 1 udp 1 127.0.0.1 50128 typ host",
            "candidate:6 1 udp 1 169.254.7.7 50129 typ host",
            "candidate:7 1 udp 1 fe80::1 50130 typ host",
            "candidate:8 1 tcp 1 192.168.1.20 9 typ host tcptype active",
        ]
        .map(str::to_owned);
        assert_eq!(to_send(&local, &found[3..]), Err(Unusable::NoAddress));
        let sent = to_send(&local, &found).unwrap();
        assert_eq!(
            candidates(&sent),
            [
                "1 1 udp 2122260223 192.168.1.20 50123 typ host",
                "2 1 udp 2122194687 100.101.102.103 50125 typ host",
                "3 1 udp 2122194687 fd7a:115c:a1e0::5 50126 typ host",
            ]
        );
        assert_eq!(sent.matches("192.168.1.20").count(), 1, "{sent}");
        for never in [
            "203.0.113.9",
            "169.254",
            "fe80",
            "network-cost",
            "x-made-up",
        ] {
            assert!(!sent.contains(never), "{never} in {sent}");
        }
    }

    #[test]
    fn what_comes_in_can_point_at_a_devices_own_addresses_only() {
        for never in [
            "1 1 udp 1 127.0.0.1 50000 typ host",
            "1 1 udp 1 0.0.0.0 50000 typ host",
            "1 1 udp 1 0.1.2.3 50000 typ host",
            "1 1 udp 1 169.254.169.254 50000 typ host",
            "1 1 udp 1 224.0.0.251 5353 typ host",
            "1 1 udp 1 255.255.255.255 50000 typ host",
            "1 1 udp 1 ::1 50000 typ host",
            "1 1 udp 1 ::ffff:127.0.0.1 50000 typ host",
            "1 1 udp 1 fe80::1 50000 typ host",
            "1 1 udp 1 ff02::1 50000 typ host",
            "1 1 udp 1 printer.local 50000 typ host",
            "1 1 udp 1 example.com 50000 typ host",
            "1 1 udp 1 192.168.1.1 53 typ host",
            "1 1 udp 1 192.168.1.1 99999 typ host",
            "1 1 tcp 1 192.168.1.1 50000 typ host tcptype passive",
            "1 1 udp 1 203.0.113.9 50000 typ relay raddr 0.0.0.0 rport 0",
            "1 2 udp 1 192.168.1.1 50000 typ host",
            "",
            "1 1 udp",
        ] {
            let line = format!("a=candidate:{never}");
            assert_eq!(take(&sdp(&[&line])), Err(Unusable::NoAddress), "{never}");
            let beside_a_good_one = take(&sdp(&[&line, HOST])).unwrap();
            assert_eq!(candidates(&beside_a_good_one).len(), 1, "{never}");
        }
    }

    #[test]
    fn they_name_twenty_addresses_in_a_call_at_most() {
        let named = |third: usize, n: usize| -> Vec<String> {
            (0..n)
                .map(|i| {
                    format!(
                        "a=candidate:1 1 udp 1 10.0.{third}.{} 50000 typ host",
                        i + 1
                    )
                })
                .collect()
        };
        let text = |lines: &[String]| sdp(&lines.iter().map(String::as_str).collect::<Vec<_>>());
        let mut addresses = Addresses::default();
        let (first, source) = received(&text(&named(1, 30)), &mut addresses).unwrap();
        assert_eq!(candidates(&first).len(), MAX_CANDIDATES);
        assert_eq!(source, 77);
        // Another try in the same call, from elsewhere.
        let more = received(&text(&named(2, 3)), &mut addresses);
        assert_eq!(more, Err(Unusable::NoAddress));
        // The same addresses again are fine.
        let (again, _) = received(&text(&named(1, 3)), &mut addresses).unwrap();
        assert_eq!(candidates(&again).len(), 3);
    }

    #[test]
    fn one_address_with_many_ports_counts_each_time_in_a_try() {
        let ports: Vec<String> = (0..50)
            .map(|i| format!("a=candidate:1 1 udp 1 10.0.0.1 {} typ host", 50_000 + i))
            .collect();
        let text = sdp(&ports.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(candidates(&take(&text).unwrap()).len(), MAX_CANDIDATES);
    }

    #[test]
    fn only_one_voice_and_a_data_channel_is_a_call() {
        let good = sdp(&[HOST]);
        assert!(take(&good).is_ok());
        let (voice, data) = good.split_at(good.find("m=application").unwrap());
        let another = &voice[voice.find("m=audio").unwrap()..];
        for bad in [
            String::new(),
            "hello".into(),
            voice.to_owned(),
            format!("{voice}{another}{data}"),
            format!("{good}{another}"),
            good.replace("m=audio", "m=video"),
            good.replace("a=group:BUNDLE 0 1\r\n", ""),
            // Two voices in one, and one that doesn't say which it is.
            good.replace("a=ssrc:77 msid", "a=ssrc:78 msid"),
            good.replace("a=ssrc:77", "a=mid:0"),
        ] {
            assert_eq!(take(&bad), Err(Unusable::NotACall), "{bad}");
        }
        let long = good + &"a=mid:0\r\n".repeat(1000);
        assert_eq!(take(&long), Err(Unusable::TooLong));
    }

    #[test]
    fn their_voice_is_announced_once_in_the_voices_part_and_nowhere_else() {
        let good = sdp(&[HOST]);
        let voice = "a=ssrc:77 cname:x\r\na=ssrc:77 msid:- y\r\n";
        let without = good.replace(voice, "");
        assert_ne!(good, without);
        for (bad, why) in [
            (
                without.replace("m=audio", &format!("{voice}m=audio")),
                "before any part",
            ),
            (format!("{without}{voice}"), "in the data channel's part"),
            (format!("{good}{voice}"), "there as well"),
            (
                good.replace("m=audio", &format!("{voice}m=audio")),
                "before, as well",
            ),
            (good.replace("a=ssrc:77", "a=ssrc:me"), "not a number"),
            (good.replace("a=ssrc:77", "a=ssrc:0"), "none"),
            (good.replace("a=ssrc:77", "a=ssrc:4294967296"), "too large"),
        ] {
            assert_eq!(take(&bad), Err(Unusable::NotACall), "{why}");
        }
    }

    #[test]
    fn what_a_call_has_no_use_for_is_left_out() {
        let text = take(&sdp(&[
            HOST,
            "a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:x",
            "a=remote-candidates:1 10.0.0.1 1",
            "a=mid:\u{202e}0",
            "b=AS:1",
            "k=clear:x",
        ]))
        .unwrap();
        for never in ["crypto", "remote-candidates", "\u{202e}", "b=AS", "k=clear"] {
            assert!(!text.contains(never), "{never} in {text}");
        }
        assert!(text.contains("a=fingerprint:sha-256 AA:BB\r\n"));
    }

    #[test]
    fn we_send_next_to_nothing_in_pauses() {
        let text = take(&sdp(&[HOST])).unwrap();
        assert!(text.contains("a=fmtp:111 minptime=10;useinbandfec=1;usedtx=1\r\n"));
        assert!(text.contains("a=fmtp:63 111/111\r\n"), "RED as it was");
    }

    /// Whatever comes, it's refused or cut down, without a panic.
    #[test]
    fn any_text_is_refused_or_cut_down() {
        let mut rng = fastrand::Rng::with_seed(0x5EED_0D1C);
        let good = sdp(&[HOST]);
        for _ in 0..20_000 {
            let mut bytes = good.clone().into_bytes();
            for _ in 0..rng.usize(1..12) {
                let at = rng.usize(..bytes.len().max(1));
                match rng.u8(..3) {
                    _ if bytes.is_empty() => {}
                    0 => bytes[at] = rng.u8(..),
                    1 => drop(bytes.remove(at)),
                    _ => bytes.truncate(at.max(1)),
                }
            }
            let text = String::from_utf8_lossy(&bytes);
            if let Ok(text) = take(&text) {
                let taken = take(&text).expect("what was cut down can be read again");
                assert_eq!(taken, text);
            }
        }
    }
}
