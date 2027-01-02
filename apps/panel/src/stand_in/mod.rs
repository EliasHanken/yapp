//! `yapp-panel play`: a web game in its maker's own browser, without a server
//! (docs/plans/2026-12-25-networked-games.md, section 9.5). Each tab is another player at one
//! [`table`], with the `yapp` that YAPP puts into a game's page, the same limits and the same
//! rules for what the page may load. The program under `[game]` in the folder's note is there too.
//!
//! - **It's for trying, not a wall.** The game runs in the maker's browser as any page does, with
//!   what the browser lets a page do. The rules are the same so that what works here works in YAPP.
//! - **It listens on this computer alone,** and answers no other page's requests ([`http`]).
//! - **Nothing is kept,** and what the players say is never shown: only what's [`wrong`].

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::future::pending;
use std::hash::{Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use futures_util::{SinkExt as _, StreamExt as _};
use serde::{Deserialize, Serialize};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, sleep, sleep_until};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as Frame;
use yapp_bot::games::{Happens, Says};
use yapp_domain::GameLabel;
use yapp_web_game::link::talk::{Door, Heard, Posted};
use yapp_web_game::package::{Package, pack};
use yapp_web_game::page::{RULES, START, kind_of, without_gz};

use self::http::{Answer, Request};
use self::table::{Goes, Tab, Table};
use self::wrong::Wrong;
use crate::folder::{FILE, Panel};
use crate::process::Interrupts;
use crate::program::{Program, Stop};
use crate::{Output, game, terminal_safe};

mod http;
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
/// Some browsers don't count a WebSocket to the page's own address as `'self'`.
const THE_LINE: &str = "connect-src 'self' ws://127.0.0.1:* ws://localhost:*";
const DESK_POLICY: &str = "default-src 'none'; script-src 'unsafe-inline'; \
    style-src 'unsafe-inline'; connect-src 'self'";

/// How many problems are kept: the newest.
const MOST_WRONG: usize = 50;
/// The slowest line there is, each way together, in milliseconds.
const SLOWEST: u64 = 1000;

/// Serve the game in `folder` until it's interrupted.
pub async fn run(folder: &Path) -> Result<ExitCode> {
    let out: Output = Arc::new(|line| println!("{}", terminal_safe(&line)));
    let folder = std::path::absolute(folder)?;
    let listener = listen(&folder).await?;
    let port = listener.local_addr()?.port();
    let stand = Stand::new(folder, port, Arc::clone(&out));
    stand.pack();
    out(format!(
        "{} is at http://127.0.0.1:{port}\nOpen that in your browser. Each tab you open from there \
         is another player. Press Ctrl-C to stop.",
        stand.name
    ));
    let mut interrupts = Interrupts::new()?;
    let stop = Stop::default();
    let going = serve(Arc::clone(&stand), listener, &stop, game::Times::default());
    stop.or(going, async || interrupts.next().await).await;
    Ok(ExitCode::SUCCESS)
}

/// On this computer alone. Each folder has an address of its own, and the same one the next time
/// if it's free: a browser keeps a game's saves by it.
async fn listen(folder: &Path) -> Result<TcpListener> {
    let mut hash = DefaultHasher::new();
    folder.hash(&mut hash);
    let its = 20_000 + (hash.finish() % 10_000) as u16;
    match TcpListener::bind(("127.0.0.1", its)).await {
        Ok(listener) => Ok(listener),
        Err(_) => Ok(TcpListener::bind(("127.0.0.1", 0)).await?),
    }
}

async fn serve(stand: Arc<Stand>, listener: TcpListener, stop: &Stop, times: game::Times) {
    let program = stand.keep_program(stop, times);
    let answers = async {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => drop(tokio::spawn(Arc::clone(&stand).answer(stream))),
                // Too many files are open, say: a moment later there's room again.
                Err(_) => sleep(Duration::from_millis(100)).await,
            }
        }
    };
    tokio::join!(program, answers);
}

