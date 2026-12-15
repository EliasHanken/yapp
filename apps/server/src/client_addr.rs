//! The address a request comes from: the connection's peer, or, when that peer is a
//! reverse proxy the operator trusts, the client the proxy names in `X-Forwarded-For`.
//!
//! The per-address limits (login, account creation) and the network a session is
//! remembered by use this address. Behind a proxy on the same machine every connection
//! comes from the proxy, so without this everyone would share one address.

use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::HeaderMap;
use axum::http::request::Parts;
use ipnet::IpNet;

use crate::app::AppState;
use crate::error::AppError;

/// The reverse proxies whose `X-Forwarded-For` the server believes (`--trusted-proxy`).
/// Empty by default: the header is then never read, whoever sends it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrustedProxies(Vec<IpNet>);

/// A `--trusted-proxy` value that isn't an address or a range, or trusts everyone.
#[derive(Debug, thiserror::Error)]
pub enum ProxySettingError {
    #[error("{0:?} is not an IP address or a range such as 10.0.0.0/8")]
    Invalid(String),
    #[error("{0:?} would trust every address, so anyone could choose their own")]
    Everyone(String),
}

impl TrustedProxies {
    /// Parse addresses (`127.0.0.1`, `::1`) and ranges (`100.64.0.0/10`).
    pub fn parse<S: AsRef<str>>(values: &[S]) -> Result<Self, ProxySettingError> {
        values
            .iter()
            .map(|v| {
                let v = v.as_ref().trim();
                let net = match v.parse::<IpNet>() {
                    Ok(net) => net.trunc(),
                    Err(_) => v
                        .parse::<IpAddr>()
                        .map(|ip| IpNet::from(ip.to_canonical()))
                        .map_err(|_| ProxySettingError::Invalid(v.to_owned()))?,
                };
                if net.prefix_len() == 0 {
                    return Err(ProxySettingError::Everyone(v.to_owned()));
                }
                Ok(net)
            })
            .collect::<Result<_, _>>()
            .map(Self)
    }

    /// Whether any proxy is trusted.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Where a request from `peer` with these `headers` really comes from.
    ///
    /// Only a trusted peer's `X-Forwarded-For` is read. Each proxy appends the address it
    /// was reached from, so the list is read from the right: trusted proxies are skipped
    /// and the first address that isn't one is the client. Anything to its left came from
    /// the client and is never believed. A malformed entry where the client should be
    /// means the proxy can't be understood, so the peer is used (and logged, without
    /// the header's contents).
    pub fn client_ip(&self, peer: IpAddr, headers: &HeaderMap) -> IpAddr {
        let peer = peer.to_canonical();
        if !self.trusts(peer) {
            return peer;
        }
        match self.forwarded_client(headers) {
            Ok(Some(client)) => client,
            Ok(None) => peer,
            Err(reason) => {
                tracing::debug!(%peer, reason, "unusable X-Forwarded-For; using the proxy's address");
                peer
            }
        }
    }

    fn trusts(&self, ip: IpAddr) -> bool {
        self.0.iter().any(|net| net.contains(&ip))
    }

    /// The right-most forwarded address that isn't a trusted proxy; if every one is, the
    /// left-most (the farthest hop known). `None` without the header.
    fn forwarded_client(&self, headers: &HeaderMap) -> Result<Option<IpAddr>, &'static str> {
        // Several header lines are one list, in order (RFC 9110 §5.3).
        let mut farthest = None;
        for line in headers.get_all(X_FORWARDED_FOR).iter().rev() {
            let line = line.to_str().map_err(|_| "not text")?;
            for entry in line.rsplit(',') {
                let ip = entry
                    .trim()
                    .parse::<IpAddr>()
                    .map_err(|_| "not an IP address")?
                    .to_canonical();
                if !self.trusts(ip) {
                    return Ok(Some(ip));
                }
                farthest = Some(ip);
            }
        }
        Ok(farthest)
    }
}

const X_FORWARDED_FOR: &str = "x-forwarded-for";

/// The resolved client address of a request, for handlers (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientIp(pub IpAddr);

impl FromRequestParts<AppState> for ClientIp {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let ConnectInfo(peer) = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .copied()
            .ok_or_else(|| AppError::Internal(anyhow::anyhow!("no peer address")))?;
        Ok(ClientIp(
            state
                .config
                .trusted_proxies
                .client_ip(peer.ip(), &parts.headers),
        ))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use axum::http::HeaderValue;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn trusting(values: &[&str]) -> TrustedProxies {
        TrustedProxies::parse(values).unwrap()
    }

    /// Headers with one `X-Forwarded-For` line per value, in order.
    fn forwarded(lines: &[&str]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for line in lines {
            h.append("x-forwarded-for", HeaderValue::from_str(line).unwrap());
        }
        h
    }

    const PROXY: &str = "127.0.0.1";

