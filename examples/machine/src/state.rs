//! How a machine is, in its own words. What a newer machine says beyond this is left out,
//! and a word this doesn't know is `Unknown`.

use std::fmt;
use std::str::FromStr;

use anyhow::{Error, ensure};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

/// What a program is called on its machine: small letters, digits and `-`, a letter first.
/// So it can go in a command, a button's id or a file's name as it is.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Id(String);

impl Id {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for Id {
    type Err = Error;

    fn from_str(id: &str) -> Result<Id, Error> {
        let fits = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
        ensure!(
            id.len() <= 40 && id.chars().all(fits) && id.starts_with(|c: char| c.is_alphabetic()),
            "{id:?} should be up to 40 small letters, digits and -, a letter first"
        );
        Ok(Id(id.to_owned()))
    }
}

impl TryFrom<String> for Id {
    type Error = Error;

    fn try_from(id: String) -> Result<Id, Error> {
        id.parse()
    }
}

impl From<Id> for String {
    fn from(id: Id) -> String {
        id.0
    }
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A machine and everything on it, at one moment.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct State {
    pub name: String,
    /// Made up, as on the showcase's machine: say so where you show it.
    #[serde(default)]
    pub pretend: bool,
    /// When this was, by the machine's own clock.
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    /// How much of its processors is used, in percent.
    pub cpu: u32,
    pub memory_mb: u64,
    pub memory_most_mb: u64,
    pub disk: Disk,
    pub programs: Vec<Program>,
}

impl State {
    pub fn program(&self, id: &Id) -> Option<&Program> {
        self.programs.iter().find(|program| program.id == *id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Disk {
    pub used_mb: u64,
    pub size_mb: u64,
}

/// One program.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Program {
    pub id: Id,
    pub name: String,
    pub kind: Kind,
    pub state: Condition,
    /// What's wrong, in a sentence.
    #[serde(default)]
    pub why: Option<String>,
    /// Since when it has been like this.
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub since: Option<OffsetDateTime>,
    /// Until when it waits, while it's [`Condition::Waiting`].
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub until: Option<OffsetDateTime>,
    /// How often in a row it has ended by itself, while it's [`Condition::Restarting`].
    #[serde(default)]
    pub tries: u32,
    /// How much of a processor it uses, in percent.
    pub cpu: u32,
    pub memory_mb: u64,
    /// What it may use.
    pub memory_most_mb: u64,
    #[serde(default)]
    pub version: Option<String>,
    /// The one before, if it can go back to it.
    #[serde(default)]
    pub previous: Option<String>,
    /// The one a deploy would bring.
    #[serde(default)]
    pub next: Option<String>,
    /// Who plays, for a game.
    #[serde(default)]
    pub players: Vec<Player>,
    /// How many can.
    #[serde(default)]
    pub seats: Option<u32>,
    #[serde(default)]
    pub backup: Option<Backup>,
    /// What's being done with it now.
    #[serde(default)]
    pub doing: Option<Doing>,
    /// What was done with it last.
    #[serde(default)]
    pub last: Option<Done>,
    /// What can be asked for now, from the machine's own list.
    #[serde(default)]
    pub can: Vec<What>,
    /// What there is to read of it: its own log, and for some another of their deploys.
    #[serde(default)]
    pub logs: Vec<Id>,
}

impl Program {
    /// Whether somebody has seen to it already, and it's a matter of waiting.
    pub fn underway(&self) -> bool {
        self.doing.is_some() || self.state == Condition::Starting
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Game,
    Container,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Condition {
    Starting,
    Running,
    /// It runs, but something's wrong.
    Trouble,
    /// It keeps ending, and is started again after a while.
    Restarting,
    Stopped,
    /// Not there, as it should be: its time comes later.
    Waiting,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Player {
    /// The name they chose, which can be anything.
    pub name: String,
    #[serde(default)]
    pub doing: Option<String>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub since: Option<OffsetDateTime>,
}

/// The newest backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Backup {
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    pub mb: u64,
}

/// Something being done.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Doing {
    pub what: What,
    /// The version it's about, or how many GB of memory.
    #[serde(default)]
    pub to: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub since: OffsetDateTime,
}

/// Something that was done, or tried.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Done {
    pub what: What,
    #[serde(default)]
    pub to: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    pub well: bool,
    /// Why it didn't go well.
    #[serde(default)]
    pub why: Option<String>,
}

/// The kinds of things that can be asked for ([`crate::Action`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum What {
    Restart,
    Backup,
    Memory,
    Deploy,
    Back,
    #[serde(other)]
    Unknown,
}

/// What was used over time, in steps of the same length, the oldest first. Each number is the
/// highest in its step, so nothing short is lost, and `None` where there was none: it didn't
/// run then, which isn't zero.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Numbers {
    #[serde(default)]
    pub pretend: bool,
    /// When the first step begins.
    #[serde(with = "time::serde::rfc3339")]
    pub from: OffsetDateTime,
    pub every_seconds: u32,
    /// In percent.
    pub cpu: Vec<Option<u32>>,
    pub memory_mb: Vec<Option<u64>>,
    /// Only of a game.
    #[serde(default)]
    pub players: Vec<Option<u32>>,
    /// Only of the whole machine.
    #[serde(default)]
    pub disk_mb: Vec<Option<u64>>,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn an_id_is_safe_in_a_command() {
        for good in ["web", "my-api-2"] {
            assert_eq!(good.parse::<Id>().unwrap().as_str(), good);
        }
        for bad in [
            "", "-f", "2nd", "web;ls", "$(ls)", "Web", "a b", "a\n", "../x", "ä",
        ] {
            assert!(bad.parse::<Id>().is_err(), "{bad:?}");
            assert!(serde_json::from_value::<Id>(bad.into()).is_err());
        }
    }

    #[test]
    fn words_of_a_newer_machine_are_unknown_and_not_an_error() {
        let program = r#"{"id":"web","name":"Web","kind":"lambda","state":"asleep","cpu":1,
            "memory_mb":2,"memory_most_mb":3,"can":["restart","paint"],"colour":"red"}"#;
        let program: Program = serde_json::from_str(program).unwrap();
        assert_eq!(
            (program.kind, program.state),
            (Kind::Unknown, Condition::Unknown)
        );
        assert_eq!(program.can, [What::Restart, What::Unknown]);
    }
}
