//! The helper: `yapp-term [--app SOCKET] [--record FILE] [--stats FILE] [--no-grid]
//! [-- COMMAND...]`, and `yapp-term take`, which the shells' integration runs.
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alacritty_terminal::event::WindowSize;
use alacritty_terminal::tty::{self, Options, Shell};
use rustix::termios;
use yapp_term_spike::check;
use yapp_term_spike::grid::{Grid, Size};
use yapp_term_spike::outer::{read, write};
use yapp_term_spike::wire::{Msg, encode};

/// What Ctrl+Y becomes for a shell with the integration, while a suggestion waits.
const FETCH: &[u8] = b"\x1b[5731~";
const CTRL_Y: u8 = 0x19;
/// How long Enter is dropped after a suggestion was fetched.
const LOOK: Duration = Duration::from_millis(500);
const PACE: Duration = Duration::from_millis(50);
/// Wait this long after a change, so a screen isn't sent half drawn.
const SETTLE: Duration = Duration::from_millis(3);
const BYTES_A_SECOND: f64 = 64_000.0;

/// Keys read from the sharer's own keyboard: the only thing that goes to the pty.
struct LocalKeys<'a>(&'a [u8]);

/// The pty's input. Nothing else in the helper holds it.
struct PtyInput {
    pty: File,
    record: Option<File>,
}

impl PtyInput {
    fn forward(&mut self, keys: LocalKeys<'_>) {
        if let Some(r) = &mut self.record {
            let _ = r.write_all(keys.0);
        }
        write(&self.pty, keys.0);
    }
}

#[derive(Default)]
struct Suggestions {
    waiting: Mutex<Option<String>>,
    /// Ctrl+Y was pressed at a prompt at this moment.
    asked: Mutex<Option<Instant>>,
    /// Enter is dropped until then, so a suggestion can't be run before it was seen.
    unseen: Mutex<Option<Instant>>,
    at_prompt: AtomicBool,
}

enum ToGrid {
    Output(Vec<u8>),
    Resize(Size),
    Fresh,
}

#[derive(Default)]
struct Counts {
    raw: AtomicU64,
    sent: AtomicU64,
    packets: AtomicU64,
    updates: AtomicU64,
}

