//! Where webhooks may go (ADR-0016 section 6, threat T33): only public addresses. The
//! address is checked when it is set, and resolved and checked again at every connect;
//! the connection goes to the addresses that were checked, with no second lookup.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// May a webhook connect to `ip`? False for loopback, private, link-local (the cloud
/// metadata address included), carrier-grade NAT, unspecified, multicast, broadcast,
/// reserved and documentation space, and for IPv6 forms that carry one of those
/// (IPv4-mapped, NAT64, 6to4).
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

/// IPv4 ranges that aren't the public internet (IANA special-purpose registry).
const NOT_PUBLIC_V4: [(Ipv4Addr, u8); 15] = [
    (Ipv4Addr::new(0, 0, 0, 0), 8),       // "this network", unspecified
    (Ipv4Addr::new(10, 0, 0, 0), 8),      // private
    (Ipv4Addr::new(100, 64, 0, 0), 10),   // carrier-grade NAT (Tailscale's range)
    (Ipv4Addr::new(127, 0, 0, 0), 8),     // loopback
    (Ipv4Addr::new(169, 254, 0, 0), 16),  // link-local, the cloud metadata address
    (Ipv4Addr::new(172, 16, 0, 0), 12),   // private
    (Ipv4Addr::new(192, 0, 0, 0), 24),    // IETF protocol assignments
    (Ipv4Addr::new(192, 0, 2, 0), 24),    // documentation
    (Ipv4Addr::new(192, 88, 99, 0), 24),  // 6to4 relay anycast
    (Ipv4Addr::new(192, 168, 0, 0), 16),  // private
    (Ipv4Addr::new(198, 18, 0, 0), 15),   // benchmarking
    (Ipv4Addr::new(198, 51, 100, 0), 24), // documentation
    (Ipv4Addr::new(203, 0, 113, 0), 24),  // documentation
    (Ipv4Addr::new(224, 0, 0, 0), 4),     // multicast
    (Ipv4Addr::new(240, 0, 0, 0), 4),     // reserved, broadcast
];

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let bits = u32::from(ip);
    !NOT_PUBLIC_V4.iter().any(|&(net, len)| {
        let mask = u32::MAX << (32 - u32::from(len));
        bits & mask == u32::from(net) & mask
    })
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let bits = u128::from(ip);
    let within = |net: u128, len: u32| bits >> (128 - len) == net >> (128 - len);
    // Forms that carry an IPv4 address: judged by that address.
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_v4(v4);
    }
    if within(0x0064_ff9b_u128 << 96, 96) {
        return is_public_v4(Ipv4Addr::from(bits as u32)); // NAT64
    }
    if within(0x2002_u128 << 112, 16) {
        return is_public_v4(Ipv4Addr::from((bits >> 80) as u32)); // 6to4
    }
    // Only global unicast, less its special ranges: Teredo, benchmarking, ORCHID and
    // documentation. Everything outside 2000::/3 (loopback, unspecified, the deprecated
    // IPv4-compatible form, unique local, link-local, site-local, multicast) is refused.
    within(1_u128 << 125, 3)
        && !within(0x2001_0000_u128 << 96, 32)
        && !within(0x2001_0002_u128 << 96, 48)
        && !within(0x2001_0010_u128 << 96, 28)
        && !within(0x2001_0db8_u128 << 96, 32)
        && !within(0x3fff_u128 << 112, 20)
}

/// Longest webhook address, in bytes.
pub const MAX_ADDRESS: usize = 2048;

/// Why a webhook address is refused, in plain words.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Refused(pub &'static str);

/// Check a webhook address: `https://` (plain `http://` only with development webhooks),
/// a host, no user name or password, at most [`MAX_ADDRESS`] bytes, and an address
/// written as an IP must be public. A name is checked when it's resolved, at every
/// connect ([`GuardedResolver`]).
pub fn check_address(text: &str, development: bool) -> Result<reqwest::Url, Refused> {
    if text.len() > MAX_ADDRESS {
        return Err(Refused("the address is too long"));
    }
    let url = reqwest::Url::parse(text).map_err(|_| Refused("that isn't a web address"))?;
    match url.scheme() {
        "https" => {}
        "http" if development => {}
        _ => return Err(Refused("a webhook address must start with https://")),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Refused(
            "a webhook address can't carry a user name or password",
        ));
    }
    let host = url
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or(Refused("a webhook address needs a host"))?;
    let literal = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
        .ok();
    if let Some(ip) = literal
        && !development
        && !is_public(ip)
    {
        return Err(Refused("a webhook can't go to a private or local address"));
    }
    Ok(url)
}

/// The lowest port a webhook of a developer who isn't an instance admin may use besides
/// 443: below it are the well-known services (SSH, SMTP, databases' defaults) that a
/// webhook, with the delivery status as its answer, could otherwise probe on any host.
pub const LOWEST_OPEN_PORT: u16 = 1024;

/// For developers who aren't instance admins: the address's port is 443 (also the
/// default for `https://`) or from [`LOWEST_OPEN_PORT`] up.
pub fn check_port(url: &reqwest::Url) -> Result<(), Refused> {
    match url.port_or_known_default() {
        Some(443) => Ok(()),
        Some(port) if port >= LOWEST_OPEN_PORT => Ok(()),
        _ => Err(Refused("a webhook's port must be 443, or 1024 or above")),
    }
}

