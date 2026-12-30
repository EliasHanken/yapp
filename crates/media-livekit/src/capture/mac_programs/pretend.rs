//! A Mac that is made up: programs, an output, and what is made of taps and devices. It gives a
//! sound only when a test has it do so.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard};

use super::whose::App;
use super::{About, Hear, Mac, Object, Open, Output, Part, Process, Refused, Tapped};

pub(super) const US: i32 = 1;

pub(super) const SPEAKERS: Output = Output {
    device: 500,
    rate: 48_000,
    off: false,
};

#[derive(Default)]
struct State {
    processes: Vec<Process>,
    playing: HashSet<Object>,
    about: HashMap<i32, About>,
    open: HashMap<App, Open>,
    /// The bundle ID of what lies at a path.
    bundles: HashMap<String, String>,
    by_bundle: Option<ByBundle>,
    output: Option<Output>,
    made: Object,
    /// Each tap there is, and what it's of.
    taps: HashMap<Object, Vec<Object>>,
    /// The taps that go on by bundle ID, and those they wait for.
    waiting: HashMap<Object, Vec<String>>,
    /// Each device there is, and the tap it carries.
    devices: HashMap<Object, Object>,
    readers: HashMap<Object, Hear>,
    running: HashSet<Object>,
    rate: Option<u32>,
    /// What it refuses to do.
    refuses: Option<&'static str>,
    done: Vec<&'static str>,
}

/// What this Mac's taps do about a process that ends: nothing before macOS 26, which is `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ByBundle {
    /// They go on by its bundle ID, unless told not to.
    UnlessToldNot,
    /// Whatever they're told.
    Always,
}

/// What a tap is to be of, and whether it goes on by bundle ID.
pub(super) struct Plan {
    of: Vec<Object>,
    by_bundle: Option<bool>,
}

/// The bundle ID of an app, or a helper, whose file this is.
fn named_after(file: &str) -> Option<String> {
    let inner = file.rsplit_once(".app/")?.0;
    let name = inner.rsplit('/').next()?;
    Some(format!(
        "com.example.{}",
        name.to_lowercase().replace(' ', "-")
    ))
}

pub(super) struct PretendMac(Mutex<State>);

impl Default for PretendMac {
    fn default() -> Self {
        PretendMac(Mutex::new(State {
            output: Some(SPEAKERS),
            rate: Some(48_000),
            by_bundle: Some(ByBundle::UnlessToldNot),
            made: 1_000,
            ..State::default()
        }))
    }
}

impl PretendMac {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }

    /// An app runs, with a window or without.
    pub(super) fn app(&self, pid: i32, bundle: &str, name: &str) {
        let file = format!("{bundle}/Contents/MacOS/main");
        self.runs(pid, &file, true);
        self.opened(App::Bundle(bundle.into()), name);
    }

    /// A process runs, known to Core Audio but silent. What lies in a bundle has a bundle ID,
    /// made of its name.
    pub(super) fn runs(&self, pid: i32, file: &str, is_app: bool) {
        let around = file.match_indices(".app/").map(|(at, _)| &file[..at + 4]);
        for path in around {
            let id = named_after(&format!("{path}/")).unwrap();
            (self.state().bundles.entry(path.into())).or_insert(id);
        }
        let about = About {
            file: Some(file.to_owned()),
            is_app,
            bundle: named_after(file),
        };
        self.runs_as(pid, about);
    }

    /// A process runs of which the system says just that. A tap that waits for its bundle ID
    /// takes it in, as macOS does.
    pub(super) fn runs_as(&self, pid: i32, about: About) {
        let mut state = self.state();
        let object = pid as Object + 100;
        state.processes.push(Process { object, pid });
        let State { waiting, taps, .. } = &mut *state;
        for (tap, ids) in waiting {
            if about.bundle.as_ref().is_some_and(|id| ids.contains(id)) {
                taps.get_mut(tap).unwrap().push(object);
            }
        }
        state.about.insert(pid, about);
    }

    /// The system says something else of a process now.
    pub(super) fn now_said(&self, pid: i32, change: impl FnOnce(&mut About)) {
        change(self.state().about.get_mut(&pid).unwrap());
    }

    /// The system finds that app open, and knows its name.
    pub(super) fn opened(&self, app: App, name: &str) {
        let name = Some(name.into());
        self.state().open.insert(app, Open { name });
    }

    /// The system doesn't find that app, though it runs.
    pub(super) fn isnt_found(&self, app: &App) {
        self.state().open.remove(app);
    }

    /// What lies at `path` has that bundle ID now, or nothing lies there any more.
    pub(super) fn lies_at(&self, path: &str, bundle: Option<&str>) {
        let bundles = &mut self.state().bundles;
        match bundle {
            Some(id) => bundles.insert(path.into(), id.into()),
            None => bundles.remove(path),
        };
    }

    pub(super) fn taps_go_on(&self, by_bundle: Option<ByBundle>) {
        self.state().by_bundle = by_bundle;
    }

    pub(super) fn plays_now(&self, pid: i32, plays: bool) {
        let object = pid as Object + 100;
        let mut state = self.state();
        match plays {
            true => state.playing.insert(object),
            false => state.playing.remove(&object),
        };
    }

    /// A process ends; if it was an app's own, the app is closed.
    pub(super) fn quit(&self, pid: i32) {
        self.plays_now(pid, false);
        let mut state = self.state();
        state.processes.retain(|process| process.pid != pid);
        let about = state.about.remove(&pid).unwrap();
        let object = pid as Object + 100;
        let State { waiting, taps, .. } = &mut *state;
        for (tap, of) in taps {
            let had = of.len();
            of.retain(|process| *process != object);
            if let (true, Some(ids)) = (of.len() < had, waiting.get_mut(tap)) {
                ids.extend(about.bundle.clone());
            }
        }
        if about.is_app {
            state.open.remove(&App::of(pid, &about).unwrap());
        }
    }

    pub(super) fn plays_on(&self, output: Option<Output>) {
        self.state().output = output;
    }

    pub(super) fn runs_at(&self, rate: Option<u32>) {
        self.state().rate = rate;
    }

    pub(super) fn refuses(&self, what: Option<&'static str>) {
        self.state().refuses = what;
    }

    /// What was done since this was last asked.
    pub(super) fn done(&self) -> Vec<&'static str> {
        std::mem::take(&mut self.state().done)
    }

    /// What the one tap there is, running, is of.
    pub(super) fn tapped(&self) -> Option<Vec<Object>> {
        let state = self.state();
        assert!(state.taps.len() <= 1, "one at a time");
        let (tap, of) = state.taps.iter().next()?;
        let (device, _) = state.devices.iter().find(|(_, carries)| *carries == tap)?;
        state.running.contains(device).then(|| of.clone())
    }

    /// Nothing of what was made is left.
    pub(super) fn is_clean(&self) -> bool {
        let state = self.state();
        state.taps.is_empty()
            && state.devices.is_empty()
            && state.readers.is_empty()
            && state.running.is_empty()
    }

    /// The device that runs gives `samples`, left and right in turn; does nothing without one.
    pub(super) fn gives(&self, samples: &[f32]) {
        let mut state = self.state();
        let Some(device) = state.running.iter().next().copied() else {
            return;
        };
        let part = Part {
            channels: 2,
            samples,
        };
        state.readers.get_mut(&device).unwrap()(&[part]);
    }

    fn does(&self, what: &'static str) -> Result<MutexGuard<'_, State>, Refused> {
        let mut state = self.state();
        if state.refuses == Some(what) {
            return Err(Refused { what, status: -1 });
        }
        state.done.push(what);
        Ok(state)
    }
}

