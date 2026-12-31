//! A helper that the app starts and keeps going, for as long as the app is open. It's told on its
//! input what to do ([`crate::talk`]), and that input closing is how it's told to stop. So it
//! stops too when the app is gone, whatever ended that.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{Child, ChildStdout, Command};
use tokio::runtime::Handle;
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep, timeout};

use crate::talk::{Go, LONGEST, LOOK, Looked, Over, RUN, Tell};
use crate::walls::Walls;

struct Patience {
    /// Before it's started again, each time it broke.
    pauses: &'static [Duration],
    /// After running for so long, what broke before doesn't count any more.
    good: Duration,
    /// To be gone once it's told to stop.
    to_leave: Duration,
}

const PATIENCE: Patience = Patience {
    pauses: &[
        Duration::from_secs(2),
        Duration::from_secs(10),
        Duration::from_secs(30),
        Duration::from_secs(120),
    ],
    good: Duration::from_secs(10 * 60),
    // It gives the program three seconds itself.
    to_leave: Duration::from_secs(6),
};
/// To read a folder, which may be on a slow disk.
const TO_LOOK: Duration = Duration::from_secs(20);

/// It would open a console of its own otherwise.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// What to keep going, with which helper.
#[derive(Clone)]
pub struct Start {
    pub helper: PathBuf,
    pub folder: PathBuf,
    pub go: Go,
}

/// How it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum News {
    Starting,
    Running,
    /// A line for people, as the helper wrote it: whoever shows it cleans it.
    Says(String),
    /// The helper broke, and is started again after this.
    Again(Duration),
    /// The last there is to hear: nothing of it runs any more.
    Over(End),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// It was told to.
    Stopped,
    Over(Over),
    /// It broke each time.
    Broke,
    /// The system didn't start it.
    DidntStart(String),
}

/// One that's kept going. It stops when this is dropped, and has a moment for it: the last news
/// come after that.
#[derive(Debug)]
pub struct Going {
    _stops: oneshot::Sender<()>,
}

impl Going {
    pub fn start(rt: &Handle, start: Start, news: impl Fn(News) + Send + Sync + 'static) -> Going {
        let (stops, stop) = oneshot::channel();
        rt.spawn(async move {
            let end = keep(start, stop, &news, &PATIENCE).await;
            news(News::Over(end));
        });
        Going { _stops: stops }
    }
}

/// What's in `folder`. Nothing in it is started.
pub async fn look(helper: &Path, folder: &Path) -> Looked {
    let mut command = command(helper, LOOK, folder);
    command.stdin(Stdio::null()).kill_on_drop(true);
    let said = one_at_a_time(|| command.output());
    let said = match timeout(TO_LOOK, said).await {
        Ok(said) => said.map_err(|e| format!("YAPP's helper didn't start: {e}."))?,
        Err(_) => return Err("The folder takes too long to read.".to_owned()),
    };
    let looked: Looked = serde_json::from_slice(&said.stdout)
        .map_err(|_| "YAPP's helper broke while it read the folder.".to_owned())?;
    looked
}

async fn keep(
    mut start: Start,
    mut stop: oneshot::Receiver<()>,
    news: &(impl Fn(News) + Sync),
    patience: &Patience,
) -> End {
    let mut broke = 0;
    loop {
        news(News::Starting);
        let began = Instant::now();
        match once(&mut start, &mut stop, news, patience.to_leave).await {
            Ok(Some(end)) => return end,
            Ok(None) => {}
            Err(e) => return End::DidntStart(e.to_string()),
        }
        if began.elapsed() >= patience.good {
            broke = 0;
        }
        let Some(pause) = patience.pauses.get(broke) else {
            return End::Broke;
        };
        broke += 1;
        news(News::Again(*pause));
        tokio::select! {
            _ = &mut stop => return End::Stopped,
            () = sleep(*pause) => {}
        }
    }
}

