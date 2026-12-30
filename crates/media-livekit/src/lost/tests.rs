use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use super::*;

const AIRPODS: &str = "{0.0.0}.{airpods}";
const LAPTOP: &str = "{0.0.0}.{laptop}";

/// Windows with its devices, and libwebrtc's device module on one of them, which behaves as
/// its source says: its thread ends when the device goes, and it goes on saying it runs.
#[derive(Default)]
struct Pretend {
    /// The devices there are, the default first.
    present: Vec<&'static str>,
    picked: Option<&'static str>,
    gone: HashMap<String, u64>,
    set_up: bool,
    /// libwebrtc asked for it, whether or not it could be opened.
    meant: bool,
    /// The device sound really goes through.
    sounds_on: Option<&'static str>,
    /// Pieces of sound that went through, as many as in half a second between two looks.
    through: u64,
    /// Its thread ends right after each start.
    ends_at_once: bool,
    switched: Option<Switched>,
    refuses: bool,
    restarts: u32,
}

#[derive(Clone, Default)]
struct Computer(Arc<Mutex<Pretend>>);

impl Computer {
    fn with(present: &[&'static str]) -> Self {
        let computer = Computer::default();
        computer.is().present = present.to_vec();
        computer
    }

    fn is(&self) -> MutexGuard<'_, Pretend> {
        self.0.lock().unwrap()
    }

    /// libwebrtc starts it by itself, as for a call's first voice or as you unmute. Where
    /// there is no device, that fails, and it isn't tried again.
    fn starts(&self) {
        let mut is = self.is();
        is.meant = true;
        is.sounds_on = is.wanted();
        is.set_up = is.sounds_on.is_some();
    }

    fn is_muted(&self) {
        let mut is = self.is();
        is.meant = false;
        is.set_up = false;
        is.sounds_on = None;
    }

    fn goes(&self, device: &str) {
        let mut is = self.is();
        is.present.retain(|d| *d != device);
        *is.gone.entry(device.to_owned()).or_default() += 1;
        if is.sounds_on == Some(device) {
            is.sounds_on = None;
        }
    }

    /// Back, and the default again.
    fn comes_back(&self, device: &'static str) {
        self.is().present.insert(0, device);
    }

    /// A Bluetooth headset between its modes, for music and for calls: no sound can go
    /// through for a moment, and libwebrtc's thread ends. For Windows it was there all along.
    fn changes_mode(&self) {
        self.is().sounds_on = None;
    }

    fn sounds_on(&self) -> Option<&'static str> {
        self.is().sounds_on
    }

    fn restarts(&self) -> u32 {
        self.is().restarts
    }
}

impl Pretend {
    fn wanted(&self) -> Option<&'static str> {
        match self.picked {
            Some(pick) => self.present.iter().find(|d| **d == pick).copied(),
            None => self.present.first().copied(),
        }
    }
}

impl Endpoint for Computer {
    fn wanted(&mut self) -> Option<String> {
        self.is().wanted().map(str::to_owned)
    }

    fn times_gone(&mut self, id: &str) -> u64 {
        self.is().gone.get(id).copied().unwrap_or_default()
    }

    fn runs(&mut self) -> bool {
        self.is().set_up
    }

    fn meant(&mut self) -> bool {
        self.is().meant
    }

    fn through(&mut self) -> u64 {
        let mut is = self.is();
        if is.sounds_on.is_some() {
            is.through += 50;
        }
        is.through
    }

    fn switched(&mut self) -> Option<Switched> {
        self.is().switched.take()
    }

    fn restart(&mut self) -> Result<(), CallError> {
        let mut is = self.is();
        is.restarts += 1;
        is.set_up = !is.refuses;
        is.sounds_on = if is.refuses { None } else { is.wanted() };
        let started = is.sounds_on;
        if is.ends_at_once {
            is.sounds_on = None;
        }
        match started {
            Some(_) => Ok(()),
            None => Err(CallError::Devices("it didn't start".into())),
        }
    }
}

/// A call that plays, and what keeps it playing.
fn call_on(computer: &Computer) -> Reviver<Computer> {
    let mut reviver = Reviver::new(DeviceKind::Output, computer.clone());
    computer.starts();
    assert_eq!(reviver.look(), None);
    reviver
}

/// What was reported: out of range with AirPods, back again, and silence until you left the
/// call and joined again.
#[test]
fn a_headset_that_comes_back_into_range_is_heard_again() {
    let computer = Computer::with(&[AIRPODS]);
    let mut reviver = call_on(&computer);
    computer.goes(AIRPODS);
    for _ in 0..100 {
        assert_eq!(reviver.look(), None);
    }
    assert_eq!(computer.restarts(), 0, "nothing to start it on");
    computer.comes_back(AIRPODS);
    assert_eq!(computer.sounds_on(), None, "it doesn't come back by itself");
    assert_eq!(reviver.look(), None);
    assert_eq!(computer.sounds_on(), Some(AIRPODS));
}

