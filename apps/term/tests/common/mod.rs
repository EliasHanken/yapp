//! Plays the person's terminal window and the app, around the real `yapp-term`. Shells get
//! an empty home folder, no start-up files and an environment of four variables.
#![allow(clippy::unwrap_used, clippy::expect_used, dead_code)] // Each test file uses some of it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{VoidListener, WindowSize};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::tty::{self, Options, Pty};
use alacritty_terminal::vte::ansi::Processor;
use rustix::event::{PollFd, PollFlags, poll};
use yapp_terminal::local::{Listener, Tell, Terminal, Told};
use yapp_terminal::wire::Row;
use yapp_terminal::{State, Took, View};

pub const COLS: u16 = 80;
pub const ROWS: u16 = 24;

/// Waits until `true`, or says what didn't come.
pub fn until(what: &str, is: impl FnMut() -> bool) {
    until_for(what, Duration::from_secs(20), is);
}

/// The same, with more patience.
pub fn until_for(what: &str, patience: Duration, mut is: impl FnMut() -> bool) {
    let give_up = Instant::now() + patience;
    while !is() {
        assert!(Instant::now() < give_up, "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

struct Dim(u16, u16);
impl Dimensions for Dim {
    fn total_lines(&self) -> usize {
        self.1.into()
    }
    fn screen_lines(&self) -> usize {
        self.1.into()
    }
    fn columns(&self) -> usize {
        self.0.into()
    }
}

/// What the window shows and received.
struct Shown {
    term: Term<VoidListener>,
    parser: Processor,
    /// Everything it was sent, unless told not to look.
    bytes: Vec<u8>,
    count: usize,
    ended: bool,
}

/// The person's terminal window, with something running in it.
pub struct Window {
    pty: Pty,
    shown: Arc<Mutex<Shown>>,
}

impl Window {
    /// Opens it with `sh -c script`; `$YAPP_TERM_BIN` is `yapp-term`.
    pub fn open(home: &Home, script: &str) -> Window {
        Window::open_quietly(home, script, true)
    }

    /// `look`: keep what it shows. Without, only count it.
    pub fn open_quietly(home: &Home, script: &str, look: bool) -> Window {
        let mut args: Vec<String> = vec!["-i".into()];
        args.extend(home.env());
        args.extend(["/bin/sh".into(), "-c".into(), script.into()]);
        let options = Options {
            shell: Some(tty::Shell::new("/usr/bin/env".into(), args)),
            working_directory: Some(home.path().to_owned()),
            ..Options::default()
        };
        let pty = tty::new(&options, window_size(COLS, ROWS), 0).unwrap();
        let shown = Arc::new(Mutex::new(Shown {
            term: Term::new(Config::default(), &Dim(COLS, ROWS), VoidListener),
            parser: Processor::new(),
            bytes: Vec::new(),
            count: 0,
            ended: false,
        }));
        let (s, from) = (shown.clone(), pty.file().try_clone().unwrap());
        std::thread::spawn(move || {
            let mut buf = vec![0; 65_536];
            loop {
                let _ = poll(&mut [PollFd::new(&from, PollFlags::IN)], None);
                match rustix::io::read(&from, &mut buf[..]) {
                    Ok(n @ 1..) => {
                        let mut s = s.lock().unwrap();
                        let s = &mut *s;
                        s.count += n;
                        if look {
                            s.bytes.extend(&buf[..n]);
                            s.parser.advance(&mut s.term, &buf[..n]);
                        }
                    }
                    Err(rustix::io::Errno::AGAIN | rustix::io::Errno::INTR) => {}
                    _ => break,
                }
            }
            s.lock().unwrap().ended = true;
        });
        Window { pty, shown }
    }

    /// The person types.
    pub fn types(&self, keys: &[u8]) {
        let mut rest = keys;
        while !rest.is_empty() {
            match rustix::io::write(self.pty.file(), rest) {
                Ok(n) => rest = &rest[n..],
                Err(rustix::io::Errno::AGAIN) => {
                    let _ = poll(&mut [PollFd::new(self.pty.file(), PollFlags::OUT)], None);
                }
                Err(e) => panic!("{e}"),
            }
        }
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        self.shown.lock().unwrap().term.resize(Dim(cols, rows));
        let size = rustix::termios::Winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        rustix::termios::tcsetwinsize(self.pty.file(), size).unwrap();
    }

    /// The rows on screen, read by another terminal than the one under test.
    pub fn rows(&self) -> Vec<String> {
        let shown = self.shown.lock().unwrap();
        let grid = shown.term.grid();
        (0..grid.screen_lines())
            .map(|l| {
                let row = &grid[Line(l as i32)];
                let text: String = (0..grid.columns())
                    .map(|c| &row[Column(c)])
                    .filter(|c| !c.flags.contains(Flags::WIDE_CHAR_SPACER))
                    .map(|c| c.c)
                    .collect();
                text.trim_end().to_owned()
            })
            .collect()
    }

    pub fn shows(&self, text: &str) -> bool {
        self.rows().iter().any(|r| r.contains(text))
    }

    pub fn wait_for(&self, text: &str) {
        let give_up = Instant::now() + Duration::from_secs(20);
        while !self.shows(text) {
            assert!(
                Instant::now() < give_up,
                "{text:?} never showed: {:#?}",
                self.rows()
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Everything it was sent.
    pub fn bytes(&self) -> Vec<u8> {
        self.shown.lock().unwrap().bytes.clone()
    }

    /// The person types `command`; waits until the window was sent all that it prints.
    pub fn runs(&self, command: &str) {
        let before = self.count();
        self.types(format!("{command}; echo DO''NE\r").as_bytes());
        until("the command is done", || {
            self.bytes()[before..].windows(4).any(|w| w == b"DONE")
        });
    }

    /// How much it was sent.
    pub fn count(&self) -> usize {
        self.shown.lock().unwrap().count
    }

    pub fn ended(&self) -> bool {
        self.shown.lock().unwrap().ended
    }

    /// The process that runs in it.
    pub fn pid(&self) -> u32 {
        self.pty.child().id()
    }
}

fn window_size(cols: u16, rows: u16) -> WindowSize {
    WindowSize {
        num_lines: rows,
        num_cols: cols,
        cell_width: 8,
        cell_height: 16,
    }
}

/// An empty home folder, with YAPP's data folder in it.
pub struct Home(tempfile::TempDir);

impl Home {
    pub fn new() -> Home {
        let dir = tempfile::Builder::new()
            .prefix("yt")
            .tempdir_in("/tmp")
            .unwrap();
        std::fs::create_dir_all(dir.path().join("data")).unwrap();
        std::fs::create_dir_all(dir.path().join("tmp")).unwrap();
        Home(dir)
    }

    pub fn path(&self) -> &Path {
        self.0.path()
    }

    pub fn data(&self) -> PathBuf {
        self.path().join("data")
    }

    fn env(&self) -> Vec<String> {
        let home = self.path().display();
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

    /// Every file in it, read.
    pub fn files(&self) -> Vec<(PathBuf, Vec<u8>)> {
        fn walk(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let kind = entry.file_type().unwrap();
                if kind.is_dir() {
                    walk(&entry.path(), out);
                } else if kind.is_file() {
                    out.push((entry.path(), std::fs::read(entry.path()).unwrap()));
                }
            }
        }
        let mut out = Vec::new();
        walk(self.path(), &mut out);
        out
    }
}

/// Whether it's a fresh one, and its bytes.
pub type Packet = (bool, Vec<u8>);

/// The app, with one viewer who watches from the first update on.
pub struct App {
    pub terminal: Terminal,
    pub view: Arc<Mutex<View>>,
    /// Every packet so far.
    pub packets: Arc<Mutex<Vec<Packet>>>,
    /// How many it has read. The next one waits for `view`: whoever locks that plays an app
    /// that is slow to read.
    read: Arc<AtomicUsize>,
    over: Arc<Mutex<bool>>,
}

impl App {
    /// Takes the next terminal and welcomes it.
    pub fn welcome(listener: &Listener) -> App {
        let terminal = listener.accept().unwrap();
        terminal.tell(Tell::Welcome).unwrap();
        let app = App {
            view: Arc::default(),
            packets: Arc::default(),
            read: Arc::default(),
            over: Arc::default(),
            terminal,
        };
        let from = app.terminal.handle().unwrap();
        let (view, packets, over) = (app.view.clone(), app.packets.clone(), app.over.clone());
        let read = app.read.clone();
        std::thread::spawn(move || {
            while let Ok(Some(told)) = from.next() {
                read.fetch_add(1, Ordering::SeqCst);
                let (fresh, packet) = match told {
                    Told::Update(p) => (false, p),
                    Told::Fresh(p) => (true, p),
                };
                if !fresh {
                    let took = view.lock().unwrap().take(&packet);
                    assert!(matches!(took, Took::Current | Took::Waiting), "{took:?}");
                }
                packets.lock().unwrap().push((fresh, packet));
            }
            *over.lock().unwrap() = true;
        });
        app
    }

    pub fn tell(&self, tell: Tell) {
        self.terminal.tell(tell).unwrap();
    }

    /// While `during` runs, the app reads one packet, which `first` brings about, and leaves
    /// the rest on their way.
    pub fn slow(&self, first: impl FnOnce(), during: impl FnOnce()) {
        let _waits = self.view.lock().unwrap();
        let before = self.read.load(Ordering::SeqCst);
        first();
        until("the app reads one more", || {
            self.read.load(Ordering::SeqCst) > before
        });
        during();
    }

    pub fn rows(&self) -> Vec<String> {
        let view = self.view.lock().unwrap();
        view.screen()
            .iter()
            .map(|r: &Row| r.text().trim_end().to_owned())
            .collect()
    }

    pub fn wait_for(&self, text: &str) {
        until(&format!("a viewer never saw {text:?}"), || {
            self.rows().iter().any(|r| r.contains(text))
        });
    }

    /// Everything `yapp-term` sent since packet `from`, for everyone and for late viewers.
    pub fn received(&self, from: usize) -> String {
        let packets = self.packets.lock().unwrap();
        let bytes: Vec<u8> = packets[from..].iter().flat_map(|p| p.1.clone()).collect();
        String::from_utf8(bytes).unwrap()
    }

    /// Someone comes late. Waits until they have the screen.
    pub fn late(&self) {
        let told = self.told();
        self.tell(Tell::Fresh);
        until("a late viewer has the screen", || {
            self.packets.lock().unwrap()[told..].iter().any(|p| p.0)
        });
    }

    /// Waits until a pause or a stop told after packet `from` was said twice: by the app's
    /// end of the channel at once, and by `yapp-term` when it gets there. Then nothing more
    /// is on its way.
    pub fn hushed(&self, from: usize, state: State) {
        let word = match state {
            State::Paused => r#""paused""#,
            State::Ended => r#""ended""#,
            State::Live => panic!("nothing was hushed"),
        };
        until("both said so", || {
            self.received(from).matches(word).count() == 2
        });
        assert_eq!(self.view.lock().unwrap().state(), state);
        assert_eq!(self.rows().concat(), "", "{state:?}");
    }

    pub fn told(&self) -> usize {
        self.packets.lock().unwrap().len()
    }

    /// The terminal is gone.
    pub fn is_over(&self) -> bool {
        *self.over.lock().unwrap()
    }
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
