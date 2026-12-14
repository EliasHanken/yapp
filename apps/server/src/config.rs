use std::net::SocketAddr;

/// Refuse to serve plain HTTP on a non-loopback address unless explicitly allowed
/// (ADR-0006): beyond this machine the server speaks TLS, either its own (`tls`) or a
/// reverse proxy's on the same host (which reaches it over loopback).
pub fn check_bind(addr: SocketAddr, tls: bool, allow_insecure: bool) -> anyhow::Result<()> {
    if addr.ip().is_loopback() || tls || allow_insecure {
        Ok(())
    } else {
        anyhow::bail!(
            "refusing to serve plain HTTP on {addr}: pass --tls-cert and --tls-key, or bind \
             127.0.0.1 behind a reverse proxy that does TLS. \
             (--insecure-dev-allow-nonlocal serves plain HTTP for testing on a trusted LAN.)"
        )
    }
}