fn main() {
    let mut args = std::env::args().skip(1).peekable();
    if args.peek().map(String::as_str) == Some("take") {
        std::process::exit(take());
    }
    let (mut app, mut record, mut stats, mut grid) = (None, None, None, true);
    let mut command = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--app" => app = args.next(),
            "--record" => record = args.next(),
            "--stats" => stats = args.next(),
            "--no-grid" => grid = false,
            "--" => command = args.by_ref().collect(),
            _ => panic!("what is {a}?"),
        }
    }
    let started = Instant::now();
    let dir = integration_dir();
    let mut nonce = [0u8; 16];
    File::open("/dev/urandom").unwrap().read_exact(&mut nonce).unwrap();
    let nonce: String = nonce.iter().map(|b| format!("{b:02x}")).collect();
    let mark = format!("\x1b]5731;{nonce};");
    let (shell, env) = shell(&command, &dir, &nonce);

    let window = termios::tcgetwinsize(std::io::stdin()).unwrap();
    let size = Size { cols: window.ws_col.max(2) as usize, rows: window.ws_row.max(1) as usize };
    let options = Options { shell: Some(shell), env: env.into_iter().collect(), ..Options::default() };
    let to = |s: Size| WindowSize { num_lines: s.rows as u16, num_cols: s.cols as u16, cell_width: 8, cell_height: 16 };
    let pty = tty::new(&options, to(size), 0).expect("a pty");
    let master = pty.file().try_clone().unwrap();
    let before = termios::tcgetattr(std::io::stdin()).unwrap();
    let mut raw = before.clone();
    raw.make_raw();
    termios::tcsetattr(std::io::stdin(), termios::OptionalActions::Now, &raw).unwrap();

    let waiting = Arc::new(Suggestions::default());
    let counts = Arc::new(Counts::default());
    let (to_grid, from) = sync_channel::<ToGrid>(64);

    // The shell fetches here.
    let listener = UnixListener::bind(dir.join("take.sock")).unwrap();
    let w = waiting.clone();
    std::thread::spawn(move || serve_take(listener, &w));

    // Changes of the window's size.
    let (resized, m) = (to_grid.clone(), pty.file().try_clone().unwrap());
    let mut winch = signal_hook::iterator::Signals::new([signal_hook::consts::SIGWINCH]).unwrap();
    std::thread::spawn(move || {
        for _ in winch.forever() {
            let Ok(ws) = termios::tcgetwinsize(std::io::stdin()) else { return };
            let _ = termios::tcsetwinsize(&m, ws);
            let _ = resized.send(ToGrid::Resize(Size { cols: ws.ws_col.max(2) as usize, rows: ws.ws_row.max(1) as usize }));
        }
    });

    // The sharer's keyboard.
    let mut input = PtyInput { pty: pty.file().try_clone().unwrap(), record: record.map(|p| File::create(p).unwrap()) };
    let w = waiting.clone();
    std::thread::spawn(move || {
        let mut buf = [0; 4096];
        while let Ok(n @ 1..) = std::io::stdin().read(&mut buf) {
            keyboard(&buf[..n], &w, &mut input);
        }
    });

    // The app, over its socket.
    let socket = app.map(|p| UnixStream::connect(p).expect("the app's socket"));
    if let Some(s) = &socket {
        let (s, w, g) = (s.try_clone().unwrap(), waiting.clone(), to_grid.clone());
        std::thread::spawn(move || from_app(s, &w, &g));
    }
    let c = counts.clone();
    let sharing = std::thread::spawn(move || {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| share(from, size, socket, &c)));
        if r.is_err() {
            eprintln!("\r\nyapp-term: sharing stopped; your shell goes on\r");
        }
    });

    // The program's output: passed on first, then given to the grid.
    let mut buf = vec![0; 65536];
    let mut seen = Vec::new();
    let mut out = std::io::stdout().lock();
    while let Some(n) = read(&master, &mut buf) {
        out.write_all(&buf[..n]).and_then(|()| out.flush()).ok();
        counts.raw.fetch_add(n as u64, Relaxed);
        marks(&buf[..n], &mark, &mut seen, &waiting);
        if grid {
            let _ = to_grid.send(ToGrid::Output(buf[..n].to_vec()));
        }
    }
    drop(to_grid);
    let _ = termios::tcsetattr(std::io::stdin(), termios::OptionalActions::Now, &before);
    std::thread::sleep(Duration::from_millis(150));
    drop(sharing);
    if let Some(p) = stats {
        let used = cpu();
        let s = serde_json::json!({
            "wall_s": started.elapsed().as_secs_f64(), "cpu_s": used.0, "rss_mb": used.1,
            "raw": counts.raw.load(Relaxed), "sent": counts.sent.load(Relaxed),
            "packets": counts.packets.load(Relaxed), "updates": counts.updates.load(Relaxed),
        });
        std::fs::write(p, s.to_string()).unwrap();
    }
    let _ = std::fs::remove_dir_all(&dir);
    std::process::exit(0);
}

/// This process's own CPU time and most memory, its children left out.
fn cpu() -> (f64, f64) {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    let s = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    (s(u.ru_utime) + s(u.ru_stime), u.ru_maxrss as f64 / 1e6)
}

fn keyboard(keys: &[u8], w: &Suggestions, input: &mut PtyInput) {
    for part in keys.split_inclusive(|b| *b == CTRL_Y) {
        let fetch = part.last() == Some(&CTRL_Y) && w.at_prompt.load(Relaxed) && w.waiting.lock().unwrap().is_some();
        let typed = if fetch { &part[..part.len() - 1] } else { part };
        let typed = &match *w.unseen.lock().unwrap() {
            Some(until) if Instant::now() < until => typed.iter().copied().filter(|b| !matches!(b, b'\r' | b'\n')).collect(),
            _ => typed.to_vec(),
        }[..];
        if typed.iter().any(|b| matches!(b, b'\r' | b'\n' | 3 | 4)) {
            w.at_prompt.store(false, Relaxed);
        }
        if !typed.is_empty() {
            input.forward(LocalKeys(typed));
        }
        if fetch {
            *w.asked.lock().unwrap() = Some(Instant::now());
            *w.unseen.lock().unwrap() = Some(Instant::now() + LOOK);
            input.forward(LocalKeys(FETCH));
        }
    }
}

