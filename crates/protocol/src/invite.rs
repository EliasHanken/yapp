//! Invite links: `<server origin>/i/<code>`. A link carries both where to register and
//! the code, so a pasted link fills in the server too. The code alone also works.

/// Prefix of every invite code.
pub const CODE_PREFIX: &str = "yapp_i_";

/// What a pasted invite says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InviteLink {
    /// The server origin, when a whole link was given.
    pub server: Option<String>,
    pub code: String,
}

/// The link for `code` on the server at `origin`.
pub fn link(origin: &str, code: &str) -> String {
    format!("{}/i/{code}", origin.trim_end_matches('/'))
}

/// The link that opens `code` in the app (`yapp://invite/<host>/<code>`) for the server
/// at `origin`, an origin like `https://chat.example.org`. The scheme is left out: the
/// app takes https, and http only for a loopback host (beta slice 4), so an http origin
/// elsewhere has no app link. `None` if `origin` isn't such an origin.
pub fn app_link(origin: &str, code: &str) -> Option<String> {
    let (scheme, authority) = origin.trim_end_matches('/').split_once("://")?;
    let fine = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']');
    let scheme_fits = scheme == "https" || (scheme == "http" && is_loopback(origin));
    if !scheme_fits || authority.is_empty() || !authority.chars().all(fine) {
        return None;
    }
    Some(format!("yapp://invite/{authority}/{code}"))
}

/// Read a pasted invite link or bare code; `None` if it is neither.
pub fn parse(input: &str) -> Option<InviteLink> {
    let input = input.trim();
    let (server, code) = match input.rsplit_once("/i/") {
        Some((server, code)) => (Some(server.to_owned()), code),
        None => (None, input),
    };
    let rest = code.strip_prefix(CODE_PREFIX)?;
    let base64url = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    if rest.is_empty() || !rest.chars().all(base64url) {
        return None;
    }
    Some(InviteLink {
        server,
        code: code.to_owned(),
    })
}

/// Whether the server `origin` names (`http://127.0.0.1:7171`, `http://localhost`,
/// `http://[::1]:7171`) is the computer it's used on, so a link to it works for no one
/// else.
pub fn is_loopback(origin: &str) -> bool {
    let rest = origin.trim();
    let rest = rest.split_once("://").map_or(rest, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let authority = authority.rsplit_once('@').map_or(authority, |(_, a)| a);
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => authority.split(':').next().unwrap_or_default(),
    };
    let host = host.to_ascii_lowercase();
    match host.parse::<std::net::IpAddr>() {
        Ok(ip) => ip.is_loopback(),
        Err(_) => host == "localhost" || host.ends_with(".localhost"),
    }
}
