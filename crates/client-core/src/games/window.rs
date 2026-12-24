//! The game window's program: starting it, and hearing how it goes. It gets no token, no name
//! of a person or a server, and an environment with only what the system's own parts need.
//! What it does get goes over the pipe: a program's arguments can be read by any other.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use futures_util::StreamExt as _;
use tokio::fs::File;
use tokio::io::AsyncWriteExt as _;
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until, timeout};
use tokio_util::codec::{FramedRead, LinesCodec, LinesCodecError};
use yapp_web_game::link::{Ask, End, LONGEST_TELL, Start, TO_LEAVE, Tell};

/// How long forgetting one store may take.
const TO_FORGET: Duration = Duration::from_secs(10);

/// What the program gets of this one's environment, where it's set: where a person's folders
/// and the system's are, which web views don't work without.
const ENVIRONMENT: &[&str] = if cfg!(windows) {
    &[
        "SystemRoot",
        "SystemDrive",
        "windir",
        "ProgramData",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "TEMP",
        "TMP",
    ]
} else {
    &["HOME", "TMPDIR", "LANG"]
};

/// The game window as this app has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameWindow {
    pub program: PathBuf,
    /// This app's data folder: its clients'.
    pub data_dir: PathBuf,
}

impl GameWindow {
    /// The folder with a folder for each store ([`super::stores`]).
    pub(super) fn stores(&self) -> PathBuf {
        self.data_dir.join("game-stores")
    }
}

/// What a window says, line by line. One that says something longer is ended.
type Said = FramedRead<ChildStdout, LinesCodec>;

/// `ends_with_us`: at once, in the middle of whatever it does. Otherwise it closes by itself as
/// the pipe does.
fn started(program: &Path, ends_with_us: bool) -> io::Result<(Child, ChildStdin, Said)> {
    let kept = ENVIRONMENT.iter().copied();
    let mut child = Command::new(program)
        .env_clear()
        .envs(kept.filter_map(|name| Some((name, std::env::var_os(name)?))))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(ends_with_us)
        .spawn()?;
    let no_pipe = || io::Error::other("no pipe to the game window");
    let to = child.stdin.take().ok_or_else(no_pipe)?;
    let from = child.stdout.take().ok_or_else(no_pipe)?;
    let lines = LinesCodec::new_with_max_length(LONGEST_TELL);
    Ok((child, to, FramedRead::new(from, lines)))
}

async fn next(said: &mut Said) -> io::Result<Option<String>> {
    said.next().await.transpose().map_err(|e| match e {
        LinesCodecError::Io(e) => e,
        long => io::Error::other(long),
    })
}

/// Tell the window everything: how it starts, the package if there's one, then what it's asked.
/// An error once it doesn't listen any more; then its end is heard.
async fn tell(
    mut to: ChildStdin,
    start: String,
    package: Option<File>,
    mut asks: mpsc::UnboundedReceiver<Ask>,
) -> io::Result<()> {
    to.write_all(start.as_bytes()).await?;
    if let Some(mut package) = package {
        tokio::io::copy(&mut package, &mut to).await?;
    }
    while let Some(ask) = asks.recv().await {
        to.write_all(format!("{ask}\n").as_bytes()).await?;
    }
    Ok(())
}

/// Run `program` for `start` and its `package` until it ends, passing `asks` on. `opened` is
/// called once the game is there to be seen.
pub(super) async fn run(
    program: &Path,
    start: &Start,
    package: Option<File>,
    mut asks: mpsc::UnboundedReceiver<Ask>,
    opened: impl Fn(),
) -> io::Result<End> {
    let line = start.to_line()?;
    let (child, to, mut said) = started(program, false)?;
    let (ask, asked) = mpsc::unbounded_channel();
    // On its way while the window is heard: it may end before it has read everything.
    let mut telling = Box::pin(tell(to, line, package, asked));
    let mut told = false;
    let mut leaves_by: Option<Instant> = None;
    let end = loop {
        let overdue = async {
            match leaves_by {
                Some(at) => sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            line = next(&mut said) => match line?.as_deref().map(str::parse) {
                Some(Ok(Tell::Opened)) => opened(),
                Some(Ok(Tell::Ended(end))) => break end,
                Some(_) => tracing::debug!("the game window said something unknown"),
                // Its end without a word.
                None if leaves_by.is_some() => break End::Closed,
                None => break End::Crashed,
            },
            _ = &mut telling, if !told => told = true,
            Some(asked) = asks.recv() => {
                if asked == Ask::Leave {
                    leaves_by.get_or_insert(Instant::now() + TO_LEAVE);
                }
                // One that's closing doesn't listen any more: its end is heard above.
                let _ = ask.send(asked);
            }
            () = overdue => break End::Closed,
        }
    };
    drop(telling);
    finish(child).await?;
    Ok(end)
}

/// Whether `program` deleted what `start` names.
pub(super) async fn forget(program: &Path, start: &Start) -> bool {
    let forgetting = async {
        let line = start.to_line()?;
        let (child, mut to, mut said) = started(program, true)?;
        to.write_all(line.as_bytes()).await?;
        let said = next(&mut said).await?;
        drop(to);
        finish(child).await?;
        io::Result::Ok(said.as_deref().map(str::parse) == Some(Ok(Tell::Forgotten)))
    };
    match timeout(TO_FORGET, forgetting).await {
        Ok(Ok(forgotten)) => forgotten,
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "the game window didn't start");
            false
        }
        Err(_) => false,
    }
}

