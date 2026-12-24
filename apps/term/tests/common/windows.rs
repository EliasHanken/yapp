//! The person's terminal window on Windows, by way of another ConPTY than the one under
//! test. Shells get the environment of the test, and an own data folder for YAPP.

use std::io::{Read as _, Write as _};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alacritty_terminal::event::OnResize as _;
use alacritty_terminal::tty::{self, EventedPty as _, EventedReadWrite as _, Options};

use super::{COLS, Home, ROWS, Shown, until, window_size};

pub fn temporary() -> PathBuf {
    std::env::temp_dir()
}

pub struct Pty {
    pty: Arc<Mutex<tty::Pty>>,
    pid: u32,
    /// The window was closed.
    closed: Arc<AtomicBool>,
}

impl Pty {
    /// Runs `script` as a file for `cmd`, whose prompt is `ok>`.
    pub fn open(home: &Home, script: &str, shown: Arc<Mutex<Shown>>) -> Pty {
        let file = home.path().join("start.cmd");
        std::fs::write(&file, format!("@echo off\r\n{script}\r\n")).unwrap();
        let env = [
            ("YAPP_DATA_DIR", home.data().display().to_string()),
            ("YAPP_TERM_BIN", env!("CARGO_BIN_EXE_yapp-term").to_owned()),
            ("PROMPT", "ok$G".to_owned()),
        ];
        let args = ["/d", "/c"].map(str::to_owned).into_iter();
        let options = Options {
            shell: Some(tty::Shell::new(
                "cmd.exe".into(),
                args.chain([file.display().to_string()]).collect(),
            )),
            working_directory: Some(home.path().to_owned()),
            env: env.map(|(name, value)| (name.to_owned(), value)).into(),
            escape_args: true,
            ..Options::default()
        };
        let pty = tty::new(&options, window_size(COLS, ROWS), 0).unwrap();
        let pid = pty.child_watcher().pid().unwrap().get();
        let pty = Arc::new(Mutex::new(pty));
        let closed = Arc::new(AtomicBool::new(false));
        let (from, over) = (pty.clone(), closed.clone());
        std::thread::spawn(move || {
            while !over.load(Ordering::SeqCst) {
                if !turn(&mut from.lock().unwrap(), &shown) {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        });
        Pty { pty, pid, closed }
    }

    pub fn types(&self, keys: &[u8]) {
        let mut rest = keys;
        until("the window takes the keys", || {
            rest = &rest[self.pty.lock().unwrap().writer().write(rest).unwrap()..];
            rest.is_empty()
        });
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let size = window_size(cols, rows);
        self.pty.lock().unwrap().on_resize(size);
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
    }
}

/// Shows what came, and answers what it asked. False if there was nothing.
fn turn(pty: &mut tty::Pty, shown: &Mutex<Shown>) -> bool {
    let mut buf = [0; 16 << 10];
    let n = pty.reader().read(&mut buf).unwrap();
    let mut shown = shown.lock().unwrap();
    shown.takes(&buf[..n]);
    let answers = std::mem::take(&mut *shown.answers.0.lock().unwrap());
    if !answers.is_empty() {
        pty.writer().write_all(&answers).unwrap();
    }
    if n == 0 && pty.next_child_event().is_some() {
        shown.ended = true;
    }
    n > 0
}
