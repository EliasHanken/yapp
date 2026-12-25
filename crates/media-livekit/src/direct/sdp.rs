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
//! [`MAX_CANDIDATES`], with [`MAX_PORTS`] on them, over all the tries of a call.
//!
//! libwebrtc writes a line it can't read into the log, so each has to be in the shape it
//! reads ([`is_well_formed`]); and it sends what the other side says it takes, so that can
//! only be Opus ([`voice_format`]).

use std::collections::HashSet;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};

use yapp_protocol::direct_calls::{MAX_CANDIDATES, MAX_SIGNAL_BYTES};

/// Nothing listens below this but services, which are no business of a call's.
const FIRST_PORT: u16 = 1024;

/// How many ports the other side may name in a call, on all their addresses together: each
/// try has new ones. Enough for hours of a network that comes and goes.
const MAX_PORTS: usize = 200;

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
    #[error("its voice isn't in Opus")]
    Codec,
    #[error("it has a line that makes no sense")]
    Garbled,
}

/// The addresses the other person has named in a call.
#[derive(Debug, Default)]
pub(super) struct Addresses {
    hosts: HashSet<IpAddr>,
    ports: HashSet<SocketAddr>,
}

impl Addresses {
    /// Whether `address` is one of theirs, or can still become one.
    fn take(&mut self, address: SocketAddr) -> bool {
        let host = address.ip();
        let known = self.ports.contains(&address);
        let room = self.ports.len() < MAX_PORTS
            && (self.hosts.contains(&host) || self.hosts.len() < MAX_CANDIDATES);
        if !known && room {
            self.hosts.insert(host);
            self.ports.insert(address);
        }
        known || room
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
    let text = said.text(false);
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
    Ok((said.text(true), said.source))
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
    fn read(text: &str, mut take: impl FnMut(SocketAddr) -> bool) -> Result<Described, Unusable> {
        let mut said = Described {
            lines: Vec::new(),
            at: 0,
            candidates: Vec::new(),
            source: 0,
        };
        let mut parts = Vec::new();
        let mut sources = HashSet::new();
        // The numbers the voice may come by, those said to be a codec of it, and those
        // something more is said of.
        let (mut numbers, mut codecs) = (HashSet::new(), HashSet::new());
        let mut detailed = HashSet::new();
        for line in text.lines() {
            // Judged as it will be passed on, not as it came.
            let Some(line) = without_addresses(line)? else {
                continue;
            };
            if !is_in_its_place(&line, said.lines.len(), parts.is_empty()) {
                return Err(Unusable::Garbled);
            }
            if let Some(voice) = line.strip_prefix("m=audio ") {
                // After its port and the protocol.
                numbers.extend(voice.split(' ').skip(2).map(str::to_owned));
            }
            if let Some(format) = line.strip_prefix("a=rtpmap:") {
                if parts != ["m=audio"] {
                    return Err(Unusable::NotACall);
                }
                let number = voice_format(format).ok_or(Unusable::Codec)?;
                if !codecs.insert(number.to_owned()) {
                    return Err(Unusable::Codec);
                }
            }
            let detail = line.strip_prefix("a=fmtp:");
            if let Some(detail) = detail.or_else(|| line.strip_prefix("a=rtcp-fb:")) {
                detailed.extend(detail.split(' ').next().map(str::to_owned));
            }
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
                let source = source.split(' ').next().and_then(digits);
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
        // Some numbers stand for a codec without being said to.
        if numbers.is_empty() || numbers != codecs || !detailed.is_subset(&codecs) {
            return Err(Unusable::Codec);
        }
        Ok(said)
    }

    /// Adds a `candidate` (what follows its name), if it may be used and `take` takes it.
    fn add(&mut self, candidate: Option<&str>, mut take: impl FnMut(SocketAddr) -> bool) {
        if self.candidates.len() < MAX_CANDIDATES
            && let Some(candidate) = candidate.and_then(Candidate::read)
            && !self.candidates.contains(&candidate)
            && take(SocketAddr::new(candidate.address, candidate.port))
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

    /// Written out again. To be `quiet_in_pauses`, our encoder is told to send next to
    /// nothing then (DTX), as it does through the media server: it goes by what the other
    /// side says it takes, whatever that was.
    fn text(&self, quiet_in_pauses: bool) -> String {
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
            let opus = said.strip_prefix("a=rtpmap:").and_then(opus_number);
            let detail = said.strip_prefix("a=fmtp:");
            if let Some(number) = opus.filter(|_| quiet_in_pauses) {
                line(said);
                line(&self.with_dtx(number));
            } else if !(quiet_in_pauses && detail.is_some_and(|d| self.is_of_opus(d))) {
                line(said);
            }
        }
        text
    }

    /// What is said of the Opus that goes by `number`, with DTX on.
    fn with_dtx(&self, number: &str) -> String {
        let details = self.lines.iter().filter_map(|line| {
            let (of, detail) = line.strip_prefix("a=fmtp:")?.split_once(' ')?;
            (of == number).then_some(detail)
        });
        let kept = details.flat_map(|detail| detail.split(';')).map(str::trim);
        let kept = kept.filter(|said| {
            let name = said.split('=').next().unwrap_or_default().trim();
            !name.is_empty() && !name.eq_ignore_ascii_case("usedtx")
        });
        let all: Vec<&str> = kept.chain(["usedtx=1"]).collect();
        format!("a=fmtp:{number} {}", all.join(";"))
    }

    /// Whether `detail` (what follows `a=fmtp:`) is of a number Opus goes by.
    fn is_of_opus(&self, detail: &str) -> bool {
        let number = detail.split(' ').next();
        let mut formats = self
            .lines
            .iter()
            .filter_map(|l| l.strip_prefix("a=rtpmap:"));
        formats.any(|format| number.is_some() && opus_number(format) == number)
    }
}

/// The number in a `format` (what follows `a=rtpmap:`), if it's Opus's.
fn opus_number(format: &str) -> Option<&str> {
    let (number, codec) = format.split_once(' ')?;
    let name = codec.split('/').next()?;
    name.eq_ignore_ascii_case("opus").then_some(number)
}

/// The number of a voice's `format` (what follows `a=rtpmap:`), if it's Opus, or RED around
/// it, by a number free for it.
fn voice_format(format: &str) -> Option<&str> {
    let (number, codec) = format.split_once(' ')?;
    let known = ["opus/48000/2", "red/48000/2"]
        .iter()
        .any(|known| known.eq_ignore_ascii_case(codec));
    let free = matches!(digits(number)?, 35..=65 | 96..=127);
    (known && free).then_some(number)
}

/// `text` as a number, if it's written as numbers are: no sign, and no zeros before it.
fn digits(text: &str) -> Option<u32> {
    let plain = text.bytes().all(|b| b.is_ascii_digit()) && (text == "0" || !text.starts_with('0'));
    text.parse().ok().filter(|_| plain)
}

/// Whether `text` can name something in a description.
fn is_a_name(text: &str) -> bool {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.".contains(&b);
    !text.is_empty() && text.bytes().all(plain)
}

/// Whether `line` may come after so many `before` it: a description begins with the same
/// four, once each, and says where to connect to only in a part.
fn is_in_its_place(line: &str, before: usize, no_part_yet: bool) -> bool {
    match ["v=", "o=", "s=", "t="]
        .iter()
        .position(|first| line.starts_with(first))
    {
        Some(place) => place == before,
        None => before >= 4 && !(no_part_yet && line.starts_with("c=")),
    }
}

/// Whether the attribute `name` with this `value` is as libwebrtc reads it. What codec it
/// is, and whose voice, is looked at where they're read.
fn is_well_formed(name: &str, value: Option<&str>) -> bool {
    let Some(value) = value else {
        return matches!(
            name,
            "extmap-allow-mixed"
                | "inactive"
                | "recvonly"
                | "sendonly"
                | "sendrecv"
                | "rtcp-mux"
                | "rtcp-rsize"
        );
    };
    let words: Vec<&str> = value.split(' ').collect();
    let secret = |of: std::ops::RangeInclusive<usize>| {
        let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'+' || b == b'/';
        of.contains(&value.len()) && value.bytes().all(plain)
    };
    match (name, words.as_slice()) {
        ("fingerprint", ["sha-256", print]) => is_sha_256(print),
        ("ice-ufrag", _) => secret(4..=256),
        ("ice-pwd", _) => secret(22..=256),
        ("setup", [role]) => ["active", "passive", "actpass"].contains(role),
        ("fmtp" | "rtcp-fb", [number, says, ..]) => {
            digits(number).is_some_and(|n| n < 128) && !says.is_empty()
        }
        ("extmap", [id, what, ..]) => {
            digits(id).is_some_and(|n| (1..=255).contains(&n)) && !what.is_empty()
        }
        ("sctp-port", [port]) => digits(port).is_some_and(is_a_port),
        ("max-message-size" | "maxptime" | "ptime", [number]) => {
            digits(number).is_some_and(|n| n <= 1 << 20)
        }
        ("mid", [mid]) => is_a_name(mid),
        ("msid", [stream]) => !stream.is_empty(),
        ("msid", [stream, track]) => !stream.is_empty() && !track.is_empty(),
        ("group", all) => all.iter().all(|word| is_a_name(word)),
        // What it says of the voice: a name and a value.
        ("ssrc", [_, says] | [_, says, _]) if !words.contains(&"") => {
            (says.split_once(':')).is_some_and(|(name, _)| !name.is_empty())
        }
        ("ice-options" | "msid-semantic" | "rtpmap", _) => true,
        _ => false,
    }
}

/// Whether `part` (what follows `m=`) is as a call has it, or of a kind it hasn't, which is
/// looked at where the parts are.
fn is_a_part(part: &str) -> bool {
    let words: Vec<&str> = part.split(' ').collect();
    let port = |port: &str| digits(port).is_some_and(is_a_port);
    match words.as_slice() {
        ["audio", at, "UDP/TLS/RTP/SAVPF", numbers @ ..] => {
            port(at) && numbers.iter().all(|number| digits(number).is_some())
        }
        ["application", at, "UDP/DTLS/SCTP", "webrtc-datachannel"] => port(at),
        [kind, ..] => !["audio", "application"].contains(kind),
        [] => false,
    }
}

fn is_a_port(number: u32) -> bool {
    number <= u32::from(u16::MAX)
}

/// Whether `print` is a SHA-256 fingerprint: 32 bytes in capitals, with colons.
fn is_sha_256(print: &str) -> bool {
    let hex = |b: u8| matches!(b, b'0'..=b'9' | b'A'..=b'F');
    let bytes: Vec<&str> = print.split(':').collect();
    bytes.len() == 32 && (bytes.iter()).all(|b| b.len() == 2 && b.bytes().all(hex))
}

/// `line` with no address in it, or nothing if a call has no use for it.
fn without_addresses(line: &str) -> Result<Option<String>, Unusable> {
    let plain = line.chars().all(|c| c.is_ascii_graphic() || c == ' ');
    let Some((kind, value)) = line.split_once('=').filter(|_| plain) else {
        return Ok(None);
    };
    let line = match kind {
        "c" => "c=IN IP4 0.0.0.0".into(),
        "o" => {
            // The name, the session and its version; then the address.
            let mut said = value.split(' ').skip(1);
            let mut number = || {
                said.next()
                    .filter(|n| !n.starts_with('+') && n.parse::<u64>().is_ok())
            };
            let (Some(session), Some(version)) = (number(), number()) else {
                return Err(Unusable::Garbled);
            };
            format!("o=- {session} {version} IN IP4 127.0.0.1")
        }
        "a" => {
            let (name, value) = match value.split_once(':') {
                Some((name, value)) => (name, Some(value)),
                None => (value, None),
            };
            match name {
                "rtcp" => "a=rtcp:9 IN IP4 0.0.0.0".into(),
                "candidate" if value.is_some() => line.to_owned(),
                _ if !ATTRIBUTES.contains(&name) => return Ok(None),
                _ if is_well_formed(name, value) => line.to_owned(),
                _ => return Err(Unusable::Garbled),
            }
        }
        "v" if value == "0" => line.to_owned(),
        "s" => "s=-".into(),
        "t" if value == "0 0" => line.to_owned(),
        "m" if is_a_part(value) => line.to_owned(),
        "v" | "t" | "m" => return Err(Unusable::Garbled),
        _ => return Ok(None),
    };
    Ok(Some(line))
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
                // 0.x.x.x, "this network", and 240 up, which nobody was given.
                || matches!(v4.octets()[0], 0 | 240..))
        }
        IpAddr::V6(v6) => {
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_unicast_link_local()
                || v6.is_multicast()
                || carries_an_ipv4_address(v6))
        }
    }
}

