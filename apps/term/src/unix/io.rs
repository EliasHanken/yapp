//! Reading and writing terminals, where a signal or a full buffer isn't the end.

use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;

/// Whether `fd` has something to read, or has ended, within `wait`.
pub fn readable(fd: BorrowedFd<'_>, wait: Duration) -> bool {
    let wait = Timespec::try_from(wait).ok();
    let mut fds = [PollFd::from_borrowed_fd(fd, PollFlags::IN)];
    matches!(poll(&mut fds, wait.as_ref()), Ok(1..))
}

/// Reads what is there, waiting for it if need be. None at the end.
pub fn read(fd: impl AsFd, buf: &mut [u8]) -> Option<&[u8]> {
    let fd = fd.as_fd();
    loop {
        match rustix::io::read(fd, &mut *buf) {
            // Linux says EIO when the last program in a terminal has gone.
            Ok(0) | Err(Errno::IO) => return None,
            Ok(n) => return Some(&buf[..n]),
            Err(Errno::INTR) => {}
            Err(Errno::AGAIN) => {
                let _ = poll(&mut [PollFd::from_borrowed_fd(fd, PollFlags::IN)], None);
            }
            Err(_) => return None,
        }
    }
}

/// Writes all of it, waiting as long as the other side takes.
pub fn write(fd: impl AsFd, mut bytes: &[u8]) -> io::Result<()> {
    let fd = fd.as_fd();
    while !bytes.is_empty() {
        match rustix::io::write(fd, bytes) {
            Ok(n) => bytes = &bytes[n..],
            Err(Errno::INTR) => {}
            // The person's terminal may have been left non-blocking by another program.
            Err(Errno::AGAIN) => {
                let _ = poll(&mut [PollFd::from_borrowed_fd(fd, PollFlags::OUT)], None);
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
