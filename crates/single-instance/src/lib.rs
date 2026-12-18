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
//! [`MAX_LINKS`] of at most [`MAX_LINK`] bytes each, read within a second, one start at a time. The app
//! parses each line as a link and drops anything else.

use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;
use std::time::Duration;

use tokio::io::{
    AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _,
};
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
}

/// The start that runs the app: it holds the folder's lock until dropped (or the process
/// ends) and takes hand-overs from later starts.
#[derive(Debug)]
pub struct Primary {
    listener: channel::Listener,
    _lock: File,
}

impl Primary {
    /// The next hand-over: the links a later start brought, unchecked (none: it only
    /// asks for the window). A connection that fails, or isn't this user's, is skipped.
    pub async fn next(&mut self) -> Vec<String> {
        loop {
            let mut stream = match self.listener.accept().await {
                Ok(s) => s,
                Err(e) => {
                    tracing::warn!("a later start couldn't connect: {e}");
                    sleep(RETRY).await;
                    continue;
                }
            };
            match receive(&mut stream).await {
                Ok(links) => return links,
                Err(e) => tracing::warn!("a hand-over failed: {e}"),
            }
        }
    }
}

/// Claims `dir` for this process, or hands `links` to the process that has it.
///
/// An error means neither happened: the folder can't be locked or listened in, or the
/// first start didn't take the links within a few seconds.
pub async fn start(dir: &Path, links: &[String]) -> io::Result<Start> {
    std::fs::create_dir_all(dir)?;
    let give_up = Instant::now() + WAIT;
    loop {
        if let Some(lock) = try_lock(dir)? {
            let listener = channel::Listener::bind(dir)?;
            return Ok(Start::First(Primary {
                listener,
                _lock: lock,
            }));
        }
        match channel::connect(dir).await {
            Ok(mut stream) => {
                // Not retried from here on: the first may already have the links.
                send(&mut stream, links).await?;
                return Ok(Start::HandedOver);
            }
            Err(e) if Instant::now() < give_up => {
                tracing::debug!("the running app isn't listening yet: {e}");
                sleep(RETRY).await;
            }
            Err(e) => return Err(e),
        }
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
            Start::HandedOver => panic!("nothing was running"),
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_start_that_says_nothing_doesnt_hold_up_the_next() {
        let dir = tempfile::tempdir().unwrap();
        let mut primary = first(dir.path()).await;
        let got = tokio::spawn(async move { primary.next().await });
        let _silent = channel::connect(dir.path()).await.unwrap();
        let link = "yapp://invite/chat.example.org/yapp_i_abc".to_string();
        assert!(matches!(
            start(dir.path(), std::slice::from_ref(&link))
                .await
                .unwrap(),
            Start::HandedOver
        ));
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
