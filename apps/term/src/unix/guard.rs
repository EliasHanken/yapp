//! What the outer process does about terminals and signals on macOS and Linux.

use std::io;
use std::process::Child;
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process};
use rustix::termios::{OptionalActions, Termios, tcgetattr, tcsetattr};
use signal_hook::consts::{SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP};

/// How long `inside` gets to end after a signal.
const LEAVE: Duration = Duration::from_secs(2);

/// How the person's terminal was.
pub struct Before(Termios);

impl Before {
    pub fn remember() -> io::Result<Before> {
        Ok(Before(tcgetattr(rustix::stdio::stdin())?))
    }

    pub fn put_back(&self) {
        let _ = tcsetattr(rustix::stdio::stdin(), OptionalActions::Now, &self.0);
    }
}

/// Signals to this process, which are meant for `inside`.
pub struct Signals(signal_hook::iterator::Signals);

impl Signals {
    pub fn catch() -> io::Result<Signals> {
        signal_hook::iterator::Signals::new([SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP])
            .map(Signals)
    }

    /// From now on, and those since they were caught.
    pub fn pass_on_to(mut self, inside: &Child) {
        let pid = Pid::from_child(inside);
        std::thread::spawn(move || {
            for signal in &mut self.0 {
                // Stopped, it would leave a terminal nobody can type in.
                if signal == SIGTSTP {
                    continue;
                }
                if let Some(signal) = Signal::from_named_raw(signal) {
                    let _ = kill_process(pid, signal);
                }
                std::thread::sleep(LEAVE);
                let _ = kill_process(pid, Signal::KILL);
            }
        });
    }
}
