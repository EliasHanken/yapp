//! Where the bridge posts: `{YAPP_SERVER}/v1/mcp`, over HTTPS, or plain HTTP only to this
//! computer (ADR-0020 §2). A token sent in the clear across a network is a token given
//! away.

use anyhow::{Result, bail};
use url::{Host, Url};

/// The MCP endpoint of the server at `server`, if it's one the token may go to.
pub fn of(server: &Url) -> Result<Url> {
    match server.scheme() {
        "https" => {}
        "http" if is_loopback(server) => {}
        "http" => bail!(
            "YAPP_SERVER must be https:// (plain http:// only to this computer, such as \
             http://127.0.0.1:7171): the token would cross the network unencrypted"
        ),
        _ => bail!("YAPP_SERVER must be an https:// address"),
    }
    if server.host().is_none() {
        bail!("YAPP_SERVER has no host");
    }
    // Never echoed: the address might hold a password.
    if !server.username().is_empty() || server.password().is_some() {
        bail!("YAPP_SERVER mustn't hold a name or password");
    }
    if server.query().is_some() || server.fragment().is_some() {
        bail!("YAPP_SERVER should be the server's address alone, without ? or #");
    }
    let base = server.as_str().trim_end_matches('/');
    Ok(Url::parse(&format!("{base}/v1/mcp"))?)
}

/// Whether plain HTTP is allowed: only `localhost` and loopback addresses.
pub fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}
