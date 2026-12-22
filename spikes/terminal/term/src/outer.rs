//! The sharer's own terminal, played by a pty: it runs the helper, takes keys and keeps
//! the screen a person would see, read independently of the helper.
use std::io::Write;
use std::os::fd::AsFd;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alacritty_terminal::event::WindowSize;
use alacritty_terminal::tty::{self, Options, Pty, Shell};
use rustix::event::{PollFd, PollFlags, poll};

use crate::grid::{Grid, Size};

pub struct Outer {
    pty: Pty,
    pub grid: Arc<Mutex<Grid>>,
    pub bytes: Arc<Mutex<u64>>,
    pub done: Arc<Mutex<Option<Instant>>>,
}

impl Outer {
    pub fn run(program: &Path, args: &[String], size: Size) -> Outer {
        Outer::start(program, args, size, true)
    }

    /// `look`: keep the screen; without it the output is only counted.
    pub fn start(program: &Path, args: &[String], size: Size, look: bool) -> Outer {
        let options = Options { shell: Some(Shell::new(program.display().to_string(), args.to_vec())), ..Options::default() };
        let window = WindowSize { num_lines: size.rows as u16, num_cols: size.cols as u16, cell_width: 8, cell_height: 16 };
        let pty = tty::new(&options, window, 0).expect("a pty");
        let grid = Arc::new(Mutex::new(Grid::new(size)));
        let (bytes, done) = (Arc::new(Mutex::new(0)), Arc::new(Mutex::new(None)));
        let reader = pty.file().try_clone().unwrap();
        let (g, b, d) = (grid.clone(), bytes.clone(), done.clone());
        std::thread::spawn(move || {
            let mut buf = vec![0; 65536];
            loop {
                match read(&reader, &mut buf) {
                    Some(n) => {
                        *b.lock().unwrap() += n as u64;
                        if look {
                            g.lock().unwrap().feed(&buf[..n]);
                        }
                    }
                    None => break,
                }
            }
            *d.lock().unwrap() = Some(Instant::now());
        });
        Outer { pty, grid, bytes, done }
    }

    pub fn keys(&self, keys: &[u8]) {
        write(self.pty.file(), keys);
    }

    pub fn screen(&self) -> Vec<String> {
        self.grid.lock().unwrap().text()
    }

    pub fn shows(&self, text: &str) -> bool {
        self.screen().join("").contains(text)
    }

    pub fn wait_for(&self, text: &str, most: Duration) -> bool {
        let end = Instant::now() + most;
        while Instant::now() < end {
            if self.shows(text) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    pub fn wait_end(&self, most: Duration) -> bool {
        let end = Instant::now() + most;
        while Instant::now() < end {
            if self.done.lock().unwrap().is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }
}

/// The pty's end is non-blocking (alacritty sets it so); wait, then read. None at its end.
pub fn read(file: &std::fs::File, buf: &mut [u8]) -> Option<usize> {
    loop {
        let mut fds = [PollFd::new(file, PollFlags::IN)];
        let _ = poll(&mut fds, None);
        match rustix::io::read(file.as_fd(), &mut *buf) {
            Ok(0) => return None,
            Ok(n) => return Some(n),
            Err(rustix::io::Errno::AGAIN | rustix::io::Errno::INTR) => {}
            Err(_) => return None,
        }
    }
}

pub fn write(mut file: &std::fs::File, mut bytes: &[u8]) {
    while !bytes.is_empty() {
        match file.write(bytes) {
            Ok(n) => bytes = &bytes[n..],
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                let _ = poll(&mut [PollFd::new(file, PollFlags::OUT)], None);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}
