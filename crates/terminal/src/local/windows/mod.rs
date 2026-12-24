//! The channel as a named pipe. Its access list lets in this user and nobody else, which
//! Windows checks as someone opens it; no program on another computer, and none of low
//! integrity, such as a part of a browser. The app makes it under a random name with the flag
//! that fails if someone has that name already, and writes the name into a folder inside its
//! data folder. `yapp-term` believes only a name of that shape, so it can't be led to another
//! computer, and asks who owns the pipe and how far Windows trusts it before it says anything.
//!
//! Reads and writes are "overlapped": one handle can do both at a time only so, and only so
//! can they be given up. Each waits for its own end before it returns, so nothing of it is
//! left behind.
#![allow(unsafe_code)] // Win32 calls; each block says why it is sound.

mod access;
mod name;

use std::io;
use std::os::windows::io::{
    AsHandle as _, AsRawHandle as _, BorrowedHandle, FromRawHandle as _, OwnedHandle,
};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_PIPE_BUSY,
    ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE,
    INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING,
    PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, WaitNamedPipeW,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects,
};
use windows_sys::core::BOOL;

use self::access::Access;
use super::{ANSWER, denied, entries, lock};

/// What a pipe holds each way until it's read: about one packet, as what waits there is out
/// of `yapp-term`'s hands.
const HOLDS: u32 = 16 << 10;
/// Between two tries at a pipe that is busy, in milliseconds.
const BUSY: u32 = 50;

