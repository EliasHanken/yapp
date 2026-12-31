//! Random runs of what can happen between an owner's devices, a server and the agent's computer:
//! orders written within a second, held back, swapped, dropped and sent twice, clocks set forward
//! and back on both sides, a computer that stops between its two saves, a place that's lost or
//! brought back from a backup. After every step the rules at [`World::deliver`] have to hold.
//!
//! The normal run always goes the same way. A longer one with other luck:
//! `EVENTS_RUNS=1000000 EVENTS_SEED=7 cargo test --release -p yapp-agent-orders --test events`

// The shared helpers unwrap outside a `#[test]`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use proptest::prelude::*;
use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
use support::*;
use yapp_agent_orders::*;

/// Well inside the day's certificate, whichever way a clock is set.
const START: u64 = CERTIFICATE_ISSUED + 15_000;
const END: u64 = START + 20_000;
/// When the certificate of the stolen key was over: before every time that a clock shows here.
const STOLEN_UNTIL: u64 = START - 5_000;

#[derive(Debug, Clone, Copy)]
enum Which {
    /// The one that waits longest.
    Next,
    /// The one written last, before those that wait.
    Newest,
    /// Any that was ever written, also one that was delivered.
    Any(usize),
}

#[derive(Debug, Clone, Copy)]
enum Event {
    Write {
        device: usize,
        /// The app was installed anew and has forgotten its last order.
        anew: bool,
        /// With the day key of before, whose certificate ends soon after the start.
        old_key: bool,
    },
    Deliver {
        which: Which,
        /// The owner saw something else, so it's refused for a reason beside the memory.
        saw_something_else: bool,
        /// The computer stops when only the first place is saved.
        stops: bool,
    },
    Wait(u64),
    NoteTheTime,
    /// How far a clock is from the true time from now on.
    AgentClock(i64),
    DeviceClock(usize, i64),
    /// The owner says at the agent's computer that its clock is right now.
    ClockIsRight,
    /// The agent starts, and may mend what a stop between the saves left.
    Start,
    /// The owner says at the agent's computer that the two places may be joined.
    Join,
    Backup(usize),
    Lose(usize),
    BringBack(usize),
    /// Somebody has a day key that was over long ago, and signs with it.
    Flood,
}

/// Half of the runs are calm: orders close together, swapped and sent again, and clocks that move
/// by less than a minute. In the others everything happens, and much is refused for that.
fn events() -> impl Strategy<Value = Vec<Event>> {
    prop_oneof![
        prop::collection::vec(calm(), 1..30),
        prop::collection::vec(prop_oneof![calm(), wild()], 1..60),
    ]
}

fn calm() -> impl Strategy<Value = Event> {
    let device = || prop_oneof![3 => Just(0_usize), 1 => Just(1)];
    let which = prop_oneof![
        3 => Just(Which::Next),
        4 => Just(Which::Newest),
        4 => (0..64_usize).prop_map(Which::Any),
    ];
    let clock = prop::sample::select(vec![0, 0, 30, -30, 40, -50]);
    prop_oneof![
        8 => device().prop_map(|device| Event::Write { device, anew: false, old_key: false }),
        9 => which.prop_map(|which| Event::Deliver {
            which,
            saw_something_else: false,
            stops: false,
        }),
        2 => prop_oneof![3 => 1..4_u64, 1 => 4..70_u64].prop_map(Event::Wait),
        3 => (device(), clock).prop_map(|(device, off)| Event::DeviceClock(device, off)),
    ]
}

fn wild() -> impl Strategy<Value = Event> {
    let device = || 0..2_usize;
    let clock = || prop::sample::select(vec![0, 0, 0, 30, -59, 61, -61, 700, -700, 4_000, -4_000]);
    let any = || (0..64_usize).prop_map(Which::Any);
    let deliver = |saw_something_else, stops| {
        move |which| Event::Deliver {
            which,
            saw_something_else,
            stops,
        }
    };
    prop_oneof![
        1 => device().prop_map(|device| Event::Write { device, anew: true, old_key: false }),
        3 => device().prop_map(|device| Event::Write { device, anew: false, old_key: true }),
        1 => Just(Event::Flood),
        2 => any().prop_map(deliver(true, false)),
        2 => any().prop_map(deliver(false, true)),
        1 => (300..900_u64).prop_map(Event::Wait),
        1 => Just(Event::NoteTheTime),
        2 => clock().prop_map(Event::AgentClock),
        1 => (device(), clock()).prop_map(|(device, off)| Event::DeviceClock(device, off)),
        1 => Just(Event::ClockIsRight),
        3 => Just(Event::Start),
        2 => Just(Event::Join),
        2 => device().prop_map(Event::Backup),
        1 => device().prop_map(Event::Lose),
        2 => device().prop_map(Event::BringBack),
    ]
}

