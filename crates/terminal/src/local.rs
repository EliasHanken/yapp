//! The channel between `yapp-term` and the app on the same computer: a Unix socket for
//! this user only.
//!
//! The app listens ([`Listener`]) in a folder of its own inside its data folder, mode
//! 0700, so nobody else can reach the socket, read from it or put another in its place.
//! Both ends also ask the system who the other is, and drop anyone but this user.
//!
//! **Any program of this user can connect**, one running in the shared terminal too: that
//! is what "this user" means to the system. It can then offer a terminal of its own making,
//! under a name the person might take for theirs, and learn from the answer whether they
//! are in a call and share already. If the person says yes to it ([`Tell::Share`]), it
//! chooses what the call sees. So the app always asks, says plainly that a new terminal is
//! being offered, takes one at a time, and best listens only during a call. The other way
//! there is little: the app has only the few words in [`Tell`], and no text of any kind that
//! could reach a shell.
//!
//! A message is a frame: what it is (one byte), its length (four, big-endian), its bytes.
//! Lengths are checked before anything is read. A kind that isn't known is skipped, so a
//! newer end can say more.

use std::fs::DirBuilder;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::process::{Pid, test_kill_process};

use serde::{Deserialize, Serialize};

use crate::viewers::Viewers;

use crate::wire::PACKET;

/// The version of this channel, in the [`Hello`].
pub const VERSION: u32 = 1;

/// Holds a socket for each copy of the app that listens, named by its process.
const FOLDER: &str = "terminal";
/// The longest message that isn't an update.
const WORDS: usize = 1_024;
/// How long the other end may take for its first words, and to take what it's told.
const ANSWER: Duration = Duration::from_secs(2);

const HELLO: u8 = b'H';
const TELL: u8 = b'T';
const UPDATE: u8 = b'U';
const FRESH: u8 = b'F';
const QUIET: u8 = b'Q';

/// The first thing `yapp-term` says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// The [`VERSION`] it speaks.
    pub version: u32,
}

/// What the app tells `yapp-term`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Tell {
    /// First answer: the app will ask the person whether to share.
    Welcome,
    /// First answer: this terminal can't be shared now.
    Refused {
        /// Why; `yapp-term` has its own words for each.
        why: Why,
    },
    /// The person said yes: send updates from now on, starting with a full screen.
    Share,
    /// Send no more; the shell goes on. [`Tell::Share`] starts again. Counts at once: what is
    /// still on its way, [`Terminal::next`] leaves out. So a [`Tell::Fresh`] that wasn't
    /// answered yet has to be told again.
    Stop,
    /// Send nothing until [`Tell::Resume`]. Counts at once, like [`Tell::Stop`].
    Pause,
    /// Go on after a pause, with a full screen and an empty past.
    Resume,
    /// Hide the last lines from everyone, for good: up to so many on the screen, or all of a
    /// full-screen program's. Every viewer gets a full screen without them and an empty
    /// past, or a blank one during a pause. Counts at once, like [`Tell::Stop`].
    ///
    /// A program that draws them again shows them again, and what viewers have read or
    /// copied stays with them.
    Hide {
        /// How many.
        lines: u16,
    },
    /// Someone needs a full screen. The answer is [`Told::Fresh`]; one answers every
    /// request made before it.
    Fresh,
    /// Something a newer app says.
    #[serde(other)]
    Unknown,
}

impl Tell {
    /// Whether nothing sent before this was heard counts any more.
    pub fn hushes(self) -> bool {
        matches!(self, Tell::Stop | Tell::Pause | Tell::Hide { .. })
    }
}

/// Why the app won't share a terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// The person isn't in a call.
    NoCall,
    /// They share another terminal already.
    AlreadySharing,
    /// They may not share one in this call.
    NotAllowed,
    /// They're trying out a role in the app: nothing they press does anything meanwhile.
    TryingOut,
    /// A reason from a newer app.
    #[serde(other)]
    Unknown,
}

/// What `yapp-term` tells the app: packets of [`crate::wire`], to pass on as they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Told {
    /// For everyone watching.
    Update(Vec<u8>),
    /// A packet of a full screen, only for those who needed one ([`Tell::Fresh`]): it
    /// replaces the past a viewer has.
    Fresh(Vec<u8>),
}