/// Every answer for a name must be public; no answer at all is refused too.
pub fn screen(addrs: &[SocketAddr], development: bool) -> Result<(), Refused> {
    if addrs.is_empty() {
        return Err(Refused("the webhook's host has no address"));
    }
    if !development && addrs.iter().any(|a| !is_public(a.ip())) {
        return Err(Refused(
            "the webhook's host resolves to a private or local address",
        ));
    }
    Ok(())
}

/// Resolves webhook hosts for the HTTP client and refuses a name if any of its addresses
/// isn't public. The client connects to the addresses returned here, so what was checked
/// is what is used: a name can't answer differently on a second lookup.
#[derive(Debug, Clone, Copy)]
pub struct GuardedResolver {
    /// Development webhooks: private and local addresses allowed.
    pub development: bool,
}

impl reqwest::dns::Resolve for GuardedResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let development = self.development;
        Box::pin(async move {
            let addrs: Vec<SocketAddr> =
                tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            screen(&addrs, development)?;
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::dns::Resolve;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn private_and_special_addresses_are_refused() {
        for s in [
            "127.0.0.1",
            "127.8.9.10",
            "169.254.169.254",
            "10.0.0.1",
            "10.255.255.255",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "100.64.0.1",
            "100.127.255.255",
            "0.0.0.0",
            "0.1.2.3",
            "255.255.255.255",
            "224.0.0.1",
            "240.0.0.1",
            "192.0.0.8",
            "192.0.2.1",
            "198.18.0.1",
            "198.51.100.7",
            "203.0.113.9",
            "::1",
            "::",
            "fe80::1",
            "fc00::1",
            "fd12:3456::1",
            "ff02::1",
            "fec0::1",
            "2001:db8::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "::ffff:10.0.0.1",
            "64:ff9b::7f00:1",
            "2002:7f00:1::",
            "2001::1",
            "::127.0.0.1",
        ] {
            assert!(!is_public(ip(s)), "{s} must be refused");
        }
    }

    #[test]
    fn public_addresses_are_allowed() {
        for s in [
            "1.1.1.1",
            "8.8.8.8",
            "93.184.216.34",
            "172.32.0.1",
            "100.128.0.1",
            "2606:4700:4700::1111",
            "::ffff:8.8.8.8",
            "2002:0808:0808::",
        ] {
            assert!(is_public(ip(s)), "{s} is public");
        }
    }

    #[test]
    fn an_address_is_https_with_a_host_and_no_credentials() {
        let ok = |t: &str, dev: bool| check_address(t, dev).is_ok();
        assert!(ok("https://bot.example.com/hook", false));
        assert!(ok("https://93.184.216.34:8443/hook", false));
        assert!(!ok("http://bot.example.com/hook", false));
        assert!(ok("http://bot.example.com/hook", true));
        assert!(!ok("ftp://bot.example.com/", true));
        assert!(!ok("https://user:pw@bot.example.com/", false));
        assert!(!ok("not an address", false));
        assert!(!ok(
            &format!("https://bot.example.com/{}", "a".repeat(MAX_ADDRESS)),
            false
        ));
        for private in [
            "https://127.0.0.1/",
            "https://169.254.169.254/latest/meta-data",
            "https://10.1.2.3/",
            "https://100.64.0.1/",
            "https://[::ffff:127.0.0.1]/",
            "https://[::1]/",
        ] {
            assert!(!ok(private, false), "{private}");
            assert!(
                ok(&private.replace("https", "http"), true),
                "{private} in development"
            );
        }
    }

    #[test]
    fn a_non_admins_port_is_443_or_unprivileged() {
        let port = |s: &str| check_port(&reqwest::Url::parse(s).unwrap());
        for ok in [
            "https://example.com/hook",
            "https://example.com:443/",
            "https://example.com:1024/",
            "https://example.com:8443/",
            "https://example.com:65535/",
        ] {
            assert!(port(ok).is_ok(), "{ok}");
        }
        for refused in [
            "https://example.com:22/",
            "https://example.com:25/",
            "https://example.com:80/",
            "https://example.com:1023/",
            "http://example.com/",
        ] {
            assert!(port(refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn a_name_is_refused_if_any_answer_is_private() {
        let at = |s: &str| SocketAddr::new(ip(s), 443);
        assert!(screen(&[at("93.184.216.34")], false).is_ok());
        assert!(screen(&[at("93.184.216.34"), at("10.0.0.1")], false).is_err());
        assert!(screen(&[], false).is_err());
        assert!(screen(&[at("10.0.0.1")], true).is_ok());
    }

    #[tokio::test]
    async fn a_name_that_resolves_to_loopback_is_refused_at_connect() {
        let guard = GuardedResolver { development: false };
        let refused = guard
            .resolve("localhost".parse().unwrap())
            .await
            .err()
            .expect("localhost is refused");
        assert!(
            refused.to_string().contains("private or local"),
            "{refused}"
        );
        let dev = GuardedResolver { development: true };
        assert!(dev.resolve("localhost".parse().unwrap()).await.is_ok());
    }
}
