//! Every agent stopped at once: by its owner, or by somebody who manages apps in its community
//! (ADR-0022, 20). Kept beside the agent's settings, for what it may begin by itself.
//!
//! Orders don't ask here. After its owner's stop new ones go in as always, and while a community's
//! agents are stopped the server hands over none.

use std::io::ErrorKind;
use std::path::PathBuf;

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_bot::types::{AgentStopId, BotStopDto};

use crate::own::{Kind, Own};

/// What holds back whatever it would begin by itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    /// Its owner's stop. It holds until they turn that on again, and no order does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    owner: Option<One>,
    /// Its community's, for as long as the agents there are stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    here: Option<One>,
}

/// Which stop, and when it was said.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct One {
    id: AgentStopId,
    #[serde(with = "time::serde::rfc3339")]
    at: OffsetDateTime,
}

/// Whether this agent may begin something that nobody orders right then, such as a standing task.
///
/// **Each such thing has to ask this, every time before it begins**, and only once its program heard
/// from YAPP since it started: a stop may wait there. What can't be read counts as a no.
pub fn may_begin_by_itself(own: &Own) -> bool {
    Kept::read(own).is_ok_and(|kept| kept == Kept::default())
}

/// Keep `stop`, before anybody hears that the agent stopped.
pub fn hears(own: &Own, stop: &BotStopDto) -> Result<()> {
    let one = Some(One {
        id: stop.id,
        at: stop.at,
    });
    // Of what can't be read nobody knows whether its owner's was there.
    let was = Kept::read(own).unwrap_or(Kept {
        owner: one,
        here: None,
    });
    let kept = match (stop.by_owner, stop.lasts) {
        (true, _) => Kept { owner: one, ..was },
        (false, true) => Kept { here: one, ..was },
        // They were turned on again before it heard.
        (false, false) => Kept { here: None, ..was },
    };
    kept.keep(own)
}

/// The server answered without a stop, so the agents in its community aren't stopped any more.
pub fn is_on_here(own: &Own) -> Result<()> {
    match Kept::read(own) {
        Ok(Kept { here: None, .. }) | Err(_) => Ok(()),
        Ok(kept) => Kept { here: None, ..kept }.keep(own),
    }
}

impl Kept {
    fn read(own: &Own) -> Result<Kept> {
        match std::fs::read_to_string(file(own)) {
            Ok(text) => toml::from_str(&text).map_err(|e| anyhow!("{}", e.message())),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Kept::default()),
            Err(e) => Err(e.into()),
        }
    }

    fn keep(&self, own: &Own) -> Result<()> {
        if Kept::read(own).is_ok_and(|there| there == *self) {
            return Ok(());
        }
        own.put(&file(own), &toml::to_string(self)?, Kind::Kept)
    }
}

fn file(own: &Own) -> PathBuf {
    own.path().join("all-stop.toml")
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::Seq;

    fn stop(by_owner: bool, lasts: bool) -> BotStopDto {
        BotStopDto {
            id: AgentStopId::new(),
            at: OffsetDateTime::from_unix_timestamp(1_798_000_000).unwrap(),
            by_owner,
            by: None,
            lasts,
            up_to: Seq::ZERO,
        }
    }

    fn own() -> (tempfile::TempDir, Own) {
        let dir = tempfile::tempdir().unwrap();
        let own = Own::at(dir.path().to_owned());
        (dir, own)
    }

    #[test]
    fn after_its_owners_stop_nothing_begins_by_itself_also_after_a_restart() {
        let (_dir, own) = own();
        assert!(may_begin_by_itself(&own));
        let first = stop(true, false);
        hears(&own, &first).unwrap();
        assert!(!may_begin_by_itself(&own));
        // Nor because the server has nothing more to say: that's no word of its owner's.
        is_on_here(&own).unwrap();
        assert!(!may_begin_by_itself(&own));
        // Which one and when is there for whoever turns it on again.
        let kept = Kept::read(&own).unwrap();
        assert_eq!(
            kept.owner.map(|one| (one.id, one.at)),
            Some((first.id, first.at))
        );
    }

    #[test]
    fn a_communitys_stop_holds_for_as_long_as_it_lasts() {
        let (_dir, own) = own();
        hears(&own, &stop(false, true)).unwrap();
        assert!(!may_begin_by_itself(&own));
        is_on_here(&own).unwrap();
        assert!(may_begin_by_itself(&own));
        // It slept through it, and through the end of it.
        hears(&own, &stop(false, false)).unwrap();
        assert!(may_begin_by_itself(&own));
    }

    #[test]
    fn of_both_neither_ends_the_other() {
        let (_dir, own) = own();
        hears(&own, &stop(true, false)).unwrap();
        hears(&own, &stop(false, true)).unwrap();
        is_on_here(&own).unwrap();
        assert!(!may_begin_by_itself(&own));
    }

    #[test]
    fn what_cant_be_read_is_a_no_and_stays_one() {
        let (_dir, own) = own();
        for broken in ["owner = 1\n", "nobody = true\n", "[owner]\n"] {
            std::fs::write(file(&own), broken).unwrap();
            assert!(!may_begin_by_itself(&own), "{broken}");
            is_on_here(&own).unwrap();
            assert!(!may_begin_by_itself(&own), "{broken}");
            hears(&own, &stop(false, true)).unwrap();
            is_on_here(&own).unwrap();
            assert!(!may_begin_by_itself(&own), "{broken}");
        }
    }
}
