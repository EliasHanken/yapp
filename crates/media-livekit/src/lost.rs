//! A microphone or speakers that went away under a call, opened again (Windows).
//!
//! Walk too far from the computer with a Bluetooth headset, and its devices are gone until
//! you're back. libwebrtc's Windows device module doesn't get over that. From its source
//! at the commit our prebuilt is built from (webrtc-sdk/webrtc a6e4448,
//! `modules/audio_device/win/audio_device_core_win.cc`):
//! - The thread that plays (`DoRenderThread`), and the one that captures
//!   (`DoCaptureThread`), end at the first error from the device ("thread has ended
//!   pre-maturely"). Nothing starts them again, whatever comes back.
//! - `Playing` and `PlayoutIsInitialized`, and the same for recording, go on saying yes,
//!   so libwebrtc doesn't start them either: the call stood silent until you left it and
//!   joined again.
//! - It opens the default device as it is then, and doesn't follow it to another.
//! - Once it failed to open a device it holds none, and refuses to start until one is
//!   set again. So each restart sets it, also when it's the default.
//! - It opens a device once, when the first voice comes or you unmute, and doesn't try
//!   again if that fails (`audio/audio_state.cc`): unmute while the headset is away, and
//!   nobody heard you once it was back.
//! - Both threads also end when the device says nothing for half a second
//!   (`WAIT_TIMEOUT`), or closes the stream, though it never went away. A Bluetooth headset
//!   likely does that as it changes between its mode for music and the one for calls, which
//!   it does as its microphone opens and closes: muting closes it, and unmuting opens it.
//!   (The end is in the source; that a headset causes it is concluded from a report: muted
//!   for a while with AirPods, and no voices after unmuting.)
//!
//! So while a call is up, a thread of ours looks every [`POLL`] at the device each kind
//! should be on ([`Endpoint::wanted`]) and starts it again there when that is another than
//! it was opened on, or when that one has been away meanwhile ([`Reviver`]). Windows says
//! when a device goes, so one that was back before the next look counts too. While there is
//! no such device, nothing is tried. It also starts one again that says it runs while no
//! sound has gone through it for [`STILL`] looks, whatever the reason, and one that was to
//! run and doesn't ([`Endpoint::meant`]) after as many. A restart that fails is told to
//! client-core once ([`CallEvent::DeviceRestarted`]) and tried again, as in
//! [`crate::playout`].
//!
//! With no pick, the call moves to whatever is Windows' default for calls meanwhile, such
//! as the computer's own speakers, and back again. With a pick, it waits for that one:
//! there's no way back to the default then (see [`crate::devices`]). Either is opened by its
//! id, never by a place in the list that has become another's (`device_by_id.h` in our
//! webrtc-sys).
//!
//! Tests never open a device: the logic runs against a pretend one below. What Windows says
//! is read by `windows.rs`, which nothing here runs.

use yapp_client_core::call::{CallError, CallEvent, DeviceKind};

use crate::devices::Switched;
use crate::playout::Backoff;

#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "windows")]
pub(crate) use windows::{Watching, default_for_calls, watch};

/// How many looks in a row nothing may go through a device that is to run before it's started
/// again: over a second. libwebrtc's threads give up after half a second without a word
/// from the device, and a start can take a while with a Bluetooth headset.
const STILL: u32 = 3;

/// The call's microphone or speakers: Windows and libwebrtc's device module in the app,
/// a pretend one in tests.
pub(crate) trait Endpoint {
    /// The device the call should be on now, by Windows' id for it; `None` while it isn't
    /// there.
    fn wanted(&mut self) -> Option<String>;
    /// How often the device `id` has gone away since the call began.
    fn times_gone(&mut self, id: &str) -> u64;
    /// Whether libwebrtc has it set up. It says so of one that stopped by itself, too.
    fn runs(&mut self) -> bool;
    /// Whether libwebrtc asked for it and hasn't stopped it since. If it doesn't run then,
    /// it couldn't be opened, and libwebrtc doesn't try again.
    fn meant(&mut self) -> bool;
    /// How much sound has gone through it, silence included: it grows while its thread lives.
    fn through(&mut self) -> u64;
    /// How a switch by the person went, if there was one since this was last asked.
    fn switched(&mut self) -> Option<Switched>;
    /// Stops it, and starts it on the device the call should be on. Blocks meanwhile.
    fn restart(&mut self) -> Result<(), CallError>;
}