struct Written {
    order: SignedOrder,
    number: Number,
    previous: Option<Number>,
    device: usize,
    old_key: bool,
    issued: u64,
    /// By a clock that was right.
    honest: bool,
    delivered: bool,
    taken: bool,
    /// How the owner was told that this one isn't done.
    told_no: Option<&'static str>,
    /// The computer stopped while it took this one or the one after it. Nobody heard anything, and
    /// it may be remembered as not done.
    maybe_no: bool,
}

/// Made once for all runs, as P-256 is slow in a debug build.
struct Keys {
    /// The agent's computer, which trusts both devices.
    desk: Desk,
    /// The day key of before, and the one of now.
    of_devices: [[(DayKey, SignedDayCert); 2]; 2],
    stolen: (DayKey, SignedDayCert),
}

struct Device {
    clock: i64,
    last: Option<Number>,
    last_issued: u64,
    /// Which of its orders was taken last.
    last_taken: Option<usize>,
}

/// What really happened, beside what the agent's computer remembers of it.
struct World<'a> {
    keys: &'a Keys,
    devices: [Device; 2],
    /// The app keeps its rule that each order is issued later than the one before it.
    apps_keep_order: bool,
    disk: Disk,
    backups: [Option<Vec<u8>>; 2],
    /// The places differ because the computer stopped between the saves, and for no other reason.
    stopped: bool,
    now: u64,
    agent_clock: i64,
    /// The latest time that the agent's computer used.
    latest: u64,
    /// The latest it ever used. A place from a backup may still hold it, though the owner said since
    /// that it was wrong, and joining takes the later one.
    ever_latest: u64,
    /// What may be remembered as the latest time since places were joined.
    maybe_latest: u64,
    newest: u64,
    /// Up to this second more may be remembered than was done, as the computer stopped while it
    /// took an order or its places were joined. Which came last in it isn't known either.
    unsure_until: u64,
    written: Vec<Written>,
}

fn shows(now: u64, off: i64) -> u64 {
    now.checked_add_signed(off).unwrap()
}

