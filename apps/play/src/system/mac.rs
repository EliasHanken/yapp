//! macOS: the wall around this program, and what it uses.
#![allow(unsafe_code)] // Calls to the system; each block says why it is sound.

use std::ffi::{CStr, c_char, c_int};

use yapp_box_game::link::End;

/// Nothing at all: no file, no network, no other program, no service of the system. What is
/// open already stays open, so [`close_all_but_the_link`] comes first.
const NOTHING: &CStr = c"(version 1)(deny default)";

unsafe extern "C" {
    // Marked as old since 10.8, with nothing in its place for a program outside the App
    // Store's sandbox. Browsers put their walls up with it.
    fn sandbox_init(profile: *const c_char, flags: u64, error: *mut *mut c_char) -> c_int;
}

/// Seconds of computing, of all threads together. Far more than an evening of play
/// takes: a picture of Pong is 0.02 ms.
const MOST_COMPUTING: libc::rlim_t = 60 * 60;

/// Put the wall up, with nothing behind it but this program and its link to the app. There
/// is no way to take it down again.
pub fn wall() -> Result<(), String> {
    close_all_but_the_link()?;
    stop_after(MOST_COMPUTING)?;
    let mut error = std::ptr::null_mut();
    // SAFETY: the profile is a C string that lives for ever, and `error` is a place for the
    // one pointer it writes. That text is left alone: the program ends when there is one.
    match unsafe { sandbox_init(NOTHING.as_ptr(), 0, &mut error) } {
        0 => Ok(()),
        _ => Err("macOS didn't put the wall up".into()),
    }
}

/// Close whatever this program was given besides its input, output and error output. Starting
/// a program hands on everything that isn't marked to stay behind, and what the app has open
/// isn't all marked: a connection of a call would still send from behind the wall.
fn close_all_but_the_link() -> Result<(), String> {
    let unknown = |e: std::io::Error| format!("what is open isn't known: {e}");
    let open = std::fs::read_dir("/dev/fd").map_err(unknown)?;
    let mut given = Vec::new();
    for one in open {
        let name = one.map_err(unknown)?.file_name();
        given.extend(name.to_str().and_then(|name| name.parse::<c_int>().ok()));
    }
    for one in given.into_iter().filter(|one| *one > libc::STDERR_FILENO) {
        // SAFETY: these take numbers. Nothing here owns one of them: this comes first, and
        // the list itself is closed already.
        let still_open = unsafe {
            libc::close(one);
            libc::fcntl(one, libc::F_GETFD) != -1
        };
        if still_open {
            return Err("something of the app's stays open".into());
        }
    }
    Ok(())
}

/// Have the system end this program once it has computed for so many seconds. For when the
/// app is gone, and what is here no longer ends by itself.
fn stop_after(seconds: libc::rlim_t) -> Result<(), String> {
    let most = libc::rlimit {
        rlim_cur: seconds,
        rlim_max: seconds,
    };
    // SAFETY: it reads one `rlimit`.
    match unsafe { libc::setrlimit(libc::RLIMIT_CPU, &most) } {
        0 => Ok(()),
        _ => Err("macOS didn't limit how long it computes".into()),
    }
}

/// The most memory this program has had, in bytes.
pub fn memory() -> u64 {
    // SAFETY: `rusage` is numbers only, so all zeros is one, and `getrusage` writes no more
    // than one.
    let usage = unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut usage);
        usage
    };
    // In bytes here, where other systems count in KiB.
    u64::try_from(usage.ru_maxrss).unwrap_or(u64::MAX)
}