/// Wait for `child` to be gone, and end it if it takes too long.
async fn finish(mut child: Child) -> io::Result<()> {
    if timeout(TO_LEAVE, child.wait()).await.is_err() {
        child.kill().await?;
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::cell::Cell;
    use std::os::unix::fs::PermissionsExt as _;

    use yapp_web_game::link::StoreId;

    use super::*;

    /// A window's program that does what `script` says.
    fn program(script: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("window");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        (dir, path)
    }

    fn start() -> Start {
        Start::Forget {
            store: StoreId([1; 16]),
            stores: "/nowhere".into(),
        }
    }

    /// How a window ends that does what `script` says and is asked `asks`, and whether it was
    /// said to be open.
    async fn ends(script: &str, asks: &[Ask]) -> (End, bool) {
        let (_dir, program) = program(&format!("read -r start; {script}"));
        let (ask, asked) = mpsc::unbounded_channel();
        asks.iter().for_each(|a| ask.send(*a).unwrap());
        let open = Cell::new(false);
        let end = run(&program, &start(), None, asked, || open.set(true)).await;
        (end.unwrap(), open.get())
    }

    #[tokio::test]
    async fn a_window_says_how_it_ended() {
        let said = ends("echo opened; echo ended stuck", &[]).await;
        assert_eq!(said, (End::Stuck, true));
        let silent = ends("echo what; exit 3", &[]).await;
        assert_eq!(silent, (End::Crashed, false));
    }

    #[tokio::test]
    async fn it_hears_what_it_is_asked() {
        let script = "read a; read b; [ \"$a $b\" = 'show leave' ] && echo ended stuck";
        let end = ends(script, &[Ask::Show, Ask::Leave]).await;
        // "Closed" is what it is anyway once it was asked to leave.
        assert_eq!(end, (End::Stuck, false));
    }

    #[tokio::test]
    async fn it_gets_what_to_play_over_the_pipe_and_nothing_to_be_seen_by_others() {
        let script = "read -r start; package=$(dd bs=1 count=5 2>/dev/null); read ask; \
             [ $# = 0 ] && [ \"$package $ask\" = 'games leave' ] && \
             case $start in *0101*) echo ended stuck;; esac";
        let (dir, program) = program(script);
        let package = dir.path().join("package");
        std::fs::write(&package, "games").unwrap();
        let package = File::open(package).await.unwrap();
        let (ask, asked) = mpsc::unbounded_channel();
        ask.send(Ask::Leave).unwrap();
        let end = run(&program, &start(), Some(package), asked, || ()).await;
        assert_eq!(end.unwrap(), End::Stuck);
    }

    #[tokio::test]
    async fn one_that_ends_before_it_has_read_everything_is_heard() {
        let (dir, program) = program("echo ended old-system");
        let package = dir.path().join("package");
        std::fs::write(&package, vec![0; 4 << 20]).unwrap();
        let package = File::open(package).await.unwrap();
        let (_ask, asked) = mpsc::unbounded_channel();
        let end = run(&program, &start(), Some(package), asked, || ()).await;
        assert_eq!(end.unwrap(), End::OldSystem);
    }

    #[tokio::test]
    async fn one_that_never_stops_talking_is_ended() {
        let (_dir, program) = program("while :; do printf xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx; done");
        let (_ask, asked) = mpsc::unbounded_channel();
        let start = start();
        let running = run(&program, &start, None, asked, || ());
        let end = timeout(Duration::from_secs(20), running).await;
        assert!(end.expect("ended").is_err());
    }

    #[tokio::test]
    async fn one_that_doesnt_leave_is_ended() {
        let before = Instant::now();
        let end = ends("exec sleep 60", &[Ask::Leave]).await;
        assert_eq!(end.0, End::Closed);
        assert!(before.elapsed() < Duration::from_secs(20));
    }

    #[tokio::test]
    async fn the_app_going_away_leaves_it_the_time_to_save() {
        let script = "cat >/dev/null; sleep 0.3; echo all >\"$0.saved\"";
        let (_dir, program) = program(&format!("read -r start; echo opened; {script}"));
        let (_ask, asked) = mpsc::unbounded_channel();
        let open = Cell::new(false);
        let start = start();
        let running = run(&program, &start, None, asked, || open.set(true));
        // As when the app ends: nobody goes on with it from here.
        assert!(timeout(Duration::from_secs(2), running).await.is_err());
        assert!(open.get());
        tokio::time::sleep(Duration::from_secs(2)).await;
        let saved = std::fs::read_to_string(program.with_extension("saved"));
        assert_eq!(saved.unwrap(), "all\n");
    }

    #[tokio::test]
    async fn it_gets_nothing_of_the_apps_environment() {
        // cargo sets this one for every test.
        assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
        let script = "[ -z \"$CARGO_MANIFEST_DIR\" ] && [ -n \"$HOME\" ] && echo ended closed";
        assert_eq!(ends(script, &[]).await.0, End::Closed);
    }

    #[tokio::test]
    async fn forgetting_is_done_only_when_it_says_so() {
        let (_dir, good) = program("read -r start; case $start in *forget*) echo forgotten;; esac");
        assert!(forget(&good, &start()).await);
        let (_dir, bad) = program("echo ended failed");
        assert!(!forget(&bad, &start()).await);
        assert!(!forget(Path::new("/nowhere/window"), &start()).await);
    }
}
