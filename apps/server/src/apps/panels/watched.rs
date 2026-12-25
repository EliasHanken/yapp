//! The live sheets somebody looks at, and the newest lines of each
//! ([`super::live_lines`]). In memory only: nothing here is written down anywhere, and a sheet is
//! forgotten [`STAYS`] after the last one left. A restart forgets all of them, and each app asks
//! again within a minute.
//!
//! It knows who looks, not who may: that's asked of the database before anyone is let in here,
//! and again before each line.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use time::OffsetDateTime;
use yapp_domain::{InstallationId, SessionId, UserId};
use yapp_protocol::lines::Line;
use yapp_protocol::live_lines::{LINES_HELD, LINES_HELD_BYTES, LinesPart};

use super::lookers::{LOOKS_FOR, Place};

/// A sheet stays so long after the last one left: whoever only turned to another tab finds it
/// as it was.
const STAYS: Duration = Duration::from_secs(30);
/// Sheets on the whole server, those that only stay too.
const SHEETS: usize = 200;
/// People at one sheet.
const PEOPLE: usize = 50;
/// Sheets one person looks at, on all their devices: nobody takes all there are.
const SHEETS_EACH: usize = 8;
/// What the lines of one frame may weigh, as JSON: well under
/// [`MAX_FRAME_BYTES`](yapp_protocol::gateway::MAX_FRAME_BYTES), which would end the connection.
const PART_BYTES: usize = 48 * 1024;

/// A sheet of a panel's page.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct SheetAt {
    pub place: Place,
    pub sheet: String,
}

impl SheetAt {
    /// One number for it, to count by.
    pub(super) fn key(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.hash(&mut hasher);
        hasher.finish()
    }
}

pub(super) type Device = (UserId, SessionId);

/// The sheets somebody looks at, or did a moment ago.
#[derive(Debug, Default)]
pub struct Watched(Mutex<HashMap<SheetAt, Sheet>>);

#[derive(Debug)]
struct Sheet {
    /// Whose device it is, and when it last asked.
    by: HashMap<SessionId, (UserId, Instant)>,
    /// Since when nobody looks.
    left: Option<Instant>,
    lines: Held,
}

/// The newest lines of one run, each with its number.
#[derive(Default)]
struct Held {
    run: u64,
    /// The number the next line gets.
    next: u64,
    /// As JSON, so that what's held weighs what the limit says.
    lines: VecDeque<(u64, Box<str>)>,
    bytes: usize,
}

/// Never the lines, wherever this ends up.
impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Held(run {}, {} lines)", self.run, self.lines.len())
    }
}

/// As many as may look do.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Full;

/// Nobody looks.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Nobody;

/// What a bot sent, as it's told.
#[derive(Debug)]
pub(super) struct Added {
    pub run: u64,
    pub part: LinesPart,
    /// The devices that look.
    pub devices: Vec<Device>,
}

impl Held {
    /// With nothing in it, in a run after `before`: the time, so that none comes back after a
    /// restart either.
    fn anew(before: u64) -> Held {
        let now = OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
        Held {
            run: u64::try_from(now).unwrap_or(0).max(before + 1),
            next: 1,
            ..Held::default()
        }
    }

    /// Number `lines`, after `skipped` that never came, and hold the newest. Of more than fit a
    /// frame, the oldest are skipped too.
    fn add(&mut self, mut skipped: u64, mut lines: Vec<Line>) -> LinesPart {
        let (mut written, mut bytes) = (Vec::new(), 0);
        for line in lines.iter().rev().take(LINES_HELD) {
            let Ok(json) = serde_json::to_string(line) else {
                break;
            };
            // Its comma counts.
            bytes += json.len() + 1;
            if bytes > PART_BYTES {
                break;
            }
            written.push(json.into_boxed_str());
        }
        let left_out = lines.len() - written.len();
        lines.drain(..left_out);
        skipped += left_out as u64;
        let first = self.next + skipped;
        self.next = first + lines.len() as u64;
        for (number, json) in (first..).zip(written.into_iter().rev()) {
            self.bytes += json.len();
            self.lines.push_back((number, json));
        }
        while self.lines.len() > LINES_HELD || self.bytes > LINES_HELD_BYTES {
            let Some((_, json)) = self.lines.pop_front() else {
                break;
            };
            self.bytes -= json.len();
        }
        LinesPart {
            first,
            skipped,
            lines,
        }
    }