/// End now, whatever the other threads are doing.
pub fn leave(end: End) -> ! {
    // SAFETY: it takes a number and never returns. Nothing is left to be written: the link
    // is flushed after every message.
    unsafe { libc::_exit(end.code()) }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::fs::File;
    use std::io::Read as _;
    use std::net::{TcpListener, TcpStream, UdpSocket};
    use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd as _, OwnedFd, RawFd};
    use std::os::unix::process::ExitStatusExt as _;
    use std::process::Command;
    use std::time::{Duration, Instant};

    const INSIDE: &str = "YAPP_TEST_BEHIND_THE_WALL";
    const GIVEN: &str = "YAPP_TEST_GIVEN";

    /// The same, as every program started from now on gets it.
    fn to_be_inherited(what: &impl AsRawFd) -> OwnedFd {
        // SAFETY: `what` is open, and the copy belongs to nobody else.
        unsafe { OwnedFd::from_raw_fd(libc::dup(what.as_raw_fd())) }
    }

    /// Whether what the one who started this left open here still works: a file that can be
    /// read, and a socket that can send.
    fn given_works([file, socket]: [RawFd; 2]) -> [bool; 2] {
        let copy = |fd| {
            // SAFETY: only to copy it, which fails if nothing is open there.
            unsafe { BorrowedFd::borrow_raw(fd) }.try_clone_to_owned()
        };
        let read = copy(file).map(|file| File::from(file).read(&mut [0]).is_ok());
        let sent = copy(socket).map(|socket| UdpSocket::from(socket).send(b"x").is_ok());
        [read.unwrap_or(false), sent.unwrap_or(false)]
    }

    /// There's no way back from behind the wall, so this test runs itself once more, there.
    #[test]
    fn behind_the_wall_nothing_can_be_reached() {
        let Ok(address) = std::env::var(INSIDE) else {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap().to_string();
            let file = to_be_inherited(&File::open("/etc/hosts").unwrap());
            let hears = UdpSocket::bind("127.0.0.1:0").unwrap();
            let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
            socket.connect(hears.local_addr().unwrap()).unwrap();
            let socket = to_be_inherited(&socket);
            let name = "system::tests::behind_the_wall_nothing_can_be_reached";
            let inside = Command::new(std::env::current_exe().unwrap())
                .args([name, "--exact", "--nocapture"])
                .env(INSIDE, address)
                .env(
                    GIVEN,
                    format!("{} {}", file.as_raw_fd(), socket.as_raw_fd()),
                )
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&inside.stdout);
            assert!(inside.status.success(), "{said}");
            assert!(said.contains("1 passed"), "{said}");
            return;
        };
        let file = std::env::temp_dir().join(format!("yapp-wall-{}", std::process::id()));
        let tries = || {
            [
                ("read a file", std::fs::read("/etc/hosts").is_ok()),
                ("list a folder", std::fs::read_dir("/Users").is_ok()),
                ("write a file", std::fs::write(&file, "x").is_ok()),
                ("connect", TcpStream::connect(&address).is_ok()),
                ("listen", TcpListener::bind("127.0.0.1:0").is_ok()),
                (
                    "start a program",
                    Command::new("/usr/bin/true").status().is_ok(),
                ),
            ]
        };
        for (what, worked) in tries() {
            assert!(worked, "without the wall it can {what}");
        }
        std::fs::remove_file(&file).unwrap();
        let given = std::env::var(GIVEN).unwrap();
        let given: Vec<RawFd> = given.split(' ').map(|fd| fd.parse().unwrap()).collect();
        let given = [given[0], given[1]];
        assert_eq!(given_works(given), [true, true]);
        super::wall().unwrap();
        assert_eq!(given_works(given), [false, false], "a file, a socket");
        assert!(super::stop_after(super::MOST_COMPUTING + 1).is_err());
        for (what, worked) in tries() {
            assert!(!worked, "behind the wall it can {what}");
        }
    }
    /// What the system does with a program that never ends by itself.
    #[test]
    fn a_program_that_only_computes_is_ended_by_the_system() {
        const INSIDE: &str = "YAPP_TEST_COMPUTES";
        if std::env::var_os(INSIDE).is_none() {
            let name = "system::tests::a_program_that_only_computes_is_ended_by_the_system";
            let inside = Command::new(std::env::current_exe().unwrap())
                .args([name, "--exact"])
                .env(INSIDE, "1")
                .output()
                .unwrap();
            assert_eq!(inside.status.signal(), Some(libc::SIGXCPU));
            return;
        }
        super::stop_after(1).unwrap();
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(30) {
            std::hint::spin_loop();
        }
    }
}