impl World<'_> {
    fn new(keys: &Keys, apps_keep_order: bool) -> World<'_> {
        let device = || Device {
            clock: 0,
            last: None,
            last_issued: 0,
            last_taken: None,
        };
        World {
            keys,
            devices: [device(), device()],
            apps_keep_order,
            disk: Disk::connected(START),
            backups: [None, None],
            stopped: false,
            now: START,
            agent_clock: 0,
            latest: START,
            ever_latest: START,
            maybe_latest: 0,
            newest: 0,
            unsure_until: 0,
            written: Vec::new(),
        }
    }

    fn step(&mut self, event: Event) -> Result<(), String> {
        self.ever_latest = self.ever_latest.max(self.latest);
        let places_agree = self.disk.first.is_some() && self.disk.first == self.disk.second;
        match event {
            Event::Write {
                device,
                anew,
                old_key,
            } => self.write(device, anew, old_key),
            Event::Flood if places_agree => return self.flood(),
            Event::Deliver {
                which,
                saw_something_else,
                stops,
            } => {
                let waits = |w: &Written| !w.delivered;
                let index = match which {
                    Which::Next => self.written.iter().position(waits),
                    Which::Newest => self.written.iter().rposition(waits),
                    Which::Any(any) => any.checked_rem(self.written.len()),
                };
                if let Some(index) = index {
                    return self.deliver(index, saw_something_else, stops);
                }
            }
            Event::Wait(seconds) => self.now = (self.now + seconds).min(END),
            Event::NoteTheTime => {
                let shown = shows(self.now, self.agent_clock);
                if note_the_time(&mut self.disk, time(shown)).is_ok() {
                    self.latest = self.latest.max(shown);
                }
            }
            Event::AgentClock(off) => self.agent_clock = off,
            Event::DeviceClock(device, off) => self.devices[device].clock = off,
            Event::ClockIsRight => {
                let shown = shows(self.now, self.agent_clock);
                let set = |kept: &mut Kept| kept.set_clock_right(time(shown));
                if self.disk.change(set).is_ok() {
                    self.latest = shown;
                    self.maybe_latest = 0;
                }
            }
            Event::Start => {
                let mended = self.disk.join(Kept::after_a_stop_between_saves);
                if self.stopped && mended.is_err() {
                    return Err("a stop between the saves wasn't mended".to_owned());
                }
                self.stopped &= mended.is_err();
                if mended.is_ok() && !places_agree {
                    self.places_joined();
                }
            }
            Event::Join => {
                let joined = self.disk.join(Kept::join);
                self.stopped &= joined.is_err();
                if joined.is_ok() && !places_agree {
                    self.places_joined();
                }
            }
            Event::Backup(place) if places_agree => {
                self.backups[place].clone_from(&self.disk.first);
            }
            // One place at most is lost or old at a time. Both at once can't be noticed.
            Event::Lose(place) if places_agree => *self.disk.place(place) = None,
            Event::BringBack(place) if places_agree || self.disk.place(place).is_none() => {
                if let Some(backup) = &self.backups[place] {
                    *self.disk.place(place) = Some(backup.clone());
                }
            }
            Event::Backup(_) | Event::Lose(_) | Event::BringBack(_) | Event::Flood => {}
        }
        Ok(())
    }

    fn places_joined(&mut self) {
        self.unsure_until = self.unsure_until.max(self.newest);
        self.maybe_latest = self.ever_latest;
    }

    /// None of these is taken, and none leaves anything, or enough of them would fill the memory.
    fn flood(&mut self) -> Result<(), String> {
        let shown = shows(self.now, self.agent_clock);
        let size = |disk: &Disk| disk.first.as_ref().map(Vec::len);
        let before = size(&self.disk);
        let mut desk = self.keys.desk.clone();
        desk.certificate = self.keys.stolen.1.clone();
        desk.now = shown;
        // While its certificate held, and later than any order of the owner's.
        for (byte, issued) in [(1, STOLEN_UNTIL - 1), (2, END + 9_000)] {
            let order = OrderDraft {
                issued: time(issued),
                expires: time(issued + 600),
                number: Number::from_random([byte; 16]),
                ..draft()
            };
            let order = order.sign(&self.keys.stolen.0).unwrap();
            if desk.take(&order, &mut self.disk).is_ok() {
                return Err("an order by a key that's over was taken".to_owned());
            }
        }
        if shown + CLOCK_STEP_SECONDS >= self.latest {
            self.latest = self.latest.max(shown);
        }
        if size(&self.disk) != before {
            return Err("a flood by a key that's over left something".to_owned());
        }
        Ok(())
    }

    fn write(&mut self, index: usize, anew: bool, old_key: bool) {
        let device = &mut self.devices[index];
        let shown = shows(self.now, device.clock);
        let issued = if self.apps_keep_order {
            shown.max(device.last_issued + 1)
        } else {
            shown
        };
        let mut number = [0xee; 16];
        number[..8].copy_from_slice(&(self.written.len() as u64).to_be_bytes());
        let number = Number::from_random(number);
        let previous = device.last.filter(|_| !anew);
        let order = OrderDraft {
            issued: time(issued),
            expires: time(issued + 600),
            number,
            previous,
            ..draft()
        }
        .sign(&self.keys.of_devices[index][usize::from(!old_key)].0)
        .unwrap();
        device.last = Some(number);
        device.last_issued = issued;
        self.written.push(Written {
            order,
            number,
            previous,
            device: index,
            old_key,
            issued,
            honest: issued == self.now,
            delivered: false,
            taken: false,
            told_no: None,
            maybe_no: false,
        });
    }

    /// Delivers one, and checks that
    /// - none is taken twice,
    /// - none is taken that was refused before, or reported as missing,
    /// - none is taken after its time, by the latest clock used,
    /// - one that's in its turn, with clocks that are right, is always taken,
    /// - a device's orders of one second are taken only in the order they were written,
    /// - and, if the apps keep their rule, so are all of a device's orders, and none is reported as
    ///   missing that was taken.
    fn deliver(&mut self, index: usize, other: bool, stops: bool) -> Result<(), String> {
        let shown = shows(self.now, self.agent_clock);
        let in_its_turn = !other && self.is_in_its_turn(index);
        let one = &mut self.written[index];
        one.delivered = true;
        let mut desk = self.keys.desk.clone();
        desk.certificate = self.keys.of_devices[one.device][usize::from(!one.old_key)]
            .1
            .clone();
        desk.now = shown;
        if other {
            desk.last_said = LastSaid::Nothing;
        }
        let places_agree = self.disk.first.is_some() && self.disk.first == self.disk.second;
        self.disk.stops = stops && places_agree;
        let said = desk.take(&one.order, &mut self.disk);
        if places_agree && shown + CLOCK_STEP_SECONDS >= self.latest {
            self.latest = self.latest.max(shown);
        }
        if std::mem::take(&mut self.disk.stops) {
            // Nobody heard anything, and it may be remembered as taken.
            self.stopped = true;
            self.unsure_until = self.unsure_until.max(one.issued);
            let numbers = [Some(one.number), one.previous];
            for one in &mut self.written {
                one.maybe_no |= numbers.contains(&Some(one.number));
            }
            return Ok(());
        }
        let taken = match said {
            Ok(taken) => taken,
            Err(why) if in_its_turn => return Err(format!("{index} was in its turn: {why}")),
            // These say nothing about one order: no order works until somebody looked.
            Err(Refusal::MemoryUnavailable | Refusal::MemoryPlacesDiffer) => return Ok(()),
            Err(_) => {
                if !one.taken {
                    one.told_no.get_or_insert("refused");
                }
                return Ok(());
            }
        };
        let second = if one.issued == self.newest {
            "in the same second"
        } else {
            "issued later"
        };
        if one.taken {
            return Err(format!("{index} was taken twice"));
        }
        if let Some(how) = one.told_no {
            return Err(format!("{index} was taken after it was {how}, {second}"));
        }
        if self.latest >= one.issued + 600 {
            return Err(format!("{index} was taken after its time"));
        }
        one.taken = true;
        self.newest = one.issued;
        let before = self.devices[one.device].last_taken.replace(index);
        if let Some(before) = before.filter(|before| *before > index) {
            let same_second = self.written[before].issued == self.written[index].issued;
            if self.apps_keep_order || same_second {
                return Err(format!("{index} was taken after {before}, {second}"));
            }
        }
        if let Follows::AMissingOne(number) = taken.follows() {
            let missing = self.written.iter_mut().find(|w| w.number == number);
            let missing = missing.unwrap();
            if self.apps_keep_order && missing.taken {
                return Err(format!("{index} calls one missing that was taken"));
            }
            if !missing.taken {
                missing.told_no.get_or_insert("called missing");
            }
        }
        Ok(())
    }

    fn is_in_its_turn(&self, index: usize) -> bool {
        let one = &self.written[index];
        let last = self.devices[one.device]
            .last_taken
            .map(|i| &self.written[i]);
        let follows = match last {
            Some(last) if last.issued == one.issued => one.previous == Some(last.number),
            _ => true,
        };
        let clocks_are_right =
            one.honest && self.agent_clock == 0 && self.latest.max(self.maybe_latest) <= self.now;
        clocks_are_right
            && self.now < one.issued + 600
            && !one.old_key
            && !one.taken
            && one.told_no.is_none()
            && !one.maybe_no
            && one.issued > self.unsure_until
            && (one.issued > self.newest || one.issued == self.newest && follows)
            && self.disk.first.is_some()
            && self.disk.first == self.disk.second
    }
}