    /// What's held after line `after` of `run`, or all of it if that's another run.
    fn since(&self, run: Option<u64>, after: u64) -> Vec<LinesPart> {
        let after = if run == Some(self.run) { after } else { 0 };
        // The number that should come next.
        let mut expected = after.saturating_add(1).min(self.next);
        let mut parts: Vec<LinesPart> = Vec::new();
        for (number, json) in self.lines.iter().filter(|(number, _)| *number > after) {
            let Ok(line) = serde_json::from_str(json) else {
                continue;
            };
            match parts.last_mut() {
                Some(part) if *number == expected => part.lines.push(line),
                _ => parts.push(LinesPart {
                    first: *number,
                    skipped: number - expected,
                    lines: vec![line],
                }),
            }
            expected = number + 1;
        }
        if expected < self.next {
            parts.push(LinesPart {
                first: self.next,
                skipped: self.next - expected,
                lines: Vec::new(),
            });
        }
        parts
    }
}

impl Sheet {
    fn people(&self) -> BTreeSet<UserId> {
        self.by.values().map(|(person, _)| *person).collect()
    }

    /// Whether `person` looks, on whichever device.
    fn is_watched_by(&self, person: UserId) -> bool {
        self.by.values().any(|(who, _)| *who == person)
    }

    /// Only those `stay`, and since `now` nobody if none does. Whether anyone went.
    fn keep(
        &mut self,
        now: Instant,
        mut stay: impl FnMut(&SessionId, UserId, Instant) -> bool,
    ) -> bool {
        let before = self.by.len();
        (self.by).retain(|device, (person, asked)| stay(device, *person, *asked));
        if self.by.is_empty() {
            self.left.get_or_insert(now);
        }
        self.by.len() != before
    }
}

impl Watched {
    fn lock(&self) -> MutexGuard<'_, HashMap<SheetAt, Sheet>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// `person` looks at `at` on their device, from `now`. Whether they didn't yet.
    pub(super) fn look(
        &self,
        at: &SheetAt,
        (person, device): Device,
        now: Instant,
    ) -> Result<bool, Full> {
        let mut sheets = self.lock();
        let looks = |sheet: &Sheet| sheet.is_watched_by(person);
        let new = !sheets.get(at).is_some_and(looks);
        if new {
            let there = sheets.get(at).map_or(0, |sheet| sheet.people().len());
            let theirs = sheets.values().filter(|sheet| looks(sheet)).count();
            if there >= PEOPLE || theirs >= SHEETS_EACH {
                return Err(Full);
            }
        }
        if !sheets.contains_key(at) && sheets.len() >= SHEETS {
            // One that only stays makes room.
            let stays = sheets.iter().filter_map(|(at, s)| Some((s.left?, at)));
            let oldest = stays
                .min_by_key(|(left, _)| *left)
                .map(|(_, at)| at.clone());
            sheets.remove(&oldest.ok_or(Full)?);
        }
        let sheet = sheets.entry(at.clone()).or_insert_with(|| Sheet {
            by: HashMap::new(),
            left: None,
            lines: Held::anew(0),
        });
        sheet.by.insert(device, (person, now));
        sheet.left = None;
        Ok(new)
    }

    /// `device` turned away. Whether it looked.
    pub(super) fn leave(&self, at: &SheetAt, device: SessionId, now: Instant) -> bool {
        let mut sheets = self.lock();
        let sheet = sheets.get_mut(at);
        sheet.is_some_and(|sheet| sheet.keep(now, |one, _, _| *one != device))
    }

    /// These `people` don't look at `at` any more: the devices they did on.
    pub(super) fn end(&self, at: &SheetAt, people: &HashSet<UserId>, now: Instant) -> Vec<Device> {
        let mut sheets = self.lock();
        let mut gone = Vec::new();
        if let Some(sheet) = sheets.get_mut(at) {
            sheet.keep(now, |device, person, _| {
                let over = people.contains(&person);
                if over {
                    gone.push((person, *device));
                }
                !over
            });
        }
        gone
    }

    /// Forget those who haven't asked for a while, and the sheets that stayed long enough. The
    /// sheets someone went from.
    pub(super) fn sweep(&self, now: Instant) -> Vec<SheetAt> {
        let mut sheets = self.lock();
        let mut changed = Vec::new();
        for (at, sheet) in sheets.iter_mut() {
            let looks = |asked| now.saturating_duration_since(asked) < LOOKS_FOR;
            if sheet.keep(now, |_, _, asked| looks(asked)) {
                changed.push(at.clone());
            }
        }
        sheets.retain(|_, sheet| {
            let stays = |left| now.saturating_duration_since(left) < STAYS;
            sheet.left.is_none_or(stays)
        });
        changed
    }

