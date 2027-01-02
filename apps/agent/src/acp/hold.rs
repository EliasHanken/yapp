//! A program of ours with all that it started, and the end of all of it.
//!
//! It gets a session of its own ([`Alone`]), and with it a group. What it starts can leave that, as a
//! shell for the AI's commands does, so who came from whom is looked up too. A background program often
//! has no parent any more by the end, so [`Held::looks`] is called all along, and whoever was seen once
//! is known from then on. **What leaves its group *and* loses its parent between two looks can't be
//! found.** So at the end all of them are held still first: whoever can't go on starts nobody, and
//! nobody's parent is gone. The AI tool ends its own commands when it's cancelled, which comes before.

use std::collections::HashMap;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context as _, Result};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::time::timeout;

use crate::alone::Alone;

/// How long it may take to end by itself.
const GRACE: Duration = Duration::from_millis(500);
/// How often is looked for what began meanwhile. One that never stops starting others must not hold
/// us up.
const LOOKS: u32 = 5;

#[derive(Debug)]
pub struct Held {
    child: Child,
    /// The number of the process, and of its session and group.
    id: Option<u32>,
    family: Family,
}

/// Everyone who came from it so far, by number, and when each began: a number is given anew once its
/// process is gone.
#[derive(Debug, Default)]
struct Family {
    known: HashMap<u32, String>,
    /// The groups of those who were there at the last look.
    groups: Vec<u32>,
}

/// A process, by one line of a list.
#[derive(Debug, Clone, PartialEq, Eq)]
struct One {
    id: u32,
    parent: u32,
    group: u32,
    began: String,
}

impl Held {
    pub(super) fn start(mut alone: Alone) -> Result<(Held, ChildStdin, ChildStdout)> {
        let command = alone.command();
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().context("Can't start the AI tool")?;
        let (input, output) = (child.stdin.take(), child.stdout.take());
        let id = child.id();
        let family = Family::default();
        let held = Held { child, id, family };
        let input = input.context("The AI tool has no input")?;
        let output = output.context("The AI tool has no output")?;
        Ok((held, input, output))
    }

    /// See who's there by now, to find them again at the end.
    pub(super) fn looks(&mut self) -> Vec<u32> {
        self.family.looks(self.id, &listed())
    }

    /// Ask it to end, and end what's left of it a moment later.
    pub(super) async fn end(mut self) {
        let all = self.looks();
        signal(self.id, &all, Signal::Ask);
        let _ = timeout(GRACE, self.child.wait()).await;
        self.end_now();
        let _ = self.child.wait().await;
    }

    /// End all of them, and what they started since they were listed.
    fn end_now(&mut self) {
        // Before their end: after it nobody can tell whose the others were.
        self.until_no_more(Signal::Still);
        // One that began right before its parent stood still may be in no list yet.
        self.until_no_more(Signal::Now);
        self.id = None;
    }

    /// Send it to all of them, and to who turns up by that, until nobody new does.
    fn until_no_more(&mut self, how: Signal) {
        let mut before = Vec::new();
        for _ in 0..LOOKS {
            let now = self.looks();
            signal(self.id, &now, how);
            if now.iter().all(|id| before.contains(id)) {
                break;
            }
            before = now;
        }
    }
}

impl Drop for Held {
    /// Whatever went wrong on the way here.
    fn drop(&mut self) {
        if self.id.is_some() {
            self.end_now();
        }
    }
}

impl Family {
    /// Those who are there by the list `all`, with `first` at their head.
    fn looks(&mut self, first: Option<u32>, all: &[One]) -> Vec<u32> {
        let is_known = |one: &&One| {
            Some(one.id) == first
                || self
                    .known
                    .get(&one.id)
                    .is_some_and(|began| *began == one.began)
        };
        let mut found: Vec<&One> = all.iter().filter(is_known).collect();
        // A shell may have ended since and left somebody in its group.
        let left = all.iter().filter(|one| self.groups.contains(&one.group));
        for one in left {
            if !found.iter().any(|there| there.id == one.id) {
                found.push(one);
            }
        }
        let mut at = 0;
        while let Some(one) = found.get(at).copied() {
            // Whoever heads a group of their own has it alone.
            let heads = one.group == one.id;
            let new = all
                .iter()
                .filter(|other| other.parent == one.id || heads && other.group == one.group);
            for other in new {
                if !found.iter().any(|there| there.id == other.id) {
                    found.push(other);
                }
            }
            at += 1;
        }
        // Not that of whoever started us: only groups that one of them heads.
        self.groups = found.iter().map(|one| one.group).collect();
        self.groups.retain(|group| {
            Some(*group) == first
                || self.known.contains_key(group)
                || found.iter().any(|one| one.id == *group)
        });
        for one in &found {
            self.known.insert(one.id, one.began.clone());
        }
        found.iter().map(|one| one.id).collect()
    }
}

