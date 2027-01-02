//! The five computers, played by a chess engine that runs beside the bot as programs of its
//! own (docs/plans/2026-12-26-chess.md, section 6). They talk [UCI][uci], lines of text.
//!
//! - **One program for each game.** Patricia keeps its allowance for mistakes inside until a
//!   new game, so two games in one would share it.
//! - **One thinks at a time,** the others wait in line.
//! - **The engine is told moves the bot itself has written,** and nothing else: no name, no
//!   rating, nothing a person typed.
//! - **Its answer counts only if it may be played.** One that says nothing, dies or answers
//!   something else is ended, and another gets the whole game once more.
//!
//! [uci]: https://official-stockfish.github.io/docs/stockfish-wiki/UCI-&-Commands.html

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{OnceCell, OwnedSemaphorePermit, Semaphore};
use tokio::time::timeout;

use super::openings;
use super::position::{Move, Position};

/// Games against computers at once, for a whole server.
pub const MOST: usize = 8;
/// For so long it may think, in milliseconds. Its depth has ended it long before.
const THINKS: u32 = 500;
/// An engine that hasn't answered by then doesn't any more.
const PATIENCE: Duration = Duration::from_secs(2);
/// The same as the bots start, when the whole machine may be starting.
const PATIENCE_AT_START: Duration = Duration::from_secs(10);
/// A line of an engine's is a few hundred bytes.
const LONGEST_LINE: u64 = 16 * 1024;
/// Where the engine is: a file's path. Without it nobody can play a computer.
const FILE: &str = "YAPP_CHESS_ENGINE";
/// How far behind the bot, the server and the calls it stands, of 19.
#[cfg(unix)]
const BEHIND: i32 = 10;

/// Somebody to play when nobody's around.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Computer {
    Crumb,
    Pip,
    Moss,
    Quill,
    Granite,
}

impl Computer {
    /// The weakest first.
    pub const ALL: [Computer; 5] = [
        Computer::Crumb,
        Computer::Pip,
        Computer::Moss,
        Computer::Quill,
        Computer::Granite,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Computer::Crumb => "Crumb",
            Computer::Pip => "Pip",
            Computer::Moss => "Moss",
            Computer::Quill => "Quill",
            Computer::Granite => "Granite",
        }
    }

    /// What it's called on the way to a page, and in a game that's kept.
    pub fn key(self) -> &'static str {
        match self {
            Computer::Crumb => "crumb",
            Computer::Pip => "pip",
            Computer::Moss => "moss",
            Computer::Quill => "quill",
            Computer::Granite => "granite",
        }
    }

    pub(super) fn by_key(key: &str) -> Option<Computer> {
        Computer::ALL.into_iter().find(|one| one.key() == key)
    }

    /// Patricia's `Skill_Level`, and how many half moves it looks ahead. With both, each gets
    /// 74 to 89 of 100 points against the one before (measured, #841); by the steps alone
    /// they're too close. Not by positions: then 5.1 doesn't answer.
    fn strength(self) -> (u8, u8) {
        match self {
            Computer::Crumb => (1, 1),
            Computer::Pip => (1, 2),
            Computer::Moss => (2, 3),
            Computer::Quill => (3, 4),
            Computer::Granite => (6, 5),
        }
    }
}

/// Why nobody sits down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nobody {
    /// This server has no engine.
    NotHere,
    /// [`MOST`] games are going on.
    AllBusy,
}

/// The engine gave no move that may be played, and neither did a second one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Silent;

/// The engine of this server, if it has one.
#[derive(Debug, Clone)]
pub struct Engines {
    program: Option<PathBuf>,
    places: Arc<Semaphore>,
    /// Whoever has it thinks.
    turn: Arc<Semaphore>,
}

impl Engines {
    /// `program`: the engine's file. Without one, people play each other all the same.
    pub fn new(program: Option<PathBuf>) -> Engines {
        Engines {
            program,
            places: Arc::new(Semaphore::new(MOST)),
            turn: Arc::new(Semaphore::new(1)),
        }
    }