/// Until it ends; `None` if it broke.
async fn once(
    start: &mut Start,
    stop: &mut oneshot::Receiver<()>,
    news: &impl Fn(News),
    to_leave: Duration,
) -> io::Result<Option<End>> {
    let mut command = command(&start.helper, RUN, &start.folder);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = one_at_a_time(|| command.spawn())?;
    // Before it's told what to start, so that it can't have started anything outside them.
    let _walls = match Walls::around(&child) {
        Ok(walls) => walls,
        Err(e) => {
            let _ = child.kill().await;
            return Err(e);
        }
    };
    let no_pipe = || io::Error::other("no pipe to the helper");
    let mut to = child.stdin.take().ok_or_else(no_pipe)?;
    let mut lines = Lines::of(child.stdout.take().ok_or_else(no_pipe)?);
    let line = serde_json::to_string(&start.go)? + "\n";
    // One that's gone already is heard below.
    let _ = to.write_all(line.as_bytes()).await;
    let _ = to.flush().await;
    let end = loop {
        let told = tokio::select! {
            _ = &mut *stop => break Some(End::Stopped),
            told = lines.next() => told,
        };
        match told {
            Some(Tell::Says(line)) => news(News::Says(line)),
            Some(Tell::Running) => news(News::Running),
            // It works once: another start goes on without it.
            Some(Tell::Linked) => start.go.code = None,
            Some(Tell::Over(over)) => break Some(End::Over(over)),
            None => break None,
        }
    };
    drop(to);
    leave(child, lines, news, to_leave).await;
    Ok(end)
}

/// Give it a moment to end what it runs. What it still says is taken: it would wait for us.
async fn leave(mut child: Child, mut lines: Lines, news: &impl Fn(News), to_leave: Duration) {
    let hearing = async {
        while let Some(told) = lines.next().await {
            if let Tell::Says(line) = told {
                news(News::Says(line));
            }
        }
        std::future::pending::<()>().await;
    };
    tokio::select! {
        _ = child.wait() => {}
        () = hearing => {}
        () = sleep(to_leave) => {}
    }
    let _ = child.kill().await;
}

/// What the helper says. One that says something longer or something else is broken.
struct Lines {
    from: BufReader<ChildStdout>,
    line: Vec<u8>,
}

impl Lines {
    fn of(from: ChildStdout) -> Lines {
        Lines {
            from: BufReader::new(from),
            line: Vec::new(),
        }
    }

    /// The next, also if this was given up halfway before.
    async fn next(&mut self) -> Option<Tell> {
        let left = (LONGEST - self.line.len().min(LONGEST)) as u64;
        let mut from = (&mut self.from).take(left);
        from.read_until(b'\n', &mut self.line).await.ok()?;
        let told = serde_json::from_slice(self.line.strip_suffix(b"\n")?).ok();
        self.line.clear();
        told
    }
}

/// On a Mac a program can't be kept from having what's just being made for another one. A helper
/// with the input of another would hold that open, and the other wouldn't hear it close.
fn one_at_a_time<T>(start: impl FnOnce() -> T) -> T {
    static STARTS: Mutex<()> = Mutex::new(());
    let _alone = STARTS.lock().unwrap_or_else(|e| e.into_inner());
    start()
}

fn command(helper: &Path, todo: &str, folder: &Path) -> Command {
    let mut command = Command::new(helper);
    // An option of ours, were it called like one.
    command.arg(todo).arg("--").arg(folder);
    if let Some(own) = helper.parent() {
        command.current_dir(own);
    }
    if let Some(path) = path() {
        command.env("PATH", path);
    }
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

/// Where a Mac's own programs are looked for. An app from the Dock doesn't have what a terminal
/// has: a Python from python.org or Homebrew wouldn't be found.
fn path() -> Option<OsString> {
    const MORE: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];
    if !cfg!(target_os = "macos") {
        return None;
    }
    let has = std::env::var_os("PATH").unwrap_or_default();
    let has: Vec<PathBuf> = std::env::split_paths(&has).collect();
    let more = MORE.iter().map(PathBuf::from).filter(|p| !has.contains(p));
    std::env::join_paths(more.chain(has.iter().cloned())).ok()
}

#[cfg(test)]
#[cfg(unix)]
mod tests;
