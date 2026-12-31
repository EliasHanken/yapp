//! Which files of its folder changed while the agent worked, by looking there before and after. The AI
//! is never asked, git isn't started, and nothing of a file is kept but a number for each line.
//!
//! - **It stays in the folder.** Each step goes from an open folder to a name in it, and no link is
//!   followed, so nobody can swap one in between.
//! - **It has an end:** so many files, so deep, so many bytes, so long. A folder with more isn't
//!   compared at all, rather than half.
//! - **It never holds up the agent** but for the first look, and that not for long
//!   ([`tab`](crate::tab)). It has a thread of its own, and who asks doesn't wait for it.
//! - **What git leaves alone and what may hold a secret isn't there,** not even as a number
//!   ([`ignored`]). That goes by the rules from before the job and by those of now: the agent can
//!   write them too. Where we aren't sure of them nothing is told but that there may be others.

#[cfg(test)]
#[cfg(unix)]
mod as_git;
#[cfg(unix)]
mod gits;
#[cfg(unix)]
mod ignored;
#[cfg(unix)]
mod lines;
#[cfg(unix)]
mod walk;

use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use tokio::sync::oneshot;

/// A file that's another than when the job began.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changed {
    /// From the agent's folder, with `/` between. As it is: it may hide something.
    pub path: String,
    pub is: Is,
    /// Not known for what's no text, too long, or was changing while we looked.
    pub lines: Option<Moved>,
}

/// So many came and so many went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moved {
    pub new: usize,
    pub gone: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Is {
    New,
    Changed,
    Deleted,
}

/// How much is looked at.
#[derive(Debug, Clone, Copy)]
pub struct Most {
    /// Files and folders, those that are hidden too.
    pub names: usize,
    pub deep: usize,
    /// In one file.
    pub bytes: u64,
    /// In all that are read for one look.
    pub all_bytes: u64,
    pub time: Duration,
}

impl Default for Most {
    fn default() -> Most {
        Most {
            names: 20_000,
            deep: 32,
            bytes: 1024 * 1024,
            all_bytes: 64 * 1024 * 1024,
            time: Duration::from_secs(10),
        }
    }
}

/// What changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Look {
    pub changed: Vec<Changed>,
    /// There are folders in it of which there's no telling.
    pub others: bool,
}

/// What a look finds, or nothing if the folder can't be compared.
pub type Found = Option<Look>;

/// Looks at one folder from now until it's dropped.
pub struct Looker {
    asks: mpsc::Sender<oneshot::Sender<Found>>,
}

/// Comes once it's taken down how the folder was, and which rules held there.
pub type First = oneshot::Receiver<()>;

impl Looker {
    /// It takes down how `folder` is now, on its own thread.
    pub fn at(folder: PathBuf, home: PathBuf, most: Most) -> (Looker, First) {
        Looker::with(move || look(folder, home, most))
    }

    /// `first` takes down how it is, for what it gives back.
    pub(crate) fn with<L: FnMut() -> Found>(
        first: impl FnOnce() -> L + Send + 'static,
    ) -> (Looker, First) {
        let (asks, asked) = mpsc::channel::<oneshot::Sender<Found>>();
        let (done, is_done) = oneshot::channel();
        let looks = move || {
            let mut look = first();
            let _ = done.send(());
            for answer in asked {
                // Whoever asked may have gone on without it.
                let _ = answer.send(look());
            }
        };
        // Without one nobody answers, and that's as for a folder that can't be compared.
        let _ = thread::Builder::new().name("changed".into()).spawn(looks);
        (Looker { asks }, is_done)
    }

    /// What changed since. It comes when it comes; never, if there's no telling.
    pub fn look(&self) -> oneshot::Receiver<Found> {
        let (answer, comes) = oneshot::channel();
        let _ = self.asks.send(answer);
        comes
    }
}

#[cfg(unix)]
fn look(folder: PathBuf, home: PathBuf, most: Most) -> impl FnMut() -> Found {
    let person = gits::Person::at(&home, |name| std::env::var_os(name));
    let mut before = walk::Before::at(&folder, &person, most);
    move || before.as_mut()?.changed()
}

/// Here a folder can't be gone through without following a link that turns up meanwhile. No agent
/// that writes is started here anyway: its AI tool has no walls.
#[cfg(not(unix))]
fn look(_: PathBuf, _: PathBuf, _: Most) -> impl FnMut() -> Found {
    || None
}