    /// The engine of this process, for the bots of all its communities together.
    /// It's asked for one move the first time.
    pub async fn of_this_server() -> Engines {
        static ONE: OnceCell<Engines> = OnceCell::const_new();
        let one = ONE.get_or_init(|| async {
            let engines = Engines::new(std::env::var_os(FILE).map(PathBuf::from));
            if engines.are_here() {
                engines.if_they_play(PATIENCE_AT_START).await
            } else {
                tracing::info!("no chess engine ({FILE}): people play each other");
                engines
            }
        });
        one.await.clone()
    }

    /// Without the engine, if it can't play on this machine: a processor may be too old for
    /// it. Else each game would begin and be called off.
    pub(super) async fn if_they_play(self, patience: Duration) -> Engines {
        match self.try_out(patience).await {
            Ok(()) => self,
            Err(error) => {
                tracing::warn!(%error, "the chess engine can't play here: no computer is offered");
                Engines::new(None)
            }
        }
    }

    pub(super) async fn try_out(&self, patience: Duration) -> std::io::Result<()> {
        let Some(program) = &self.program else {
            return Err(std::io::ErrorKind::NotFound.into());
        };
        let asked = Engine::ask(None, program, Computer::Crumb, &[]);
        let (_, said) = timeout(patience, asked)
            .await
            .map_err(|_| std::io::Error::other("no answer"))??;
        let may = Position::start().moves();
        match may.iter().any(|mv| mv.to_string() == said) {
            true => Ok(()),
            false => Err(std::io::Error::other("its first move can't be played")),
        }
    }

    /// Whether anybody can play a computer on this server.
    pub fn are_here(&self) -> bool {
        self.program.as_ref().is_some_and(|file| file.is_file())
    }

    /// `computer` sits down for one game, and gets up when what comes back is dropped.
    pub fn sit(&self, computer: Computer) -> Result<Opponent, Nobody> {
        let program = self.program.clone().filter(|file| file.is_file());
        let program = program.ok_or(Nobody::NotHere)?;
        let place = Arc::clone(&self.places).try_acquire_owned();
        Ok(Opponent {
            computer,
            program,
            running: None,
            turn: Arc::clone(&self.turn),
            _place: place.map_err(|_| Nobody::AllBusy)?,
        })
    }
}

/// One of the five in one game.
#[derive(Debug)]
pub struct Opponent {
    computer: Computer,
    program: PathBuf,
    /// From its first move on. Away while it thinks: whoever stops waiting ends it, so that
    /// its late answer is never taken for the next one.
    running: Option<Engine>,
    turn: Arc<Semaphore>,
    _place: OwnedSemaphorePermit,
}

impl Opponent {
    /// Its move after all of `played`: one of an opening it knows, or what the engine says.
    pub async fn answer(&mut self, played: &[Move]) -> Result<Move, Silent> {
        let typed = openings::next(self.computer, played);
        let known = typed.and_then(|typed| {
            let moves = after(played)?.moves();
            moves.into_iter().find(|mv| mv.to_string() == typed)
        });
        match known {
            Some(mv) => Ok(mv),
            None => self.play(played).await,
        }
    }

    /// The engine's move after all of `played`, from the first position on. It may take a few seconds
    /// if others are in line or an engine hangs, and its clock has to stand still for that.
    pub async fn play(&mut self, played: &[Move]) -> Result<Move, Silent> {
        let may = after(played).ok_or(Silent)?.moves();
        // Never closed.
        let _turn = self.turn.acquire().await.map_err(|_| Silent)?;
        for _ in 0..2 {
            let running = self.running.take();
            let asked = Engine::ask(running, &self.program, self.computer, played);
            match timeout(PATIENCE, asked).await {
                Ok(Ok((engine, said))) => {
                    if let Some(mv) = may.iter().find(|mv| mv.to_string() == said) {
                        self.running = Some(engine);
                        return Ok(*mv);
                    }
                    tracing::warn!("the chess engine's answer can't be played, starting another");
                }
                Ok(Err(error)) => {
                    tracing::warn!(%error, "the chess engine is gone, starting another");
                }
                Err(_) => tracing::warn!("the chess engine doesn't answer, starting another"),
            }
        }
        Err(Silent)
    }

