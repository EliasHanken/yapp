//! A program of ours with all that it started, and the end of all of it.
//!
//! It gets a session of its own ([`Alone`]), and with it a group. What it starts can leave that, as a
//! shell for the AI's commands does, so who came from whom is looked up too. What left the group *and* whose parent is
//! gone can't be found. The AI tool ends its own commands when it's cancelled, which comes first.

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
        let held = Held { child, id };
        let input = input.context("The AI tool has no input")?;
        let output = output.context("The AI tool has no output")?;
        Ok((held, input, output))
    }

    /// Ask it to end, and end what's left of it a moment later.
    pub(super) async fn end(mut self) {
        let all = self.id.map(|id| all_of(vec![id])).unwrap_or_default();
        signal(self.id, &all, Signal::Ask);
        let _ = timeout(GRACE, self.child.wait()).await;
        self.end_now(all);
        let _ = self.child.wait().await;
    }

    /// End `all`, and what they started since they were listed.
    fn end_now(&mut self, mut all: Vec<u32>) {
        let group = self.id.take();
        for _ in 0..LOOKS {
            // Before their end: after it nobody can tell whose the others were.
            let now = all_of(all.clone());
            let new = now.len() > all.len();
            all = now;
            signal(group, &all, Signal::Now);
            if !new {
                return;
            }
        }
    }
}

impl Drop for Held {
    /// Whatever went wrong on the way here.
    fn drop(&mut self) {
        if let Some(id) = self.id {
            self.end_now(vec![id]);
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Signal {
    Ask,
    Now,
}

/// `these` and everything that came from them.
#[cfg(unix)]
fn all_of(these: Vec<u32>) -> Vec<u32> {
    let listed = std::process::Command::new("/bin/ps")
        .args(["-axo", "pid=,ppid="])
        .output();
    let listed = listed.map(|out| String::from_utf8_lossy(&out.stdout).into_owned());
    came_from(these, &listed.unwrap_or_default())
}

/// The same, by a list with a process and its parent on each line.
#[cfg(unix)]
fn came_from(mut all: Vec<u32>, listed: &str) -> Vec<u32> {
    let pair = |line: &str| {
        let mut numbers = line.split_whitespace().map(str::parse::<u32>);
        Some((numbers.next()?.ok()?, numbers.next()?.ok()?))
    };
    let pairs: Vec<_> = listed.lines().filter_map(pair).collect();
    let mut at = 0;
    while let Some(parent) = all.get(at).copied() {
        let new = pairs.iter().filter(|(_, from)| *from == parent);
        let new: Vec<_> = new.map(|(id, _)| *id).collect();
        all.extend(
            new.into_iter()
                .filter(|id| !all.contains(id))
                .collect::<Vec<_>>(),
        );
        at += 1;
    }
    all
}

#[cfg(unix)]
fn signal(group: Option<u32>, all: &[u32], how: Signal) {
    use nix::sys::signal::{self, kill, killpg};
    use nix::unistd::Pid;
    let how = match how {
        Signal::Ask => signal::Signal::SIGTERM,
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
fn all_of(these: Vec<u32>) -> Vec<u32> {
    these
}

#[cfg(not(unix))]
fn signal(_: Option<u32>, _: &[u32], _: Signal) {}

#[cfg(unix)]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whoever_came_from_it_is_found() {
        let listed = "  1 0\n 10 1\n 11 10\n 12 11\n 13 1\n nonsense\n 14 12\n 10 14\n";
        assert_eq!(came_from(vec![10], listed), [10, 11, 12, 14]);
        assert_eq!(came_from(vec![13], listed), [13]);
        // One whose parent is gone, of which it was known before.
        assert_eq!(came_from(vec![10, 13], listed), [10, 13, 11, 12, 14]);
    }
}
