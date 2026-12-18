//! One YAPP per data folder (beta slice 4). The first start takes `instance.lock` there
//! (`File::try_lock`) and listens; a later start with the same folder hands its links to
//! it and ends. A `yapp://` link opened from a browser on Windows or Linux starts the app
//! with the link as its argument, so without this it would be a second copy, fighting
//! the first over the same cache.
//!
//! The channel is for this user only:
//! - Unix: a socket, `instance.sock` in the folder, made 0600, and each end checks that
//!   the other runs as the same user (the peer's credentials, through tokio). Another
//!   user's connection is dropped unread.
//! - Windows: a named pipe with a random name, which the first start writes to
//!   `instance.pipe` in the folder (the user's own). The pipe keeps Windows' default
//!   access, which gives full control to the user who made it, LocalSystem and
//!   administrators and only read access to everyone else
//!   (<https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights>),
//!   so no one else can hand a link over; remote clients are refused, and a name read
//!   back from the file is used only if it has exactly the shape this crate makes (never
//!   a pipe on another computer).
//!
//! What's handed over is text, never trusted: lines, then an empty line to end, at most
//! [`MAX_LINKS`] of at most [`MAX_LINK`] bytes each, read within a second, at most
//! four starts at a time. The app parses each line as a link and drops anything else.
//!
//! A first start that is ending (holding the lock, no longer listening) is waited out:
//! the later start tries the lock again for a few seconds. Only after that does it run
//! alone, and it takes the lock as soon as it is free.

use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{
    AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _,
};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};

#[cfg(any(windows, test))]
mod pipe_name;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use unix as channel;
#[cfg(windows)]
use windows as channel;

/// The most links one start hands over; the rest are dropped.
pub const MAX_LINKS: usize = 16;
/// The longest link handed over, in bytes; longer ones are dropped.
pub const MAX_LINK: usize = 2048;
/// The most a hand-over is read for: every link at its longest, each with its line end,
/// and the empty line.
const MAX_MESSAGE: u64 = ((MAX_LINK + 1) * MAX_LINKS + 1) as u64;

const LOCK: &str = "instance.lock";
/// How long a later start keeps trying to reach the first, which may still be starting
/// to listen (or ending, leaving the lock to this one).
const WAIT: Duration = Duration::from_secs(3);
const RETRY: Duration = Duration::from_millis(50);
/// How often a start running alone tries the lock again.
const CLAIM_EVERY: Duration = Duration::from_secs(1);
/// The most later starts read at once.
const AT_ONCE: usize = 4;
/// How long the first start waits for a later one to say its part.
const READ: Duration = Duration::from_secs(1);
/// How long a later start waits for the first to take its links: longer than [`READ`],
/// since the first may be waiting out a start before it.
const ANSWER: Duration = Duration::from_secs(3);
/// What the first start answers once it has a hand-over.
const TAKEN: u8 = b'+';

/// How this start goes on.
#[derive(Debug)]
pub enum Start {
    /// It's the first with this folder: it runs the app and takes hand-overs.
    First(Primary),
    /// Another start runs the app and has its links: this one ends.
    HandedOver,
    /// Another start holds the folder but took nothing within a few seconds (say, it
    /// hangs). Last resort: this one runs too, and takes the lock when it's free
    /// ([`Waiting::claim`]).
    Alone(Waiting),
}

/// The start that runs the app: it holds the folder's lock until dropped (or the process
/// ends) and takes hand-overs from later starts.
#[derive(Debug)]
pub struct Primary {
    handovers: mpsc::Receiver<Vec<String>>,
    /// Takes connections, each read in its own task; stopped with this.
    serving: Option<JoinHandle<()>>,
    _lock: File,
}

impl Primary {
    /// Listens in `dir`, whose lock this start has. Without a channel (say, a socket
    /// path too long for the system) it still holds the lock; later starts then run
    /// alone after a few seconds.
    fn new(dir: &Path, lock: File) -> Primary {
        let (tx, handovers) = mpsc::channel(MAX_LINKS);
        let serving = match channel::Listener::bind(dir) {
            Ok(listener) => Some(tokio::spawn(serve(listener, tx))),
            Err(e) => {
                tracing::warn!("later starts can't hand over: {e}");
                None
            }
        };
        Primary {
            handovers,
            serving,
            _lock: lock,
        }
    }

    /// The next hand-over: the links a later start brought, unchecked (none: it only
    /// asks for the window). A connection that fails, or isn't this user's, is skipped.
    pub async fn next(&mut self) -> Vec<String> {
        match self.handovers.recv().await {
            Some(links) => links,
            None => std::future::pending().await,
        }
    }
}

impl Drop for Primary {
    fn drop(&mut self) {
        if let Some(serving) = &self.serving {
            serving.abort();
        }
    }
}

/// A start running alone, waiting for the folder's lock.
#[derive(Debug)]
pub struct Waiting {
    dir: PathBuf,
}

impl Waiting {
    /// Waits for the folder's lock, then is the first: later starts hand over to it.
    pub async fn claim(self) -> Primary {
        loop {
            match try_lock(&self.dir) {
                Ok(Some(lock)) => return Primary::new(&self.dir, lock),
                Ok(None) => {}
                Err(e) => tracing::warn!("the data folder's lock: {e}"),
            }
            sleep(CLAIM_EVERY).await;
        }
    }
}

