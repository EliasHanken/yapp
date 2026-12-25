//! A machine and the programs on it: how they are, their numbers over time, their logs, and
//! the few things its own list lets you do. For bots, so they can stay short.
//!
//! A [`Machine`] is a command that knows the machine and answers in JSON: here
//! `scripts/showcase/machine/northside` in a container, for yours a small program of your
//! own, beside the bot or at the other end of `ssh`. README.md says what it has to answer.
//!
//! - [`Machine`]: asks, and has things done.
//! - [`state`]: how everything is.
//! - [`action`]: what can be asked for.
//! - [`log`]: lines, as they were written and as you can show them.
//! - [`live`]: a log on a panel that people follow as it's written.
//!
//! A bot with the machine on a panel is a page and a few lines more:
//!
//! - [`keeper`]: looks, says what went wrong and that it's well again, and has done what an
//!   admin presses.
//! - [`watch`]: what went wrong, and what came of it.
//! - [`settings`]: which machine, and who may press.
//! - [`chat`] and [`parts`]: its few words, and what pages have in common.

pub mod action;
pub mod chat;
pub mod keeper;
pub mod live;
pub mod log;
pub mod parts;
pub mod settings;
pub mod state;
pub mod watch;

use std::ffi::OsString;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};
use serde::de::DeserializeOwned;
use tokio::io::{AsyncRead, AsyncReadExt as _, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

pub use action::{Action, Answer};
pub use log::Line;
pub use state::{Id, Numbers, State};

/// A machine that takes longer hasn't answered.
const PATIENCE: Duration = Duration::from_secs(10);
/// More than this isn't an answer.
const MOST: usize = 4 << 20;
/// A longer line is cut: a program can write one without an end.
const LONGEST_LINE: usize = 64 << 10;

/// How to reach a machine.
#[derive(Debug, Clone)]
pub struct Machine {
    command: Vec<OsString>,
}

impl Machine {
    /// The machine that `command` knows: a program, and what comes before our own words. No
    /// shell reads it, unless it's `ssh`, whose other end has one: what we add are words of
    /// this library, whole numbers and [`Id`]s, which mean nothing to a shell.
    pub fn new(command: impl IntoIterator<Item = impl Into<OsString>>) -> Result<Machine> {
        let command: Vec<OsString> = command.into_iter().map(Into::into).collect();
        ensure!(!command.is_empty(), "no command to ask the machine with");
        Ok(Machine { command })
    }

    /// The one in container `container`, asked with `program` in it.
    pub fn in_docker(container: &str, program: &str) -> Machine {
        // With an input: that it closes is how the program hears that we're gone.
        let command = ["docker", "exec", "--interactive", container, program];
        Machine {
            command: command.map(Into::into).to_vec(),
        }
    }

    /// How everything on it is. An error says nothing about its programs, only that the
    /// machine can't be asked.
    pub async fn state(&self) -> Result<State> {
        self.ask(&["state"]).await
    }

    /// What `program` used in the last `minutes`, in at most `points` numbers (2 to 120):
    /// 240 for an evening, 1440 for a day.
    pub async fn numbers(&self, program: &Id, minutes: u16, points: u8) -> Result<Numbers> {
        self.numbers_of(program.as_str(), minutes, points).await
    }

    /// The same for all of the machine together, its disk too.
    pub async fn all_numbers(&self, minutes: u16, points: u8) -> Result<Numbers> {
        self.numbers_of("machine", minutes, points).await
    }

    async fn numbers_of(&self, what: &str, minutes: u16, points: u8) -> Result<Numbers> {
        self.ask(&["numbers", what, &minutes.to_string(), &points.to_string()])
            .await
    }

    /// The last lines of a log ([`state::Program::logs`]), at most `last`, the oldest first.
    pub async fn log(&self, log: &Id, last: u16) -> Result<Vec<Line>> {
        let last = last.to_string();
        let said = self.run(&["log", log.as_str(), &last]).await?;
        let lines = said.split_inclusive(|byte| *byte == b'\n');
        Ok(lines.map(Line::read).collect())
    }

    /// The last lines of a log, at most `last`, and then each new one. Once this returns, the
    /// machine listens: whatever is written from then on comes. It ends for the machine too
    /// once the [`Follow`] is dropped.
    pub async fn follow(&self, log: &Id, last: u16) -> Result<Follow> {
        let mut child = self
            .command(&["follow", log.as_str(), &last.to_string()])
            .stdin(Stdio::piped())
            .spawn()
            .with_context(|| self.cannot_run())?;
        let lines = child.stdout.take().context("no output to read")?;
        let mut follow = Follow {
            _input: child.stdin.take(),
            child,
            lines: BufReader::new(lines),
        };
        let begun = tokio::time::timeout(PATIENCE, follow.begins()).await;
        begun
            .context("the machine took too long")
            .flatten()
            .with_context(|| format!("can't follow {log}"))?;
        Ok(follow)
    }

    /// Have `action` done. It only begins here, and takes a while: how it's going is in the
    /// [`State`]. The machine does one thing at a time for each program, so a second press
    /// is [`Answer::Busy`]. After an error it may have begun or not: look before asking again.
    pub async fn act(&self, action: &Action) -> Result<Answer> {
        let words = action.words();
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let answer = self.ask(&words).await;
        answer.context("whether it began isn't known")
    }

    async fn ask<T: DeserializeOwned>(&self, words: &[&str]) -> Result<T> {
        let said = self.run(words).await?;
        serde_json::from_slice(&said)
            .with_context(|| format!("the answer to {} isn't right", words[0]))
    }

    async fn run(&self, words: &[&str]) -> Result<Vec<u8>> {
        let answer = tokio::time::timeout(PATIENCE, async {
            let mut child = self
                .command(words)
                .spawn()
                .with_context(|| self.cannot_run())?;
            let out = child.stdout.take().context("no output to read")?;
            let problem = child.stderr.take().context("no errors to read")?;
            let (said, problem) =
                tokio::try_join!(at_most(out, MOST), at_most(problem, LONGEST_LINE))?;
            let end = child.wait().await?;
            let problem = String::from_utf8_lossy(&problem);
            ensure!(end.success(), "{} ended with {end}: {problem}", words[0]);
            Ok(said)
        });
        answer
            .await
            .context("the machine took too long to answer")?
    }

    fn command(&self, words: &[&str]) -> Command {
        let mut command = Command::new(&self.command[0]);
        command
            .args(&self.command[1..])
            .args(words)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // The machine has no business with the bot's token.
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("YAPP_") {
                command.env_remove(name);
            }
        }
        command
    }

    fn cannot_run(&self) -> String {
        format!("can't run {}", self.command[0].to_string_lossy())
    }
}

