//! `yapp-panel play`: a web game in its maker's own browser, without a server
//! (docs/plans/2026-12-25-networked-games.md, section 9.5). Each tab is another player at one
//! [`table`], with the `yapp` that YAPP puts into a game's page, the same limits and the same
//! rules for what the page may load. The program under `[game]` in the folder's note is there too.
//!
//! - **It's for trying, not a wall.** The game runs in the maker's browser as any page does, with
//!   what the browser lets a page do. The rules are the same so that what works here works in YAPP.
//! - **It listens on this computer alone,** and answers no other page's requests ([`http`]). The
//!   page with the buttons has an address of its own, so the game can't press them.
//! - **What the game wrote is in quotes,** short and on one line, where it stands beside our words:
//!   the maker gives those to an AI.
//! - **Nothing is kept,** and what the players say is never shown: only what's [`wrong`].

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::future::pending;
use std::hash::{Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::Result;
use futures_util::{SinkExt as _, StreamExt as _};
use serde::{Deserialize, Serialize};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, mpsc};
use tokio::time::{Instant, sleep, sleep_until};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as Frame;
use yapp_bot::games::Happens;
use yapp_domain::{GameLabel, GameScore};
use yapp_web_game::link::talk::{Allowance, Door, Heard, Posted, Said, Who};
use yapp_web_game::package::{Package, pack};
use yapp_web_game::page::{RULES, START, kind_of, without_gz};

use self::http::{Answer, Request};
use self::table::{Goes, Tab, Table};
use self::wrong::Wrong;
use crate::process::Interrupts;
use crate::program::Stop;
use crate::{Output, game, terminal_safe};

mod http;
mod program;
mod table;
#[cfg(test)]
mod tests;
mod wrong;

/// What's ours, under a name that no file of a game can have.
const OURS: &str = "/.yapp/";
/// `yapp`, as YAPP puts it into a page, and what stands for YAPP's window before it.
const SCRIPT: &str = concat!(
    include_str!("door.js"),
    include_str!("../../../game-window/src/yapp.js")
);
const DESK: &str = include_str!("desk.html");
const HTML: &str = "text/html; charset=utf-8";

/// What a game's page may load: the same as in YAPP (`POLICY` in apps/game-window/src/page.rs),
/// and the line to the table.
const POLICY: &str = "default-src 'none'; \
    script-src 'self' blob: 'unsafe-inline' 'unsafe-eval' 'wasm-unsafe-eval'; \
    style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; \
    font-src 'self' data:; media-src 'self' data: blob:; \
    connect-src 'self' data: blob:; worker-src 'self' blob:; \
    frame-src 'none'; object-src 'none'; form-action 'none'; base-uri 'none'; \
    webrtc 'block'; sandbox allow-scripts allow-same-origin";
const DESK_POLICY: &str = "default-src 'none'; script-src 'unsafe-inline'; \
    style-src 'unsafe-inline'; connect-src 'self'";

/// A page of ours that goes on to the game's. What a browser opens from the page with the buttons
/// comes from another address, which the game's refuses; from here on it's the game's own.
const OPENS: &str = "<!doctype html><script>location.replace(\"/index.html\")</script>";

/// How many problems are kept: the newest.
const MOST_WRONG: usize = 50;
/// And of the program's, which says much the same each time it ends.
const MOST_OF_PROGRAM: usize = 10;
/// How many of them, and how many bytes, the game may bring up in a second.
const GAME_TELLS: (f64, f64) = (5.0, 16.0 * 1024.0);
/// What may wait for one tab, in bytes, as in YAPP. After that its line is a new one.
const MOST_WAITS: usize = 512 * 1024;
/// What each one takes besides its text, about.
const EACH: usize = 64;
/// Connections at once at each address.
const MOST_LINES: usize = 100;
/// The slowest line there is, each way together, in milliseconds.
const SLOWEST: u64 = 1000;

