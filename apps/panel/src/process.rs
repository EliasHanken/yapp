//! The process of a bot or of a panel's program, and stopping all of it.
//!
//! `cargo run` starts the bot as a child of its own, so killing the process `app dev`
//! started could leave the bot running with its token. On Unix the bot is started in
//! a process group of its own, and stopping it signals the whole group: `SIGTERM`, a
//! moment's grace, then `SIGKILL`. Being in its own group, it no longer gets the
//! terminal's Ctrl-C itself: [`Interrupts`] catches Ctrl-C (and `SIGTERM`) for `app
//! dev`, which stops the bot; a second Ctrl-C during the grace stops it at once. On
//! Windows a Ctrl-C reaches every process on the console, and a stop ends the whole
//! tree with `taskkill /T`.

use std::process::ExitStatus;
use std::time::Duration;

use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};

/// How long the bot has to finish after `SIGTERM`.
pub const GRACE: Duration = Duration::from_secs(3);

/// How often to see whether all it started is gone.
const LOOK_AGAIN: Duration = Duration::from_millis(20);

/// Whether anything of the group `id` still runs.
#[cfg(unix)]
fn is_there(id: Option<u32>) -> bool {
    let Some(id) = id.and_then(|id| i32::try_from(id).ok()) else {
        return false;
    };
    let gone = nix::errno::Errno::ESRCH;
    nix::sys::signal::killpg(nix::unistd::Pid::from_raw(id), None) != Err(gone)
}

/// Nothing there was asked to end, so nothing is waited for once the first is gone.
#[cfg(windows)]
fn is_there(_: Option<u32>) -> bool {
    false
}

/// The bot's running process (and on Unix its group).
#[derive(Debug)]
pub struct BotProcess {
    child: Child,
    /// Its process (and group) id, while it may still be running.
    id: Option<u32>,
}

impl BotProcess {
    /// Start `cmd` as the bot.
    pub fn spawn(cmd: &mut Command) -> std::io::Result<BotProcess> {
        #[cfg(unix)]
        cmd.process_group(0);
        let child = cmd.spawn()?;
        let id = child.id();
        Ok(BotProcess { child, id })
    }

    /// Its input, output and errors, those that `cmd` made pipes of. Once.
    pub fn pipes(&mut self) -> (Option<ChildStdin>, Option<ChildStdout>, Option<ChildStderr>) {
        let child = &mut self.child;
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    }

    /// Until it stops by itself; then whatever it left behind in its group goes too.
    pub async fn wait(&mut self) -> std::io::Result<ExitStatus> {
        let status = self.child.wait().await?;
        self.kill_group();
        Ok(status)
    }

    /// Until it stops by itself. What it started may go on: it's for the program to say how
    /// long that lives.
    pub async fn ended(&mut self) -> std::io::Result<ExitStatus> {
        let status = self.child.wait().await?;
        self.id = None;
        Ok(status)
    }

    /// Stop it: ask, give it [`GRACE`] (cut short by `hurry`), then kill whatever is left
    /// of it.
    pub async fn stop(&mut self, hurry: impl Future<Output = ()>) -> std::io::Result<ExitStatus> {
        self.terminate_group();
        let id = self.id;
        let all = async {
            // What it started was asked as well, and may take longer than it does.
            let _ = self.child.wait().await;
            while is_there(id) {
                tokio::time::sleep(LOOK_AGAIN).await;
            }
        };
        tokio::select! {
            () = all => {}
            () = tokio::time::sleep(GRACE) => {}
            () = hurry => {}
        }
        self.kill_group();
        self.child.wait().await
    }

    #[cfg(unix)]
    fn terminate_group(&self) {
        self.signal_group(nix::sys::signal::Signal::SIGTERM);
    }

    #[cfg(unix)]
    fn kill_group(&mut self) {
        self.signal_group(nix::sys::signal::Signal::SIGKILL);
        self.id = None;
    }

    #[cfg(unix)]
    fn signal_group(&self, signal: nix::sys::signal::Signal) {
        let Some(id) = self.id.and_then(|id| i32::try_from(id).ok()) else {
            return;
        };
        // The group may be gone already: nothing to do then.
        let _ = nix::sys::signal::killpg(nix::unistd::Pid::from_raw(id), signal);
    }

    #[cfg(windows)]
    fn terminate_group(&self) {
        // There's no gentle stop for a console tree: it isn't told, but it has the grace to
        // finish what it's at.
    }

