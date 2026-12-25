//! Running the maker's program once: a line in, what it wrote out. It's started in its own
//! folder and never through a shell; what people wrote reaches it as data on its input, never
//! as an argument or in the environment.

use std::collections::VecDeque;
use std::fmt;
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _};
use tokio::process::Command;
use tokio::time::{sleep, timeout};

use super::contract::Asked;
use crate::app::process::BotProcess;
use crate::app::secrets;

/// The most an answer may be.
const ANSWER_BYTES: usize = 64 * 1024;
/// How much of a program's errors is kept: their end says most.
const ERRORS_BYTES: usize = 4 * 1024;
/// How long to go on reading once the program has ended.
const LEFT_OPEN: Duration = Duration::from_millis(500);
/// `CREATE_NO_WINDOW`, for starting a process on Windows.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// How often to see whether another run is done.
const LOOK_AGAIN: Duration = Duration::from_millis(50);
/// How long a Python may take to say which one it is.
const WHICH_PYTHON: Duration = Duration::from_secs(10);

/// The maker's program.
#[derive(Debug, Clone)]
pub struct Program {
    run: Vec<String>,
    folder: PathBuf,
}

/// What came of a run.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Ran {
    pub wrote: Vec<u8>,
    /// What it wrote as errors, the end of it.
    pub errors: String,
}

/// Why there's no answer.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    DidntStart(String),
    /// It ended with an error, and wrote this about it.
    Ended {
        how: String,
        errors: String,
    },
    TooSlow(Duration),
    TooMuch,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::DidntStart(why) => write!(f, "The program didn't start: {why}"),
            Failure::Ended { how, .. } => write!(f, "The program ended with an error ({how})."),
            Failure::TooSlow(limit) => {
                write!(f, "The program took more than {} seconds.", limit.as_secs())
            }
            Failure::TooMuch => {
                write!(f, "The program wrote more than {} KB.", ANSWER_BYTES / 1024)
            }
        }
    }
}

impl Program {
    /// The program `run` names, in `folder`. If it's Python, the one there is on this
    /// computer: it goes by another name on each system.
    pub async fn find(mut run: Vec<String>, folder: &Path) -> Result<Program, Failure> {
        let folder = std::path::absolute(folder).unwrap_or_else(|_| folder.to_owned());
        if let Some(name) = run.first().filter(|name| is_python(name)) {
            let python = find_python(name).await;
            let python = python.ok_or_else(|| Failure::DidntStart(NO_PYTHON.to_owned()))?;
            run.splice(..1, python);
        }
        // A program beside `panel.toml`, wherever the helper was started.
        if let Some(name) = run.first_mut() {
            let path = Path::new(name.as_str());
            let in_folder = path.is_relative() && path.components().count() > 1;
            if in_folder {
                *name = folder.join(path).to_string_lossy().into_owned();
            }
        }
        Ok(Program { run, folder })
    }

    /// What it's started with.
    pub fn line(&self) -> String {
        self.run.join(" ")
    }

    /// Start it with `asked`, and give it `limit`. If it takes longer it's stopped, with
    /// whatever it started. What it leaves behind when it ends by itself goes on.
    pub async fn once(&self, asked: &Asked, limit: Duration) -> Result<Ran, Failure> {
        let _alone = self.alone().await;
        let mut command = self.command();
        let line = asked
            .line()
            .map_err(|e| Failure::DidntStart(e.to_string()))?;
        let mut process =
            BotProcess::spawn(&mut command).map_err(|e| Failure::DidntStart(self.why_not(&e)))?;
        let (input, output, errors) = process.pipes();
        let (mut wrote, mut said) = (Wrote::default(), End::default());
        let give = async {
            if let Some(mut input) = input {
                // One that asks for nothing may be gone by now.
                let _ = input.write_all(line.as_bytes()).await;
            }
        };
        let run = async {
            let mut heard = pin!(async {
                tokio::join!(give, wrote.read(output), said.read(errors));
            });
            tokio::select! {
                () = &mut heard => process.ended().await,
                ended = process.ended() => {
                    // Something it left behind may hold these open for good.
                    let _ = timeout(LEFT_OPEN, &mut heard).await;
                    ended
                }
            }
        };
        let ended = timeout(limit, run)
            .await
            .map_err(|_| Failure::TooSlow(limit))?;
        let (wrote, errors) = (wrote.all().ok_or(Failure::TooMuch)?, said.text());
        match ended {
            Ok(status) if status.success() => Ok(Ran { wrote, errors }),
            Ok(status) => Err(Failure::Ended {
                how: status.to_string(),
                errors,
            }),
            Err(e) => Err(Failure::DidntStart(e.to_string())),
        }
    }

