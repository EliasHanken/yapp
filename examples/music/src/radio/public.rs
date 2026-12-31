//! Which addresses are on the internet, and not in the network of whoever runs the bot. A
//! station's name or redirect must never make the bot knock on a door at home.
//!
//! At home there may be addresses of the internet too: with IPv6 each computer has one, and a
//! server or an office can have IPv4 ones. The router doesn't keep the bot from those, as it's
//! behind it. So an address must also not be this computer's own, nor, with IPv6, in the same
//! network of 64 bits.
//!
//! What stays open: other computers beside this one with an IPv4 address of the internet each;
//! another part of a home that has more than one IPv6 network; the router by its own outside
//! address; and whatever a VPN leads to under such addresses. How large a network is isn't known
//! here, and guessing would shut out stations. Whoever has such a network keeps the bot from it
//! with a firewall.

use std::error::Error;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};

pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => {
            if let Some(ip) = ip.to_ipv4_mapped() {
                return is_public_v4(ip);
            }
            // Of all that's given out, less what carries another address in it, is for tests, or
            // stands in books.
            let [a, b, ..] = ip.segments();
            a & 0xE000 == 0x2000
                && a != 0x2002
                && !(a == 0x2001 && (b < 0x0200 || b == 0x0DB8))
                && !(a == 0x3FFF && b < 0x1000)
        }
    }
}

/// Whether the bot may go to `ip`: on the internet, and not at home under such an address.
pub fn may_go_to(ip: IpAddr) -> bool {
    is_public(ip) && !own_towards(ip).is_some_and(|own| is_near(ip, own))
}

/// Which of this computer's addresses it would use to reach `ip`. None if there's no way there:
/// then nothing can be reached either. Nothing is sent: connecting a UDP socket only looks up
/// the way.
fn own_towards(ip: IpAddr) -> Option<IpAddr> {
    let any: IpAddr = match ip {
        IpAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        IpAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    let socket = UdpSocket::bind((any, 0)).ok()?;
    socket.connect((ip, 443)).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

/// Whether `ip` is the computer with the address `own`, or in the same IPv6 network.
fn is_near(ip: IpAddr, own: IpAddr) -> bool {
    match (ip.to_canonical(), own.to_canonical()) {
        (IpAddr::V6(ip), IpAddr::V6(own)) => ip.segments()[..4] == own.segments()[..4],
        (ip, own) => ip == own,
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    let shared = a == 100 && b & 0xC0 == 64;
    let special = (a, b, c) == (192, 0, 0) || (a, b, c) == (192, 88, 99);
    let tests = a == 198 && b & 0xFE == 18;
    !(a == 0
        || a >= 224
        || shared
        || special
        || tests
        || ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_documentation())
}

/// Looks names up, and refuses one that isn't only on the internet. What was checked is what's
/// connected to: there's no second look.
pub struct OnTheInternet;

impl Resolve for OnTheInternet {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let found: Vec<SocketAddr> = found.collect();
            if found.is_empty() || !found.iter().all(|at| may_go_to(at.ip())) {
                return Err(io::Error::other("it isn't on the internet").into());
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(Box::new(found.into_iter()) as Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_computer_and_its_ipv6_network_are_near() {
        let near = |ip: &str, own: &str| is_near(ip.parse().unwrap(), own.parse().unwrap());
        for (ip, own) in [
            ("198.51.7.9", "198.51.7.9"),
            ("::ffff:198.51.7.9", "198.51.7.9"),
            ("2a00:1:2:3::5", "2a00:1:2:3::5"),
            ("2a00:1:2:3:ffff::1", "2a00:1:2:3:a:b:c:d"),
        ] {
            assert!(near(ip, own), "{ip} from {own}");
        }
        for (ip, own) in [
            ("198.51.7.10", "198.51.7.9"),
            ("2a00:1:2:4::5", "2a00:1:2:3::5"),
            ("2a00:1:2:3::5", "198.51.7.9"),
            ("198.51.7.9", "192.168.1.5"),
        ] {
            assert!(!near(ip, own), "{ip} from {own}");
        }
    }

    #[test]
    fn the_way_to_an_address_says_which_is_ones_own() {
        let home = Ipv4Addr::LOCALHOST.into();
        assert_eq!(own_towards(home), Some(home));
    }

    #[test]
    fn addresses_at_home_are_not_on_the_internet() {
        let is = |ip: &str| is_public(ip.parse().unwrap());
        for home in [
            "0.0.0.0",
            "10.1.2.3",
            "100.100.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "192.0.0.8",
            "192.168.1.1",
            "198.19.0.1",
            "203.0.113.9",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::127.0.0.1",
            "64:ff9b::7f00:1",
            "2001::1",
            "2001:db8::1",
            "2002:7f00:1::1",
            "3fff::1",
            "fc00::1",
            "fe80::1",
            "ff02::1",
        ] {
            assert!(!is(home), "{home}");
        }
        for out in [
            "1.1.1.1",
            "100.128.0.1",
            "198.20.0.1",
            "2606:4700::1111",
            "2001:4860::8888",
        ] {
            assert!(is(out), "{out}");
        }
    }
}