/// The app's end: where `yapp-term` finds it.
#[derive(Debug)]
pub struct Listener {
    listener: UnixListener,
    path: PathBuf,
}

impl Listener {
    /// Listens inside `data`, the app's data folder. Nothing keeps a second copy of the app
    /// from using that folder too, so each has a socket of its own, and `yapp-term` finds
    /// the one that's in a call ([`App::ask`]). Those of processes that are gone are removed.
    pub fn bind(data: &Path) -> io::Result<Listener> {
        let folder = data.join(FOLDER);
        match DirBuilder::new().mode(0o700).create(&folder) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        if private(&folder, own_uid())? == Private::Loose {
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700))?;
        }
        for (process, left) in sockets(&folder)? {
            if test_kill_process(process) == Err(Errno::SRCH) {
                let _ = std::fs::remove_file(left);
            }
        }
        let own = rustix::process::getpid();
        let path = folder.join(own.as_raw_nonzero().to_string());
        if UnixStream::connect(&path).is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                "this YAPP listens here already",
            ));
        }
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let listener = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        Ok(Listener { listener, path })
    }

    /// Waits for the next terminal that says hello. Anyone else, and whoever says
    /// something else or nothing for two seconds, is dropped.
    pub fn accept(&self) -> io::Result<Terminal> {
        loop {
            let (stream, _) = self.listener.accept()?;
            if let Ok(terminal) = Terminal::greet(stream) {
                return Ok(terminal);
            }
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The app's end of one shared terminal. Its end, by whatever cause, shows as the end of
/// [`Terminal::next`].
#[derive(Debug)]
pub struct Terminal {
    stream: UnixStream,
    hello: Hello,
    shared: Arc<Shared>,
}

/// What all handles on a terminal have together.
#[derive(Debug)]
struct Shared {
    viewers: Mutex<Viewers>,
    reader: Mutex<Reader>,
    /// A byte into the second ends the wait at the first.
    wakes: (UnixStream, UnixStream),
}

/// What came and wasn't handed out yet.
#[derive(Debug, Default)]
struct Reader {
    bytes: Vec<u8>,
    /// Nothing comes any more, and why, until that was said.
    ended: Option<Option<io::Error>>,
}

impl Reader {
    /// The next message, if all of it is here.
    fn message(&mut self) -> io::Result<Option<(u8, Vec<u8>)>> {
        let Some((head, rest)) = self.bytes.split_first_chunk::<5>() else {
            return Ok(None);
        };
        let [kind, len @ ..] = *head;
        let len = length(kind, len)?;
        let Some(message) = rest.get(..len) else {
            return Ok(None);
        };
        let message = message.to_vec();
        self.bytes.drain(..5 + len);
        Ok(Some((kind, message)))
    }

    /// Reads what is there. False at the end.
    fn read(&mut self, mut from: &UnixStream) -> io::Result<bool> {
        let mut buf = [0; 16 << 10];
        match or_gone(from.read(&mut buf)) {
            Ok(0) if self.bytes.is_empty() => Ok(false),
            Ok(0) => Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                self.bytes.extend(&buf[..n]);
                Ok(true)
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(true),
            Err(e) => Err(e),
        }
    }
}

/// What was read, or nothing left if the other program is gone. Linux reports a reset, once
/// all it sent is read, when that program hadn't read everything itself; macOS an end.
fn or_gone(read: io::Result<usize>) -> io::Result<usize> {
    match read {
        Err(e) if e.kind() == io::ErrorKind::ConnectionReset => Ok(0),
        read => read,
    }
}

/// Also after a panic elsewhere: what is in there stays right between two calls.
fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Terminal {
    fn greet(stream: UnixStream) -> io::Result<Terminal> {
        same_user(&stream, own_uid())?;
        stream.set_write_timeout(Some(ANSWER))?;
        let words = first(&stream, HELLO)?;
        let hello = serde_json::from_slice(&words)?;
        let wakes = UnixStream::pair()?;
        wakes.0.set_nonblocking(true)?;
        wakes.1.set_nonblocking(true)?;
        Ok(Terminal {
            stream,
            hello,
            shared: Arc::new(Shared {
                viewers: Mutex::default(),
                reader: Mutex::default(),
                wakes,
            }),
        })
    }

    /// What it said first.
    pub fn hello(&self) -> &Hello {
        &self.hello
    }

    /// Another handle on the same terminal, to tell it things while [`Terminal::next`]
    /// waits.
    pub fn handle(&self) -> io::Result<Terminal> {
        Ok(Terminal {
            stream: self.stream.try_clone()?,
            hello: self.hello.clone(),
            shared: self.shared.clone(),
        })
    }

    /// Tells it something. Fails when it's gone, or hasn't listened for two seconds.
    ///
    /// From a [`Tell::Stop`], [`Tell::Pause`] or [`Tell::Hide`] on, [`Terminal::next`] first
    /// returns a blank screen for every viewer, and nothing that was sent before the terminal
    /// heard it: at once, on any handle, and also if this fails.
    pub fn tell(&self, tell: Tell) -> io::Result<()> {
        lock(&self.shared.viewers).tell(tell);
        if tell.hushes() {
            // Full only if it will wake anyway.
            let _ = (&self.shared.wakes.1).write(&[0]);
        }
        write(&self.stream, TELL, &serde_json::to_vec(&tell)?)
    }

    /// Waits for the next packet; none, or an error, when the terminal is gone. That ends a
    /// share too, whether or not it said so: if it didn't, a blank screen and the end for
    /// viewers come first.
    ///
    /// Only what this returns may reach viewers, in this order and all of it. After the end
    /// a [`Tell::Hide`] still brings a blank screen from here.
    pub fn next(&self) -> io::Result<Option<Told>> {
        let mut reader = lock(&self.shared.reader);
        loop {
            if let Some(told) = lock(&self.shared.viewers).due() {
                return Ok(Some(told));
            }
            if let Some(why) = &mut reader.ended {
                return why.take().map_or(Ok(None), Err);
            }
            match reader.message() {
                Ok(Some((kind, packet))) => {
                    let mut viewers = lock(&self.shared.viewers);
                    let told = match kind {
                        QUIET => {
                            viewers.is_quiet();
                            continue;
                        }
                        UPDATE => Told::Update(packet),
                        FRESH => Told::Fresh(packet),
                        _ => continue,
                    };
                    if let Some(told) = viewers.pass(told) {
                        return Ok(Some(told));
                    }
                }
                Ok(None) => match self.wait().and_then(|comes| {
                    if comes {
                        reader.read(&self.stream)
                    } else {
                        Ok(true)
                    }
                }) {
                    Ok(true) => {}
                    Ok(false) => self.is_gone(&mut reader, None),
                    Err(e) => self.is_gone(&mut reader, Some(e)),
                },
                Err(e) => self.is_gone(&mut reader, Some(e)),
            }
        }
    }

    fn is_gone(&self, reader: &mut Reader, why: Option<io::Error>) {
        reader.ended = Some(why);
        lock(&self.shared.viewers).is_gone();
    }

    /// Waits until something comes, or until something is due without that: then false.
    fn wait(&self) -> io::Result<bool> {
        let woken = &self.shared.wakes.0;
        let mut both = [&self.stream, woken].map(|from| PollFd::new(from, PollFlags::IN));
        match poll(&mut both, None) {
            Err(Errno::INTR) => return Ok(false),
            other => other?,
        };
        if both[1].revents().is_empty() {
            return Ok(true);
        }
        let _ = (&*woken).read(&mut [0; 64]);
        Ok(false)
    }

    /// Ends the channel, for every handle.
    pub fn hang_up(&self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

/// `yapp-term`'s end of the channel.
#[derive(Debug)]
pub struct App {
    stream: UnixStream,
}

impl App {
    /// Asks the app whose data folder is `data` to take this terminal, and returns its
    /// answer. Of several copies of it that run, the one that welcomes the terminal, as only
    /// one in a call does; else any other's reason not to. Not found if none runs.
    pub fn ask(data: &Path) -> io::Result<(App, Tell)> {
        let mut refused: Option<(App, Tell)> = None;
        let mut silent = io::ErrorKind::NotFound.into();
        for socket in App::listening(data)? {
            let app = match App::say_hello(&socket) {
                Ok(app) => app,
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Err(e),
                // Left behind by one that is gone.
                Err(_) => continue,
            };
            match app.answer() {
                Ok(Tell::Welcome) => return Ok((app, Tell::Welcome)),
                Err(e) => silent = e,
                Ok(no) => {
                    let no_call = Tell::Refused { why: Why::NoCall };
                    if refused
                        .as_ref()
                        .is_none_or(|(_, before)| *before == no_call)
                    {
                        refused = Some((app, no));
                    }
                }
            }
        }
        refused.ok_or(silent)
    }

    /// Finds the app whose data folder is `data` and says hello, where one copy of it runs.
    /// The answer is the first of [`App::next`].
    pub fn connect(data: &Path) -> io::Result<App> {
        let found = App::listening(data)?
            .iter()
            .find_map(|s| App::say_hello(s).ok());
        found.ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    /// The sockets in the folder of the app whose data folder is `data`.
    fn listening(data: &Path) -> io::Result<Vec<PathBuf>> {
        let folder = data.join(FOLDER);
        if private(&folder, own_uid())? == Private::Loose {
            return Err(denied("others can write to the app's folder"));
        }
        Ok(sockets(&folder)?
            .into_iter()
            .map(|(_, path)| path)
            .collect())
    }

    fn say_hello(socket: &Path) -> io::Result<App> {
        let stream = UnixStream::connect(socket)?;
        same_user(&stream, own_uid())?;
        stream.set_write_timeout(Some(ANSWER))?;
        write(
            &stream,
            HELLO,
            &serde_json::to_vec(&Hello { version: VERSION })?,
        )?;
        Ok(App { stream })
    }

    /// The app's first answer, within two seconds.
    pub fn answer(&self) -> io::Result<Tell> {
        Ok(serde_json::from_slice(&first(&self.stream, TELL)?)?)
    }

    /// Another handle on the same channel, to send while [`App::next`] waits.
    pub fn handle(&self) -> io::Result<App> {
        Ok(App {
            stream: self.stream.try_clone()?,
        })
    }

    /// Sends a packet. Fails when the app is gone, or hasn't read for two seconds.
    pub fn send(&self, told: &Told) -> io::Result<()> {
        match told {
            Told::Update(packet) => write(&self.stream, UPDATE, packet),
            Told::Fresh(packet) => write(&self.stream, FRESH, packet),
        }
    }

    /// Answers one tell that [hushes](Tell::hushes), also one that changed nothing. The app
    /// drops everything sent before this, so it goes first, then what is sent after.
    pub fn quiet(&self) -> io::Result<()> {
        write(&self.stream, QUIET, &[])
    }

    /// Ends the channel, for every handle.
    pub fn hang_up(&self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }

    /// Waits for what the app tells next; none when it's gone.
    pub fn next(&self) -> io::Result<Option<Tell>> {
        loop {
            match read(&mut &self.stream)? {
                None => return Ok(None),
                Some((TELL, words)) => return Ok(Some(serde_json::from_slice(&words)?)),
                Some(_) => {}
            }
        }
    }
}

impl AsFd for App {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.stream.as_fd()
    }
}

/// The most a message of `kind` may hold.
fn most(kind: u8) -> usize {
    match kind {
        UPDATE | FRESH => PACKET,
        _ => WORDS,
    }
}

fn write(mut stream: &UnixStream, kind: u8, bytes: &[u8]) -> io::Result<()> {
    if bytes.len() > most(kind) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a message that long isn't sent",
        ));
    }
    let mut frame = Vec::with_capacity(5 + bytes.len());
    frame.push(kind);
    frame.extend((bytes.len() as u32).to_be_bytes());
    frame.extend(bytes);
    stream.write_all(&frame)
}

/// The next message; none at the end between two of them.
fn read(from: &mut impl Read) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut kind = [0];
    loop {
        match or_gone(from.read(&mut kind)) {
            Ok(0) => return Ok(None),
            Ok(_) => break,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let mut len = [0; 4];
    from.read_exact(&mut len)?;
    let mut bytes = vec![0; length(kind[0], len)?];
    from.read_exact(&mut bytes)?;
    Ok(Some((kind[0], bytes)))
}

/// The length of a message of `kind`, checked before anything of it is read.
fn length(kind: u8, len: [u8; 4]) -> io::Result<usize> {
    let len = u32::from_be_bytes(len) as usize;
    if len > most(kind) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "a message longer than any is",
        ));
    }
    Ok(len)
}