    #[test]
    fn an_untrusted_peers_forwarded_header_is_ignored() {
        let spoof = forwarded(&["198.51.100.1"]);
        // Nothing trusted (the default).
        let none = TrustedProxies::default();
        assert_eq!(none.client_ip(ip("203.0.113.9"), &spoof), ip("203.0.113.9"));
        // A proxy is trusted, but this peer isn't it.
        let proxy = trusting(&[PROXY]);
        assert_eq!(
            proxy.client_ip(ip("203.0.113.9"), &spoof),
            ip("203.0.113.9")
        );
    }

    #[test]
    fn behind_a_trusted_proxy_the_right_most_untrusted_address_is_the_client() {
        let proxy = trusting(&[PROXY]);
        // What `tailscale serve` sends: just the client.
        let h = forwarded(&["100.101.102.103"]);
        assert_eq!(proxy.client_ip(ip(PROXY), &h), ip("100.101.102.103"));
        // A client's own claims sit to the left of what the proxy added: never believed.
        let h = forwarded(&["10.0.0.1, 192.0.2.50, 100.101.102.103"]);
        assert_eq!(proxy.client_ip(ip(PROXY), &h), ip("100.101.102.103"));
        // No header: the proxy itself.
        assert_eq!(proxy.client_ip(ip(PROXY), &HeaderMap::new()), ip(PROXY));
    }

    #[test]
    fn a_chain_of_trusted_proxies_is_walked_back_to_the_client() {
        let proxies = trusting(&[PROXY, "10.1.0.0/16"]);
        let h = forwarded(&["192.0.2.66, 198.51.100.7, 10.1.4.4, 10.1.9.9"]);
        assert_eq!(proxies.client_ip(ip(PROXY), &h), ip("198.51.100.7"));
        // The same list split over several header lines reads as one list, in order.
        let h = forwarded(&["192.0.2.66, 198.51.100.7", "10.1.4.4", "10.1.9.9"]);
        assert_eq!(proxies.client_ip(ip(PROXY), &h), ip("198.51.100.7"));
        // Every hop a trusted proxy: the farthest one known.
        let h = forwarded(&["10.1.4.4, 10.1.9.9"]);
        assert_eq!(proxies.client_ip(ip(PROXY), &h), ip("10.1.4.4"));
    }

    #[test]
    fn a_malformed_forwarded_address_falls_back_to_the_peer() {
        let proxy = trusting(&[PROXY]);
        for bad in [
            "not-an-address",
            "",
            "198.51.100.7, ",
            "198.51.100.7:4321",
            "[2001:db8::1]:443",
            "unknown",
            "198.51.100.7 10.0.0.1",
        ] {
            let h = forwarded(&[bad]);
            assert_eq!(proxy.client_ip(ip(PROXY), &h), ip(PROXY), "{bad:?}");
        }
        // Bytes that aren't text.
        let mut h = HeaderMap::new();
        h.insert(
            "x-forwarded-for",
            HeaderValue::from_bytes(b"198.51.100.\xff").unwrap(),
        );
        assert_eq!(proxy.client_ip(ip(PROXY), &h), ip(PROXY));
        // Junk a client put before the address its proxy added is never looked at.
        let h = forwarded(&["junk, 198.51.100.7"]);
        assert_eq!(proxy.client_ip(ip(PROXY), &h), ip("198.51.100.7"));
    }

    #[test]
    fn ipv6_proxies_and_clients_work() {
        let proxies = trusting(&["::1", "fd00:1::/64"]);
        let h = forwarded(&["2001:db8::7, fd00:1::5"]);
        assert_eq!(proxies.client_ip(ip("::1"), &h), ip("2001:db8::7"));
        // A dual-stack listener sees IPv4 peers as IPv4-mapped IPv6.
        let v4 = trusting(&[PROXY]);
        let h = forwarded(&["fd7a:115c:a1e0::1a01:5208"]);
        assert_eq!(
            v4.client_ip(ip("::ffff:127.0.0.1"), &h),
            ip("fd7a:115c:a1e0::1a01:5208")
        );
        // And a proxy may forward an IPv4-mapped client, which is the IPv4 client.
        let h = forwarded(&["::ffff:198.51.100.7"]);
        assert_eq!(v4.client_ip(ip(PROXY), &h), ip("198.51.100.7"));
    }

    #[test]
    fn proxies_are_given_as_addresses_or_ranges() {
        let p = trusting(&["127.0.0.1", "::1", "100.64.0.0/10"]);
        assert!(!p.is_empty());
        let h = forwarded(&["198.51.100.7"]);
        assert_eq!(p.client_ip(ip("100.100.1.1"), &h), ip("198.51.100.7"));
        assert_eq!(p.client_ip(ip("::1"), &h), ip("198.51.100.7"));
        assert_eq!(p.client_ip(ip("100.128.0.1"), &h), ip("100.128.0.1"));

        assert!(TrustedProxies::parse(&["localhost"]).is_err());
        assert!(TrustedProxies::parse(&["10.0.0.0/33"]).is_err());
        assert!(TrustedProxies::parse(&["0.0.0.0/0"]).is_err());
        assert!(TrustedProxies::parse(&["::/0"]).is_err());
        assert!(TrustedProxies::parse::<&str>(&[]).unwrap().is_empty());
    }
}
