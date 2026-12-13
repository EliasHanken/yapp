use std::net::SocketAddr;

/// Refuse to serve plain HTTP on a non-loopback address unless explicitly allowed
/// (ADR-0006). M0 has no TLS; exposing it beyond the machine must be a conscious act.
pub fn check_bind(addr: SocketAddr, allow_nonlocal: bool) -> anyhow::Result<()> {
    if addr.ip().is_loopback() || allow_nonlocal {
        Ok(())
    } else {
        anyhow::bail!(
            "refusing to bind {addr} without TLS; M0 is loopback-only. \
             Pass --insecure-dev-allow-nonlocal to test on a trusted LAN."
        )
    }
}