/// The first message, which has to be of `kind` and all there within [`ANSWER`], however
/// slowly its bytes come.
fn first(stream: &UnixStream, kind: u8) -> io::Result<Vec<u8>> {
    struct By<'a>(&'a UnixStream, Instant);
    impl Read for By<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let left = self.1.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            // Not a timeout on the socket: macOS refuses to set one once the other end has
            // hung up, and what it said before that would be lost.
            let left = Timespec::try_from(left).map_err(io::Error::other)?;
            match poll(&mut [PollFd::new(self.0, PollFlags::IN)], Some(&left)) {
                Ok(0) => Err(io::ErrorKind::TimedOut.into()),
                Ok(_) => self.0.read(buf),
                Err(e) => Err(e.into()),
            }
        }
    }
    match read(&mut By(stream, Instant::now() + ANSWER))? {
        Some((k, words)) if k == kind => Ok(words),
        Some(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the first message is something else",
        )),
        None => Err(io::ErrorKind::UnexpectedEof.into()),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Private {
    Yes,
    /// This user's, but others may enter or write.
    Loose,
}

/// Whether `folder` is a real folder of the user `uid`.
fn private(folder: &Path, uid: u32) -> io::Result<Private> {
    let about = std::fs::symlink_metadata(folder)?;
    if !about.is_dir() || about.uid() != uid {
        return Err(denied("the folder for shared terminals isn't this user's"));
    }
    Ok(if about.mode() & 0o077 == 0 {
        Private::Yes
    } else {
        Private::Loose
    })
}