/// All there is: the game, its table, and who is at it.
struct Stand {
    folder: PathBuf,
    name: GameLabel,
    port: u16,
    out: Output,
    held: Mutex<Held>,
}

struct Held {
    /// As it was when somebody last opened its page.
    game: Option<Arc<Package>>,
    table: Table,
    next_tab: Tab,
    tabs: HashMap<Tab, mpsc::UnboundedSender<Heard>>,
    /// Its program's input, if it runs.
    program: Option<mpsc::Sender<Happens>>,
    has_program: bool,
    slow: u64,
    lose: bool,
    wrong: Vec<String>,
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
    wrong: &'a [String],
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
    fn new(folder: PathBuf, port: u16, out: Output) -> Arc<Stand> {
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
        };
        Arc::new(Stand {
            folder,
            name,
            port,
            out,
            held: Mutex::new(held),
        })
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Say what's wrong to whoever makes the game, once.
    fn tell(&self, wrong: String) {
        let mut held = self.held();
        if held.wrong.contains(&wrong) {
            return;
        }
        if held.wrong.len() == MOST_WRONG {
            held.wrong.remove(0);
        }
        held.wrong.push(wrong.clone());
        drop(held);
        (self.out)(wrong);
    }

    /// Read the game as it is now. What was wrong with it before is over.
    fn pack(&self) -> Option<Arc<Package>> {
        self.held().wrong.clear();
        let packed = pack(&self.folder, &RULES);
        let game = packed.and_then(|packed| Package::read(packed.bytes, &RULES));
        let game = match game {
            Ok(game) => Some(Arc::new(game)),
            Err(e) => {
                self.tell(wrong::not_a_game(&e, &self.folder));
                None
            }
        };
        self.held().game = game.clone();
        game
    }

    async fn answer(self: Arc<Self>, mut stream: TcpStream) {
        let Some(asked) = Request::read(&mut stream).await else {
            return;
        };
        let answer = if !asked.is_ours(self.port) {
            Answer::new("403 Forbidden", "text/plain", "Not for another page.")
        } else if let Some(ours) = asked.path.strip_prefix(OURS) {
            match (ours, asked.posts) {
                ("line", false) => {
                    if let Some(line) = asked.line(stream).await {
                        self.plays(line).await;
                    }
                    return;
                }
                ("page.js", false) => {
                    Answer::new("200 OK", "text/javascript; charset=utf-8", SCRIPT)
                }
                ("now", false) => Answer::new("200 OK", "application/json", self.now()),
                ("do", true) => self.does(&asked.body),
                _ => not_here(),
            }
        } else if asked.posts {
            not_here()
        } else if asked.path == "/" {
            let mut desk = Answer::new("200 OK", HTML, DESK);
            desk.policy = DESK_POLICY.to_owned();
            desk
        } else {
            self.file(asked.path.trim_start_matches('/'))
        };
        // A tab that was closed meanwhile doesn't want it any more.
        let _ = answer.write(&mut stream).await;
    }

