//! The person's terminal window on macOS and Linux. Shells get an empty home folder, no
//! start-up files and an environment of a few variables.

use std::path::Path;
use std::sync::{Arc, Mutex};

use alacritty_terminal::tty::{self, Options};
use rustix::event::{PollFd, PollFlags, poll};
use yapp_terminal::local::{Listener, Tell};

use super::{App, COLS, Home, ROWS, Shown, Window, until, window_size};

/// Short: a socket's path has a limit.
pub fn temporary() -> &'static Path {
    Path::new("/tmp")
}

pub struct Pty(tty::Pty);

impl Pty {
    /// Runs `sh -c script`.
    pub fn open(home: &Home, script: &str, shown: Arc<Mutex<Shown>>) -> Pty {
        let mut args: Vec<String> = vec!["-i".into()];
        args.extend(env(home));
        args.extend(["/bin/sh".into(), "-c".into(), script.into()]);
        let options = Options {
            shell: Some(tty::Shell::new("/usr/bin/env".into(), args)),
            working_directory: Some(home.path().to_owned()),
            ..Options::default()
        };
        let pty = tty::new(&options, window_size(COLS, ROWS), 0).unwrap();
        let from = pty.file().try_clone().unwrap();
        std::thread::spawn(move || {
            let mut buf = vec![0; 65_536];
            loop {
                let _ = poll(&mut [PollFd::new(&from, PollFlags::IN)], None);
                match rustix::io::read(&from, &mut buf[..]) {
                    Ok(n @ 1..) => shown.lock().unwrap().takes(&buf[..n]),
                    Err(rustix::io::Errno::AGAIN | rustix::io::Errno::INTR) => {}
                    _ => break,
                }
            }
            shown.lock().unwrap().ended = true;
        });
        Pty(pty)
    }

    pub fn types(&self, keys: &[u8]) {
        let mut rest = keys;
        while !rest.is_empty() {
            match rustix::io::write(self.0.file(), rest) {
                Ok(n) => rest = &rest[n..],
                Err(rustix::io::Errno::AGAIN) => {
                    let _ = poll(&mut [PollFd::new(self.0.file(), PollFlags::OUT)], None);
                }
                Err(e) => panic!("{e}"),
            }
        }
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let size = rustix::termios::Winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        rustix::termios::tcsetwinsize(self.0.file(), size).unwrap();
    }

    pub fn pid(&self) -> u32 {
        self.0.child().id()
    }
}

impl Window {
    /// The person types `command`; waits until the window was sent all that it prints.
    pub fn runs(&self, command: &str) {
        let before = self.count();
        self.types(format!("{command}; echo DO''NE\r").as_bytes());
        until("the command is done", || {
            self.bytes()[before..].windows(4).any(|w| w == b"DONE")
        });
    }
}

fn env(home: &Home) -> Vec<String> {
    let home = home.path().display();
    vec![
        format!("HOME={home}"),
        format!("ZDOTDIR={home}"),
        format!("TMPDIR={home}/tmp"),
        format!("YAPP_DATA_DIR={home}/data"),
        format!("YAPP_TERM_BIN={}", env!("CARGO_BIN_EXE_yapp-term")),
        "PATH=/usr/bin:/bin:/usr/sbin:/sbin".into(),
        "TERM=xterm-256color".into(),
        "LANG=en_US.UTF-8".into(),
        "PS1=$ ".into(),
        "SHELL=/bin/sh".into(),
    ]
}

/// A shared `sh` with a `$ ` prompt, and everyone around it.
pub fn shared(home: &Home) -> (Listener, Window, App) {
    let listener = Listener::bind(&home.data()).unwrap();
    let window = Window::open(home, "exec \"$YAPP_TERM_BIN\"");
    let app = App::welcome(&listener);
    window.wait_for("$");
    app.tell(Tell::Share);
    app.wait_for("$");
    (listener, window, app)
}