/// Follow the integration's marks: `P` at a prompt, `R` running. They carry the nonce.
fn marks(new: &[u8], mark: &str, seen: &mut Vec<u8>, w: &Suggestions) {
    seen.extend_from_slice(new);
    let mark = mark.as_bytes();
    let mut from = 0;
    while let Some(at) = seen[from..].windows(mark.len()).position(|s| s == mark) {
        let end = from + at + mark.len();
        let Some(what) = seen.get(end) else {
            // Cut right before what it says: wait for the rest.
            from += at;
            seen.drain(..from);
            return;
        };
        match what {
            b'P' => w.at_prompt.store(true, Relaxed),
            b'R' => w.at_prompt.store(false, Relaxed),
            _ => {}
        }
        from = end;
    }
    let start = from.max(seen.len().saturating_sub(mark.len()));
    seen.drain(..start);
}

fn serve_take(listener: UnixListener, w: &Suggestions) {
    for stream in listener.incoming().flatten() {
        let asked = w.asked.lock().unwrap().take().is_some_and(|t| t.elapsed() < Duration::from_secs(2));
        if asked && let Some(text) = w.waiting.lock().unwrap().take() {
            let _ = (&stream).write_all(text.as_bytes());
        }
    }
}

fn take() -> i32 {
    let Some(path) = std::env::var_os("YAPP_TERM_TAKE") else { return 1 };
    let Ok(mut s) = UnixStream::connect(path) else { return 1 };
    let mut text = Vec::new();
    let _ = s.read_to_end(&mut text);
    let _ = std::io::stdout().write_all(&text);
    i32::from(text.is_empty())
}

/// What the app says: `{"fresh":true}`, `{"suggest":"text"}`. `"unchecked"` skips the
/// check, for the tests that show what the shell alone does with bad text.
fn from_app(s: UnixStream, w: &Suggestions, grid: &SyncSender<ToGrid>) {
    use std::io::BufRead;
    for line in std::io::BufReader::new(s).lines().map_while(Result::ok) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
        if v["fresh"] == true {
            let _ = grid.send(ToGrid::Fresh);
        }
        if let Some(t) = v["suggest"].as_str() {
            if check::check(t).is_ok() {
                *w.waiting.lock().unwrap() = Some(t.to_owned());
            }
        }
        if let Some(t) = v["unchecked"].as_str() {
            *w.waiting.lock().unwrap() = Some(t.to_owned());
        }
    }
}

fn share(from: Receiver<ToGrid>, size: Size, mut app: Option<UnixStream>, counts: &Counts) {
    let mut grid = Grid::new(size);
    let mut last = Instant::now() - PACE;
    let mut dirty: Option<Instant> = None;
    let (mut credit, mut credited) = (BYTES_A_SECOND, Instant::now());
    let mut send = |msg: &Msg, credit: &mut f64| {
        counts.updates.fetch_add(1, Relaxed);
        for packet in encode(msg) {
            *credit -= packet.len() as f64;
            counts.sent.fetch_add(packet.len() as u64, Relaxed);
            counts.packets.fetch_add(1, Relaxed);
            if let Some(s) = &mut app {
                let _ = s.write_all(&(packet.len() as u32).to_be_bytes()).and_then(|()| s.write_all(&packet));
            }
        }
    };
    loop {
        let due = dirty.map(|d| {
            let owed = (-credit / BYTES_A_SECOND).max(0.0);
            (d + SETTLE).max(last + PACE).max(credited + Duration::from_secs_f64(owed))
        });
        let got = match due {
            Some(due) => from.recv_timeout(due.saturating_duration_since(Instant::now())),
            None => from.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match got {
            Ok(ToGrid::Output(bytes)) => {
                grid.feed(&bytes);
                dirty.get_or_insert_with(Instant::now);
            }
            Ok(ToGrid::Resize(size)) => {
                grid.resize(size);
                dirty.get_or_insert_with(Instant::now);
            }
            Ok(ToGrid::Fresh) => send(&grid.whole(), &mut credit),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                if let Some(msg) = grid.update() {
                    send(&msg, &mut credit);
                }
                send(&Msg::Ended, &mut credit);
                return;
            }
        }
        if due.is_some_and(|d| Instant::now() >= d) {
            let now = Instant::now();
            credit = (credit + (now - credited).as_secs_f64() * BYTES_A_SECOND).min(BYTES_A_SECOND);
            credited = now;
            if let Some(msg) = grid.update() {
                send(&msg, &mut credit);
                last = now;
            }
            dirty = None;
        }
    }
}