/// Serve the game in `folder` until it's interrupted.
pub async fn run(folder: &Path) -> Result<ExitCode> {
    let out: Output = Arc::new(|line| println!("{}", terminal_safe(&line)));
    let folder = std::path::absolute(folder)?;
    let listeners = listen(&folder).await?;
    let ports = listeners.ports()?;
    let stand = Stand::new(folder, ports, Arc::clone(&out));
    // What's wrong with it is said at once.
    let _ = stand.pack();
    out(format!(
        "{} is at http://127.0.0.1:{}\nOpen that in your browser. Each tab you open from there \
         is another player. Press Ctrl-C to stop.",
        stand.name, ports.desk
    ));
    let mut interrupts = Interrupts::new()?;
    let stop = Stop::default();
    let going = serve(Arc::clone(&stand), listeners, &stop, game::Times::default());
    stop.or(going, async || interrupts.next().await).await;
    Ok(ExitCode::SUCCESS)
}

/// Two addresses on this computer alone.
struct Two<T> {
    /// The page with the buttons.
    desk: T,
    /// The game, as its players open it.
    game: T,
}

type Ports = Two<u16>;

impl Clone for Ports {
    fn clone(&self) -> Ports {
        *self
    }
}

impl Copy for Ports {}

impl Two<TcpListener> {
    fn ports(&self) -> Result<Ports> {
        Ok(Two {
            desk: self.desk.local_addr()?.port(),
            game: self.game.local_addr()?.port(),
        })
    }
}

/// Which of the two was asked.
#[derive(Clone, Copy, PartialEq, Eq)]
enum At {
    Desk,
    Game,
}

/// Each folder has addresses of its own, and the same ones the next time if they're free: a
/// browser keeps a game's saves by them.
async fn listen(folder: &Path) -> Result<Two<TcpListener>> {
    let mut hash = DefaultHasher::new();
    folder.hash(&mut hash);
    let its = 20_000 + 2 * (hash.finish() % 5_000) as u16;
    let on = async |port| match TcpListener::bind(("127.0.0.1", port)).await {
        Ok(listener) => Ok(listener),
        Err(_) => TcpListener::bind(("127.0.0.1", 0)).await,
    };
    Ok(Two {
        desk: on(its).await?,
        game: on(its + 1).await?,
    })
}

async fn serve(stand: Arc<Stand>, listeners: Two<TcpListener>, stop: &Stop, times: game::Times) {
    let program = stand.keep_program(stop, times);
    let Two { desk, game } = &listeners;
    tokio::join!(
        program,
        answers(&stand, desk, At::Desk),
        answers(&stand, game, At::Game)
    );
}

async fn answers(stand: &Arc<Stand>, listener: &TcpListener, at: At) {
    let lines = Arc::new(Semaphore::new(MOST_LINES));
    loop {
        // It's never closed.
        let Ok(line) = Arc::clone(&lines).acquire_owned().await else {
            return;
        };
        match listener.accept().await {
            Ok((stream, _)) => {
                let answers = Arc::clone(stand).answer(stream, at);
                tokio::spawn(async move {
                    answers.await;
                    drop(line);
                });
            }
            // Too many files are open, say: a moment later there's room again.
            Err(_) => sleep(Duration::from_millis(100)).await,
        }
    }
}

/// All there is: the game, its table, and who is at it.
struct Stand {
    folder: PathBuf,
    name: GameLabel,
    ports: Ports,
    /// Where a player is opened. Only the page with the buttons knows it.
    opens: String,
    out: Output,
    held: Mutex<Held>,
}

struct Held {
    /// As it was when somebody last opened its page.
    game: Option<Arc<Package>>,
    table: Table,
    next_tab: Tab,
    tabs: HashMap<Tab, Hears>,
    /// Its program's input, if it runs.
    program: Option<mpsc::Sender<Happens>>,
    has_program: bool,
    slow: u64,
    lose: bool,
    /// What's wrong with the page as it was opened last, and with the program.
    wrong: Vec<String>,
    program_wrong: Vec<String>,
    /// How much more the game may bring up.
    may_tell: Allowance,
}