/// All of `from`, if that's no more than `most` bytes.
async fn at_most(from: impl AsyncRead + Unpin, most: usize) -> Result<Vec<u8>> {
    let mut said = Vec::new();
    let read = from.take(most as u64 + 1).read_to_end(&mut said).await?;
    ensure!(read <= most, "the machine said too much");
    Ok(said)
}

/// A log being followed ([`Machine::follow`]).
pub struct Follow {
    /// Closed with this, which tells the machine that nobody reads any more.
    _input: Option<ChildStdin>,
    child: Child,
    lines: BufReader<ChildStdout>,
}

impl Follow {
    /// Wait for the empty line with which the machine says that it listens.
    async fn begins(&mut self) -> Result<()> {
        match log::read_line(&mut self.lines, LONGEST_LINE).await? {
            Some(line) if line.trim_ascii().is_empty() => Ok(()),
            Some(_) => bail!("the machine doesn't say when it listens"),
            None => {
                let problem = self.child.stderr.take().context("no errors to read")?;
                let problem = at_most(problem, LONGEST_LINE).await?;
                bail!("{}", String::from_utf8_lossy(&problem).trim())
            }
        }
    }

    /// The next line, once there is one; `None` when the machine stopped telling. Dropped
    /// before it's done, it may lose the line it was reading.
    pub async fn next(&mut self) -> Result<Option<Line>> {
        let read = log::read_line(&mut self.lines, LONGEST_LINE).await?;
        Ok(read.map(|bytes| Line::read(&bytes)))
    }
}
