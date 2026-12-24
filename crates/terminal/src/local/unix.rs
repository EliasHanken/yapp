//! The channel as a Unix socket. It lies in a folder of its own, mode 0700, so nobody else
//! can reach it, read from it or put another in its place. Both ends also ask the system who
//! the other is, and drop anyone but this user.

use std::fs::DirBuilder;
use std::io::{self, Read as _, Write as _};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Instant;

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::process::{Pid, test_kill_process};

use super::{ANSWER, denied, entries};

/// One end of the channel.
#[derive(Debug)]
pub struct Stream(UnixStream);

impl Stream {
    /// With someone at the other end who has to be this user.
    fn over(stream: UnixStream) -> io::Result<Stream> {
        same_user(&stream, own_uid())?;
        stream.set_write_timeout(Some(ANSWER))?;
        Ok(Stream(stream))
    }

    /// Another handle on the same end.
    pub fn try_clone(&self) -> io::Result<Stream> {
        self.0.try_clone().map(Stream)
    }

    /// Reads what is there, waiting for it until `by`, or however long it takes. Nothing at
    /// the end.
    pub fn read(&self, buf: &mut [u8], by: Option<Instant>) -> io::Result<usize> {
        if let Some(by) = by {
            let left = by.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            // Not a timeout on the socket: macOS refuses to set one once the other end has
            // hung up, and what it said before that would be lost.
            let left = Timespec::try_from(left).map_err(io::Error::other)?;
            if poll(&mut [PollFd::new(&self.0, PollFlags::IN)], Some(&left))? == 0 {
                return Err(io::ErrorKind::TimedOut.into());
            }
        }
        or_gone((&self.0).read(buf))
    }

    /// The same without an end to the waiting; none if it was woken by `wake` first.
    pub fn read_unless(&self, buf: &mut [u8], wake: &Wake) -> io::Result<Option<usize>> {
        let woken = &wake.0;
        let mut both = [&self.0, woken].map(|from| PollFd::new(from, PollFlags::IN));
        match poll(&mut both, None) {
            Err(Errno::INTR) => return Ok(None),
            other => other?,
        };
        if !both[1].revents().is_empty() {
            let _ = (&*woken).read(&mut [0; 64]);
            return Ok(None);
        }
        match self.read(buf, None) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(None),
            read => read.map(Some),
        }
    }

    /// Writes all of it. Fails when the other end is gone, or takes nothing for [`ANSWER`].
    pub fn write(&self, bytes: &[u8]) -> io::Result<()> {
        (&self.0).write_all(bytes)
    }

    /// Ends the channel, for every handle.
    pub fn hang_up(&self) {
        let _ = self.0.shutdown(std::net::Shutdown::Both);
    }
}

impl AsFd for Stream {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

/// Ends a wait: a byte into the second is read from the first.
#[derive(Debug)]
pub struct Wake(UnixStream, UnixStream);

impl Wake {
    pub fn new() -> io::Result<Wake> {
        let (woken, wakes) = UnixStream::pair()?;
        woken.set_nonblocking(true)?;
        wakes.set_nonblocking(true)?;
        Ok(Wake(woken, wakes))
    }

    pub fn wake(&self) {
        // Full only if it will wake anyway.
        let _ = (&self.1).write(&[0]);
    }
}

/// The app's socket.
#[derive(Debug)]
pub struct Listener {
    listener: UnixListener,
    path: PathBuf,
}

impl Listener {
    /// Listens in `folder` as `process`, which is this one but for tests.
    pub fn bind(folder: &Path, process: u32) -> io::Result<Listener> {
        match DirBuilder::new().mode(0o700).create(folder) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        if private(folder, own_uid())? == Private::Loose {
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
        }
        for (process, left) in entries(folder)? {
            let process = i32::try_from(process).ok().and_then(Pid::from_raw);
            if process.is_some_and(|p| test_kill_process(p) == Err(Errno::SRCH)) {
                let _ = std::fs::remove_file(left);
            }
        }
        let path = folder.join(process.to_string());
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

    /// Waits for the next to connect; an error inside if it's nobody to talk to.
    pub fn accept(&self) -> io::Result<io::Result<Stream>> {
        let (stream, _) = self.listener.accept()?;
        Ok(Stream::over(stream))
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Where copies of the app may listen, by what lies in `folder`.
pub fn doors(folder: &Path) -> io::Result<Vec<PathBuf>> {
    if private(folder, own_uid())? == Private::Loose {
        return Err(denied("others can write to the app's folder"));
    }
    Ok(entries(folder)?.into_iter().map(|(_, path)| path).collect())
}

pub fn connect(door: &Path) -> io::Result<Stream> {
    Stream::over(UnixStream::connect(door)?)
}

/// What was read, or nothing left if the other program is gone. Linux reports a reset, once
/// all it sent is read, when that program hadn't read everything itself; macOS an end.
fn or_gone(read: io::Result<usize>) -> io::Result<usize> {
    match read {
        Err(e) if e.kind() == io::ErrorKind::ConnectionReset => Ok(0),
        read => read,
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

fn same_user(stream: &UnixStream, uid: u32) -> io::Result<()> {
    if peer_uid(stream)? == uid {
        Ok(())
    } else {
        Err(denied("another user is at the other end"))
    }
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
    use super::super::{App, FOLDER, Listener, Tell, Why};
    use super::*;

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
    fn a_door_that_lets_nobody_in_doesnt_hide_the_apps() {
        let data = tempfile::tempdir().unwrap();
        let listener = Listener::bind(data.path()).unwrap();
        // Several, as they come in no order.
        let shut: Vec<_> = (1..=8)
            .map(|process| {
                let path = data.path().join(FOLDER).join(process.to_string());
                let shut = UnixListener::bind(&path).unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
                shut
            })
            .collect();
        let no = Tell::Refused { why: Why::NoCall };
        let app = std::thread::spawn(move || {
            for answer in [Tell::Welcome, no] {
                listener.accept().unwrap().tell(answer).unwrap();
            }
        });
        for answer in [Tell::Welcome, no] {
            assert_eq!(App::ask(data.path()).unwrap().1, answer);
        }
        app.join().unwrap();
        let e = App::ask(data.path()).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        drop(shut);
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
}