/// What one tab is to hear.
struct Hears {
    /// `None`: too much waited, and its line is a new one from here.
    to: mpsc::UnboundedSender<Option<Heard>>,
    waits: usize,
    /// It hears nothing more until it's there anew.
    over: bool,
}

/// What the page with the buttons shows.
#[derive(Serialize)]
struct Now<'a> {
    game: &'a str,
    people: Vec<Plays<'a>>,
    /// `None`: it has none.
    program: Option<&'static str>,
    slow: u64,
    lose: bool,
    /// Where a player is opened.
    opens: String,
    wrong: Vec<&'a String>,
}

#[derive(Serialize)]
struct Plays<'a> {
    tab: Tab,
    name: &'a str,
    seat: u8,
    leads: bool,
    score: &'a str,
}

/// What its buttons do.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Does {
    Slow(u64),
    Lose(bool),
    Drop(Tab),
}

impl Stand {
    fn new(folder: PathBuf, ports: Ports, out: Output) -> Arc<Stand> {
        let name = name_in(&folder);
        let held = Held {
            game: None,
            table: Table::new(name.clone()),
            next_tab: 0,
            tabs: HashMap::new(),
            program: None,
            has_program: false,
            slow: 0,
            lose: false,
            wrong: Vec::new(),
            program_wrong: Vec::new(),
            may_tell: Allowance::of(Duration::from_secs(2), GAME_TELLS),
        };
        Arc::new(Stand {
            folder,
            name,
            ports,
            opens: format!("{OURS}player/{}", uuid::Uuid::new_v4()),
            out,
            held: Mutex::new(held),
        })
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Say what's wrong with the page to whoever makes the game, once.
    fn tell(&self, wrong: String) {
        if keep(&mut self.held().wrong, &wrong, MOST_WRONG) {
            (self.out)(wrong);
        }
    }

    /// As [`Self::tell`], for what the game itself brings up: only so much of it.
    fn tell_for_game(&self, wrong: String) {
        let now = std::time::Instant::now();
        if self.held().may_tell.take(wrong.len(), now) {
            self.tell(wrong);
        }
    }

    /// The same of the program.
    fn tell_of_program(&self, wrong: String) {
        // The terminal's line begins with the time.
        let (time, rest) = wrong.split_once(' ').unwrap_or_default();
        let timed = time.len() == 5 && time.as_bytes()[2] == b':';
        self.keep_of_program(if timed { rest } else { &wrong });
        (self.out)(wrong);
    }

    /// Whether it's new.
    fn keep_of_program(&self, wrong: &str) -> bool {
        keep(&mut self.held().program_wrong, wrong, MOST_OF_PROGRAM)
    }

    /// Read the game as it is now, or say why it's none. What was wrong with it before is over.
    fn pack(&self) -> Result<Arc<Package>, String> {
        self.held().wrong.clear();
        let packed = pack(&self.folder, &RULES);
        let game = packed.and_then(|packed| Package::read(packed.bytes, &RULES));
        let game = game.map(Arc::new).map_err(|e| {
            let why = wrong::not_a_game(&e, &self.folder);
            self.tell(why.clone());
            why
        });
        self.held().game = game.as_ref().ok().cloned();
        game
    }

    async fn answer(self: Arc<Self>, mut stream: TcpStream, at: At) {
        let Some(asked) = Request::read(&mut stream).await else {
            return;
        };
        let port = match at {
            At::Desk => self.ports.desk,
            At::Game => self.ports.game,
        };
        let opens = at == At::Game && asked.path == self.opens && asked.names_us(port).is_some();
        let answer = if opens && !asked.posts {
            let mut opens = Answer::new("200 OK", HTML, OPENS);
            opens.policy = "default-src 'none'; script-src 'unsafe-inline'".to_owned();
            opens
        } else if !asked.is_ours(port) {
            Answer::new("403 Forbidden", "text/plain", "Not for another page.")
        } else {
            match (at, asked.path.strip_prefix(OURS), asked.posts) {
                (At::Desk, Some("now"), false) => {
                    Answer::new("200 OK", "application/json", self.now())
                }
                (At::Desk, Some("do"), true) => self.does(&asked.body),
                (At::Desk, None, false) if asked.path == "/" => {
                    let mut desk = Answer::new("200 OK", HTML, DESK);
                    desk.policy = DESK_POLICY.to_owned();
                    desk
                }
                (At::Game, Some("line"), false) => {
                    if let Some(line) = asked.line(stream).await {
                        self.plays(line).await;
                    }
                    return;
                }
                (At::Game, Some("page.js"), false) => {
                    Answer::new("200 OK", "text/javascript; charset=utf-8", SCRIPT)
                }
                (At::Game, None, false) => self.file(asked.path.trim_start_matches('/')),
                _ => not_here(),
            }
        };
        // A tab that was closed meanwhile doesn't want it any more.
        let _ = answer.write(&mut stream).await;
    }

    /// A file of the game, as its page gets it in YAPP.
    fn file(&self, name: &str) -> Answer {
        let game = match name {
            START => match self.pack() {
                Ok(game) => Some(game),
                Err(why) => {
                    return Answer::new("404 Not Found", "text/plain; charset=utf-8", why);
                }
            },
            _ => self.held().game.clone(),
        };
        let Some(game) = game else {
            return not_here();
        };
        let Some((file, kind)) = game.file(name).zip(kind_of(name)) else {
            // Browsers ask for it by themselves.
            if name != "favicon.ico" {
                self.tell_for_game(wrong::no_file(name, &self.folder));
            }
            return not_here();
        };
        let mut answer = match kind {
            HTML => Answer::new("200 OK", kind, with_ours(file)),
            _ => Answer::new("200 OK", kind, file),
        };
        // Some browsers don't count a WebSocket to the page's own address as `'self'`.
        let port = self.ports.game;
        let line = format!("connect-src 'self' ws://127.0.0.1:{port} ws://localhost:{port}");
        answer.policy = POLICY.replace("connect-src 'self'", &line);
        answer.connections = Some(format!(
            "(response-origin \"ws://127.0.0.1:{port}/*\" \"ws://localhost:{port}/*\");webrtc=block"
        ));
        // The server unpacks those as the game is added. Here the browser does.
        answer.packed = without_gz(name).is_some();
        answer
    }

    fn now(&self) -> String {
        let held = self.held();
        let people = held.table.people().iter().enumerate();
        let now = Now {
            game: self.name.as_str(),
            people: people
                .map(|(i, one)| Plays {
                    tab: one.tab,
                    name: one.name(),
                    seat: one.seat(),
                    leads: i == 0,
                    score: held.table.score_of(one.tab),
                })
                .collect(),
            program: held.has_program.then(|| match held.program {
                Some(_) => "runs",
                None => "stopped",
            }),
            slow: held.slow,
            lose: held.lose,
            opens: format!("http://127.0.0.1:{}{}", self.ports.game, self.opens),
            wrong: held.program_wrong.iter().chain(&held.wrong).collect(),
        };
        // Only fails for what can't be JSON, and this can.
        serde_json::to_string(&now).unwrap_or_default()
    }

    fn does(&self, body: &[u8]) -> Answer {
        let Ok(does) = serde_json::from_slice(body) else {
            return Answer::new("400 Bad Request", "text/plain", "");
        };
        let mut held = self.held();
        match does {
            Does::Slow(by) => held.slow = by.min(SLOWEST),
            Does::Lose(lose) => held.lose = lose,
            Does::Drop(tab) => {
                let goes = held.table.line_drops(tab);
                held.pass(goes);
            }
        }
        Answer::new("200 OK", "text/plain", "")
    }

    /// One tab, for as long as it's there.
    async fn plays(&self, mut line: WebSocketStream<TcpStream>) {
        let (to, mut hears) = mpsc::unbounded_channel();
        let tab = {
            let mut held = self.held();
            held.next_tab += 1;
            let tab = held.next_tab;
            let hears = Hears {
                to,
                waits: 0,
                over: false,
            };
            held.tabs.insert(tab, hears);
            tab
        };
        let mut door = Door::of_the_window();
        // What's on its way, each until it's due: what the page said, and what it's to hear.
        let (mut said, mut heard) = (VecDeque::new(), VecDeque::new());
        let mut nows = 0u32;
        loop {
            tokio::select! {
                frame = line.next() => match frame {
                    Some(Ok(Frame::Text(text))) => {
                        if let Some(posted) = self.posted(&mut door, &text) {
                            said.push_back((self.in_a_while(), posted));
                        }
                    }
                    Some(Ok(Frame::Close(_)) | Err(_)) | None => break,
                    Some(Ok(_)) => {}
                },
                Some(one) = hears.recv() => match one {
                    Some(one) => {
                        if let Some(from) = one.now_from() {
                            nows += 1;
                            if is_lost(nows) && self.held().lose {
                                self.held().heard(tab, &one);
                                continue;
                            }
                            self.only_newest(tab, &mut heard, from);
                        }
                        heard.push_back((self.in_a_while(), one));
                    }
                    // What waited is gone. The line is there anew, as after one that dropped.
                    None => {
                        heard.clear();
                        self.held().is_anew(tab);
                    }
                },
                () = due(&said) => if let Some((_, posted)) = said.pop_front() {
                    self.held().says(tab, posted);
                },
                () = due(&heard) => if let Some((_, next)) = heard.pop_front() {
                    if line.send(Frame::text(next.to_line())).await.is_err() {
                        break;
                    }
                    self.held().heard(tab, &next);
                }
            }
        }
        let mut held = self.held();
        held.tabs.remove(&tab);
        let goes = held.table.leaves(tab);
        held.pass(goes);
    }

    /// Of `now` from one only the newest counts: one that could have gone already, as the tab
    /// doesn't keep up, is let go.
    fn only_newest(&self, tab: Tab, heard: &mut VecDeque<(Instant, Heard)>, from: Who) {
        let now = Instant::now();
        let old = |(at, one): &(Instant, Heard)| *at <= now && one.now_from() == Some(from);
        if let Some((_, old)) = heard.iter().position(old).and_then(|i| heard.remove(i)) {
            self.held().heard(tab, &old);
        }
    }

    /// Half of how slow the line is: a word goes to the table, and from there.
    fn in_a_while(&self) -> Instant {
        Instant::now() + Duration::from_millis(self.held().slow) / 2
    }

    /// What a page posted, through the same door as in YAPP. What's wrong with it is told.
    fn posted(&self, door: &mut Door, text: &str) -> Option<Posted> {
        if let Some(wrong) = Wrong::read(text) {
            self.tell_for_game(wrong.words(self.ports.game));
            return None;
        }
        let before = door.counts();
        let posted = door.posted(text, std::time::Instant::now());
        if posted.is_none() {
            self.tell(wrong::refused(before, door.counts()).to_owned());
        }
        if let Some(Posted::Said(Said::Score { text })) = &posted {
            let text = text.text();
            if !text.is_empty() && GameScore::parse(text).is_err() {
                self.tell(wrong::NO_SCORE.to_owned());
                return None;
            }
        }
        posted
    }
}

impl Held {
    fn says(&mut self, tab: Tab, posted: Posted) {
        let (Posted::Listens | Posted::Said(_)) = posted else {
            return;
        };
        // That goes to their line in the channel, and opens none to the table.
        if let Posted::Said(Said::Score { text }) = posted {
            return self.table.goes_so(tab, text.text().trim());
        }
        // In YAPP too the page's line to the table opens with the first of these.
        let mut goes = self.table.sits(tab);
        if let Posted::Said(said) = posted {
            goes.extend(self.table.says(tab, said));
        }
        self.pass(goes);
    }