impl Mac for PretendMac {
    type Plan = Plan;
    /// The device it reads.
    type Reader = Object;

    fn us(&self) -> i32 {
        US
    }

    fn processes(&self) -> Vec<Process> {
        self.state().processes.clone()
    }

    fn plays(&self, process: Object) -> bool {
        self.state().playing.contains(&process)
    }

    fn about(&self, pid: i32) -> About {
        self.state().about.get(&pid).cloned().unwrap_or_default()
    }

    fn bundle_at(&self, path: &str) -> Option<String> {
        self.state().bundles.get(path).cloned()
    }

    fn open(&self, app: &App) -> Option<Open> {
        self.state().open.get(app).cloned()
    }

    fn output(&self) -> Option<Output> {
        self.state().output
    }

    fn plan_tap(&self, processes: &[Object]) -> Result<Plan, Refused> {
        Ok(Plan {
            of: processes.to_vec(),
            by_bundle: self.state().by_bundle.map(|_| true),
        })
    }

    fn goes_by_bundle(&self, plan: &Plan) -> Option<bool> {
        plan.by_bundle
    }

    fn only_these(&self, plan: &mut Plan) {
        if self.state().by_bundle == Some(ByBundle::UnlessToldNot) {
            plan.by_bundle = Some(false);
        }
    }

    fn make_tap(&self, plan: Plan) -> Result<Tapped, Refused> {
        let mut state = self.does("a tap")?;
        state.made += 1;
        let tap = state.made;
        state.taps.insert(tap, plan.of);
        if plan.by_bundle == Some(true) {
            state.waiting.insert(tap, Vec::new());
        }
        let uid = tap.to_string();
        Ok(Tapped { tap, uid })
    }

    fn drop_tap(&self, tap: Object) {
        let mut state = self.does("no tap").unwrap();
        assert!(!state.devices.values().any(|carries| *carries == tap));
        assert!(state.taps.remove(&tap).is_some());
        state.waiting.remove(&tap);
    }

    fn make_device(&self, tap: &Tapped) -> Result<Object, Refused> {
        let mut state = self.does("a device")?;
        assert!(state.taps.contains_key(&tap.tap) && tap.uid == tap.tap.to_string());
        state.made += 1;
        let device = state.made;
        state.devices.insert(device, tap.tap);
        Ok(device)
    }

    fn drop_device(&self, device: Object) {
        let mut state = self.does("no device").unwrap();
        assert!(!state.readers.contains_key(&device));
        assert!(state.devices.remove(&device).is_some());
    }

    fn rate(&self, device: Object, tap: Object) -> Option<u32> {
        let state = self.state();
        assert_eq!(state.devices.get(&device), Some(&tap));
        state.rate
    }

    fn read(&self, device: Object, hear: Hear) -> Result<Object, Refused> {
        let mut state = self.does("a reader")?;
        state.readers.insert(device, hear);
        Ok(device)
    }

    fn begin(&self, device: Object, reader: &Object) -> Result<(), Refused> {
        let mut state = self.does("beginning")?;
        assert_eq!(device, *reader);
        state.running.insert(device);
        Ok(())
    }

    fn end(&self, device: Object, reader: Object) {
        let mut state = self.does("ending").unwrap();
        assert_eq!(device, reader);
        state.running.remove(&device);
        assert!(state.readers.remove(&device).is_some());
    }
}