    /// A file of the game, as its page gets it in YAPP.
    fn file(&self, name: &str) -> Answer {
        let game = match name {
            START => self.pack(),
            _ => self.held().game.clone(),
        };
        let Some(game) = game else {
            let why = self.held().wrong.join("\n");
            return Answer::new("404 Not Found", "text/plain; charset=utf-8", why);
        };
        let Some((file, kind)) = game.file(name).zip(kind_of(name)) else {
            // Browsers ask for it by themselves.
            if name != "favicon.ico" {
                self.tell(wrong::no_file(name, &self.folder));
            }
            return not_here();
        };
        let mut answer = match kind {
            HTML => Answer::new("200 OK", kind, with_ours(file)),
            _ => Answer::new("200 OK", kind, file),
        };
        answer.policy = POLICY.replace("connect-src 'self'", THE_LINE);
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
                    score: &one.score,
                })
                .collect(),
            program: held.has_program.then(|| match held.program {
                Some(_) => "runs",
                None => "stopped",
            }),
            slow: held.slow,
            lose: held.lose,
            wrong: &held.wrong,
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
            held.tabs.insert(tab, to);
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
                Some(one) = hears.recv() => {
                    let is_now = matches!(one, Heard::Now { .. });
                    nows += u32::from(is_now);
                    if !(is_now && nows.is_multiple_of(5) && self.held().lose) {
                        heard.push_back((self.in_a_while(), one));
                    }
                }
                () = due(&said) => if let Some((_, posted)) = said.pop_front() {
                    self.held().says(tab, posted);
                },
                () = due(&heard) => {
                    let line_of = |(_, one): (_, Heard)| Frame::text(one.to_line());
                    let Some(next) = heard.pop_front().map(line_of) else { continue };
                    if line.send(next).await.is_err() {
                        break;
                    }
                }
            }
        }
        let mut held = self.held();
        held.tabs.remove(&tab);
        let goes = held.table.leaves(tab);
        held.pass(goes);
    }

    /// Half of how slow the line is: a word goes to the table, and from there.
    fn in_a_while(&self) -> Instant {
        Instant::now() + Duration::from_millis(self.held().slow) / 2
    }

    /// What a page posted, through the same door as in YAPP. What's wrong with it is told.
    fn posted(&self, door: &mut Door, text: &str) -> Option<Posted> {
        if let Some(wrong) = Wrong::read(text) {
            self.tell(wrong.words(self.port));
            return None;
        }
        let before = door.counts();
        let posted = door.posted(text, std::time::Instant::now());
        if posted.is_none() {
            self.tell(wrong::refused(before, door.counts()).to_owned());
        }
        posted
    }

    /// Keep the game's program going, if the folder has one.
    async fn keep_program(&self, stop: &Stop, times: game::Times) {
        if !self.folder.join(FILE).exists() {
            return;
        }
        let program = async {
            let Some(run) = Panel::in_folder(&self.folder)?.game else {
                return Ok(None);
            };
            let program = Program::find(run, &self.folder).await;
            let program = program.map_err(|e| anyhow!("The game: {e}"))?;
            anyhow::Ok(Some(program.stopped_by(stop)))
        };
        let program = match program.await.context("The game's program isn't there") {
            Ok(Some(program)) => program,
            Ok(None) => return,
            Err(e) => return self.tell(format!("{e:#}")),
        };
        self.held().has_program = true;
        let (over, there) = (watch::Sender::new(false), watch::Sender::new(false));
        let line = |to, mut says: mpsc::Receiver<Says>| async move {
            let _here = ProgramHere::new(self, to);
            while let Some(says) = says.recv().await {
                let mut held = self.held();
                let goes = held.table.program_says(says);
                held.pass(goes);
            }
            pending().await
        };
        game::keep_started(&program, &self.out, times, &over, &there, line).await;
    }
}

/// The program is at the table for as long as this is there.
struct ProgramHere<'a>(&'a Stand);

impl<'a> ProgramHere<'a> {
    fn new(stand: &'a Stand, to: mpsc::Sender<Happens>) -> ProgramHere<'a> {
        let mut held = stand.held();
        held.program = Some(to);
        let goes = held.table.program_is(true);
        held.pass(goes);
        ProgramHere(stand)
    }
}

impl Drop for ProgramHere<'_> {
    fn drop(&mut self) {
        let mut held = self.0.held();
        held.program = None;
        let goes = held.table.program_is(false);
        held.pass(goes);
    }
}

impl Held {
    fn says(&mut self, tab: Tab, posted: Posted) {
        let (Posted::Listens | Posted::Said(_)) = posted else {
            return;
        };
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
                    if let Some(to) = self.tabs.get(&tab) {
                        let _ = to.send(heard);
                    }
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
