//! Capturing the sound of one program: what is made for it, and looking after it while it runs.
//!
//! A tap copies what the app's processes play, a device that only this app sees carries it, and a
//! reader takes it from there ([`Reading`]). All three are let go of in turn, however it ends.
//! What comes goes on to the call by a thread of its own ([`super::came`]).
//!
//! Every [`LOOK_EVERY`] a thread looks how things stand ([`Following::look`]), as playout does
//! (`crate::playout`), rather than have Core Audio call us from threads of its own. It ends when
//! the app quits; a browser's helper that comes and goes doesn't end it. It's made anew when the
//! app plays from other processes, when the computer plays elsewhere or at another rate, and when
//! nothing comes any more, as after the computer slept.

use std::collections::HashMap;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use yapp_client_core::call::{CaptureEnd, Unheard};

use super::came::{Came, HandingOn};
use super::whose::{App, Us, find};
use super::{Mac, Object, Output, Process, Refused, Tapped};
use crate::capture::sound::{SoundOut, SoundSource};
use crate::capture::{Capture, CaptureError};

/// What a look costs is a few properties read, as in `crate::playout::POLL`.
const LOOK_EVERY: Duration = Duration::from_millis(500);

/// No piece came for this long though the program plays: the device stands still.
const STANDS_STILL: Duration = Duration::from_secs(2);

/// Nothing was ever to be heard for this long, though the program plays and the computer's sound
/// is on: the person is told that macOS may not allow it.
const NOTHING_COMES: Duration = Duration::from_secs(5);

/// How often it's made anew while nothing comes: what the person allows meanwhile may count only
/// for one made after that. Long enough to answer macOS's own question first.
const TRY_AGAIN: Duration = Duration::from_secs(15);

/// What's quieter for this long counts as silent, to say that the computer's sound is off.
const SILENT_FOR: Duration = Duration::from_secs(1);

/// Making it anew has failed for this long: it's over.
const GIVE_UP: Duration = Duration::from_secs(10);

/// The sound of the program that goes by `id` ([`App::id`]).
pub(super) struct ProgramTap<M> {
    mac: Arc<M>,
    id: u64,
}

impl<M> ProgramTap<M> {
    pub(super) fn new(mac: Arc<M>, id: u64) -> Self {
        ProgramTap { mac, id }
    }
}

impl<M: Mac> SoundSource for ProgramTap<M> {
    fn start(&self, out: SoundOut) -> Result<Capture, CaptureError> {
        let mut following =
            Following::begin(self.mac.clone(), self.id, out.clone(), Instant::now())?;
        let failed = |e: std::io::Error| CaptureError::Failed(e.to_string());
        let handing_on = HandingOn::begin(&following.came, out).map_err(failed)?;
        let (running, stopped) = channel::<()>();
        // Let go of on that thread, as soon as `running` goes: whoever stops it never waits for
        // Core Audio. If there's no thread to be had, here and now.
        std::thread::Builder::new()
            .name("yapp-program-sound".into())
            .spawn(move || {
                let _until_the_end = handing_on;
                while stopped.recv_timeout(LOOK_EVERY) == Err(RecvTimeoutError::Timeout) {
                    if following.look(Instant::now()).is_break() {
                        return;
                    }
                }
            })
            .map_err(failed)?;
        Ok(Capture::new(running))
    }
}

/// A tap of these `processes` and no others, ever. Which may be heard is ours to say, by where
/// each lies; a bundle ID anybody can give their program.
fn tap_of<M: Mac>(mac: &M, processes: &[Object]) -> Result<Tapped, Refused> {
    let mut plan = mac.plan_tap(processes)?;
    mac.only_these(&mut plan);
    if mac.goes_by_bundle(&plan) == Some(true) {
        return Err(Refused {
            what: "a tap of this program alone",
            status: 0,
        });
    }
    mac.make_tap(plan)
}

/// A tap, the device that carries it and its reader. Whatever was made of them is let go of when
/// this is dropped, the last first.
struct Reading<M: Mac> {
    mac: Arc<M>,
    tap: Object,
    device: Option<Object>,
    reader: Option<M::Reader>,
}