/// An IPv4 address in disguise, which could be one of those a device doesn't have, or one
/// that a gateway on the way turns it into.
fn carries_an_ipv4_address(v6: Ipv6Addr) -> bool {
    v6.to_ipv4().is_some()
        || matches!(
            v6.segments(),
            // Translated (SIIT), NAT64 (well known, and a network's own), Teredo and 6to4.
            [0, 0, 0, 0, 0xffff, 0, ..]
                | [0x64, 0xff9b, 0, 0, 0, 0, ..]
                | [0x64, 0xff9b, 1, ..]
                | [0x2001, 0, ..]
                | [0x2002, ..]
        )
}

#[cfg(test)]
mod tests {
    use livekit::webrtc::session_description::{SdpType, SessionDescription};

    use super::*;

    const HOST: &str = "a=candidate:1 1 udp 2122260223 192.168.1.20 50123 typ host \
                        generation 0 network-id 1 network-cost 10";

    const FINGERPRINT: &str = "a=fingerprint:sha-256 \
        00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:\
        00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF";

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
            "a=ice-pwd:0123456789abcdefghijkl",
            FINGERPRINT,
            "a=setup:actpass",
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
            "1 1 udp 1 240.0.0.1 50000 typ host",
            "1 1 udp 1 ::7f00:1 50000 typ host",
            "1 1 udp 1 ::ffff:0:127.0.0.1 50000 typ host",
            "1 1 udp 1 64:ff9b::7f00:1 50000 typ host",
            "1 1 udp 1 64:ff9b:1::7f00:1 50000 typ host",
            "1 1 udp 1 2002:7f00:1::1 50000 typ host",
            "1 1 udp 1 2001:0:7f00:1::1 50000 typ host",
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