/// Text as Windows takes it.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// A number returned that isn't zero, or the error.
fn worked(returned: BOOL) -> io::Result<()> {
    match returned {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

fn is(e: &io::Error, code: u32) -> bool {
    e.raw_os_error() == i32::try_from(code).ok()
}

/// Something to wait for.
#[derive(Debug)]
struct Event(OwnedHandle);

impl Event {
    /// `stays`: once set, it stays so. Otherwise one wait ends by it.
    fn new(stays: bool) -> io::Result<Event> {
        // SAFETY: no pointer but null ones, which stand for the usual access and no name.
        let event = unsafe { CreateEventW(std::ptr::null(), stays.into(), 0, std::ptr::null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: just made, and nobody else's.
        Ok(Event(unsafe { OwnedHandle::from_raw_handle(event) }))
    }

    fn set(&self) {
        // SAFETY: the event is open as long as `self`. Fails for no event that is.
        unsafe { SetEvent(self.0.as_raw_handle()) };
    }
}

/// How an operation ended.
enum Ended {
    /// It was done, with so many bytes.
    Done(usize),
    /// It wasn't, and the event at this place came first; none if the time was up.
    Before(Option<usize>),
}

/// Starts an operation on `pipe` with `start`, and waits until it's done, one of `others`
/// comes, or it's `by`. What isn't done by then is taken back.
///
/// # Safety
///
/// `start` hands the operation to one call of Windows, and what else that call was given
/// lives until this returns.
unsafe fn overlapped(
    pipe: BorrowedHandle<'_>,
    others: &[&Event],
    by: Option<Instant>,
    start: impl FnOnce(HANDLE, *mut OVERLAPPED) -> BOOL,
) -> io::Result<Ended> {
    let pipe = pipe.as_raw_handle();
    let done = Event::new(true)?;
    let mut operation = OVERLAPPED {
        hEvent: done.0.as_raw_handle(),
        ..OVERLAPPED::default()
    };
    let operation = &raw mut operation;
    if start(pipe, operation) == 0 {
        let e = io::Error::last_os_error();
        if !is(&e, ERROR_IO_PENDING) {
            return Err(e);
        }
    }
    let came = wait(&done, others, by);
    if !matches!(came, Ok(Some(0))) {
        // SAFETY: the pipe is open, and the operation is still in its place. Fails if it was
        // done just now, which shows below.
        unsafe { CancelIoEx(pipe, operation) };
    }
    let mut bytes = 0;
    // SAFETY: as above. It waits until Windows is through with the operation, so that nothing
    // is written into it or its buffer after this.
    let result = worked(unsafe { GetOverlappedResult(pipe, operation, &mut bytes, 1) });
    match (result, came?) {
        // Also when it was done just before it could be taken back.
        (Ok(()), _) => Ok(Ended::Done(bytes as usize)),
        (Err(e), Some(0)) => Err(e),
        (Err(_), came) => Ok(Ended::Before(came.map(|place| place - 1))),
    }
}

/// Which came first: 0 for `done`, then `others`. None once it's `by`.
fn wait(done: &Event, others: &[&Event], by: Option<Instant>) -> io::Result<Option<usize>> {
    let events: Vec<HANDLE> = [&done]
        .into_iter()
        .chain(others)
        .map(|event| event.0.as_raw_handle())
        .collect();
    loop {
        let left = by.map(|by| by.saturating_duration_since(Instant::now()));
        // Rounded up: a moment before `by` isn't the end yet.
        let left = left.map_or(INFINITE, |left| {
            u32::try_from(left.as_micros().div_ceil(1_000)).unwrap_or(INFINITE - 1)
        });
        let count = events.len() as u32;
        // SAFETY: that many handles, all open while they are borrowed here.
        let came = unsafe { WaitForMultipleObjects(count, events.as_ptr(), 0, left) };
        match came.wrapping_sub(WAIT_OBJECT_0) {
            place if place < count => return Ok(Some(place as usize)),
            _ if came == WAIT_TIMEOUT && by.is_some_and(|by| Instant::now() < by) => {}
            _ if came == WAIT_TIMEOUT => return Ok(None),
            _ => return Err(io::Error::last_os_error()),
        }
    }
}

/// One end of the channel.
#[derive(Debug, Clone)]
pub struct Stream(Arc<End>);

#[derive(Debug)]
struct End {
    /// None once it was hung up. Whoever reads or writes at that moment holds it a little
    /// longer.
    pipe: Mutex<Option<Arc<OwnedHandle>>>,
    /// It was hung up.
    over: Event,
}

impl Stream {
    fn new(pipe: OwnedHandle) -> io::Result<Stream> {
        Ok(Stream(Arc::new(End {
            pipe: Mutex::new(Some(Arc::new(pipe))),
            over: Event::new(true)?,
        })))
    }

    /// Another handle on the same end.
    pub fn try_clone(&self) -> io::Result<Stream> {
        Ok(self.clone())
    }

    fn pipe(&self) -> Option<Arc<OwnedHandle>> {
        lock(&self.0.pipe).clone()
    }

    /// Reads what is there, waiting for it until `by`, or however long it takes. Nothing at
    /// the end.
    pub fn read(&self, buf: &mut [u8], by: Option<Instant>) -> io::Result<usize> {
        match self.read_or(buf, by, None)? {
            Some(n) => Ok(n),
            None => Err(io::ErrorKind::TimedOut.into()),
        }
    }

    /// The same without an end to the waiting; none if it was woken by `wake` first.
    pub fn read_unless(&self, buf: &mut [u8], wake: &Wake) -> io::Result<Option<usize>> {
        self.read_or(buf, None, Some(wake))
    }

    fn read_or(
        &self,
        buf: &mut [u8],
        by: Option<Instant>,
        wake: Option<&Wake>,
    ) -> io::Result<Option<usize>> {
        let Some(pipe) = self.pipe() else {
            return Ok(Some(0));
        };
        let others: Vec<&Event> = [&self.0.over]
            .into_iter()
            .chain(wake.map(|wake| &wake.0))
            .collect();
        let most = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        let to = buf.as_mut_ptr();
        // SAFETY: `buf` is borrowed until this returns, and `most` isn't more than it holds.
        let ended = unsafe {
            overlapped(pipe.as_handle(), &others, by, |pipe, operation| {
                ReadFile(pipe, to, most, std::ptr::null_mut(), operation)
            })
        };
        match ended {
            Ok(Ended::Done(n)) => Ok(Some(n)),
            Ok(Ended::Before(Some(0))) => Ok(Some(0)),
            Ok(Ended::Before(_)) => Ok(None),
            Err(e) if is(&e, ERROR_BROKEN_PIPE) || is(&e, ERROR_PIPE_NOT_CONNECTED) => Ok(Some(0)),
            Err(e) => Err(e),
        }
    }

    /// Writes all of it. Fails when the other end is gone, or hasn't taken it in [`ANSWER`].
    pub fn write(&self, bytes: &[u8]) -> io::Result<()> {
        let pipe = self.pipe().ok_or(io::ErrorKind::BrokenPipe)?;
        let by = Some(Instant::now() + ANSWER);
        let mut rest = bytes;
        while !rest.is_empty() {
            let most = u32::try_from(rest.len()).unwrap_or(u32::MAX);
            let from = rest.as_ptr();
            // SAFETY: `bytes` is borrowed until this returns, and `rest` is a part of it.
            let ended = unsafe {
                overlapped(pipe.as_handle(), &[&self.0.over], by, |pipe, operation| {
                    WriteFile(pipe, from, most, std::ptr::null_mut(), operation)
                })
            }?;
            match ended {
                Ended::Done(n) => rest = &rest[n..],
                Ended::Before(Some(_)) => return Err(io::ErrorKind::BrokenPipe.into()),
                Ended::Before(None) => return Err(io::ErrorKind::TimedOut.into()),
            }
        }
        Ok(())
    }

    /// Ends the channel, for every handle. What was written can still be read at the other
    /// end.
    pub fn hang_up(&self) {
        lock(&self.0.pipe).take();
        self.0.over.set();
    }
}

/// Ends a wait.
#[derive(Debug)]
pub struct Wake(Event);

impl Wake {
    pub fn new() -> io::Result<Wake> {
        Event::new(false).map(Wake)
    }

    pub fn wake(&self) {
        self.0.set();
    }
}

/// The app's pipe.
#[derive(Debug)]
pub struct Listener {
    name: String,
    /// The instance of it that the next one connects to.
    free: Mutex<OwnedHandle>,
    /// Holds the name.
    file: PathBuf,
}

impl Listener {
    /// Listens as `process`, which is this one but for tests, and says so in `folder`.
    pub fn bind(folder: &Path, process: u32) -> io::Result<Listener> {
        match std::fs::create_dir(folder) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        for (_, left) in entries(folder)? {
            if !leads_somewhere(&left) {
                let _ = std::fs::remove_file(left);
            }
        }
        let file = folder.join(process.to_string());
        if file.exists() {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                "this YAPP listens here already",
            ));
        }
        let name = name::new();
        let free = Mutex::new(instance(&name, FILE_FLAG_FIRST_PIPE_INSTANCE)?);
        // Whole or not at all: whoever reads it never sees half.
        let part = folder.join(format!("{process}.part"));
        std::fs::write(&part, &name)?;
        std::fs::rename(&part, &file)?;
        Ok(Listener { name, free, file })
    }

    /// Waits for the next to connect; an error inside if it's nobody to talk to.
    pub fn accept(&self) -> io::Result<io::Result<Stream>> {
        let mut free = lock(&self.free);
        // SAFETY: the call is given nothing but the pipe and the operation.
        let connected = unsafe {
            overlapped(free.as_handle(), &[], None, |pipe, operation| {
                ConnectNamedPipe(pipe, operation)
            })
        };
        match connected {
            Err(e) if is(&e, ERROR_PIPE_CONNECTED) => {}
            // Gone again already, which shows when it's read from.
            Err(e) if is(&e, ERROR_NO_DATA) => {}
            Err(e) => return Err(e),
            Ok(_) => {}
        }
        // Before anything is said, so that one who is slow to talk keeps nobody out.
        let next = instance(&self.name, 0)?;
        Ok(Stream::new(std::mem::replace(&mut *free, next)))
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
    }
}

/// An instance of the pipe `name`, for one other end, which has to be this user's.
fn instance(name: &str, first: u32) -> io::Result<OwnedHandle> {
    instance_for(name, first, &Access::only_this_user()?)
}

fn instance_for(name: &str, first: u32, access: &Access) -> io::Result<OwnedHandle> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: access.descriptor(),
        bInheritHandle: 0,
    };
    let name = wide(name);
    // SAFETY: the name ends in a zero, and it, the attributes and the access list they point
    // to live longer than the call.
    let pipe = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | first,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            HOLDS,
            HOLDS,
            0,
            &attributes,
        )
    };
    owned(pipe)
}

fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: just made, and nobody else's.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// The pipe that `door` names, if that is one of ours.
fn named_in(door: &Path) -> io::Result<String> {
    let name = std::fs::read_to_string(door)?;
    match name::is_ours(&name) {
        true => Ok(name),
        false => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the app's folder names a pipe that isn't YAPP's",
        )),
    }
}

/// Whether someone still has the pipe that `door` names, busy or not.
fn leads_somewhere(door: &Path) -> bool {
    named_in(door).is_ok_and(|name| match wait_for(&name) {
        Err(e) => !is(&e, ERROR_FILE_NOT_FOUND),
        Ok(()) => true,
    })
}

/// Waits a moment for a free instance of the pipe `name`, without connecting to it.
fn wait_for(name: &str) -> io::Result<()> {
    let name = wide(name);
    // SAFETY: the name ends in a zero and lives longer than the call.
    worked(unsafe { WaitNamedPipeW(name.as_ptr(), BUSY) })
}

/// Where copies of the app may listen, by what lies in `folder`.
pub fn doors(folder: &Path) -> io::Result<Vec<PathBuf>> {
    Ok(entries(folder)?.into_iter().map(|(_, path)| path).collect())
}

/// Fails with [`io::ErrorKind::TimedOut`] if the app is there but takes nobody.
pub fn connect(door: &Path) -> io::Result<Stream> {
    let name = named_in(door)?;
    let by = Instant::now() + ANSWER;
    let pipe = loop {
        match open(&name) {
            // The app makes the next instance once it has taken one.
            Err(e) if is(&e, ERROR_PIPE_BUSY) => {
                if Instant::now() >= by {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                if wait_for(&name).is_err() {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            opened => break opened?,
        }
    };
    if !access::is_this_users(pipe.as_handle())? {
        return Err(denied("another user is at the other end"));
    }
    if !access::is_trusted(pipe.as_handle())? {
        return Err(denied("a program with few rights is at the other end"));
    }
    Stream::new(pipe)
}

fn open(name: &str) -> io::Result<OwnedHandle> {
    let name = wide(name);
    // Whoever has the pipe may learn who this is, but not act for them.
    let flags = FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION;
    // SAFETY: the name ends in a zero and lives longer than the call; the other pointers are
    // null, which stands for the usual.
    let pipe = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            0,
            std::ptr::null(),
            OPEN_EXISTING,
            flags,
            std::ptr::null_mut(),
        )
    };
    owned(pipe)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::super::{App, FOLDER, Listener, Tell};
    use super::access::tests::labelled;
    use super::*;

    /// Where this process says that it listens.
    fn door(data: &Path) -> PathBuf {
        data.join(FOLDER).join(std::process::id().to_string())
    }

    #[test]
    fn a_second_server_cant_take_the_pipes_name() {
        let data = tempfile::tempdir().unwrap();
        let _listener = Listener::bind(data.path()).unwrap();
        let name = named_in(&door(data.path())).unwrap();
        let e = instance(&name, FILE_FLAG_FIRST_PIPE_INSTANCE).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied, "{e}");
        App::connect(data.path()).unwrap();
    }

    #[test]
    fn a_name_that_isnt_ours_is_never_opened() {
        let data = tempfile::tempdir().unwrap();
        std::fs::create_dir(data.path().join(FOLDER)).unwrap();
        for name in [r"\\elsewhere\pipe\yapp-terminal-1", r"\\.\pipe\other", ""] {
            std::fs::write(door(data.path()), name).unwrap();
            let e = connect(&door(data.path())).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidData, "{name}");
        }
        // And makes room for the app's own.
        let _listener = Listener::bind(data.path()).unwrap();
        App::connect(data.path()).unwrap();
    }

    #[test]
    fn a_pipe_that_isnt_trusted_is_refused_and_doesnt_hide_the_apps() {
        let data = tempfile::tempdir().unwrap();
        let listener = Listener::bind(data.path()).unwrap();
        // Several, as they come in no order.
        let low: Vec<_> = (1..=8)
            .map(|process: u32| {
                let name = name::new();
                let door = data.path().join(FOLDER).join(process.to_string());
                std::fs::write(&door, &name).unwrap();
                (labelled(&name, "S:(ML;;NW;;;LW)"), door)
            })
            .collect();
        let app = std::thread::spawn(move || {
            let terminal = listener.accept().unwrap();
            terminal.tell(Tell::Welcome).unwrap();
        });
        assert_eq!(App::ask(data.path()).unwrap().1, Tell::Welcome);
        app.join().unwrap();
        // The first one asked was let in, and lets in nobody else.
        let fresh = name::new();
        let _low = labelled(&fresh, "S:(ML;;NW;;;LW)");
        let (_, door) = &low[0];
        std::fs::write(door, &fresh).unwrap();
        let e = connect(door).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn a_running_app_keeps_its_pipe_and_a_dead_ones_name_goes() {
        let data = tempfile::tempdir().unwrap();
        let first = Listener::bind(data.path()).unwrap();
        assert_eq!(
            Listener::bind(data.path()).unwrap_err().kind(),
            io::ErrorKind::AddrInUse
        );
        // An app that was killed leaves its name behind.
        let left = data.path().join(FOLDER).join("1");
        std::fs::write(&left, name::new()).unwrap();
        let another = Listener::bind_as(data.path(), 2).unwrap();
        assert!(!left.exists());
        assert!(door(data.path()).exists(), "the first still runs");
        drop((first, another));
        assert!(doors(&data.path().join(FOLDER)).unwrap().is_empty());
    }

    /// All of a pipe's instances taken, another start waits its turn.
    #[test]
    fn many_at_once_all_get_in() {
        let data = tempfile::tempdir().unwrap();
        let listener = Listener::bind(data.path()).unwrap();
        std::thread::scope(|s| {
            let asks: Vec<_> = (0..8)
                .map(|_| s.spawn(|| App::connect(data.path())))
                .collect();
            for _ in 0..8 {
                listener.accept().unwrap();
            }
            for ask in asks {
                ask.join().unwrap().unwrap();
            }
        });
    }

    #[test]
    fn a_write_that_nobody_takes_is_given_up() {
        let data = tempfile::tempdir().unwrap();
        let listener = Listener::bind(data.path()).unwrap();
        let app = connect(&door(data.path())).unwrap();
        let _terminal = listener.0.accept().unwrap().unwrap();
        let began = Instant::now();
        let e = app.write(&vec![0; 4 * HOLDS as usize]).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::TimedOut);
        assert!(began.elapsed() < ANSWER * 2, "{:?}", began.elapsed());
    }

    #[test]
    fn hanging_up_ends_a_wait_here_and_there() {
        let data = tempfile::tempdir().unwrap();
        let listener = Listener::bind(data.path()).unwrap();
        let app = connect(&door(data.path())).unwrap();
        let terminal = listener.0.accept().unwrap().unwrap();
        std::thread::scope(|s| {
            let here = s.spawn(|| app.read(&mut [0; 8], None));
            let there = s.spawn(|| terminal.read(&mut [0; 8], None));
            app.hang_up();
            assert_eq!(here.join().unwrap().unwrap(), 0);
            assert_eq!(there.join().unwrap().unwrap(), 0);
        });
        assert!(app.write(b"late").is_err());
    }
}
