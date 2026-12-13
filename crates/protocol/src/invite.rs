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