    /// Each try may name other ports; one computer's can't all be knocked at that way.
    #[test]
    fn they_name_two_hundred_ports_in_a_call_at_most() {
        let mut addresses = Addresses::default();
        let mut try_from = |port: usize| {
            let line = format!("a=candidate:1 1 udp 1 10.0.0.1 {port} typ host");
            received(&sdp(&[&line]), &mut addresses).map(|_| ())
        };
        for i in 0..200 {
            assert_eq!(try_from(50_000 + i), Ok(()), "{i}");
        }
        assert_eq!(try_from(50_200), Err(Unusable::NoAddress));
        assert_eq!(try_from(50_199), Ok(()), "one named before");
    }

    /// What we send is encoded as they say: it's Opus, whatever they say.
    #[test]
    fn the_voice_is_in_opus_and_nothing_else() {
        let good = sdp(&[HOST]);
        for (from, to) in [
            ("opus/48000/2", "L16/48000/2"),
            ("opus/48000/2", "PCMU/8000"),
            ("opus/48000/2", "opus/48000"),
            ("red/48000/2", "red/8000"),
            ("red/48000/2", "telephone-event/8000"),
            // Numbers that stand for a codec by themselves.
            ("SAVPF 63 111", "SAVPF 63 111 0"),
            ("SAVPF 63 111", "SAVPF 8"),
            ("SAVPF 63 111", "SAVPF 63 111 112"),
            ("SAVPF 63 111", "SAVPF"),
            ("a=rtpmap:111 ", "a=rtpmap:0 "),
            ("a=rtpmap:111 ", "a=rtpmap:63 "),
            ("a=fmtp:111 ", "a=fmtp:112 "),
        ] {
            let bad = good.replace(from, to);
            assert_ne!(bad, good, "{from}");
            assert_eq!(take(&bad), Err(Unusable::Codec), "{to}");
        }
        assert!(take(&good.replace("opus/48000/2", "OPUS/48000/2")).is_ok());
    }

