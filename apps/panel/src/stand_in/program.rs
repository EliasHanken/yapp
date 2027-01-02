//! The game's own program at the stand-in table, with as much to say as a server lets it
//! (`apps/server/src/games/tables/program.rs`). What's wrong with it is kept apart from what's
//! wrong with the page: a page that's opened anew mends nothing here.

use std::fs::{File, TryLockError};
use std::future::pending;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, anyhow};
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, sleep, sleep_until};
use yapp_bot::games::{Happens, Says, To};
use yapp_protocol::game_tables::MOST_AT_A_TABLE;
use yapp_web_game::link::talk::Allowance;

use super::{Stand, wrong};
use crate::folder::{FILE, Panel};
use crate::link::Busy;
use crate::program::{Program, Stop};
use crate::{Output, game, secrets};

/// What a program says in a second in all, and to one seat, in bytes: as in YAPP.
const SAYS: f64 = 600.0;
const TO_ONE_SEAT: f64 = 256.0 * 1024.0;
const ROOM: Duration = Duration::from_secs(1);
/// What was wrong with the program before is over once it has run for so long.
const RUNS_WELL: Duration = Duration::from_secs(10);

const TOO_MUCH: &str = "The game's program says more than it may, so what it says comes late: 600 \
     messages in a second, and 256 KB to one player. Say only what changed.";

/// How much more the program may say now.
struct Limits {
    messages: Allowance,
    seats: [Allowance; MOST_AT_A_TABLE],
}

impl Limits {
    fn new() -> Limits {
        let seat = || Allowance::of(ROOM, (1e9, TO_ONE_SEAT));
        Limits {
            messages: Allowance::of(ROOM, (SAYS, 1e9)),
            seats: std::array::from_fn(|_| seat()),
        }
    }

    /// Waits until `says` may pass. Whether it had to.
    async fn turn(&mut self, says: &Says) -> bool {
        let (bytes, to) = match says {
            Says::Say { m, to, .. } => (m.len(), *to),
            Says::Now { m, .. } => (m.len(), To::All),
            Says::Forgot(_) => return false,
        };
        let seats = self.seats.iter_mut().zip(1u8..);
        let hears = seats.filter(|(_, seat)| match to {
            To::All => true,
            To::Seat(one) => one == *seat,
        });
        let each = hears.map(|(seat, _)| seat);
        let mut waited = false;
        for allowance in [&mut self.messages].into_iter().chain(each) {
            while let Some(wait) = allowance.wait_for(bytes, std::time::Instant::now()) {
                waited = true;
                sleep(wait).await;
            }
        }
        waited
    }
}

impl Stand {
    /// Keep the game's program going, if the folder has one.
    pub(super) async fn keep_program(self: &Arc<Self>, stop: &Stop, times: game::Times) {
        if !self.folder.join(FILE).exists() {
            return;
        }
        let program = async {
            // What's in the note may stand in it.
            let quoted = |why: String| anyhow!(wrong::quoted(&why));
            let note = Panel::in_folder(&self.folder).map_err(|e| quoted(format!("{e:#}")))?;
            let Some(run) = note.game else {
                return Ok(None);
            };
            let program = Program::find(run, &self.folder).await;
            let program = program.map_err(|e| quoted(e.to_string()))?;
            anyhow::Ok(Some((program.stopped_by(stop), self.alone()?)))
        };
        let (program, _held) = match program.await.context("The game's program isn't there") {
            Ok(Some(program)) => program,
            Ok(None) => return,
            Err(e) => {
                let why = format!("{e:#}");
                let why = why.trim_end_matches('.');
                return self.tell_of_program(format!("{why}. Then start yapp-panel play again."));
            }
        };
        (self.out)(format!(
            "It starts the game's program too: {}",
            program.line()
        ));
        self.held().has_program = true;
        let stand = Arc::clone(self);
        let ours: Output = Arc::new(move |line| stand.tell_of_program(line));
        let stand = Arc::clone(self);
        let its: Output = Arc::new(move |line: String| {
            // The maker reads all of it in the terminal.
            (stand.out)(line.clone());
            stand.keep_of_program(&wrong::errors(&line));
        });
        let (over, there) = (watch::Sender::new(false), watch::Sender::new(false));
        let line = |to, says| async move {
            let _here = ProgramHere::new(self, to);
            self.hears_program(says).await;
            pending().await
        };
        game::keep_started(&program, (&ours, &its), times, &over, &there, line).await;
    }