    #[cfg(windows)]
    fn kill_group(&mut self) {
        if let Some(id) = self.id.take() {
            let _ = std::process::Command::new("taskkill")
                .args(["/T", "/F", "/PID", &id.to_string()])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
}

impl Drop for BotProcess {
    /// However `app dev` ends, the bot doesn't outlive it.
    fn drop(&mut self) {
        self.kill_group();
    }
}

/// Ctrl-C, and on Unix `SIGTERM` and closing the terminal's window, for as long as
/// `yapp-cli app dev` or `yapp-panel run` does: caught from the moment this is made, so none of
/// them can end it before it has stopped what it runs.
pub struct Interrupts {
    #[cfg(unix)]
    int: tokio::signal::unix::Signal,
    #[cfg(unix)]
    term: tokio::signal::unix::Signal,
    #[cfg(unix)]
    window: tokio::signal::unix::Signal,
}

impl Interrupts {
    pub fn new() -> std::io::Result<Interrupts> {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            Ok(Interrupts {
                int: signal(SignalKind::interrupt())?,
                term: signal(SignalKind::terminate())?,
                window: signal(SignalKind::hangup())?,
            })
        }
        #[cfg(not(unix))]
        Ok(Interrupts {})
    }

    /// The next one.
    pub async fn next(&mut self) {
        #[cfg(unix)]
        tokio::select! {
            _ = self.int.recv() => {}
            _ = self.term.recv() => {}
            _ = self.window.recv() => {}
        }
        #[cfg(not(unix))]
        {
            let _ = tokio::signal::ctrl_c().await;
        }
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;

    /// Whether process `pid` still exists.
    fn alive(pid: i32) -> bool {
        nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_ok()
    }

    /// Whether process `pid` is gone within two seconds (a killed orphan is reaped by
    /// init a moment later).
    async fn gone(pid: i32) -> bool {
        for _ in 0..100 {
            if !alive(pid) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    }

    async fn grandchild(script: &str) -> (BotProcess, i32, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "yapp-panel-proc-{}-{}",
            std::process::id(),
            nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let pidfile = dir.join("pid");
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg(script.replace("PIDFILE", &pidfile.display().to_string()));
        let bot = BotProcess::spawn(&mut cmd).unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let pid = loop {
            if let Some(pid) = std::fs::read_to_string(&pidfile)
                .ok()
                .and_then(|p| p.trim().parse::<i32>().ok())
            {
                break pid;
            }
            assert!(tokio::time::Instant::now() < deadline, "no grandchild");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        (bot, pid, dir)
    }

    fn nanos() -> u128 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    }

    /// As `cargo run` does: the bot is a child of the process `app dev` started.
    #[tokio::test]
    async fn stopping_the_bot_stops_what_it_started_too() {
        let (mut bot, pid, dir) = grandchild("sleep 600 & echo $! > PIDFILE; wait").await;
        assert!(alive(pid));
        bot.stop(std::future::pending()).await.unwrap();
        assert!(gone(pid).await, "the grandchild outlived the stop");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// `run = ["sh", "panel.sh"]`: the shell is gone at once, the program in it has notes.
    #[tokio::test]
    async fn what_it_started_has_the_grace_too() {
        let program = "trap \"sleep 0.4; echo saved > PIDFILE.notes; exit\" TERM
            echo $$ > PIDFILE; while :; do sleep 0.05; done";
        let (mut bot, pid, dir) = grandchild(&format!("sh -c '{program}' & wait")).await;
        let started = std::time::Instant::now();
        bot.stop(std::future::pending()).await.unwrap();
        assert!(started.elapsed() < GRACE);
        assert_eq!(
            std::fs::read_to_string(dir.join("pid.notes")).unwrap_or_default(),
            "saved\n"
        );
        assert!(!alive(pid));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_bot_that_ignores_sigterm_is_killed_after_the_grace() {
        let script = "trap '' TERM; (trap '' TERM; sleep 600) & echo $! > PIDFILE; wait";
        let (mut bot, pid, dir) = grandchild(script).await;
        let started = std::time::Instant::now();
        bot.stop(std::future::pending()).await.unwrap();
        assert!(started.elapsed() >= GRACE - Duration::from_millis(100));
        assert!(gone(pid).await);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn dropping_it_leaves_nothing_running() {
        let (bot, pid, dir) = grandchild("sleep 600 & echo $! > PIDFILE; wait").await;
        drop(bot);
        assert!(gone(pid).await);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