fn integration_dir() -> PathBuf {
    let dir = PathBuf::from(format!("/tmp/yapp-term-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

fn put(path: PathBuf, text: &str) {
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path).unwrap();
    f.write_all(text.as_bytes()).unwrap();
}

/// The command to run, with the integration if it's a shell we know.
fn shell(command: &[String], dir: &Path, nonce: &str) -> (Shell, Vec<(String, String)>) {
    let program = command.first().cloned().unwrap_or_else(|| std::env::var("SHELL").unwrap_or("/bin/sh".into()));
    let mut args: Vec<String> = command.iter().skip(1).cloned().collect();
    let mut env = vec![
        ("YAPP_TERM_TAKE".into(), dir.join("take.sock").display().to_string()),
        ("YAPP_TERM_BIN".into(), std::env::current_exe().unwrap().display().to_string()),
    ];
    match program.rsplit('/').next() {
        Some("zsh") => {
            for f in [".zshenv", ".zprofile", ".zshrc", ".zlogin"] {
                let own = if f == ".zshrc" { ZSH.replace("@NONCE@", nonce) } else { String::new() };
                put(dir.join(f), &format!("ZDOTDIR=$YAPP_ZDOTDIR\n[[ -f $ZDOTDIR/{f} ]] && source $ZDOTDIR/{f}\nYAPP_ZDOTDIR=$ZDOTDIR\n[[ {f} == .zshrc && ! -o login || {f} == .zlogin ]] || ZDOTDIR={}\n{own}", dir.display()));
            }
            let own = std::env::var("ZDOTDIR").or_else(|_| std::env::var("HOME")).unwrap_or_default();
            env.push(("YAPP_ZDOTDIR".into(), own));
            env.push(("ZDOTDIR".into(), dir.display().to_string()));
        }
        Some("bash") => {
            put(dir.join("bashrc"), &BASH.replace("@NONCE@", nonce));
            args.splice(0..0, ["--rcfile".into(), dir.join("bashrc").display().to_string()]);
        }
        _ => {}
    }
    (Shell::new(program, args), env)
}

const ZSH: &str = r#"
_yapp_take() {
  emulate -L zsh
  if [[ -n $BUFFER ]]; then zle -M "Clear the line first, then press Ctrl+Y again."; return; fi
  local text
  text=$("$YAPP_TERM_BIN" take) || return 0
  BUFFER=$text
  CURSOR=$#BUFFER
}
zle -N _yapp_take
for _yapp_map in emacs viins vicmd; do bindkey -M $_yapp_map '\e[5731~' _yapp_take; done
unset _yapp_map
_yapp_at_prompt() { print -n '\e]5731;@NONCE@;P\a' }
_yapp_running() { print -n '\e]5731;@NONCE@;R\a' }
autoload -Uz add-zsh-hook add-zle-hook-widget
add-zle-hook-widget line-init _yapp_at_prompt
add-zsh-hook preexec _yapp_running
"#;

/// `READLINE_LINE` can be set from bash 4 on; an older one gets no integration, so the
/// helper never sees a prompt and the card offers Copy.
const BASH: &str = r#"
[[ -f ~/.bashrc ]] && source ~/.bashrc
if (( BASH_VERSINFO[0] >= 4 )) || [[ -n $YAPP_TRY_OLD_BASH ]]; then
  _yapp_take() {
    [[ -n $READLINE_LINE ]] && return
    local text
    text=$("$YAPP_TERM_BIN" take) || return 0
    READLINE_LINE=$text
    READLINE_POINT=${#READLINE_LINE}
  }
  bind -x '"\e[5731~": _yapp_take'
  PS1="$PS1\[\e]5731;@NONCE@;P\a\]"
fi
"#;