#[derive(Debug, Clone, Copy)]
enum Signal {
    Ask,
    /// Go no further, whether it likes to or not.
    Still,
    Now,
}

/// Every process of this computer.
#[cfg(unix)]
fn listed() -> Vec<One> {
    let listed = std::process::Command::new("/bin/ps")
        .args(["-axo", "pid=,ppid=,pgid=,lstart="])
        .env("LC_ALL", "C")
        .output();
    let listed = listed.map(|out| String::from_utf8_lossy(&out.stdout).into_owned());
    read(&listed.unwrap_or_default())
}

#[cfg(unix)]
fn read(listed: &str) -> Vec<One> {
    let one = |line: &str| {
        let mut words = line.split_whitespace();
        let mut number = || words.next()?.parse::<u32>().ok();
        let (id, parent, group) = (number()?, number()?, number()?);
        let began = words.collect::<Vec<_>>().join(" ");
        Some(One {
            id,
            parent,
            group,
            began,
        })
    };
    listed.lines().filter_map(one).collect()
}

#[cfg(unix)]
fn signal(group: Option<u32>, all: &[u32], how: Signal) {
    use nix::sys::signal::{self, kill, killpg};
    use nix::unistd::Pid;
    let how = match how {
        Signal::Ask => signal::Signal::SIGTERM,
        Signal::Still => signal::Signal::SIGSTOP,
        Signal::Now => signal::Signal::SIGKILL,
    };
    let pid = |id: u32| i32::try_from(id).ok().map(Pid::from_raw);
    // Each may be gone by now, and that's fine.
    if let Some(group) = group.and_then(pid) {
        let _ = killpg(group, how);
    }
    for one in all.iter().copied().filter_map(pid) {
        let _ = kill(one, how);
    }
}

/// Agents aren't set up on Windows itself.
#[cfg(not(unix))]
fn listed() -> Vec<One> {
    Vec::new()
}

#[cfg(not(unix))]
fn signal(_: Option<u32>, _: &[u32], _: Signal) {}

#[cfg(unix)]
#[cfg(test)]
mod tests {
    use super::*;

    fn looks(family: &mut Family, listed: &str) -> Vec<u32> {
        let mut found = family.looks(Some(10), &read(listed));
        found.sort_unstable();
        found
    }

    #[test]
    fn whoever_came_from_it_is_found() {
        let listed = " 1 0 1 a\n 10 1 10 a\n 11 10 11 a\n 12 11 11 a\n 13 1 13 a\n nonsense\n \
            14 12 14 a\n";
        assert_eq!(looks(&mut Family::default(), listed), [10, 11, 12, 14]);
    }

    /// A dev server whose shell is gone, by its group and by having been seen.
    #[test]
    fn whoever_lost_their_parent_is_still_known() {
        let mut family = Family::default();
        looks(
            &mut family,
            "10 1 10 a\n11 10 11 a\n12 11 11 b\n13 11 13 b\n",
        );
        // The shell is gone. One more began in its group right before that.
        let after = "10 1 10 a\n12 1 11 b\n13 1 13 b\n14 1 11 c\n15 1 15 c\n16 13 13 c\n";
        assert_eq!(looks(&mut family, after), [10, 12, 13, 14, 16]);
        // Numbers that somebody else has by now.
        let anew = "10 1 10 a\n12 1 12 z\n13 1 99 z\n14 1 11 c\n";
        assert_eq!(looks(&mut family, anew), [10, 14]);
    }

    /// Whoever started us isn't one of them, nor are the others of their group.
    #[test]
    fn a_group_of_somebody_elses_is_left_alone() {
        let mut family = Family::default();
        let listed = "7 1 7 a\n8 7 7 a\n10 8 7 a\n11 10 7 a\n";
        for _ in 0..2 {
            assert_eq!(looks(&mut family, listed), [10, 11]);
        }
    }

    /// Each of them in a session of its own, so nothing but its parent tells whose it is.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn whoever_is_started_while_it_ends_is_ended_too() {
        for round in 0..5 {
            // Nobody else on this computer sleeps for just so long.
            let long = format!("30.{}{round}", std::process::id());
            let script = format!("trap '' TERM; while :; do setsid sleep {long} & done");
            let mut command = tokio::process::Command::new("/bin/sh");
            command
                .args(["-c", &script])
                .process_group(0)
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let child = command.spawn().unwrap();
            let id = child.id();
            let family = Family::default();
            let held = Held { child, id, family };
            tokio::time::sleep(Duration::from_millis(20)).await;
            drop(held);
            let sleeps = || {
                let listed = std::process::Command::new("/bin/ps")
                    .args(["-axo", "stat=,args="])
                    .output();
                let listed = listed.unwrap().stdout;
                let listed = String::from_utf8_lossy(&listed).into_owned();
                let is_one = |line: &&str| line.contains(&long) && !line.starts_with('Z');
                listed.lines().filter(is_one).count()
            };
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert_eq!(sleeps(), 0, "round {round}");
        }
    }
}