    /// For the tests, which are there on Unix alone.
    #[cfg(all(test, unix))]
    pub(super) fn process(&self) -> Option<u32> {
        self.running.as_ref()?.child.id()
    }
}

fn after(played: &[Move]) -> Option<Position> {
    let mut position = Position::start();
    for mv in played {
        position.play(*mv)?;
    }
    Some(position)
}

/// One running program. Dropped, it's ended.
#[derive(Debug)]
struct Engine {
    child: Child,
    tells: ChildStdin,
    says: BufReader<ChildStdout>,
}

impl Engine {
    /// What it plays after `played`, as it wrote it. Starts one if none is running.
    async fn ask(
        running: Option<Engine>,
        program: &Path,
        computer: Computer,
        played: &[Move],
    ) -> std::io::Result<(Engine, String)> {
        let mut engine = match running {
            Some(engine) => engine,
            None => Engine::start(program, computer).await?,
        };
        let mut asks = String::from("position startpos");
        for (n, mv) in played.iter().enumerate() {
            asks.push_str(if n == 0 { " moves " } else { " " });
            asks.push_str(&mv.to_string());
        }
        let (_, depth) = computer.strength();
        asks.push_str(&format!("\ngo depth {depth} movetime {THINKS}\n"));
        engine.tell(&asks).await?;
        let said = engine.hear("bestmove").await?;
        Ok((engine, said))
    }

    async fn start(program: &Path, computer: Computer) -> std::io::Result<Engine> {
        let mut child = Command::from(yapp_quiet_start::command(program))
            // Nothing of the bot's surroundings is its business.
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        #[cfg(unix)]
        steps_back(&child);
        let (Some(tells), Some(says)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        };
        let mut engine = Engine {
            child,
            tells,
            says: BufReader::new(says),
        };
        let (skill, _) = computer.strength();
        engine.tell("uci\n").await?;
        engine.hear("uciok").await?;
        let set = format!(
            "setoption name Hash value 1\nsetoption name Threads value 1\n\
             setoption name Skill_Level value {skill}\nucinewgame\nisready\n"
        );
        engine.tell(&set).await?;
        engine.hear("readyok").await?;
        Ok(engine)
    }

    async fn tell(&mut self, lines: &str) -> std::io::Result<()> {
        self.tells.write_all(lines.as_bytes()).await?;
        self.tells.flush().await
    }

    /// Reads on to the line that begins with `word`, and gives the word after it.
    async fn hear(&mut self, word: &str) -> std::io::Result<String> {
        loop {
            let mut line = Vec::new();
            let mut upto = (&mut self.says).take(LONGEST_LINE);
            upto.read_until(b'\n', &mut line).await?;
            if line.is_empty() {
                let ended = self.child.wait().await?;
                return Err(std::io::Error::other(format!("it ended, {ended}")));
            }
            if line.last() != Some(&b'\n') {
                return Err(std::io::Error::other("it writes without an end"));
            }
            let line = String::from_utf8_lossy(&line);
            let mut words = line.split_whitespace();
            if words.next() == Some(word) {
                return Ok(words.next().unwrap_or_default().to_owned());
            }
        }
    }
}

/// Behind calls and chat. One that can't be moved back plays all the same.
#[cfg(unix)]
fn steps_back(child: &Child) {
    let id = child.id().and_then(|id| i32::try_from(id).ok());
    let Some(id) = id.and_then(rustix::process::Pid::from_raw) else {
        return;
    };
    if let Err(error) = rustix::process::setpriority_process(Some(id), BEHIND) {
        tracing::debug!(%error, "the chess engine keeps the bot's priority");
    }
}
