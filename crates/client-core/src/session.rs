//! The saved session file (`session.token`, user-only permissions).

use std::io::Write as _;
use std::path::Path;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_protocol::http::UserDto;

use crate::error::{ClientError, Result};

/// What a client needs to resume without asking for the password. Deliberately not
/// `Debug`: it holds the bearer token.
#[derive(Serialize, Deserialize)]
pub(crate) struct SavedSession {
    pub(crate) token: String,
    pub(crate) user: UserDto,
    #[serde(with = "time::serde::rfc3339")]
    pub(crate) expires_at: OffsetDateTime,
}

pub(crate) fn save(path: &Path, s: &SavedSession) -> Result<()> {
    if let Some(dir) = path.parent() {
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            b.mode(0o700);
        }
        b.create(dir)?;
    }
    let tmp = path.with_extension("token.tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        o.mode(0o600);
    }
    let mut f = o.open(&tmp)?;
    let json = serde_json::to_vec(s).map_err(|e| ClientError::Corrupt(e.to_string()))?;
    f.write_all(&json)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    Ok(())
}

pub(crate) fn load(path: &Path) -> Result<Option<SavedSession>> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| ClientError::Corrupt("unreadable session file".into()))
}