#[test]
fn a_headset_back_before_the_next_look_is_heard_again_too() {
    let computer = Computer::with(&[AIRPODS]);
    let mut reviver = call_on(&computer);
    computer.goes(AIRPODS);
    computer.comes_back(AIRPODS);
    reviver.look();
    assert_eq!(computer.sounds_on(), Some(AIRPODS));
}

#[test]
fn without_a_pick_the_call_moves_to_the_default_and_back() {
    let computer = Computer::with(&[AIRPODS, LAPTOP]);
    let mut reviver = call_on(&computer);
    computer.goes(AIRPODS);
    reviver.look();
    assert_eq!(computer.sounds_on(), Some(LAPTOP));
    computer.comes_back(AIRPODS);
    reviver.look();
    assert_eq!(computer.sounds_on(), Some(AIRPODS));
    assert_eq!(computer.restarts(), 2);
}

#[test]
fn a_picked_headset_is_waited_for() {
    let computer = Computer::with(&[LAPTOP, AIRPODS]);
    computer.is().picked = Some(AIRPODS);
    let mut reviver = call_on(&computer);
    computer.goes(AIRPODS);
    reviver.look();
    assert_eq!(computer.restarts(), 0);
    computer.comes_back(AIRPODS);
    reviver.look();
    assert_eq!(computer.sounds_on(), Some(AIRPODS));
}

#[test]
fn a_device_that_stays_is_left_alone() {
    let computer = Computer::with(&[AIRPODS, LAPTOP]);
    let mut reviver = call_on(&computer);
    computer.goes(LAPTOP);
    computer.comes_back("{0.0.0}.{usb}");
    computer.is().present.swap(0, 1);
    for _ in 0..100 {
        assert_eq!(reviver.look(), None);
    }
    assert_eq!(computer.restarts(), 0);
}

/// Muted, or with nobody to hear yet: it opens what there is when it starts.
#[test]
fn what_doesnt_run_isnt_started() {
    let computer = Computer::with(&[AIRPODS]);
    let mut reviver = Reviver::new(DeviceKind::Input, computer.clone());
    computer.goes(AIRPODS);
    computer.comes_back(AIRPODS);
    assert_eq!(reviver.look(), None);
    assert_eq!(computer.restarts(), 0);
    computer.starts();
    assert_eq!(reviver.look(), None);
    assert_eq!(computer.restarts(), 0, "started after it came back");
}

/// A Bluetooth headset may be listed a moment before it can be opened.
#[test]
fn a_restart_that_fails_is_told_once_and_tried_until_it_works() {
    let computer = Computer::with(&[AIRPODS]);
    let mut reviver = call_on(&computer);
    computer.goes(AIRPODS);
    reviver.look();
    computer.comes_back(AIRPODS);
    computer.is().refuses = true;
    let failed = reviver.look();
    assert!(
        matches!(
            failed,
            Some(CallEvent::DeviceRestarted(DeviceKind::Output, Err(_)))
        ),
        "{failed:?}"
    );
    for _ in 0..100 {
        assert_eq!(reviver.look(), None, "told already");
    }
    let tries = computer.restarts();
    assert!((5..30).contains(&tries), "less and less often: {tries}");
    computer.is().refuses = false;
    let worked = (0..20).find_map(|_| reviver.look());
    assert_eq!(
        worked,
        Some(CallEvent::DeviceRestarted(DeviceKind::Output, Ok(())))
    );
    assert_eq!(computer.sounds_on(), Some(AIRPODS));
}

#[test]
fn a_switch_that_worked_isnt_done_again() {
    let computer = Computer::with(&[AIRPODS, LAPTOP]);
    let mut reviver = call_on(&computer);
    {
        let mut is = computer.is();
        is.picked = Some(LAPTOP);
        is.sounds_on = Some(LAPTOP);
        is.switched = Some(Switched::Reopened);
    }
    assert_eq!(reviver.look(), None);
    assert_eq!(reviver.look(), None);
    assert_eq!(computer.restarts(), 0);
}

/// The SDK's switch stops the device first, and leaves it stopped if the new one won't start.
#[test]
fn a_switch_that_left_it_silent_is_made_good() {
    let computer = Computer::with(&[AIRPODS]);
    let mut reviver = call_on(&computer);
    {
        let mut is = computer.is();
        is.set_up = false;
        is.sounds_on = None;
        is.switched = Some(Switched::Failed);
    }
    reviver.look();
    assert_eq!(computer.sounds_on(), Some(AIRPODS));
}

