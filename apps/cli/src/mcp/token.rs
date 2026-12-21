//! The personal AI token the bridge sends (`yapp_mcp_…`, ADR-0020 §3): from
//! `YAPP_MCP_TOKEN`, or from the file named in `YAPP_MCP_TOKEN_FILE`, readable by its
//! owner alone. Never from a flag (flags show in `ps` for everyone on the machine), and
//! never printed: `Debug` says `<redacted>`, and no error repeats it.

use std::ffi::OsString;
use std::fmt;
use std::path::Path;

use anyhow::{Result, anyhow, bail};
use reqwest::header::HeaderValue;

/// Where the token is read from.
pub const TOKEN_ENV: &str = "YAPP_MCP_TOKEN";
/// Or the file it's in, `0600`.
pub const TOKEN_FILE_ENV: &str = "YAPP_MCP_TOKEN_FILE";

const PREFIX: &str = "yapp_mcp_";
/// Longer than any token the server makes (`yapp_mcp_` and 43 characters).
const MAX_LEN: usize = 256;

/// A personal AI token.
#[derive(Clone, PartialEq, Eq)]
pub struct McpToken(String);

impl McpToken {
    /// A token from its text (surrounding whitespace, such as a file's last newline, is
    /// dropped). Refuses anything that isn't one, so a session or bot token pasted by
    /// mistake fails here, not at the server.
    pub fn new(text: &str) -> Result<McpToken> {
        let token = text.trim();
        let well_formed = token.len() <= MAX_LEN
            && token
                .strip_prefix(PREFIX)
                .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_graphic()));
        if !well_formed {
            bail!(
                "that isn't a personal AI token: it should start with `{PREFIX}` (make one in \
                 YAPP: Settings › You › AI tools)"
            );
        }
        Ok(McpToken(token.to_owned()))
    }

    /// The token from this process's environment.
    pub fn from_env() -> Result<McpToken> {
        Self::from_sources(
            std::env::var_os(TOKEN_ENV),
            std::env::var_os(TOKEN_FILE_ENV),
        )
    }

    /// The token from `YAPP_MCP_TOKEN`'s value or `YAPP_MCP_TOKEN_FILE`'s, exactly one.
    pub fn from_sources(value: Option<OsString>, file: Option<OsString>) -> Result<McpToken> {
        match (value, file) {
            (Some(_), Some(_)) => {
                bail!("both {TOKEN_ENV} and {TOKEN_FILE_ENV} are set; keep one")
            }
            (Some(value), None) => {
                let text = value
                    .into_string()
                    .map_err(|_| anyhow!("{TOKEN_ENV} isn't text"))?;
                McpToken::new(&text)
            }
            (None, Some(path)) => McpToken::from_file(Path::new(&path)),
            (None, None) => bail!(
                "no AI token: set {TOKEN_ENV}, or {TOKEN_FILE_ENV} to a file only you can read \
                 (make a token in YAPP: Settings › You › AI tools)"
            ),
        }
    }

    /// The token in the file at `path`, which must be readable by its owner alone (mode
    /// `0600` on Unix): a token in a file others can read is as good as published.
    pub fn from_file(path: &Path) -> Result<McpToken> {
        check_private(path)?;
        let text = std::fs::read_to_string(path)
            .map_err(|e| anyhow!("can't read {}: {e}", path.display()))?;
        McpToken::new(&text)
    }

    /// `Authorization: Bearer …`, marked sensitive so nothing that prints headers shows it.
    pub fn bearer(&self) -> HeaderValue {
        // `new` let only visible ASCII through, so this always makes a header value.
        let mut value = HeaderValue::from_str(&format!("Bearer {}", self.0))
            .unwrap_or_else(|_| HeaderValue::from_static("Bearer"));
        value.set_sensitive(true);
        value
    }
}

impl fmt::Debug for McpToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("McpToken(<redacted>)")
    }
}

/// Refuse a file that others than its owner may read or write.
#[cfg(unix)]
fn check_private(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let meta =
        std::fs::metadata(path).map_err(|e| anyhow!("can't read {}: {e}", path.display()))?;
    let mode = meta.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        bail!(
            "{} can be read by others (mode {mode:o}); run `chmod 600 {}`",
            path.display(),
            path.display()
        );
    }
    Ok(())
}

/// Windows keeps a user's files private through their ACLs; there is no mode to check.
#[cfg(not(unix))]
fn check_private(_path: &Path) -> Result<()> {
    Ok(())
}