/// Claims `dir` for this process, or hands `links` to the process that has it. Until a
/// few seconds have passed, a failed hand-over (the first may be ending) means trying
/// the lock again; after that this start runs alone ([`Start::Alone`]).
///
/// An error means the folder can't be made or locked at all.
pub async fn start(dir: &Path, links: &[String]) -> io::Result<Start> {
    std::fs::create_dir_all(dir)?;
    let give_up = Instant::now() + WAIT;
    loop {
        if let Some(lock) = try_lock(dir)? {
            return Ok(Start::First(Primary::new(dir, lock)));
        }
        match hand_over(dir, links).await {
            Ok(()) => return Ok(Start::HandedOver),
            Err(e) if Instant::now() < give_up => {
                tracing::debug!("no hand-over yet: {e}");
                sleep(RETRY).await;
            }
            Err(e) => {
                tracing::warn!("the running app took nothing ({e}); this one runs alone");
                return Ok(Start::Alone(Waiting {
                    dir: dir.to_owned(),
                }));
            }
        }
    }
}

async fn hand_over(dir: &Path, links: &[String]) -> io::Result<()> {
    let mut stream = channel::connect(dir).await?;
    send(&mut stream, links).await
}

/// Takes connections, at most [`AT_ONCE`] being read at a time, each in its own task so
/// one that says nothing holds up no other.
async fn serve(mut listener: channel::Listener, handovers: mpsc::Sender<Vec<String>>) {
    let at_once = Arc::new(Semaphore::new(AT_ONCE));
    loop {
        let Ok(slot) = at_once.clone().acquire_owned().await else {
            return;
        };
        let mut stream = match listener.accept().await {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("a later start couldn't connect: {e}");
                sleep(RETRY).await;
                continue;
            }
        };
        let handovers = handovers.clone();
        tokio::spawn(async move {
            let _slot = slot;
            match receive(&mut stream).await {
                Ok(links) => {
                    let _ = handovers.send(links).await;
                }
                Err(e) => tracing::warn!("a hand-over failed: {e}"),
            }
        });
    }
}

/// The folder's lock, if no other start holds it.
fn try_lock(dir: &Path) -> io::Result<Option<File>> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(dir.join(LOCK))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// Whether `link` can be handed over: one line, not empty, not too long.
fn fits(link: &str) -> bool {
    !link.is_empty() && link.len() <= MAX_LINK && !link.contains(['\n', '\r'])
}

async fn send<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    links: &[String],
) -> io::Result<()> {
    let mut message = String::new();
    for link in links.iter().filter(|l| fits(l)).take(MAX_LINKS) {
        message.push_str(link);
        message.push('\n');
    }
    message.push('\n');
    stream.write_all(message.as_bytes()).await?;
    stream.flush().await?;
    let mut answer = [0u8; 1];
    timeout(ANSWER, stream.read_exact(&mut answer))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "the running app didn't answer"))??;
    if answer[0] == TAKEN {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the running app answered something else",
        ))
    }
}

async fn receive<S: AsyncRead + AsyncWrite + Unpin>(stream: &mut S) -> io::Result<Vec<String>> {
    let links = timeout(READ, read_links(&mut *stream))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "nothing handed over in time"))??;
    stream.write_all(&[TAKEN]).await?;
    stream.flush().await?;
    Ok(links)
}

/// Lines up to the empty one; those that don't fit are left out.
async fn read_links<S: AsyncRead + Unpin>(stream: S) -> io::Result<Vec<String>> {
    let mut reader = tokio::io::BufReader::new(stream.take(MAX_MESSAGE));
    let mut links = Vec::new();
    loop {
        let mut line = Vec::new();
        if reader.read_until(b'\n', &mut line).await? == 0 || line.last() != Some(&b'\n') {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the hand-over ended early or ran long",
            ));
        }
        line.pop();
        if line.is_empty() {
            return Ok(links);
        }
        if let Ok(link) = String::from_utf8(line)
            && fits(&link)
            && links.len() < MAX_LINKS
        {
            links.push(link);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    async fn first(dir: &Path) -> Primary {
        match start(dir, &[]).await.unwrap() {
            Start::First(p) => p,
            other => panic!("nothing was running, yet {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn starts_that_say_nothing_dont_hold_up_the_next() {
        let dir = tempfile::tempdir().unwrap();
        let mut primary = first(dir.path()).await;
        let got = tokio::spawn(async move { primary.next().await });
        let mut silent = Vec::new();
        for _ in 0..AT_ONCE - 1 {
            silent.push(channel::connect(dir.path()).await.unwrap());
        }
        let link = "yapp://invite/chat.example.org/yapp_i_abc".to_string();
        let began = Instant::now();
        assert!(matches!(
            start(dir.path(), std::slice::from_ref(&link))
                .await
                .unwrap(),
            Start::HandedOver
        ));
        // Read one after another, it would wait out a silent one: a whole `READ`.
        assert!(began.elapsed() < READ * 3 / 4, "{:?}", began.elapsed());
        assert_eq!(got.await.unwrap(), vec![link]);
    }

    #[tokio::test]
    async fn a_hand_over_that_runs_long_or_stops_short_is_refused() {
        let long = vec![b'a'; MAX_MESSAGE as usize + 10];
        assert!(read_links(&long[..]).await.is_err());
        assert!(read_links(&b"yapp://invite/a/b\n"[..]).await.is_err());
        assert!(read_links(&b"yapp://invite/a/b"[..]).await.is_err());
        let not_text = b"\xff\xfe\nyapp://invite/a/b\n\n";
        assert_eq!(
            read_links(&not_text[..]).await.unwrap(),
            ["yapp://invite/a/b"]
        );
    }
}