fn from_environment(name: &str) -> Option<u32> {
    let value = std::env::var(name).ok()?;
    Some(value.parse().expect("a number"))
}

#[test]
fn whatever_happens_the_rules_hold() {
    let config = Config {
        cases: from_environment("EVENTS_RUNS").unwrap_or(1_500),
        failure_persistence: None,
        ..Config::default()
    };
    let mut seed = [0; 32];
    seed[..4].copy_from_slice(&from_environment("EVENTS_SEED").unwrap_or(1).to_be_bytes());
    let (public, key, certificate) = second_device();
    let (_, key_again, certificate_again) = second_device();
    let second_device_again = (key_again, certificate_again);
    let keys = Keys {
        desk: Desk {
            devices: vec![device(), public],
            ..Desk::default()
        },
        of_devices: [
            [
                another_day(7, START - 30_000, START + 1_500),
                (day_key(), certify(&certificate_draft())),
            ],
            // Its key of before is left out: the same one twice.
            [second_device_again, (key, certificate)],
        ],
        stolen: another_day(8, START - 40_000, STOLEN_UNTIL),
    };
    let luck = TestRng::from_seed(RngAlgorithm::ChaCha, &seed);
    let events = (any::<bool>(), events());
    TestRunner::new_with_rng(config, luck)
        .run(&events, |(apps_keep_order, events)| {
            let mut world = World::new(&keys, apps_keep_order);
            for event in events {
                world.step(event).map_err(TestCaseError::fail)?;
            }
            Ok(())
        })
        .unwrap();
}
