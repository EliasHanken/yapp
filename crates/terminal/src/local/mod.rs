//! The channel between `yapp-term` and the app on the same computer, for this user only: a
//! Unix socket, or on Windows a named pipe ([`system`] says how each keeps others out).
//! `yapp-term` finds it in a folder inside the app's data folder.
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

#[cfg(unix)]
#[path = "unix.rs"]
mod system;
#[cfg(windows)]
#[path = "windows/mod.rs"]
mod system;
#[cfg(test)]
mod tests;

use std::io::{self, Read};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use self::system::{Stream, Wake};
use crate::viewers::Viewers;
use crate::wire::PACKET;

/// The version of this channel, in the [`Hello`].
pub const VERSION: u32 = 1;

/// Holds an entry for each copy of the app that listens, named by its process.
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
pub struct Listener(system::Listener);

impl Listener {
    /// Listens inside `data`, the app's data folder. Nothing keeps a second copy of the app
    /// from using that folder too, so each has an entry of its own, and `yapp-term` finds
    /// the one that's in a call ([`App::ask`]). Those of processes that are gone are removed.
    pub fn bind(data: &Path) -> io::Result<Listener> {
        Listener::bind_as(data, std::process::id())
    }

    fn bind_as(data: &Path, process: u32) -> io::Result<Listener> {
        system::Listener::bind(&data.join(FOLDER), process).map(Listener)
    }

    /// Waits for the next terminal that says hello. Anyone else, and whoever says
    /// something else or nothing for two seconds, is dropped.
    pub fn accept(&self) -> io::Result<Terminal> {
        loop {
            if let Ok(terminal) = self.0.accept()?.and_then(Terminal::greet) {
                return Ok(terminal);
            }
        }
    }
}

/// Nobody finds this process in `data` any more. For an app that ends while a [`Listener`]
/// still waits: that one is never dropped then.
pub fn leave(data: &Path) {
    let _ = std::fs::remove_file(data.join(FOLDER).join(std::process::id().to_string()));
}

/// The app's end of one shared terminal. Its end, by whatever cause, shows as the end of
/// [`Terminal::next`].
#[derive(Debug)]
pub struct Terminal {
    stream: Stream,
    hello: Hello,
    shared: Arc<Shared>,
}

/// What all handles on a terminal have together.
#[derive(Debug)]
struct Shared {
    viewers: Mutex<Viewers>,
    reader: Mutex<Reader>,
    /// Ends the wait of whoever reads.
    wake: Wake,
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

    /// Takes in what was read, nothing at the end. False then.
    fn take(&mut self, bytes: &[u8]) -> io::Result<bool> {
        self.bytes.extend(bytes);
        match (bytes, &self.bytes[..]) {
            ([], []) => Ok(false),
            ([], _) => Err(io::ErrorKind::UnexpectedEof.into()),
            _ => Ok(true),
        }
    }
}

/// Also after a panic elsewhere: what is in there stays right between two calls.
fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Terminal {
    fn greet(stream: Stream) -> io::Result<Terminal> {
        let words = first(&stream, HELLO)?;
        let hello = serde_json::from_slice(&words)?;
        Ok(Terminal {
            stream,
            hello,
            shared: Arc::new(Shared {
                viewers: Mutex::default(),
                reader: Mutex::default(),
                wake: Wake::new()?,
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
            self.shared.wake.wake();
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
                Ok(None) => match self.read(&mut reader) {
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

    /// Waits until something comes, or until something is due without that. False at the end.
    fn read(&self, reader: &mut Reader) -> io::Result<bool> {
        let mut buf = [0; 16 << 10];
        match self.stream.read_unless(&mut buf, &self.shared.wake)? {
            Some(n) => reader.take(&buf[..n]),
            None => Ok(true),
        }
    }

    /// Ends the channel, for every handle.
    pub fn hang_up(&self) {
        self.stream.hang_up();
    }
}

#[cfg(unix)]
impl std::os::fd::AsFd for Terminal {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.stream.as_fd()
    }
}

/// `yapp-term`'s end of the channel.
#[derive(Debug)]
pub struct App {
    stream: Stream,
}

impl App {
    /// Asks the app whose data folder is `data` to take this terminal, and returns its
    /// answer. Of several copies of it that run, the one that welcomes the terminal, as only
    /// one in a call does; else any other's reason not to. If none answers, permission is
    /// denied where one isn't to be trusted or won't let us in, and not found if none runs.
    pub fn ask(data: &Path) -> io::Result<(App, Tell)> {
        let mut refused: Option<(App, Tell)> = None;
        let mut denied = None;
        let mut silent = io::ErrorKind::NotFound.into();
        for door in system::doors(&data.join(FOLDER))? {
            let app = match App::say_hello(&door) {
                Ok(app) => app,
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                    denied = Some(e);
                    continue;
                }
                // It runs, but others are before us and it takes nobody.
                Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                    silent = e;
                    continue;
                }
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
        refused.ok_or_else(|| denied.unwrap_or(silent))
    }

    /// Finds the app whose data folder is `data` and says hello, where one copy of it runs.
    /// The answer is the first of [`App::next`].
    pub fn connect(data: &Path) -> io::Result<App> {
        let found = system::doors(&data.join(FOLDER))?
            .iter()
            .find_map(|door| App::say_hello(door).ok());
        found.ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    fn say_hello(door: &Path) -> io::Result<App> {
        let stream = system::connect(door)?;
        let hello = Hello { version: VERSION };
        write(&stream, HELLO, &serde_json::to_vec(&hello)?)?;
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
        self.stream.hang_up();
    }

    /// Waits for what the app tells next; none when it's gone.
    pub fn next(&self) -> io::Result<Option<Tell>> {
        loop {
            match read(&mut By(&self.stream, None))? {
                None => return Ok(None),
                Some((TELL, words)) => return Ok(Some(serde_json::from_slice(&words)?)),
                Some(_) => {}
            }
        }
    }
}

#[cfg(unix)]
impl std::os::fd::AsFd for App {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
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

fn write(stream: &Stream, kind: u8, bytes: &[u8]) -> io::Result<()> {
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
    stream.write(&frame)
}

/// The next message; none at the end between two of them.
fn read(from: &mut impl Read) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut kind = [0];
    loop {
        match from.read(&mut kind) {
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

/// Reads a stream until a moment, if there is one, however slowly its bytes come.
struct By<'a>(&'a Stream, Option<Instant>);

impl Read for By<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf, self.1)
    }
}

/// The first message, which has to be of `kind` and all there within [`ANSWER`].
fn first(stream: &Stream, kind: u8) -> io::Result<Vec<u8>> {
    match read(&mut By(stream, Some(Instant::now() + ANSWER)))? {
        Some((k, words)) if k == kind => Ok(words),
        Some(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the first message is something else",
        )),
        None => Err(io::ErrorKind::UnexpectedEof.into()),
    }
}

fn denied(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, why)
}

/// The entries in `folder`, each with the process that listens there, or did.
fn entries(folder: &Path) -> io::Result<Vec<(u32, std::path::PathBuf)>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        if let Some(process) = name.to_str().and_then(|name| name.parse().ok()) {
            found.push((process, entry.path()));
        }
    }
    Ok(found)
}
