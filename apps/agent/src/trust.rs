//! What decides whose orders count, kept beside the agent's settings and never in its project. It's
//! written at this computer alone: **no word of the server changes it**, but for the time of the
//! newest order, which only moves on.

use std::path::PathBuf;

use anyhow::{Context as _, Result, anyhow};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::MessageId;

use crate::key::Fingerprint;
use crate::own::{Kind, Own};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trust {
    /// It takes signed orders only. Nothing signs yet, so an agent with this takes none.
    pub wants_signatures: bool,
    /// The fingerprint of its owner's key, from the line it was connected with. The key itself, once
    /// the server passes it on, has to be the one with this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_key: Option<String>,
    /// The newest order it took. An older one, or this one again, is none any more, also after a
    /// restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub newest: Option<Newest>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Newest {
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    pub id: MessageId,
}

impl Trust {
    pub fn new(owner_key: Option<Fingerprint>) -> Trust {
        Trust {
            owner_key: owner_key.map(|key| key.to_string()),
            ..Trust::default()
        }
    }

    /// What was kept. Without it nobody can tell whose orders count, so that's an error and no
    /// beginning anew: whoever could take the file away would talk the agent out of it.
    pub fn read(own: &Own) -> Result<Trust> {
        let file = file(own);
        let text = std::fs::read_to_string(&file)
            .with_context(|| format!("Can't read {}. Connect the agent anew", file.display()))?;
        toml::from_str(&text).map_err(|e| {
            let file = file.display();
            anyhow!("{file} doesn't read right: {}", e.message())
        })
    }

    /// The same, or nothing if this agent is new here.
    pub fn before(own: &Own) -> Result<Option<Trust>> {
        match file(own).try_exists() {
            Ok(false) => Ok(None),
            _ => Trust::read(own).map(Some),
        }
    }

    pub fn keep(&self, own: &Own) -> Result<()> {
        own.put(&file(own), &toml::to_string(self)?, Kind::Kept)
    }

    /// Whether an order from `at` with this `id` is newer than every one it took.
    pub fn is_new(&self, at: OffsetDateTime, id: MessageId) -> bool {
        self.newest
            .is_none_or(|newest| at >= newest.at && id != newest.id)
    }
}

fn file(own: &Own) -> PathBuf {
    own.path().join("trust.toml")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_reads_back_and_is_never_made_up() {
        let dir = tempfile::tempdir().unwrap();
        let own = Own::at(dir.path().to_owned());
        assert!(Trust::read(&own).is_err());
        let mut trust = Trust::new(Some(Fingerprint::of("test", b"key")));
        trust.wants_signatures = true;
        let at = OffsetDateTime::from_unix_timestamp(1_798_000_000).unwrap();
        trust.newest = Some(Newest {
            at,
            id: MessageId::new(),
        });
        trust.keep(&own).unwrap();
        assert_eq!(Trust::read(&own).unwrap(), trust);
        for broken in ["", "wants_signature = false\n", "wants_signatures = 0\n"] {
            std::fs::write(file(&own), broken).unwrap();
            assert!(Trust::read(&own).is_err(), "{broken}");
        }
    }

    #[test]
    fn an_older_order_and_the_same_again_are_none() {
        let at = OffsetDateTime::from_unix_timestamp(1_798_000_000).unwrap();
        let second = time::Duration::SECOND;
        let id = MessageId::new();
        let trust = Trust {
            newest: Some(Newest { at, id }),
            ..Trust::default()
        };
        assert!(trust.is_new(at + second, MessageId::new()));
        // Two in one moment are two.
        assert!(trust.is_new(at, MessageId::new()));
        assert!(!trust.is_new(at, id) && !trust.is_new(at - second, MessageId::new()));
        assert!(!trust.is_new(at + second, id));
        assert!(Trust::default().is_new(at, id));
    }
}
