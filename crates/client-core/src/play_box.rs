//! The Play box (ADR-0019): starting its program for one game, handing on what it's asked,
//! and watching it from outside. It gets no token, no name of a server, and an empty
//! environment, and closes what else the app has open before it does anything. What it says
//! is a stranger's: see `yapp_box_game::link`.
//!
//! It is watched here as well as by itself: what no longer listens to its own limits still
//! has to answer.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::process::{ChildStderr, ChildStdin, ChildStdout, Command};
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::timeout;
use yapp_box_game::link::{
    Ask, Draw, End, MAX_LOG_LINES, MAX_TELL, Open, Tell, VERSION, length, packed,
};
use yapp_domain::has_hidden_characters;

pub use yapp_box_game::link::Picture;

/// To start and put its wall up. The first time, macOS looks at a new program for a while.
const TO_START: Duration = Duration::from_secs(10);
/// To compile the game and start it: a little more than it gives itself.
const TO_OPEN: Duration = Duration::from_secs(12);
/// For a picture. It ends itself long before, if it still can.
const TO_DRAW: Duration = Duration::from_secs(3);
/// To be gone, once its link is closed.
const TO_LEAVE: Duration = Duration::from_secs(1);
/// How much is read of what it writes about its end, in bytes.
const MAX_WHY: u64 = 4 * 1024;

/// How it goes with a game in the box.
#[derive(Debug, Clone, PartialEq)]
pub enum BoxNews {
    /// It can be drawn: a [`Draw`] is answered by one [`Picture`].
    Opened,
    Picture(Picture),
    /// Why it's about to end, line by line, for whoever made the game. Its own words may be
    /// among them.
    Why(Vec<String>),
    /// The last there is to hear.
    Ended(End),
}

/// A game being played. It ends when this is dropped, however far it is.
#[derive(Debug)]
pub struct Playing {
    draws: mpsc::Sender<Draw>,
    task: JoinHandle<()>,
}

impl Playing {
    /// Play `game` in the box at `program`. What happens is told to `news`.
    pub fn start(
        rt: &Handle,
        program: PathBuf,
        game: Open,
        news: impl Fn(BoxNews) + Send + Sync + 'static,
    ) -> Playing {
        let (draws, asked) = mpsc::channel(1);
        let task = rt.spawn(async move { play(&program, game, asked, news).await });
        Playing { draws, task }
    }

    /// Ask for a picture: once it's open, and then each time the last one came.
    pub fn draw(&self, draw: Draw) {
        // There is room, as the one before is answered. If not, the game is over.
        let _ = self.draws.try_send(draw);
    }
}

impl Drop for Playing {
    fn drop(&mut self) {
        // The program goes with the task.
        self.task.abort();
    }
}

/// Play `game` in `program` until `draws` is closed or it ends by itself.
async fn play(program: &Path, game: Open, draws: mpsc::Receiver<Draw>, news: impl Fn(BoxNews)) {
    let end = match run(program, game, draws, &news).await {
        Ok(end) => end,
        Err(e) => {
            tracing::warn!(error = %e, "the Play box couldn't be started");
            End::Crashed
        }
    };
    news(BoxNews::Ended(end));
}

async fn run(
    program: &Path,
    game: Open,
    mut draws: mpsc::Receiver<Draw>,
    news: &impl Fn(BoxNews),
) -> io::Result<End> {
    let mut child = Command::new(program)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let no_pipe = || io::Error::other("no pipe to the Play box");
    let mut link = Link {
        to: child.stdin.take().ok_or_else(no_pipe)?,
        from: child.stdout.take().ok_or_else(no_pipe)?,
        second: Instant::now(),
        lines: 0,
    };
    // Beside the talk, or one that writes a lot would wait for us. It goes with this.
    let mut why = JoinSet::new();
    why.spawn(beginning(child.stderr.take().ok_or_else(no_pipe)?));
    let stopped = match link.talk(game, &mut draws, news).await {
        Ok(()) => return Ok(End::Closed),
        Err(stopped) => stopped,
    };
    // It says why with its exit code. One that isn't gone by then is ended.
    drop(link);
    let left = timeout(TO_LEAVE, child.wait()).await;
    let _ = child.start_kill();
    if let Ok(Some(Ok(written))) = timeout(TO_LEAVE, why.join_next()).await {
        let lines = plain_lines(&written);
        if !lines.is_empty() {
            news(BoxNews::Why(lines));
        }
    }
    Ok(match (stopped, left) {
        (Stopped::Silent(end), _) => end,
        (Stopped::Gone, Ok(status)) => match End::of(status?.code()) {
            // Nobody closed it.
            End::Closed => End::Crashed,
            end => end,
        },
        (Stopped::Gone, Err(_)) => End::Crashed,
    })
}