    pub(super) fn is_watched(&self, at: &SheetAt) -> bool {
        self.lock()
            .get(at)
            .is_some_and(|sheet| !sheet.by.is_empty())
    }

    /// Everyone who looks at a sheet that `which` picks, with it.
    pub(super) fn who(&self, which: impl Fn(&SheetAt) -> bool) -> Vec<(UserId, SheetAt)> {
        let sheets = self.lock();
        let picked = sheets.iter().filter(|(at, _)| which(at));
        picked
            .flat_map(|(at, sheet)| sheet.people().into_iter().map(|who| (who, at.clone())))
            .collect()
    }

    pub(super) fn devices(&self, at: &SheetAt) -> Vec<Device> {
        self.lock().get(at).map_or_else(Vec::new, |sheet| {
            let devices = sheet.by.iter();
            devices.map(|(device, (who, _))| (*who, *device)).collect()
        })
    }

    /// The sheets of `installation`'s bot that somebody looks at.
    pub(super) fn of(&self, installation: InstallationId) -> HashSet<SheetAt> {
        let sheets = self.lock();
        let watched = sheets.iter().filter(|(_, sheet)| !sheet.by.is_empty());
        let theirs = watched.filter(|(at, _)| at.place.installation == installation);
        theirs.map(|(at, _)| at.clone()).collect()
    }

    /// The run of `at`, and what's held of it after line `after` of `run`.
    pub(super) fn held(
        &self,
        at: &SheetAt,
        run: Option<u64>,
        after: u64,
    ) -> Option<(u64, Vec<LinesPart>)> {
        let sheets = self.lock();
        let held = &sheets.get(at)?.lines;
        Some((held.run, held.since(run, after)))
    }