    /// Until no other helper is at it: the maker's AI checks the page while the panel runs, and
    /// both would be at the same notes. Only a folder that was linked has runs to wait for.
    async fn alone(&self) -> Option<File> {
        let turn = secrets::dir(&self.folder).join("turn");
        let mut how = File::options();
        let turn = how.create(true).truncate(false).write(true).open(turn);
        let turn = turn.ok()?;
        while let Err(TryLockError::WouldBlock) = turn.try_lock() {
            sleep(LOOK_AGAIN).await;
        }
        Some(turn)
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.run[0]);
        command
            .args(&self.run[1..])
            .current_dir(&self.folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // On Windows, Python writes the system's old encoding into a pipe otherwise.
            .env("PYTHONUTF8", "1");
        // A console of its own, which nobody sees: Ctrl-C and closing our window would reach
        // all that's on ours, also a game server the program started long ago.
        #[cfg(windows)]
        command.creation_flags(CREATE_NO_WINDOW);
        // Ours may hold a token or a password.
        for (name, _) in std::env::vars_os() {
            if is_ours(&name.to_string_lossy()) {
                command.env_remove(name);
            }
        }
        command
    }

    fn why_not(&self, e: &std::io::Error) -> String {
        match e.kind() {
            std::io::ErrorKind::NotFound => {
                format!("there's no {:?} on this computer.", self.run[0])
            }
            _ => format!("{e}."),
        }
    }
}

const NO_PYTHON: &str = "it needs Python 3, and there's none on this computer. Install it from \
     https://www.python.org/downloads (on Windows, tick \"Add python.exe to PATH\"), then try again.";

/// Whether an environment variable is for YAPP itself. Windows doesn't mind small letters.
fn is_ours(name: &str) -> bool {
    name.to_uppercase().starts_with("YAPP_")
}

fn is_python(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(name.trim_end_matches(".exe"), "python" | "python3" | "py")
}

/// The first Python 3 that runs: `name`, or what it's called elsewhere. On Windows a
/// `python3` that only opens the Store "exists" too, so each is asked which one it is.
async fn find_python(name: &str) -> Option<Vec<String>> {
    for python in [&[name][..], &["py", "-3"], &["python3"], &["python"]] {
        let mut ask = Command::new(python[0]);
        ask.args(&python[1..])
            .arg("--version")
            .stdin(Stdio::null())
            .kill_on_drop(true);
        let Ok(Ok(said)) = timeout(WHICH_PYTHON, ask.output()).await else {
            continue;
        };
        if said.status.success() && said.stdout.starts_with(b"Python 3") {
            return Some(python.iter().map(|&part| part.to_owned()).collect());
        }
    }
    None
}

/// All a program wrote, if it isn't more than an answer may be.
#[derive(Default)]
struct Wrote {
    all: Vec<u8>,
    too_much: bool,
}

impl Wrote {
    /// To the end also when it's too much, so that the program isn't stuck.
    async fn read(&mut self, from: Option<impl AsyncRead + Unpin>) {
        let Some(mut from) = from else { return };
        let mut part = vec![0; 8 * 1024];
        while let Ok(n @ 1..) = from.read(&mut part).await {
            self.too_much |= self.all.len() + n > ANSWER_BYTES;
            if !self.too_much {
                self.all.extend_from_slice(&part[..n]);
            }
        }
    }

    fn all(self) -> Option<Vec<u8>> {
        (!self.too_much).then_some(self.all)
    }
}

/// The end of what a program wrote.
#[derive(Default)]
struct End(VecDeque<u8>);

impl End {
    async fn read(&mut self, from: Option<impl AsyncRead + Unpin>) {
        let Some(mut from) = from else { return };
        let mut part = vec![0; 1024];
        while let Ok(n @ 1..) = from.read(&mut part).await {
            self.0.extend(&part[..n]);
            let over = self.0.len().saturating_sub(ERRORS_BYTES);
            self.0.drain(..over);
        }
    }