/// The first [`MAX_WHY`] bytes of it. After those it's closed: what else is written is lost.
async fn beginning(from: ChildStderr) -> Vec<u8> {
    let mut all = Vec::new();
    // What came before it broke is still worth having.
    let _ = from.take(MAX_WHY).read_to_end(&mut all).await;
    all
}

/// `written` as lines with nothing in them that a terminal would obey or that is hidden.
fn plain_lines(written: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(written);
    let plain = |line: &str| {
        let line = line.replace(char::is_control, " ");
        match has_hidden_characters(&line) {
            // As they are written in code, so they can be found.
            true => line.escape_debug().to_string(),
            false => line,
        }
    };
    let lines = text.split('\n').map(plain);
    lines.filter(|line| !line.trim().is_empty()).collect()
}

/// Why the talk with a box is over, other than that nobody wants to play any more.
enum Stopped {
    /// It took too long to answer.
    Silent(End),
    /// It's gone, or said something that makes no sense.
    Gone,
}

struct Link {
    to: ChildStdin,
    from: ChildStdout,
    /// When the second began that is counted now, and how many lines the game wrote for its
    /// maker in it.
    second: Instant,
    lines: usize,
}

impl Link {
    async fn talk(
        &mut self,
        game: Open,
        draws: &mut mpsc::Receiver<Draw>,
        news: &impl Fn(BoxNews),
    ) -> Result<(), Stopped> {
        let ready = Tell::Ready { version: VERSION };
        if self.hear(TO_START, End::NotReady).await? != ready {
            return Err(Stopped::Gone);
        }
        let open = Ask::Open(game);
        if self.ask(&open, TO_OPEN, End::NotReady).await? != Tell::Opened {
            return Err(Stopped::Gone);
        }
        news(BoxNews::Opened);
        while let Some(draw) = draws.recv().await {
            let answer = self.ask(&Ask::Draw(draw), TO_DRAW, End::Stuck).await?;
            let Tell::Picture(mut picture) = answer else {
                return Err(Stopped::Gone);
            };
            self.shorten(&mut picture.log);
            news(BoxNews::Picture(picture));
        }
        Ok(())
    }

    /// Leave out the lines that are more than a second has room for.
    fn shorten(&mut self, log: &mut Vec<String>) {
        if self.second.elapsed() >= Duration::from_secs(1) {
            self.second = Instant::now();
            self.lines = 0;
        }
        log.truncate(MAX_LOG_LINES - self.lines);
        self.lines += log.len();
    }

    /// Ask, and hear the answer.
    async fn ask(&mut self, ask: &Ask, most: Duration, late: End) -> Result<Tell, Stopped> {
        let message = packed(ask);
        // One that doesn't read would keep us here.
        match timeout(most, self.to.write_all(&message)).await {
            Ok(Ok(())) => self.hear(most, late).await,
            Ok(Err(_)) => Err(Stopped::Gone),
            Err(_) => Err(Stopped::Silent(late)),
        }
    }