    fn pass(&mut self, goes: Vec<Goes>) {
        for one in goes {
            match one {
                Goes::To(tab, heard) => {
                    let Some(to) = self.tabs.get_mut(&tab).filter(|to| !to.over) else {
                        continue;
                    };
                    to.waits += size(&heard);
                    to.over = to.waits > MOST_WAITS;
                    let _ = to.to.send((!to.over).then_some(heard));
                }
                // One that doesn't read what it's told misses it.
                Goes::Program(happens) => {
                    if let Some(to) = &self.program {
                        let _ = to.try_send(happens);
                    }
                }
            }
        }
    }
}

impl Held {
    /// `one` doesn't wait for `tab` any more.
    fn heard(&mut self, tab: Tab, one: &Heard) {
        if let Some(to) = self.tabs.get_mut(&tab) {
            to.waits = to.waits.saturating_sub(size(one));
        }
    }

    /// Too much waited for `tab`: it begins anew.
    fn is_anew(&mut self, tab: Tab) {
        if let Some(to) = self.tabs.get_mut(&tab) {
            (to.waits, to.over) = (0, false);
        }
        let goes = self.table.line_drops(tab);
        self.pass(goes);
    }
}

/// What `heard` counts for while it waits.
fn size(heard: &Heard) -> usize {
    heard.to_line().len() + EACH
}

/// One in five of `now`, if some are to be lost.
fn is_lost(nth: u32) -> bool {
    nth.is_multiple_of(5)
}

/// Keep `wrong` among the newest, unless it's there. Whether it's new.
fn keep(all: &mut Vec<String>, wrong: &str, most: usize) -> bool {
    if all.iter().any(|one| one == wrong) {
        return false;
    }
    if all.len() == most {
        all.remove(0);
    }
    all.push(wrong.to_owned());
    true
}

/// When the first of them is due. Never, if there's none.
async fn due<T>(waits: &VecDeque<(Instant, T)>) {
    match waits.front() {
        Some((at, _)) => sleep_until(*at).await,
        None => pending().await,
    }
}

fn not_here() -> Answer {
    Answer::new("404 Not Found", "text/plain", "")
}

/// `page` with our script before its own. After its doctype: a page without one in front is
/// drawn by other rules.
fn with_ours(page: &[u8]) -> Vec<u8> {
    let start = &page[..page.len().min(1024)];
    let mark = b"<!doctype";
    let mut parts = start.windows(mark.len());
    let doctype = parts.position(|part| part.eq_ignore_ascii_case(mark));
    let end = doctype.and_then(|at| Some(at + start[at..].iter().position(|&b| b == b'>')? + 1));
    let (before, after) = page.split_at(end.unwrap_or(0));
    let ours = format!("<script src=\"{OURS}page.js\"></script>");
    [before, ours.as_bytes(), after].concat()
}

/// What the game is called: as its note says, or as its folder.
fn name_in(folder: &Path) -> GameLabel {
    let note = std::fs::read_to_string(folder.join("yapp-game.toml")).ok();
    let note = note.and_then(|note| note.parse::<toml::Table>().ok());
    let in_note = note.and_then(|note| Some(note.get("name")?.as_str()?.to_owned()));
    let of_folder = || Some(folder.file_name()?.to_string_lossy().into_owned());
    let named = in_note.or_else(of_folder);
    named
        .and_then(|name| GameLabel::parse(&name).ok())
        .or_else(|| GameLabel::parse("Your game").ok())
        .expect("a plain name")
}