    fn text(mut self) -> String {
        let text = String::from_utf8_lossy(self.0.make_contiguous());
        text.trim().to_owned()
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use std::time::Instant;

    use yapp_domain::{ChannelId, UserId};

    use super::super::contract::Why;
    use super::*;

    const LONG: Duration = Duration::from_secs(10);

    fn asked() -> Asked {
        Asked {
            why: Why::Time,
            channel: ChannelId::new(),
            maker: UserId::new(),
            press: None,
            check: true,
        }
    }

    /// `script` for the shell, in a folder of its own.
    async fn run(script: &str, limit: Duration) -> Result<Ran, Failure> {
        let folder = tempfile::Builder::new()
            .prefix("my panel é")
            .tempdir()
            .unwrap();
        let line = ["sh", "-c", script].map(str::to_owned).to_vec();
        let program = Program::find(line, folder.path()).await.unwrap();
        program.once(&asked(), limit).await
    }

    #[tokio::test]
    async fn it_gets_a_line_in_its_folder_and_its_words_come_back() {
        let ran = run("cat; pwd; echo oops >&2", LONG).await.unwrap();
        let wrote = String::from_utf8(ran.wrote).unwrap();
        let mut lines = wrote.lines();
        let line: serde_json::Value = serde_json::from_str(lines.next().unwrap()).unwrap();
        assert_eq!(
            (&line["why"], &line["check"]),
            (&"time".into(), &true.into())
        );
        assert!(lines.next().unwrap().contains("my panel é"));
        assert_eq!(ran.errors, "oops");
        // One that doesn't read what it's given.
        let ran = run("exec <&-; echo '{}'", LONG).await.unwrap();
        assert_eq!(ran.wrote, b"{}\n");
    }

    #[tokio::test]
    async fn a_program_beside_its_toml_is_found_there() {
        use std::os::unix::fs::PermissionsExt as _;
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("go.sh");
        std::fs::write(&path, "#!/bin/sh\necho here\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let program = Program::find(vec!["./go.sh".into()], folder.path()).await;
        let ran = program.unwrap().once(&asked(), LONG).await.unwrap();
        assert_eq!(ran.wrote, b"here\n");
    }

    #[tokio::test]
    async fn what_stops_it_is_said() {
        let e = run("echo 'line 3: no such thing' >&2; exit 3", LONG).await;
        let Err(Failure::Ended { how, errors }) = e else {
            panic!("{e:?}");
        };
        assert!(how.contains('3'));
        assert_eq!(errors, "line 3: no such thing");
        let e = run(
            "yes 0123456789 | head -c 9000 >&2; echo end >&2; exit 1",
            LONG,
        )
        .await;
        let Err(Failure::Ended { errors, .. }) = e else {
            panic!("{e:?}");
        };
        assert!(errors.len() <= ERRORS_BYTES && errors.ends_with("end"));
        let much = "yes 0123456789 | head -c 200000";
        assert_eq!(run(much, LONG).await, Err(Failure::TooMuch));

        let nobody = vec!["yapp-no-such-program".to_owned()];
        let program = Program::find(nobody, Path::new(".")).await.unwrap();
        let e = program.once(&asked(), LONG).await.unwrap_err();
        assert!(
            e.to_string()
                .contains("there's no \"yapp-no-such-program\""),
            "{e}"
        );
    }

    /// Also when a check comes in the middle of the helper's run.
    #[tokio::test]
    async fn two_helpers_run_it_one_after_the_other() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join(".yapp")).unwrap();
        let script = "echo begins >> log; sleep 0.3; echo ends >> log";
        let line = ["sh", "-c", script].map(str::to_owned).to_vec();
        let program = Program::find(line, folder.path()).await.unwrap();
        let (one, two) = (asked(), asked());
        let (one, two) = tokio::join!(program.once(&one, LONG), program.once(&two, LONG));
        assert!(one.is_ok() && two.is_ok());
        let log = std::fs::read_to_string(folder.path().join("log")).unwrap();
        assert_eq!(log, "begins\nends\n".repeat(2));
    }

    /// One that hangs ends with everything it started. One that starts a game server and says
    /// so is done, also while that holds on to its output, and the server goes on.
    #[tokio::test]
    async fn only_what_it_leaves_by_itself_goes_on() {
        let folder = tempfile::tempdir().unwrap();
        let later = |name: &str| {
            let mark = folder.path().join(name);
            format!("(sleep 2; touch '{}') &", mark.display())
        };
        let started = Instant::now();
        let e = run(
            &format!("{} sleep 60", later("hung")),
            Duration::from_millis(500),
        )
        .await;
        assert_eq!(e, Err(Failure::TooSlow(Duration::from_millis(500))));
        let ran = run(&format!("{} echo done", later("server")), LONG)
            .await
            .unwrap();
        assert_eq!(ran.wrote, b"done\n");
        assert!(started.elapsed() < Duration::from_secs(2));
        tokio::time::sleep(Duration::from_millis(2_500)).await;
        let there = |name: &str| folder.path().join(name).exists();
        assert!(!there("hung") && there("server"));
    }

    #[test]
    fn what_yapp_keeps_in_the_environment_isnt_passed_on() {
        for name in ["YAPP_BOT_TOKEN", "YAPP_PASSWORD", "yapp_bot_token"] {
            assert!(is_ours(name), "{name}");
        }
        assert!(!is_ours("PATH") && !is_ours("MY_YAPP_THING"));
    }

    #[test]
    fn python_goes_by_many_names() {
        for name in ["python3", "python", "py", "Python3.exe"] {
            assert!(is_python(name), "{name}");
        }
        for name in ["python3.py", "pypy", "node", "./python-panel"] {
            assert!(!is_python(name), "{name}");
        }
    }
}