    /// libwebrtc writes a line it can't read into the log, whatever is in it.
    #[test]
    fn a_line_that_isnt_as_it_should_be_doesnt_reach_libwebrtc() {
        let good = sdp(&[HOST]);
        let said = "SAID-BY-A-FRIEND-192.0.2.7";
        for (from, to) in [
            ("sha-256 00", "sha-256 0"),
            ("sha-256 00", "sha-256 0g"),
            ("sha-256 00", "sha-256 aa"),
            ("sha-256 00:11:", "sha-256 "),
            ("sha-256 ", said),
            ("a=ice-ufrag:abcd", "a=ice-ufrag:abc"),
            ("a=ice-ufrag:abcd", "a=ice-ufrag"),
            ("a=ice-ufrag:", "a=ice-ufrag:192.0.2.7 "),
            ("a=ice-pwd:01", "a=ice-pwd:"),
            ("a=ice-pwd:", "a=ice-pwd:192.0.2.7"),
            ("actpass", said),
            ("a=sctp-port:5000", "a=sctp-port:SAID-BY-A-FRIEND"),
            ("a=fmtp:111 ", "a=fmtp:SAID-BY-A-FRIEND "),
            ("a=fmtp:111 ", "a=fmtp:+111 "),
            ("a=mid:0", "a=rtcp-mux:SAID-BY-A-FRIEND"),
            ("a=mid:0", "a=extmap:SAID BY-A-FRIEND"),
            ("t=0 0", "t=SAID-BY-A-FRIEND"),
            ("v=0", "v=SAID-BY-A-FRIEND"),
            ("o=- 4611 2", "o=- SAID-BY A-FRIEND"),
            ("m=audio 50123", "m=audio SAID-BY-A-FRIEND"),
            ("UDP/TLS/RTP/SAVPF", "RTP/AVP"),
            ("webrtc-datachannel", "5000"),
            ("s=-", "s=-\r\ns=-"),
            ("o=- 4611 2 IN IP4 192.168.1.20\r\n", ""),
            ("a=mid:0", "a=mid:<0"),
            ("BUNDLE 0 1", "BUNDLE 0 <1"),
            ("a=mid:0", "a=candidate"),
            ("a=ssrc:77 cname:x", "a=ssrc:77 SAID-BY-A-FRIEND"),
        ] {
            let bad = good.replacen(from, to, 1);
            assert_ne!(bad, good, "{from}");
            assert_eq!(take(&bad), Err(Unusable::Garbled), "{to}");
        }
    }