    async fn hears_program(&self, mut says: mpsc::Receiver<Says>) {
        let mut limits = Limits::new();
        let before = self.held().program_wrong.len();
        let well = Instant::now() + RUNS_WELL;
        let mut is_well = false;
        loop {
            let says = tokio::select! {
                says = says.recv() => says,
                () = sleep_until(well), if !is_well => {
                    is_well = true;
                    let mut held = self.held();
                    let before = before.min(held.program_wrong.len());
                    held.program_wrong.drain(..before);
                    continue;
                }
            };
            let Some(says) = says else {
                return;
            };
            if limits.turn(&says).await && self.keep_of_program(TOO_MUCH) {
                (self.out)(TOO_MUCH.to_owned());
            }
            let mut held = self.held();
            let goes = held.table.program_says(says);
            held.pass(goes);
        }
    }

    /// The program's notes are one helper's at a time: `yapp-panel run` may have it here already.
    /// A folder that was never linked has no place to say so, and no such helper.
    fn alone(&self) -> anyhow::Result<Option<File>> {
        let held = match secrets::open_lock(&self.folder, "running") {
            Ok(held) => held,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                let dir = secrets::dir(&self.folder);
                return Err(e).with_context(|| format!("{} can't be used", dir.display()));
            }
        };
        match held.try_lock() {
            Ok(()) => Ok(Some(held)),
            Err(TryLockError::WouldBlock) => {
                Err(anyhow::Error::from(Busy).context("Stop it there"))
            }
            Err(TryLockError::Error(e)) => Err(e).context("Can't tell whether it runs already"),
        }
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use yapp_domain::ProgramTableId;
    use yapp_server::games::tables;

    use super::*;

    #[test]
    fn it_has_the_limits_that_a_server_has() {
        assert_eq!(SAYS, tables::PROGRAM_SAYS);
        assert_eq!(TO_ONE_SEAT, tables::TO_ONE_SEAT as f64);
        assert_eq!(super::super::line::MOST_WAITS, tables::MOST_WAITS);
    }

    #[tokio::test(start_paused = true)]
    async fn what_was_wrong_with_it_is_over_once_it_runs_well() {
        let ports = super::super::Two { desk: 1, game: 2 };
        let stand = Stand::new("here".into(), ports, Arc::new(|_| {}));
        stand.keep_of_program("before");
        let (_says, hears) = mpsc::channel(1);
        let runs = stand.hears_program(hears);
        let looks = async {
            sleep(RUNS_WELL - Duration::from_secs(1)).await;
            assert_eq!(stand.held().program_wrong, ["before"]);
            stand.keep_of_program("since");
            sleep(Duration::from_secs(2)).await;
            assert_eq!(stand.held().program_wrong, ["since"]);
        };
        tokio::select! {
            () = runs => panic!("it goes on"),
            () = looks => {}
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_program_that_says_too_much_waits_its_turn() {
        let says = |to, bytes: usize| Says::Say {
            table: ProgramTableId::random(),
            to,
            m: "1".repeat(bytes),
        };
        let mut limits = Limits::new();
        let half = 128 * 1024;
        for _ in 0..2 {
            assert!(!limits.turn(&says(To::Seat(1), half)).await);
        }
        assert!(!limits.turn(&says(To::Seat(2), half)).await, "another seat");
        let more = limits.seats[0].wait_for(half, std::time::Instant::now());
        assert!(more.is_some(), "the first has to wait");
    }
}