/// The sockets in `folder`, each with the process that listens there, or did.
fn sockets(folder: &Path) -> io::Result<Vec<(Pid, PathBuf)>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let process = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok());
        if let Some(process) = process.and_then(Pid::from_raw) {
            found.push((process, entry.path()));
        }
    }
    Ok(found)
}

fn same_user(stream: &UnixStream, uid: u32) -> io::Result<()> {
    if peer_uid(stream)? == uid {
        Ok(())
    } else {
        Err(denied("another user is at the other end"))
    }
}

fn denied(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, why)
}

fn own_uid() -> u32 {
    rustix::process::geteuid().as_raw()
}

#[cfg(target_os = "linux")]
fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
    Ok(rustix::net::sockopt::socket_peercred(stream)?.uid.as_raw())
}

#[cfg(not(target_os = "linux"))]
#[allow(unsafe_code)] // No safe wrapper for `getpeereid` in what we use.
fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
    use std::os::fd::AsRawFd as _;
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: the socket is open for the whole call, and both numbers outlive it.
    if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } == 0 {
        Ok(uid)
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::wire::{Look, Row, Run, Update};
    use crate::{State, Took, View};

    fn mode(path: &Path) -> u32 {
        std::fs::symlink_metadata(path).unwrap().mode() & 0o777
    }

    #[test]
    fn only_this_user_can_reach_the_socket() {
        let data = tempfile::tempdir().unwrap();
        // Left open to everyone, say by a backup that was put back.
        let folder = data.path().join(FOLDER);
        std::fs::create_dir(&folder).unwrap();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(
            App::connect(data.path()).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        let _listener = Listener::bind(data.path()).unwrap();
        assert_eq!(mode(&folder), 0o700);
        let socket = std::process::id().to_string();
        assert_eq!(mode(&folder.join(socket)), 0o600);
        App::connect(data.path()).unwrap();
    }

    #[test]
    fn a_folder_that_isnt_ours_is_refused() {
        let data = tempfile::tempdir().unwrap();
        // The system's root folder belongs to another user.
        assert!(private(Path::new("/"), own_uid().max(1)).is_err());
        // A link to a folder is as good as someone else's choice of folder.
        let real = data.path().join("real");
        std::fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, data.path().join(FOLDER)).unwrap();
        assert!(Listener::bind(data.path()).is_err());
        assert!(App::connect(data.path()).is_err());
    }

    #[test]
    fn another_users_connection_is_told_apart() {
        let (one, _other) = UnixStream::pair().unwrap();
        same_user(&one, own_uid()).unwrap();
        let e = same_user(&one, own_uid() + 1).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn what_the_app_answers_is_heard_though_it_hung_up_right_after() {
        let data = tempfile::tempdir().unwrap();
        let listener = Listener::bind(data.path()).unwrap();
        let app = App::connect(data.path()).unwrap();
        let terminal = listener.accept().unwrap();
        let why = Tell::Refused { why: Why::NoCall };
        terminal.tell(why).unwrap();
        drop(terminal);
        assert_eq!(app.answer().unwrap(), why);
    }

    #[test]
    fn a_running_app_keeps_its_socket_and_a_dead_ones_is_replaced() {
        let data = tempfile::tempdir().unwrap();
        let first = Listener::bind(data.path()).unwrap();
        assert_eq!(
            Listener::bind(data.path()).unwrap_err().kind(),
            io::ErrorKind::AddrInUse
        );
        drop(first);
        // An app that was killed leaves its socket behind.
        let mut killed = std::process::Command::new("true").spawn().unwrap();
        killed.wait().unwrap();
        let left = [killed.id(), std::process::id(), 1]
            .map(|process| data.path().join(FOLDER).join(process.to_string()));
        for socket in &left {
            drop(UnixListener::bind(socket).unwrap());
        }
        let _listener = Listener::bind(data.path()).unwrap();
        App::connect(data.path()).unwrap();
        let there = left.map(|socket| socket.exists());
        assert_eq!(there, [false, true, true], "the first process still runs");
    }

    #[test]
    fn of_two_running_copies_the_one_in_a_call_gets_the_terminal() {
        let no_call = Tell::Refused { why: Why::NoCall };
        let full = Tell::Refused {
            why: Why::AlreadySharing,
        };
        for (answers, gets) in [
            ([no_call, Tell::Welcome], Tell::Welcome),
            ([Tell::Welcome, no_call], Tell::Welcome),
            ([no_call, full], full),
            ([full, no_call], full),
            ([no_call, no_call], no_call),
        ] {
            let data = tempfile::tempdir().unwrap();
            let ours = Listener::bind(data.path()).unwrap();
            // Another copy, by a process that surely runs.
            let path = data.path().join(FOLDER).join("1");
            let listener = UnixListener::bind(&path).unwrap();
            for (copy, answer) in [ours, Listener { listener, path }].into_iter().zip(answers) {
                std::thread::spawn(move || {
                    let terminal = copy.accept().unwrap();
                    terminal.tell(answer).unwrap();
                    // As long as it's asked.
                    let _ = terminal.next();
                });
            }
            let (_app, answer) = App::ask(data.path()).unwrap();
            assert_eq!(answer, gets, "{answers:?}");
        }
    }

    #[test]
    fn no_running_copy_is_told_apart_from_one_that_doesnt_answer() {
        let data = tempfile::tempdir().unwrap();
        let kind = || App::ask(data.path()).unwrap_err().kind();
        assert_eq!(kind(), io::ErrorKind::NotFound, "never opened");
        let _silent = Listener::bind(data.path()).unwrap();
        assert_eq!(kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn messages_go_both_ways() {
        let data = tempfile::tempdir().unwrap();
        let listener = Listener::bind(data.path()).unwrap();
        let app = App::connect(data.path()).unwrap();
        let terminal = listener.accept().unwrap();
        assert_eq!(terminal.hello().version, VERSION);
        terminal.tell(Tell::Refused { why: Why::NoCall }).unwrap();
        assert_eq!(app.answer().unwrap(), Tell::Refused { why: Why::NoCall });
        let packets = [
            Told::Update(b"{}".to_vec()),
            Told::Fresh(vec![b' '; PACKET]),
        ];
        // The longest packet doesn't fit a socket's buffer: it takes a reader.
        std::thread::scope(|s| {
            s.spawn(|| packets.iter().for_each(|told| app.send(told).unwrap()));
            for told in &packets {
                assert_eq!(terminal.next().unwrap().as_ref(), Some(told));
            }
        });
        // From a newer app and a newer helper.
        write(&terminal.stream, TELL, br#"{"t":"sing"}"#).unwrap();
        assert_eq!(app.next().unwrap(), Some(Tell::Unknown));
        write(&app.stream, b'?', b"anything").unwrap();
        app.send(&Told::Update(b"after".to_vec())).unwrap();
        assert_eq!(
            terminal.next().unwrap(),
            Some(Told::Update(b"after".to_vec()))
        );
        drop(app);
        assert_eq!(terminal.next().unwrap(), None);
    }

    /// An update of the helper's.
    fn rows(n: u64) -> Told {
        Told::Update(
            Update::Rows {
                epoch: 7,
                n,
                part: [1, 1],
                cursor: None,
                shift: 1,
                skipped: 0,
                scrolled: Vec::new(),
                lines: vec![(0, line("secret"))],
            }
            .packets()
            .remove(0),
        )
    }

    fn line(text: &str) -> Row {
        let run = Run {
            text: text.into(),
            look: Look::default(),
        };
        Row {
            runs: vec![run],
            wraps: false,
        }
    }

    fn screen(n: u64) -> Told {
        Told::Update(
            Update::Screen {
                epoch: 7,
                n,
                part: [1, 1],
                size: [20, 4],
                cursor: Some([1, 2]),
                lines: vec![(0, line("secret"))],
                past: Vec::new(),
            }
            .packets()
            .remove(0),
        )
    }

    /// Passes on what the terminal says, as the app does, until it says nothing for a while.
    fn passes(terminal: &Terminal, view: &mut View) {
        let (to, packets) = std::sync::mpsc::channel();
        let (terminal, wakes) = (terminal.handle().unwrap(), terminal.handle().unwrap());
        let reads = std::thread::spawn(move || {
            while let Ok(Some(told)) = terminal.next() {
                if to.send(told).is_err() {
                    return;
                }
            }
        });
        while let Ok(told) = packets.recv_timeout(Duration::from_millis(300)) {
            if let Told::Update(packet) = told {
                assert_ne!(view.take(&packet), Took::Bad);
            }
        }
        drop(packets);
        // Whoever still waits hears this.
        wakes.hang_up();
        reads.join().unwrap();
    }

    fn shows(view: &View) -> bool {
        !view.past().is_empty() || view.screen().iter().any(|row| !row.runs.is_empty())
    }

    #[test]
    fn viewers_are_left_with_a_blank_screen_whether_or_not_the_helper_answers() {
        let hide = Tell::Hide { lines: 20 };
        for (tells, state) in [
            (&[Tell::Pause][..], State::Paused),
            (&[hide], State::Live),
            (&[Tell::Pause, hide], State::Paused),
            (&[Tell::Pause, Tell::Resume, hide], State::Live),
            (&[Tell::Stop], State::Ended),
        ] {
            let data = tempfile::tempdir().unwrap();
            let listener = Listener::bind(data.path()).unwrap();
            let app = App::connect(data.path()).unwrap();
            let terminal = listener.accept().unwrap();
            let mut view = View::default();
            app.send(&screen(1)).unwrap();
            app.send(&rows(2)).unwrap();
            terminal.tell(Tell::Share).unwrap();
            for _ in 0..2 {
                let Some(Told::Update(packet)) = terminal.next().unwrap() else {
                    panic!("an update")
                };
                assert_eq!(view.take(&packet), Took::Current);
            }
            assert!(shows(&view));
            // More is on its way, and half a message.
            app.send(&rows(3)).unwrap();
            (&app.stream)
                .write_all(&[UPDATE, 0, 0, 1, 0, b'{'])
                .unwrap();
            for tell in tells {
                terminal.tell(*tell).unwrap();
            }
            passes(&terminal, &mut view);
            assert_eq!(view.state(), state, "{tells:?}");
            assert_eq!(view.size(), [20, 4]);
            assert!(!shows(&view), "{tells:?}: {view:?}");
        }
    }

    #[test]
    fn viewers_are_left_with_a_blank_screen_when_the_helper_dies() {
        for says_so in [false, true] {
            let data = tempfile::tempdir().unwrap();
            let listener = Listener::bind(data.path()).unwrap();
            let app = App::connect(data.path()).unwrap();
            let terminal = listener.accept().unwrap();
            terminal.tell(Tell::Share).unwrap();
            app.send(&screen(1)).unwrap();
            if says_so {
                app.send(&Told::Update(Update::Ended.packets().remove(0)))
                    .unwrap();
            }
            drop(app);
            let mut view = View::default();
            while let Some(told) = terminal.next().unwrap() {
                let Told::Update(packet) = told else { continue };
                assert_ne!(view.take(&packet), Took::Bad);
            }
            assert_eq!(view.state(), State::Ended);
            // A shell that ended by itself leaves its last words, until the person hides them.
            assert_eq!(shows(&view), says_so);
            let _ = terminal.tell(Tell::Hide { lines: 20 });
            while let Some(Told::Update(packet)) = terminal.next().unwrap() {
                assert_ne!(view.take(&packet), Took::Bad);
            }
            assert_eq!((view.state(), shows(&view)), (State::Ended, false));
        }
    }

    #[test]
    fn after_a_stop_or_a_pause_the_app_gets_nothing_that_was_sent_before_it_was_heard() {
        let data = tempfile::tempdir().unwrap();
        let listener = Listener::bind(data.path()).unwrap();
        let app = App::connect(data.path()).unwrap();
        let terminal = listener.accept().unwrap();
        let update = |text: &str| Told::Update(text.into());
        app.send(&update("early")).unwrap();
        // All on another handle, before the first is heard.
        let hide = Tell::Hide { lines: 20 };
        let tells = [Tell::Stop, hide, Tell::Pause, Tell::Resume, Tell::Pause];
        let other = terminal.handle().unwrap();
        tells.iter().for_each(|tell| other.tell(*tell).unwrap());
        app.send(&Told::Fresh(b"early".to_vec())).unwrap();
        for tell in tells {
            assert_eq!(app.next().unwrap(), Some(tell));
            if tell == Tell::Resume {
                app.send(&update("between")).unwrap();
            } else {
                app.quiet().unwrap();
            }
        }
        app.send(&update("paused")).unwrap();
        assert_eq!(terminal.next().unwrap(), Some(update("paused")));
        // One answer too many doesn't count for the next.
        app.quiet().unwrap();
        app.send(&update("on")).unwrap();
        assert_eq!(terminal.next().unwrap(), Some(update("on")));
        terminal.tell(Tell::Stop).unwrap();
        app.send(&update("late")).unwrap();
        app.quiet().unwrap();
        app.send(&update("ended")).unwrap();
        assert_eq!(terminal.next().unwrap(), Some(update("ended")));
    }

    #[test]
    fn a_length_no_message_has_is_refused_before_it_is_read() {
        for (kind, len) in [(UPDATE, PACKET as u32 + 1), (TELL, 1_025), (b'?', u32::MAX)] {
            let mut frame = vec![kind];
            frame.extend(len.to_be_bytes());
            let e = read(&mut &frame[..]).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidData, "{kind}");
        }
        let (one, _other) = UnixStream::pair().unwrap();
        assert!(write(&one, UPDATE, &vec![0; PACKET + 1]).is_err());
    }

    #[test]
    fn whoever_says_nothing_or_drips_holds_up_the_next_only_briefly() {
        let data = tempfile::tempdir().unwrap();
        let listener = Listener::bind(data.path()).unwrap();
        let own = std::process::id().to_string();
        let path = data.path().join(FOLDER).join(own);
        let mut drips = UnixStream::connect(&path).unwrap();
        let dripping = std::thread::spawn(move || {
            for _ in 0..30 {
                if drips.write_all(&[HELLO]).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        });
        std::thread::sleep(Duration::from_millis(50));
        let _honest = App::connect(data.path()).unwrap();
        let began = Instant::now();
        listener.accept().unwrap();
        assert!(began.elapsed() < ANSWER * 2, "{:?}", began.elapsed());
        dripping.join().unwrap();
    }
}
