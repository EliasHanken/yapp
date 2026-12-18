//! Invite links: `<server origin>/i/<code>`. A link carries both where to register and
//! the code, so a pasted link fills in the server too. The code alone also works.
//!
//! The app's own links, `yapp://invite/<host>/<code>` (beta slice 4), arrive from the
//! system with whatever a web page put in them, so [`parse_app_link`] takes that one shape
//! and refuses everything else: no other action, no extra path, query, fragment, user
//! info, percent-escapes or non-ASCII, and only a host that is plainly one host.
//!
//! A channel's link, `yapp://channel/<host>/<channel id>` ([`channel_link`], right-click
//! menus slice 1), has the same shape. The app only makes it so far; opening one comes
//! with the next change to how links reach the running app.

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
    let authority = app_authority(origin)?;
    Some(format!("yapp://invite/{authority}/{code}"))
}

/// The link to `channel` on the server at `origin`, `yapp://channel/<host>/<channel id>`
/// (right-click menus, slice 1): "Copy link" in a channel's menu. Like [`app_link`], `None`
/// for an origin the app can't open.
pub fn channel_link(origin: &str, channel: yapp_domain::ChannelId) -> Option<String> {
    let authority = app_authority(origin)?;
    Some(format!(
        "yapp://channel/{authority}/{}",
        channel.as_uuid().hyphenated()
    ))
}

/// The link to `message` in `channel` on the server at `origin`,
/// `yapp://message/<host>/<channel id>/<message id>` (right-click menus, slice 2): "Copy
/// link to the message". `None` for an origin the app can't open.
pub fn message_link(
    origin: &str,
    channel: yapp_domain::ChannelId,
    message: yapp_domain::MessageId,
) -> Option<String> {
    let authority = app_authority(origin)?;
    Some(format!(
        "yapp://message/{authority}/{}/{}",
        channel.as_uuid().hyphenated(),
        message.as_uuid().hyphenated()
    ))
}

/// The host (and port) an app link names for the server at `origin`, in lower case:
/// https, or http only for a loopback host.
fn app_authority(origin: &str) -> Option<String> {
    let (scheme, authority) = origin.trim_end_matches('/').split_once("://")?;
    let fine = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']');
    let scheme_fits = scheme == "https" || (scheme == "http" && is_loopback(origin));
    if !scheme_fits || authority.is_empty() || !authority.chars().all(fine) {
        return None;
    }
    Some(authority.to_ascii_lowercase())
}

/// Read a pasted invite link (a web link or an app link) or bare code; `None` if it is
/// neither.
pub fn parse(input: &str) -> Option<InviteLink> {
    let input = input.trim();
    if starts_with_ignore_case(input, APP_SCHEME) {
        let app = parse_app_link(input)?;
        return Some(InviteLink {
            server: Some(app.origin.clone()),
            code: app.code.clone(),
        });
    }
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

/// The app's link scheme, with its `:`.
pub const APP_SCHEME: &str = "yapp:";

/// The longest app link taken at all.
const MAX_APP_LINK: usize = 512;
/// The longest invite code in an app link: `yapp_i_` and 43 base64url characters today.
const MAX_CODE: usize = 128;

/// An invite from an app link. `Debug` leaves the code out: it lets anyone in.
#[derive(Clone, PartialEq, Eq)]
pub struct AppInvite {
    /// Where the invite is: `https://<host>`, or `http://` for a loopback host.
    pub origin: String,
    /// The host (and port) as people should read it, in lower case.
    pub host: String,
    pub code: String,
}

impl std::fmt::Debug for AppInvite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppInvite")
            .field("origin", &self.origin)
            .field("host", &self.host)
            .field("code", &"<redacted>")
            .finish()
    }
}

/// Read `yapp://invite/<host>/<code>` (one trailing `/` allowed, as some systems add one);
/// `None` for anything else at all.
pub fn parse_app_link(url: &str) -> Option<AppInvite> {
    if url.len() > MAX_APP_LINK || !url.bytes().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    if !starts_with_ignore_case(url, APP_SCHEME) {
        return None;
    }
    let rest = url[APP_SCHEME.len()..].strip_prefix("//invite/")?;
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let (authority, code) = rest.split_once('/')?;
    if !is_code(code) || code.len() > MAX_CODE {
        return None;
    }
    let host = app_link_host(authority)?;
    let https = format!("https://{host}");
    let origin = match is_loopback(&https) {
        true => format!("http://{host}"),
        false => https,
    };
    Some(AppInvite {
        origin,
        host,
        code: code.to_owned(),
    })
}

fn starts_with_ignore_case(s: &str, prefix: &str) -> bool {
    s.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

/// An invite code: the prefix, then base64url.
fn is_code(code: &str) -> bool {
    let base64url = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    code.strip_prefix(CODE_PREFIX)
        .is_some_and(|rest| !rest.is_empty() && rest.chars().all(base64url))
}

/// The host and port of an app link, lower case: a DNS name, an IPv4 address or a
/// bracketed IPv6 address, then an optional port from 1 to 65535.
fn app_link_host(authority: &str) -> Option<String> {
    let (host, port) = match authority.strip_prefix('[') {
        Some(v6) => {
            let (addr, after) = v6.split_once(']')?;
            addr.parse::<std::net::Ipv6Addr>().ok()?;
            let port = match after {
                "" => None,
                p => Some(p.strip_prefix(':')?),
            };
            (format!("[{}]", addr.to_ascii_lowercase()), port)
        }
        None => {
            let (name, port) = match authority.split_once(':') {
                Some((name, port)) => (name, Some(port)),
                None => (authority, None),
            };
            (dns_name_or_ipv4(name)?, port)
        }
    };
    match port {
        None => Some(host),
        Some(p) => {
            let digits = !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit());
            let n: u16 = p.parse().ok().filter(|_| digits)?;
            (n != 0).then(|| format!("{host}:{n}"))
        }
    }
}

fn dns_name_or_ipv4(name: &str) -> Option<String> {
    let name = name.to_ascii_lowercase();
    if name.is_empty() || name.len() > 253 {
        return None;
    }
    let labels: Vec<&str> = name.split('.').collect();
    let label_fits = |l: &&str| {
        (1..=63).contains(&l.len())
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !l.starts_with('-')
            && !l.ends_with('-')
    };
    if !labels.iter().all(label_fits) {
        return None;
    }
    // A name ending in a number is meant as an address, and must be a whole one (so no
    // `127.1` or `0x7f.0.0.1`, which systems read differently).
    let numeric = labels
        .last()
        .is_some_and(|l| l.bytes().all(|b| b.is_ascii_digit()));
    if numeric && name.parse::<std::net::Ipv4Addr>().is_err() {
        return None;
    }
    Some(name)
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