    /// So there's nothing of theirs for it to quote.
    #[test]
    fn libwebrtc_can_read_whatever_gets_through() {
        let mut rng = fastrand::Rng::with_seed(0x0DD_1155);
        let good = sdp(&[HOST, "a=extmap:1 urn:x", "a=rtcp-fb:111 transport-cc"]);
        let (mut through, mut unread) = (0, HashSet::new());
        for _ in 0..30_000 {
            let mut bytes = good.clone().into_bytes();
            for _ in 0..rng.usize(1..4) {
                let at = rng.usize(..bytes.len());
                match rng.u8(..4) {
                    0 => bytes[at] = rng.u8(b' '..=b'~'),
                    1 => drop(bytes.remove(at)),
                    2 => bytes.insert(at, rng.u8(b' '..=b'~')),
                    // A line's end, so the rest is one of its own.
                    _ => bytes.splice(at..at, *b"\r\n").for_each(drop),
                }
            }
            if let Ok(text) = take(&String::from_utf8(bytes).unwrap()) {
                through += 1;
                let read = SessionDescription::parse(&text, SdpType::Offer);
                unread.extend(read.err().map(|e| (e.line, e.description)));
            }
        }
        assert!(unread.is_empty(), "{unread:?}");
        assert!(through > 1_000, "{through}");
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
            good.replace("a=ssrc:77", "a=x-made-up:77"),
            // A codec named where it doesn't count.
            good.replace("a=mid:1", "a=rtpmap:112 opus/48000/2"),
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
        assert!(text.contains(&format!("{FINGERPRINT}\r\n")));
    }

    #[test]
    fn we_send_next_to_nothing_in_pauses() {
        let text = take(&sdp(&[HOST])).unwrap();
        assert!(text.contains("a=fmtp:111 minptime=10;useinbandfec=1;usedtx=1\r\n"));
        assert!(text.contains("a=fmtp:63 111/111\r\n"), "RED as it was");
        // Whatever they say of it, and by whichever number we'd send.
        let formats = |text: &str| -> Vec<String> {
            let formats = text.lines().filter_map(|l| l.strip_prefix("a=fmtp:"));
            formats.map(str::to_owned).collect()
        };
        let said = "a=fmtp:111 minptime=10;useinbandfec=1\r\n";
        for (theirs, ours) in [
            ("a=fmtp:111 usedtx=0\r\n", "111 usedtx=1"),
            (
                "a=fmtp:111 usedtx=1; UseDTX=0 ;stereo=1\r\n",
                "111 stereo=1;usedtx=1",
            ),
            ("", "111 usedtx=1"),
        ] {
            let text = take(&sdp(&[HOST]).replace(said, theirs)).unwrap();
            assert_eq!(formats(&text), [ours, "63 111/111"], "{theirs}");
        }
        let two = sdp(&[HOST, "a=rtpmap:112 opus/48000/2"]).replace("SAVPF 63", "SAVPF 112 63");
        let text = take(&two).unwrap();
        assert_eq!(formats(&text).len(), 3, "{text}");
        assert_eq!(text.matches("usedtx=1").count(), 2, "{text}");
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