impl<M: Mac> Reading<M> {
    fn begin(mac: &Arc<M>, processes: &[Object], came: &Arc<Came>) -> Result<Self, Refused> {
        let tapped = tap_of(&**mac, processes)?;
        let mut reading = Reading {
            mac: mac.clone(),
            tap: tapped.tap,
            device: None,
            reader: None,
        };
        let device = mac.make_device(&tapped)?;
        reading.device = Some(device);
        reading.see_rate(came);
        let reader = mac.read(device, came.hears())?;
        mac.begin(device, reading.reader.insert(reader))?;
        Ok(reading)
    }

    /// The rate can change while it runs.
    fn see_rate(&self, came: &Came) {
        let rate = self.device.and_then(|d| self.mac.rate(d, self.tap));
        if let Some(rate) = rate {
            came.rate.store(rate, Ordering::Relaxed);
        }
    }
}

impl<M: Mac> Drop for Reading<M> {
    fn drop(&mut self) {
        if let Some(device) = self.device {
            if let Some(reader) = self.reader.take() {
                self.mac.end(device, reader);
            }
            self.mac.drop_device(device);
        }
        self.mac.drop_tap(self.tap);
    }
}

/// What a [`Reading`] was made for: another one is due once this changes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct MadeFor {
    processes: Vec<Object>,
    /// The device the computer plays on, and its rate.
    output: Option<(Object, u32)>,
}

/// One program's sound, being captured.
pub(super) struct Following<M: Mac> {
    mac: Arc<M>,
    us: Us,
    app: App,
    out: SoundOut,
    came: Arc<Came>,
    reading: Option<Reading<M>>,
    made_for: MadeFor,
    made_at: Instant,
    /// Making it anew has failed since then.
    failing_since: Option<Instant>,
    /// How many pieces, and loud ones, there were at the last look.
    counted: (u64, u64),
    /// When a piece last came from this reading, if one has.
    last_piece: Option<Instant>,
    last_loud: Instant,
    /// Something was heard, so macOS allows it.
    allowed: bool,
    /// Since when the program plays with the computer's sound on.
    on_since: Option<Instant>,
    /// Since when the computer's sound is off.
    off_since: Option<Instant>,
    said: Option<Unheard>,
    /// Whether a process is the app's, for those of which that can't change any more.
    settled: HashMap<Process, bool>,
}

impl<M: Mac> Following<M> {
    pub(super) fn begin(
        mac: Arc<M>,
        id: u64,
        out: SoundOut,
        now: Instant,
    ) -> Result<Self, CaptureError> {
        let gone = || CaptureError::Failed("that program doesn't play any more".into());
        let us = Us::of(&*mac);
        let app = find(&*mac, &us, id).ok_or_else(gone)?;
        let mut this = Following {
            mac,
            us,
            app,
            out,
            came: Arc::default(),
            reading: None,
            made_for: MadeFor::default(),
            made_at: now,
            failing_since: None,
            counted: (0, 0),
            last_piece: None,
            last_loud: now,
            allowed: false,
            on_since: None,
            off_since: None,
            said: None,
            settled: HashMap::new(),
        };
        let made_for = MadeFor {
            processes: this.processes(),
            output: this.mac.output().map(plays_on),
        };
        if made_for.processes.is_empty() {
            return Err(gone());
        }
        (this.make(made_for, now)).map_err(|e| CaptureError::Failed(e.to_string()))?;
        Ok(this)
    }

    /// The app's processes that have to do with sound now. Those of others are looked at only
    /// to tell that they aren't its own.
    fn processes(&mut self) -> Vec<Object> {
        let all = self.mac.processes();
        self.settled.retain(|process, _| all.contains(process));
        let mut ours = Vec::new();
        for process in all {
            let known = self.settled.get(&process).copied();
            if known.unwrap_or_else(|| self.is_ours(process)) {
                ours.push(process.object);
            }
        }
        ours.sort_unstable();
        ours
    }

    fn is_ours(&mut self, process: Process) -> bool {
        let about = self.mac.about(process.pid);
        let whose = self.us.whose_else(&*self.mac, process.pid, &about);
        let is_ours = whose.as_ref() == Some(&self.app);
        // One that is an app of its own stays that one, though it may leave the Dock. Any other
        // that lies in the app's bundle is asked about at every look: it may be an app inside
        // it that only starts, which the system doesn't call one yet.
        let is_an_app = about.is_app && whose.is_some();
        if is_an_app || self.app.cant_have(process.pid, &about) {
            self.settled.insert(process, is_ours);
        }
        is_ours
    }