/// What was reported: muted for a while with AirPods, and nobody to be heard after unmuting.
#[test]
fn a_headset_that_changes_mode_is_heard_again() {
    let computer = Computer::with(&[AIRPODS, LAPTOP]);
    let mut reviver = call_on(&computer);
    computer.changes_mode();
    for _ in 0..STILL {
        assert_eq!(computer.sounds_on(), None, "it doesn't come back by itself");
        assert_eq!(reviver.look(), None);
    }
    assert_eq!(computer.sounds_on(), Some(AIRPODS));
    for _ in 0..100 {
        assert_eq!(reviver.look(), None);
    }
    assert_eq!(computer.restarts(), 1);
}

/// Unmuting opens the microphone, and a Bluetooth headset's takes a moment.
#[test]
fn what_just_started_gets_time_to_begin() {
    let computer = Computer::with(&[AIRPODS]);
    let mut reviver = Reviver::new(DeviceKind::Input, computer.clone());
    for _ in 0..100 {
        assert_eq!(reviver.look(), None, "muted");
    }
    computer.is().set_up = true;
    for _ in 1..STILL {
        assert_eq!(reviver.look(), None);
    }
    computer.starts();
    for _ in 0..100 {
        assert_eq!(reviver.look(), None);
    }
    assert_eq!(computer.restarts(), 0);
}

#[test]
fn one_that_stops_after_each_start_is_tried_less_and_less_often() {
    let computer = Computer::with(&[AIRPODS]);
    let mut reviver = call_on(&computer);
    computer.is().ends_at_once = true;
    computer.changes_mode();
    for _ in 0..100 {
        assert_eq!(reviver.look(), None);
    }
    let tries = computer.restarts();
    assert!((5..15).contains(&tries), "{tries}");
    computer.is().ends_at_once = false;
    for _ in 0..20 {
        reviver.look();
    }
    assert_eq!(computer.sounds_on(), Some(AIRPODS));
    // Once sound goes through again, the next time is as the first.
    computer.changes_mode();
    for _ in 0..STILL {
        reviver.look();
    }
    assert_eq!(computer.sounds_on(), Some(AIRPODS));
}

/// Nothing opens a microphone that you muted while it was to be started again.
#[test]
fn one_muted_before_the_next_try_is_left_alone() {
    let computer = Computer::with(&[AIRPODS]);
    let mut reviver = call_on(&computer);
    computer.is().ends_at_once = true;
    computer.changes_mode();
    while computer.restarts() < 3 {
        reviver.look();
    }
    for _ in 0..STILL {
        reviver.look();
    }
    computer.is_muted();
    for _ in 0..100 {
        assert_eq!(reviver.look(), None);
    }
    assert_eq!(computer.restarts(), 3);
}

/// Muted as the headset goes, and unmuted before it's back: there was nothing to open then.
#[test]
fn a_headset_that_was_away_as_you_unmuted_is_opened_when_its_back() {
    let computer = Computer::with(&[LAPTOP, AIRPODS]);
    computer.is().picked = Some(AIRPODS);
    let mut reviver = call_on(&computer);
    computer.is_muted();
    computer.goes(AIRPODS);
    assert_eq!(reviver.look(), None);
    computer.starts();
    for _ in 0..100 {
        assert_eq!(reviver.look(), None);
    }
    assert_eq!(computer.restarts(), 0, "nothing to start it on");
    computer.comes_back(AIRPODS);
    assert_eq!(computer.sounds_on(), None, "it doesn't come back by itself");
    assert_eq!(reviver.look(), None);
    assert_eq!(computer.sounds_on(), Some(AIRPODS));
    for _ in 0..100 {
        assert_eq!(reviver.look(), None);
    }
    assert_eq!(computer.restarts(), 1);
}

/// The call had nothing to open from its start.
#[test]
fn a_headset_that_comes_after_you_joined_is_opened() {
    let computer = Computer::with(&[]);
    let mut reviver = call_on(&computer);
    for _ in 0..100 {
        assert_eq!(reviver.look(), None);
    }
    computer.comes_back(AIRPODS);
    assert_eq!(reviver.look(), None);
    assert_eq!(computer.sounds_on(), Some(AIRPODS));
}

#[test]
fn one_muted_again_before_the_headset_is_back_stays_closed() {
    let computer = Computer::with(&[AIRPODS]);
    let mut reviver = call_on(&computer);
    computer.is_muted();
    computer.goes(AIRPODS);
    computer.starts();
    for _ in 0..100 {
        reviver.look();
    }
    computer.is_muted();
    computer.comes_back(AIRPODS);
    for _ in 0..100 {
        assert_eq!(reviver.look(), None);
    }
    assert_eq!(computer.restarts(), 0);
}