    async fn hear(&mut self, most: Duration, late: End) -> Result<Tell, Stopped> {
        let hearing = async {
            let mut head = [0; 4];
            self.from.read_exact(&mut head).await.ok()?;
            let mut body = vec![0; length(head, MAX_TELL).ok()?];
            self.from.read_exact(&mut body).await.ok()?;
            Tell::read(&body).ok()
        };
        match timeout(most, hearing).await {
            Ok(said) => said.ok_or(Stopped::Gone),
            Err(_) => Err(Stopped::Silent(late)),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::cell::RefCell;
    use std::os::unix::fs::PermissionsExt as _;

    use yapp_box_game::link::Table;

    use super::*;

    /// A box that says `says`, one file of bytes, and then does what `script` says.
    fn program(says: &[Tell], script: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let said = dir.path().join("said");
        let bytes: Vec<u8> = says.iter().flat_map(packed).collect();
        std::fs::write(&said, bytes).unwrap();
        let path = dir.path().join("box");
        let script = format!("#!/bin/sh\n/bin/cat '{}'\n{script}\n", said.display());
        // Another program writes it. While we have it open for writing, a test beside this one
        // may start a program, which then has it open too, and it can't be run ("Text file
        // busy").
        let text = dir.path().join("text");
        std::fs::write(&text, script).unwrap();
        let copied = std::process::Command::new("/bin/cp")
            .args([&text, &path])
            .status();
        assert!(copied.unwrap().success());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        (dir, path)
    }

    fn game() -> Open {
        Open {
            rules: vec![1; 100],
            screen: vec![2; 100],
            ticks: 30,
            seeds: [1, 2],
            table: Table {
                name: "Ada".into(),
                dark: true,
                calm: false,
            },
        }
    }

    /// The news of a box like that, asked for `pictures` and then left.
    async fn news(says: &[Tell], script: &str, pictures: usize) -> Vec<BoxNews> {
        let (_dir, program) = program(says, script);
        let (ask, asked) = mpsc::channel(8);
        for _ in 0..pictures {
            let happened = vec![];
            let draw = Draw {
                passed: 16,
                happened,
            };
            ask.send(draw).await.unwrap();
        }
        drop(ask);
        let heard = RefCell::new(Vec::new());
        play(&program, game(), asked, |news| {
            heard.borrow_mut().push(news)
        })
        .await;
        heard.into_inner()
    }

    const READY: Tell = Tell::Ready { version: VERSION };

    fn picture() -> Picture {
        Picture {
            aloud: Some("You scored".into()),
            ..Picture::default()
        }
    }

    #[tokio::test]
    async fn a_game_opens_is_drawn_and_is_left() {
        let says = [READY, Tell::Opened, Tell::Picture(picture())];
        let heard = news(&says, "exec /bin/cat > /dev/null", 1).await;
        let expected = [
            BoxNews::Opened,
            BoxNews::Picture(picture()),
            BoxNews::Ended(End::Closed),
        ];
        assert_eq!(heard, expected);
    }

    #[tokio::test]
    async fn it_says_why_it_ended_and_nothing_it_makes_up_counts() {
        let ends = async |says: &[Tell], script: &str| {
            let news = news(says, script, 5).await;
            match news.last() {
                Some(BoxNews::Ended(end)) => *end,
                other => panic!("{other:?}"),
            }
        };
        let open = [READY, Tell::Opened];
        assert_eq!(ends(&[], "exit 20").await, End::NoWall);
        assert_eq!(ends(&open, "exit 25").await, End::TooBig);
        assert_eq!(ends(&open, "kill -9 $$").await, End::Crashed);
        // Going away without a word isn't being closed.
        assert_eq!(ends(&open, "exit 0").await, End::Crashed);
        // Another version, a picture before there is a game, noise, a length without end.
        let other = [Tell::Ready { version: 99 }, Tell::Opened];
        assert_eq!(ends(&other, "exec /bin/sleep 60").await, End::Crashed);
        let early = [READY, Tell::Picture(picture())];
        assert_eq!(ends(&early, "exec /bin/sleep 60").await, End::Crashed);
        let noise = "printf 'aaaaaaaa'; exec /bin/sleep 60";
        assert_eq!(ends(&open, noise).await, End::Crashed);
    }

    #[tokio::test]
    async fn what_it_writes_about_its_end_is_heard_and_harmless() {
        // It waits for the game first: gone before that, nothing opened.
        let red = r"/usr/bin/head -c 1 > /dev/null
            printf 'its rules: \033[31mfuel\a\n\n  at \342\200\256step\n' >&2; exit 24";
        let heard = news(&[READY, Tell::Opened], red, 1).await;
        let why = ["its rules:  [31mfuel ", "  at \\u{202e}step"].map(String::from);
        let expected = [
            BoxNews::Opened,
            BoxNews::Why(why.to_vec()),
            BoxNews::Ended(End::TooMuch),
        ];
        assert_eq!(heard, expected);
    }

    /// More than a pipe holds, too: it isn't left waiting for someone to read it.
    #[tokio::test]
    async fn only_the_beginning_of_what_it_writes_is_read() {
        let flood = "/usr/bin/head -c 1000000 /dev/zero | /usr/bin/tr '\\0' 'a' >&2; exit 26";
        let heard = news(&[READY, Tell::Opened], flood, 1).await;
        let [
            BoxNews::Opened,
            BoxNews::Why(lines),
            BoxNews::Ended(End::Broke),
        ] = &heard[..]
        else {
            panic!("{heard:?}");
        };
        assert_eq!(lines, &["a".repeat(4096)]);
    }

    #[tokio::test]
    async fn a_game_writes_ten_lines_a_second() {
        let loud = |lines| {
            let log = vec!["noise".to_owned(); lines];
            Tell::Picture(Picture {
                log,
                ..Picture::default()
            })
        };
        let says = [READY, Tell::Opened, loud(7), loud(7), loud(7)];
        let heard = news(&says, "exec /bin/cat > /dev/null", 3).await;
        let lines: Vec<usize> = heard
            .iter()
            .filter_map(|news| match news {
                BoxNews::Picture(picture) => Some(picture.log.len()),
                _ => None,
            })
            .collect();
        assert_eq!(lines, [7, 3, 0]);
    }

    #[tokio::test]
    async fn one_that_doesnt_answer_is_ended() {
        let heard = news(&[READY, Tell::Opened], "exec /bin/sleep 60", 1).await;
        assert_eq!(heard, [BoxNews::Opened, BoxNews::Ended(End::Stuck)]);
    }

    #[tokio::test]
    async fn dropping_it_ends_the_program_even_while_it_starts() {
        let dir = tempfile::tempdir().unwrap();
        let mark = dir.path().join("started");
        let script = format!("echo $$ > '{}'; exec /bin/sleep 60", mark.display());
        let (_dir, program) = program(&[], &script);
        let playing = Playing::start(&Handle::current(), program, game(), |_| {});
        let wait = async |until: &dyn Fn() -> bool| {
            for _ in 0..500 {
                if until() {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            false
        };
        let id = || std::fs::read_to_string(&mark).unwrap_or_default();
        assert!(wait(&|| id().ends_with('\n')).await);
        drop(playing);
        let runs = |id: &str| {
            let looked = std::process::Command::new("/bin/ps")
                .args(["-p", id.trim()])
                .output();
            looked.unwrap().status.success()
        };
        assert!(wait(&|| !runs(&id())).await);
    }

    #[tokio::test]
    async fn it_gets_an_empty_environment() {
        // cargo sets this one for every test.
        assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
        let script = "[ -z \"$CARGO_MANIFEST_DIR$HOME$USER\" ] && exit 21";
        let heard = news(&[], script, 0).await;
        assert_eq!(heard, [BoxNews::Ended(End::NotAGame)]);
    }

    #[tokio::test]
    async fn a_program_that_isnt_there_is_said() {
        let (_ask, asked) = mpsc::channel(1);
        let heard = RefCell::new(Vec::new());
        let nowhere = Path::new("/nowhere/yapp-play");
        play(nowhere, game(), asked, |news| heard.borrow_mut().push(news)).await;
        assert_eq!(heard.into_inner(), [BoxNews::Ended(End::Crashed)]);
    }
}