    /// How many pieces came with something to hear.
    #[cfg(all(target_os = "macos", feature = "testing"))]
    pub(super) fn heard(&self) -> u64 {
        self.came.loud.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    fn hand_on(&self) {
        self.came.hand_on(&self.out);
    }

    /// Read from a new tap, in place of the one there is.
    fn make(&mut self, made_for: MadeFor, now: Instant) -> Result<(), Refused> {
        self.reading = None;
        self.last_piece = None;
        self.made_at = now;
        let reading = Reading::begin(&self.mac, &made_for.processes, &self.came)?;
        self.reading = Some(reading);
        self.made_for = made_for;
        self.failing_since = None;
        Ok(())
    }

    /// See how things stand `now`. Once it breaks, it's over and that was said.
    fn look(&mut self, now: Instant) -> ControlFlow<()> {
        let processes = self.processes();
        if processes.is_empty() && self.mac.open(&self.app).is_none() {
            return self.over(CaptureEnd::SourceClosed);
        }
        if self.came.unreadable.load(Ordering::Relaxed) {
            return self.over(CaptureEnd::Failed("its sound is in an unknown form".into()));
        }
        self.count(now);
        if let Some(reading) = &self.reading {
            reading.see_rate(&self.came);
        }
        let output = self.mac.output();
        let plays = processes.iter().any(|process| self.mac.plays(*process));
        let on = output.is_some_and(|output| !output.off);
        match plays && on {
            true => _ = self.on_since.get_or_insert(now),
            false => self.on_since = None,
        }
        match output.is_some_and(|output| output.off) {
            true => _ = self.off_since.get_or_insert(now),
            false => self.off_since = None,
        }
        self.say(self.unheard(now));

        let made_for = MadeFor {
            processes,
            output: output.map(plays_on),
        };
        // An app that has no process for it just now, as a browser between two songs, plays
        // nothing: what there is stays until it has one again.
        let due = self.reading.is_none()
            || made_for != self.made_for
            || plays && self.stands_still(now)
            || self.nothing_comes(now) && now - self.made_at >= TRY_AGAIN;
        if !due || made_for.processes.is_empty() {
            return ControlFlow::Continue(());
        }
        if let Err(e) = self.make(made_for, now) {
            tracing::warn!("a program's sound couldn't be taken up again: {e}");
            if now - *self.failing_since.get_or_insert(now) >= GIVE_UP {
                return self.over(CaptureEnd::Failed(e.to_string()));
            }
        }
        ControlFlow::Continue(())
    }

    /// What came since the last look.
    fn count(&mut self, now: Instant) {
        let pieces = self.came.pieces.load(Ordering::Relaxed);
        let loud = self.came.loud.load(Ordering::Relaxed);
        if pieces != self.counted.0 {
            self.last_piece = Some(now);
        }
        if loud != self.counted.1 {
            self.last_loud = now;
            self.allowed = true;
        }
        self.counted = (pieces, loud);
    }

    /// It gave something, and then no more, not even silence.
    fn stands_still(&self, now: Instant) -> bool {
        self.last_piece.is_some_and(|at| now - at >= STANDS_STILL)
    }

    fn nothing_comes(&self, now: Instant) -> bool {
        !self.allowed && self.on_since.is_some_and(|at| now - at >= NOTHING_COMES)
    }

    /// Why nobody hears it, or only the person doesn't, if that can be told.
    fn unheard(&self, now: Instant) -> Option<Unheard> {
        if let Some(off) = self.off_since {
            if now - self.last_loud >= SILENT_FOR {
                return Some(Unheard::OutputOff);
            }
            // Not what was on its way as it was turned off.
            if self.last_loud.saturating_duration_since(off) >= SILENT_FOR {
                return Some(Unheard::OnlyByYou);
            }
        }
        self.nothing_comes(now).then_some(Unheard::NothingComes)
    }

    fn say(&mut self, unheard: Option<Unheard>) {
        if self.said != unheard {
            self.said = unheard;
            self.out.unheard(unheard);
        }
    }

    fn over(&mut self, why: CaptureEnd) -> ControlFlow<()> {
        self.reading = None;
        self.out.ended(why);
        ControlFlow::Break(())
    }
}

/// Of an output, what a reading is made for.
fn plays_on(output: Output) -> (Object, u32) {
    (output.device, output.rate)
}

#[cfg(test)]
#[path = "tap_tests.rs"]
mod tests;