/// A device, and how often it had gone away then.
#[derive(Debug, Clone, PartialEq, Eq)]
struct On {
    id: String,
    gone: u64,
}

/// Keeps one kind of device running, one look at a time.
pub(crate) struct Reviver<E> {
    kind: DeviceKind,
    endpoint: E,
    /// What it was opened on, as far as we know.
    on: Option<On>,
    /// It must start again: its device went, or the last try failed.
    owed: bool,
    backoff: Backoff,
    /// How much sound had gone through it at the last look.
    through: u64,
    /// Looks in a row at which it was to run and no more had.
    still: u32,
    /// What there was at the last look: something new is a new chance.
    seen: Option<On>,
    /// Why the last restart failed, as client-core was told.
    told: Option<String>,
}

impl<E: Endpoint> Reviver<E> {
    pub(crate) fn new(kind: DeviceKind, mut endpoint: E) -> Self {
        let on = there(&mut endpoint);
        // One from before this call says nothing about it.
        endpoint.switched();
        Reviver {
            kind,
            endpoint,
            seen: on.clone(),
            on,
            owed: false,
            backoff: Backoff::default(),
            through: 0,
            still: 0,
            told: None,
        }
    }

    /// Looks at the device, and restarts it if it must. Blocks while it does. Returns what
    /// client-core should hear: a failure once, and that it's over.
    pub(crate) fn look(&mut self) -> Option<CallEvent> {
        // Before anything is started: a device that goes while it starts counts as gone.
        let now = there(&mut self.endpoint);
        if now != self.seen {
            self.seen.clone_from(&now);
            self.backoff.reset();
        }
        let through = self.endpoint.through();
        if through != self.through {
            self.through = through;
            self.still = 0;
            if !self.owed {
                self.backoff.reset();
            }
        } else {
            self.still += 1;
        }
        match self.endpoint.switched() {
            Some(Switched::Reopened) => {
                self.on = now;
                self.owed = false;
                self.still = 0;
                return self.tell(Ok(()));
            }
            Some(Switched::Failed) => self.owed = true,
            None => {}
        }
        if !self.owed {
            if !self.endpoint.runs() {
                // It opens what is there when it starts.
                self.on.clone_from(&now);
                if !self.endpoint.meant() {
                    self.still = 0;
                    return None;
                }
            }
            if now == self.on && self.still < STILL {
                return None;
            }
            // One that only stands still is looked at anew each time: muted meanwhile, it's
            // left alone.
            self.owed = now != self.on;
        }
        // Nothing to start it on: wait for that.
        let now = now?;
        if !self.backoff.due() {
            return None;
        }
        tracing::info!(kind = ?self.kind, "a call's device went away, changed or stopped; restarting");
        let restarted = self.endpoint.restart();
        self.owed = restarted.is_err();
        // Whether it worked shows once sound goes through it: until then the next try, if
        // it takes one, is further off.
        self.backoff.failed();
        if restarted.is_ok() {
            self.on = Some(now);
            self.still = 0;
        }
        self.tell(restarted)
    }

    /// The event for `restarted`, if client-core doesn't know it yet.
    fn tell(&mut self, restarted: Result<(), CallError>) -> Option<CallEvent> {
        let restarted = restarted.map_err(|e| e.to_string());
        let failed = restarted.as_ref().err();
        if failed == self.told.as_ref() {
            return None;
        }
        self.told = failed.cloned();
        Some(CallEvent::DeviceRestarted(self.kind, restarted))
    }
}

/// The device the call should be on now, and how often it has gone away.
fn there(endpoint: &mut impl Endpoint) -> Option<On> {
    let id = endpoint.wanted()?;
    let gone = endpoint.times_gone(&id);
    Some(On { id, gone })
}

#[cfg(test)]
mod tests;