    /// Hold the `lines` of `at`, in a new run if they `start` one.
    pub(super) fn add(
        &self,
        at: &SheetAt,
        start: bool,
        skipped: u32,
        lines: Vec<Line>,
    ) -> Result<Added, Nobody> {
        let mut sheets = self.lock();
        let watched = sheets.get_mut(at).filter(|sheet| !sheet.by.is_empty());
        let sheet = watched.ok_or(Nobody)?;
        if start {
            sheet.lines = Held::anew(sheet.lines.run);
        }
        let part = sheet.lines.add(u64::from(skipped), lines);
        let devices = sheet.by.iter();
        Ok(Added {
            run: sheet.lines.run,
            part,
            devices: devices.map(|(device, (who, _))| (*who, *device)).collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use yapp_domain::ChannelId;

    use super::*;

    fn sheet(name: &str) -> SheetAt {
        SheetAt {
            place: Place {
                channel: ChannelId::new(),
                installation: InstallationId::new(),
                panel: "minecraft".into(),
            },
            sheet: name.into(),
        }
    }

    fn device() -> Device {
        (UserId::new(), SessionId::new())
    }

    fn after(start: Instant, seconds: u64) -> Instant {
        start + Duration::from_secs(seconds)
    }

    fn said(words: impl IntoIterator<Item = impl Into<String>>) -> Vec<Line> {
        words.into_iter().map(Line::plain).collect()
    }

    /// The numbers told of, from and to, and how many are gone before them.
    fn told(parts: &[LinesPart]) -> Vec<(u64, u64, u64)> {
        let told = parts.iter();
        told.map(|p| (p.skipped, p.first, p.first + p.lines.len() as u64))
            .collect()
    }

    #[test]
    fn a_sheet_stays_a_moment_and_then_its_lines_are_gone() {
        let (watched, start, log) = (Watched::default(), Instant::now(), sheet("log"));
        assert_eq!(watched.add(&log, true, 0, said(["x"])).unwrap_err(), Nobody);
        assert!(watched.lock().is_empty(), "nothing is held for nobody");
        let (ada, bo) = (device(), device());
        assert_eq!(watched.look(&log, ada, start), Ok(true));
        assert_eq!(watched.look(&log, ada, after(start, 1)), Ok(false));
        watched.add(&log, false, 0, said(["x"])).unwrap();
        assert!(watched.leave(&log, ada.1, after(start, 2)));
        assert!(!watched.leave(&log, ada.1, after(start, 3)));
        assert_eq!(
            watched.add(&log, false, 0, said(["y"])).unwrap_err(),
            Nobody
        );
        assert_eq!(watched.sweep(after(start, 31)), []);
        // Back in time, she finds it as it was; and she looks for 90 s after she asked.
        let (run, parts) = watched.held(&log, None, 0).unwrap();
        assert_eq!(told(&parts), [(0, 1, 2)]);
        assert_eq!(watched.look(&log, bo, after(start, 31)), Ok(true));
        assert_eq!(watched.sweep(after(start, 120)), []);
        assert_eq!(watched.sweep(after(start, 121)), std::slice::from_ref(&log));
        assert!(!watched.is_watched(&log));
        assert_eq!(watched.held(&log, None, 0).unwrap().0, run);
        watched.sweep(after(start, 151));
        assert!(watched.held(&log, None, 0).is_none());
        assert!(watched.lock().is_empty());
    }

    #[test]
    fn so_many_look_at_once_and_a_sheet_that_only_stays_makes_room() {
        let (watched, now, log) = (Watched::default(), Instant::now(), sheet("log"));
        let crowd: Vec<Device> = (0..PEOPLE).map(|_| device()).collect();
        for one in &crowd {
            assert_eq!(watched.look(&log, *one, now), Ok(true));
        }
        assert_eq!(watched.look(&log, device(), now), Err(Full));
        let another = (crowd[0].0, SessionId::new());
        assert_eq!(
            watched.look(&log, another, now),
            Ok(false),
            "a second device"
        );

        let ada = device();
        let sheets: Vec<SheetAt> = (0..SHEETS).map(|i| sheet(&i.to_string())).collect();
        for at in &sheets[..SHEETS_EACH] {
            assert_eq!(watched.look(at, ada, now), Ok(true));
        }
        assert_eq!(watched.look(&sheets[SHEETS_EACH], ada, now), Err(Full));
        for at in &sheets[SHEETS_EACH..SHEETS - 1] {
            assert_eq!(watched.look(at, device(), now), Ok(true));
        }
        let last = &sheets[SHEETS - 1];
        assert_eq!(watched.look(last, device(), now), Err(Full));
        watched.leave(&sheets[0], ada.1, now);
        assert_eq!(watched.look(last, device(), now), Ok(true));
        assert!(watched.held(&sheets[0], None, 0).is_none());
        assert_eq!(watched.lock().len(), SHEETS);
    }

    #[test]
    fn lines_are_numbered_and_every_gap_is_told() {
        let (watched, now, log) = (Watched::default(), Instant::now(), sheet("log"));
        watched.look(&log, device(), now).unwrap();
        let add = |start, skipped, lines| watched.add(&log, start, skipped, lines).unwrap();
        let first = add(true, 0, said(["a", "b", "c"]));
        assert_eq!(told(&[first.part]), [(0, 1, 4)]);
        assert_eq!(told(&[add(false, 10, said(["d"])).part]), [(10, 14, 15)]);
        assert_eq!(told(&[add(false, 2, vec![]).part]), [(2, 17, 17)]);
        let run = first.run;
        let since = |run, after| told(&watched.held(&log, run, after).unwrap().1);
        let all = [(0, 1, 4), (10, 14, 15), (2, 17, 17)];
        assert_eq!(since(None, 0), all);
        assert_eq!(since(Some(run - 1), 16), all, "another run's number");
        assert_eq!(since(Some(run), 2), [(0, 3, 4), (10, 14, 15), (2, 17, 17)]);
        assert_eq!(since(Some(run), 14), [(2, 17, 17)]);
        assert_eq!(since(Some(run), 16), []);
        assert_eq!(since(Some(run), u64::MAX), [], "more than there are");
        assert!(add(true, 0, vec![]).run > run);
        assert_eq!(since(Some(run), 16), []);
    }

    #[test]
    fn the_newest_are_held_up_to_a_number_and_a_weight() {
        let (watched, now, log) = (Watched::default(), Instant::now(), sheet("log"));
        watched.look(&log, device(), now).unwrap();
        for _ in 0..3 {
            let many = said((0..200).map(|i| i.to_string()));
            watched.add(&log, false, 0, many).unwrap();
        }
        let held = |after| told(&watched.held(&log, None, after).unwrap().1);
        assert_eq!(held(0), [(100, 101, 601)]);
        for _ in 0..10 {
            let long = said(vec!["x".repeat(400); 40]);
            watched.add(&log, false, 0, long).unwrap();
        }
        let sheets = watched.lock();
        let held = &sheets[&log].lines;
        assert!(held.bytes <= LINES_HELD_BYTES && held.bytes > LINES_HELD_BYTES - 500);
        assert_eq!(
            held.bytes,
            held.lines.iter().map(|(_, l)| l.len()).sum::<usize>()
        );
        assert!(
            !format!("{sheets:?}").contains("xxx"),
            "no words when it's printed"
        );
    }
}
