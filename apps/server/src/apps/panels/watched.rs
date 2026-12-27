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
use uuid::Uuid;
use yapp_domain::{InstallationId, SessionId, UserId, WorkspaceId};
use yapp_protocol::lines::Line;
use yapp_protocol::live_lines::{LINES_HELD, LINES_HELD_BYTES, LinesAnswer, LinesPart};

use super::lookers::{LOOKS_FOR, Place};

/// A sheet stays so long after the last one left: whoever only turned to another tab finds it
/// as it was.
const STAYS: Duration = Duration::from_secs(30);
/// Sheets on the whole server, those that only stay too.
const SHEETS: usize = 200;
/// Of one community: it can't take all there are.
const SHEETS_OF_ONE: usize = 40;
/// People at one sheet.
const PEOPLE: usize = 50;
/// Sheets one person looks at, on all their devices: nobody takes all there are.
const SHEETS_EACH: usize = 8;
/// What the lines of one frame may weigh, as JSON: well under
/// [`MAX_FRAME_BYTES`](yapp_protocol::gateway::MAX_FRAME_BYTES), which would end the connection.
const PART_BYTES: usize = 48 * 1024;

/// A sheet of a panel's page, as a path names it.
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

/// That sheet, for as long as its panel stays in the channel: one that's added again has another
/// `placement`, and nothing of what was sent there before.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct LiveSheet {
    pub at: SheetAt,
    pub placement: Uuid,
}

pub(super) type Device = (UserId, SessionId);

/// The sheets somebody looks at, or did a moment ago.
#[derive(Debug, Default)]
pub struct Watched(Mutex<Looking>);

#[derive(Debug, Default)]
struct Looking {
    sheets: HashMap<LiveSheet, Sheet>,
    /// Those being asked about, by a number.
    asked: HashMap<u64, Asked>,
    next_ask: u64,
}

#[derive(Debug)]
struct Asked {
    at: SheetAt,
    device: SessionId,
    turned_away: bool,
}

/// A device asks to look, until this is dropped. If it turns away while we find out whether it
/// may, it isn't let in after that.
#[derive(Debug)]
pub(super) struct Asking<'a> {
    watched: &'a Watched,
    id: u64,
    person: UserId,
    device: SessionId,
}

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        self.watched.lock().asked.remove(&self.id);
    }
}

#[derive(Debug)]
struct Sheet {
    community: WorkspaceId,
    /// Whose device it is, and when it last asked.
    by: HashMap<SessionId, (UserId, Instant)>,
    /// Goes up as people come and go, so that an app can tell which list of them is the newest.
    /// From the time, as [`Held::run`].
    rev: u64,
    /// Since when nobody looks.
    left: Option<Instant>,
    /// Goes up as it's opened to everyone or closed: what was sent in another turn than this
    /// one is for those who manage channels alone.
    turn: u64,
    lines: Held,
}

/// The newest lines of one run, each with its number.
#[derive(Default)]
struct Held {
    run: u64,
    /// The number the next line gets.
    next: u64,
    /// Up to this one they were sent while only those who manage channels might look.
    for_managers: u64,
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

/// Why a device isn't let in.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Refused {
    /// As many as may look do.
    Full,
    TurnedAway,
}

/// Nobody looks.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Nobody;

/// What a bot sent, as it's told.
#[derive(Debug)]
pub(super) struct Added {
    pub run: u64,
    pub part: LinesPart,
    pub watching: Watching,
}

/// Who looks at a sheet.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Watching {
    pub people: Vec<UserId>,
    /// The number of this list: a higher one is newer.
    pub rev: u64,
    pub devices: Vec<Device>,
}

/// Those who don't look any more.
#[derive(Debug)]
pub(super) struct Ended {
    pub devices: Vec<Device>,
    /// Of the list without them.
    pub rev: u64,
}

/// A number after `before`: the time in milliseconds, so that none comes back after a restart
/// either.
fn number_after(before: u64) -> u64 {
    let now = OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
    u64::try_from(now).unwrap_or(0).max(before + 1)
}

impl Held {
    /// With nothing in it, in a run after `before`.
    fn anew(before: u64) -> Held {
        Held {
            run: number_after(before),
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

    /// What's held after line `after` of `run`, or all of it if that's another run. Unless they
    /// may have `all`, what was sent for managers alone is as if it never came.
    fn since(&self, run: Option<u64>, after: u64, all: bool) -> Vec<LinesPart> {
        let has = if run == Some(self.run) { after } else { 0 };
        let after = if all { has } else { has.max(self.for_managers) };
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
        if parts.is_empty() && after > has {
            // Where it begins for them: the next line isn't one after a gap.
            parts.push(LinesPart {
                first: after + 1,
                ..LinesPart::default()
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

    fn watching(&self) -> Watching {
        let devices = self.by.iter().map(|(device, (who, _))| (*who, *device));
        Watching {
            people: self.people().into_iter().collect(),
            rev: self.rev,
            devices: devices.collect(),
        }
    }

    /// Only those devices `stay`, and since `now` nobody if none does. Whether anyone went, with
    /// all of theirs.
    fn keep(
        &mut self,
        now: Instant,
        mut stay: impl FnMut(&SessionId, UserId, Instant) -> bool,
    ) -> bool {
        let before = self.people().len();
        (self.by).retain(|device, (person, asked)| stay(device, *person, *asked));
        if self.by.is_empty() {
            self.left.get_or_insert(now);
        }
        let went = self.people().len() != before;
        if went {
            self.rev += 1;
        }
        went
    }
}

/// Room for one more of the sheets that `which` picks, of which there may be so many: if need be
/// that of one that only stays.
fn make_room(
    sheets: &mut HashMap<LiveSheet, Sheet>,
    most: usize,
    which: impl Fn(&Sheet) -> bool,
) -> Result<(), Refused> {
    let picked = || sheets.iter().filter(|(_, sheet)| which(sheet));
    if picked().count() < most {
        return Ok(());
    }
    let stays = picked().filter_map(|(at, sheet)| Some((sheet.left?, at)));
    let oldest = stays.min_by_key(|(left, _)| *left);
    let oldest = oldest.map(|(_, at)| at.clone()).ok_or(Refused::Full)?;
    sheets.remove(&oldest);
    Ok(())
}

impl Watched {
    fn lock(&self) -> MutexGuard<'_, Looking> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// `person` asks to look at `at` on their device.
    pub(super) fn asks(&self, at: &SheetAt, (person, device): Device) -> Asking<'_> {
        let mut looking = self.lock();
        let id = looking.next_ask;
        looking.next_ask += 1;
        let asked = Asked {
            at: at.clone(),
            device,
            turned_away: false,
        };
        looking.asked.insert(id, asked);
        Asking {
            watched: self,
            id,
            person,
            device,
        }
    }

    /// Those who are `asking` look at `sheet`, of a panel in `community`, from `now`. Whether
    /// they didn't yet.
    pub(super) fn look(
        &self,
        asking: &Asking,
        sheet: &LiveSheet,
        community: WorkspaceId,
        now: Instant,
    ) -> Result<bool, Refused> {
        let (person, device) = (asking.person, asking.device);
        let mut looking = self.lock();
        if (looking.asked.get(&asking.id)).is_none_or(|asked| asked.turned_away) {
            return Err(Refused::TurnedAway);
        }
        let sheets = &mut looking.sheets;
        let looks = |sheet: &Sheet| sheet.is_watched_by(person);
        let new = !sheets.get(sheet).is_some_and(looks);
        if new {
            let there = sheets.get(sheet).map_or(0, |sheet| sheet.people().len());
            let theirs = sheets.values().filter(|sheet| looks(sheet)).count();
            if there >= PEOPLE || theirs >= SHEETS_EACH {
                return Err(Refused::Full);
            }
        }
        if !sheets.contains_key(sheet) {
            make_room(sheets, SHEETS_OF_ONE, |one| one.community == community)?;
            make_room(sheets, SHEETS, |_| true)?;
        }
        let sheet = sheets.entry(sheet.clone()).or_insert_with(|| Sheet {
            community,
            by: HashMap::new(),
            rev: number_after(0),
            left: None,
            turn: number_after(0),
            lines: Held::anew(0),
        });
        sheet.by.insert(device, (person, now));
        sheet.left = None;
        if new {
            sheet.rev += 1;
        }
        Ok(new)
    }

    /// `device` turned away from the sheets that `which` picks. Those its person went from.
    pub(super) fn leave(
        &self,
        device: SessionId,
        which: impl Fn(&SheetAt) -> bool,
        now: Instant,
    ) -> Vec<LiveSheet> {
        let mut looking = self.lock();
        for asked in looking.asked.values_mut() {
            asked.turned_away |= asked.device == device && which(&asked.at);
        }
        let picked = (looking.sheets.iter_mut()).filter(|(sheet, _)| which(&sheet.at));
        picked
            .filter_map(|(at, sheet)| {
                let went = sheet.keep(now, |one, _, _| *one != device);
                went.then(|| at.clone())
            })
            .collect()
    }

    /// These `people` don't look at `sheet` any more, if any of them did.
    pub(super) fn end(
        &self,
        sheet: &LiveSheet,
        people: &HashSet<UserId>,
        now: Instant,
    ) -> Option<Ended> {
        let mut looking = self.lock();
        let sheet = looking.sheets.get_mut(sheet)?;
        let mut devices = Vec::new();
        let went = sheet.keep(now, |device, person, _| {
            let over = people.contains(&person);
            if over {
                devices.push((person, *device));
            }
            !over
        });
        went.then_some(Ended {
            devices,
            rev: sheet.rev,
        })
    }

    /// The panel that was placed so is gone, and all that's held of it.
    pub(super) fn forget(&self, placement: Uuid) {
        let mut looking = self.lock();
        (looking.sheets).retain(|sheet, _| sheet.placement != placement);
    }

    /// Forget those who haven't asked for a while, and the sheets that stayed long enough. The
    /// sheets someone went from.
    pub(super) fn sweep(&self, now: Instant) -> Vec<LiveSheet> {
        let sheets = &mut self.lock().sheets;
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

    /// The [turn](Sheet::turn) that `at` is in, if somebody looks at it.
    pub(super) fn turn(&self, at: &SheetAt) -> Option<u64> {
        let sheets = &self.lock().sheets;
        let looked = (sheets.iter()).find(|(sheet, one)| sheet.at == *at && !one.by.is_empty());
        looked.map(|(_, sheet)| sheet.turn)
    }

    /// `at` is about to be opened to everyone who reads the channel, or closed: what's held of
    /// it stays with those who manage channels.
    pub(super) fn turned(&self, at: &SheetAt) {
        let mut looking = self.lock();
        for (_, sheet) in looking.sheets.iter_mut().filter(|(one, _)| one.at == *at) {
            sheet.turn += 1;
            sheet.lines.for_managers = sheet.lines.next - 1;
        }
    }

    /// Those who look at a sheet, with it, that `which` picks.
    pub(super) fn who(
        &self,
        which: impl Fn(UserId, &LiveSheet) -> bool,
    ) -> Vec<(UserId, LiveSheet)> {
        let sheets = &self.lock().sheets;
        let mut picked = Vec::new();
        for (at, sheet) in sheets {
            let people = sheet.people().into_iter().filter(|who| which(*who, at));
            picked.extend(people.map(|who| (who, at.clone())));
        }
        picked
    }

    pub(super) fn watching(&self, sheet: &LiveSheet) -> Option<Watching> {
        self.lock().sheets.get(sheet).map(Sheet::watching)
    }

    /// The sheets of `installation`'s bot that somebody looks at.
    pub(super) fn of(&self, installation: InstallationId) -> HashSet<SheetAt> {
        let sheets = &self.lock().sheets;
        let watched = sheets.iter().filter(|(_, sheet)| !sheet.by.is_empty());
        let theirs = watched.filter(|(sheet, _)| sheet.at.place.installation == installation);
        theirs.map(|(sheet, _)| sheet.at.clone()).collect()
    }

    /// What `person` gets if they look at `sheet`: who does, and what's held after line `after`
    /// of `run`, or as much of that as they may have.
    pub(super) fn answer(
        &self,
        sheet: &LiveSheet,
        person: UserId,
        (run, after): (Option<u64>, u64),
        all: bool,
    ) -> Option<LinesAnswer> {
        let looking = self.lock();
        let sheet = looking.sheets.get(sheet)?;
        let watching = sheet.watching();
        (watching.people.contains(&person)).then(|| LinesAnswer::Live {
            run: sheet.lines.run,
            parts: sheet.lines.since(run, after, all),
            watching: watching.people,
            watching_rev: watching.rev,
        })
    }

    /// Hold the `lines` of `sheet`, in a new run if they `start` one: for everyone who looks
    /// later too, if it was `open` to them in `turn` and that's still the one it's in.
    pub(super) fn add(
        &self,
        sheet: &LiveSheet,
        (turn, open): (u64, bool),
        start: bool,
        skipped: u32,
        lines: Vec<Line>,
    ) -> Result<Added, Nobody> {
        let mut looking = self.lock();
        let watched = looking.sheets.get_mut(sheet);
        let sheet = watched.filter(|s| !s.by.is_empty()).ok_or(Nobody)?;
        if start {
            sheet.lines = Held::anew(sheet.lines.run);
        }
        let part = sheet.lines.add(u64::from(skipped), lines);
        if !open || turn != sheet.turn {
            sheet.lines.for_managers = sheet.lines.next - 1;
        }
        Ok(Added {
            run: sheet.lines.run,
            part,
            watching: sheet.watching(),
        })
    }
}

#[cfg(test)]
mod tests {
    use yapp_domain::ChannelId;

    use super::*;

    fn sheet(name: &str) -> LiveSheet {
        let place = Place {
            channel: ChannelId::new(),
            installation: InstallationId::new(),
            panel: "minecraft".into(),
        };
        let sheet = name.into();
        LiveSheet {
            at: SheetAt { place, sheet },
            placement: Uuid::now_v7(),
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

    impl Watched {
        /// Someone looks at a sheet of a community of its own.
        fn looks(&self, sheet: &LiveSheet, device: Device, now: Instant) -> Result<bool, Refused> {
            self.looks_in(WorkspaceId::new(), sheet, device, now)
        }

        fn looks_in(
            &self,
            community: WorkspaceId,
            sheet: &LiveSheet,
            device: Device,
            now: Instant,
        ) -> Result<bool, Refused> {
            self.look(&self.asks(&sheet.at, device), sheet, community, now)
        }

        fn leaves(&self, sheet: &LiveSheet, (_, device): Device, now: Instant) -> bool {
            !self.leave(device, |at| *at == sheet.at, now).is_empty()
        }

        /// Lines on a sheet that's open to everyone.
        fn adds(&self, sheet: &LiveSheet, lines: Vec<Line>) -> Result<Added, Nobody> {
            let turn = self.turn(&sheet.at).ok_or(Nobody)?;
            self.add(sheet, (turn, true), false, 0, lines)
        }

        /// The run, and what's held of it after a line.
        fn held(
            &self,
            sheet: &LiveSheet,
            run: Option<u64>,
            after: u64,
        ) -> Option<(u64, Vec<LinesPart>)> {
            let looking = self.lock();
            let held = &looking.sheets.get(sheet)?.lines;
            Some((held.run, held.since(run, after, true)))
        }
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
        assert_eq!(watched.adds(&log, said(["x"])).unwrap_err(), Nobody);
        let is_empty = || watched.lock().sheets.is_empty();
        assert!(is_empty(), "nothing is held for nobody");
        let (ada, bo) = (device(), device());
        assert_eq!(watched.looks(&log, ada, start), Ok(true));
        assert_eq!(watched.looks(&log, ada, after(start, 1)), Ok(false));
        watched.adds(&log, said(["x"])).unwrap();
        assert!(watched.leaves(&log, ada, after(start, 2)));
        assert!(!watched.leaves(&log, ada, after(start, 3)));
        assert_eq!(watched.adds(&log, said(["y"])).unwrap_err(), Nobody);
        assert_eq!(watched.sweep(after(start, 31)), []);
        // Back in time, she finds it as it was; and she looks for 90 s after she asked.
        let (run, parts) = watched.held(&log, None, 0).unwrap();
        assert_eq!(told(&parts), [(0, 1, 2)]);
        assert_eq!(watched.looks(&log, bo, after(start, 31)), Ok(true));
        assert_eq!(watched.sweep(after(start, 120)), []);
        assert_eq!(watched.sweep(after(start, 121)), std::slice::from_ref(&log));
        assert!(watched.turn(&log.at).is_none());
        assert_eq!(watched.held(&log, None, 0).unwrap().0, run);
        watched.sweep(after(start, 151));
        assert!(watched.held(&log, None, 0).is_none());
        assert!(is_empty());
    }

    #[test]
    fn a_panel_thats_added_again_has_other_sheets() {
        let (watched, now, before) = (Watched::default(), Instant::now(), sheet("log"));
        let again = LiveSheet {
            placement: Uuid::now_v7(),
            ..before.clone()
        };
        let (ada, bo) = (device(), device());
        watched.looks(&before, ada, now).unwrap();
        watched.adds(&before, said(["hers"])).unwrap();
        watched.looks(&again, bo, now).unwrap();
        assert_eq!(told(&watched.held(&again, None, 0).unwrap().1), []);
        // What we find out of the one that's gone leaves the other alone.
        let both = HashSet::from([ada.0, bo.0]);
        assert_eq!(watched.end(&before, &both, now).unwrap().devices, [ada]);
        assert_eq!(watched.watching(&again).unwrap().people, [bo.0]);
        watched.forget(before.placement);
        assert!(watched.held(&before, None, 0).is_none());
        assert!(watched.turn(&again.at).is_some());
    }

    #[test]
    fn a_later_list_of_who_looks_has_a_higher_number() {
        let (watched, now, log) = (Watched::default(), Instant::now(), sheet("log"));
        let (ada, bo) = (device(), device());
        let rev = || watched.watching(&log).unwrap().rev;
        watched.looks(&log, ada, now).unwrap();
        let first = rev();
        watched.looks(&log, ada, now).unwrap();
        watched.looks(&log, (ada.0, SessionId::new()), now).unwrap();
        assert!(!watched.leaves(&log, ada, now), "she still does elsewhere");
        assert_eq!(rev(), first, "the same people");
        watched.looks(&log, bo, now).unwrap();
        assert_eq!(rev(), first + 1);
        assert_eq!(
            watched.adds(&log, said(["x"])).unwrap().watching.rev,
            first + 1
        );
        let ended = watched.end(&log, &HashSet::from([bo.0]), now).unwrap();
        assert_eq!((ended.rev, rev()), (first + 2, first + 2));
        assert!(watched.end(&log, &HashSet::from([bo.0]), now).is_none());
        watched.sweep(after(now, 90));
        assert_eq!(rev(), first + 3);
    }

    #[test]
    fn who_turns_away_while_we_find_out_isnt_let_in() {
        let (watched, now, log, news) = (
            Watched::default(),
            Instant::now(),
            sheet("log"),
            sheet("news"),
        );
        let ada = device();
        let community = WorkspaceId::new();
        let (first, other) = (watched.asks(&log.at, ada), watched.asks(&news.at, ada));
        assert!(!watched.leaves(&log, ada, now));
        let again = watched.asks(&log.at, ada);
        let look = |asking: &Asking, sheet| watched.look(asking, sheet, community, now);
        assert_eq!(look(&first, &log), Err(Refused::TurnedAway));
        assert_eq!(look(&other, &news), Ok(true), "that was another sheet");
        assert_eq!(look(&again, &log), Ok(true), "she turned back to it");
        drop((first, other, again));
        assert!(watched.lock().asked.is_empty());
    }

    #[test]
    fn so_many_look_at_once_and_a_sheet_that_only_stays_makes_room() {
        let (watched, now, log) = (Watched::default(), Instant::now(), sheet("log"));
        let crowd: Vec<Device> = (0..PEOPLE).map(|_| device()).collect();
        for one in &crowd {
            assert_eq!(watched.looks(&log, *one, now), Ok(true));
        }
        assert_eq!(watched.looks(&log, device(), now), Err(Refused::Full));
        let another = (crowd[0].0, SessionId::new());
        assert_eq!(
            watched.looks(&log, another, now),
            Ok(false),
            "a second device"
        );

        let ada = device();
        let sheets: Vec<LiveSheet> = (0..SHEETS).map(|i| sheet(&i.to_string())).collect();
        for at in &sheets[..SHEETS_EACH] {
            assert_eq!(watched.looks(at, ada, now), Ok(true));
        }
        let ninth = &sheets[SHEETS_EACH];
        assert_eq!(watched.looks(ninth, ada, now), Err(Refused::Full));
        for at in &sheets[SHEETS_EACH..SHEETS - 1] {
            assert_eq!(watched.looks(at, device(), now), Ok(true));
        }
        let last = &sheets[SHEETS - 1];
        assert_eq!(watched.looks(last, device(), now), Err(Refused::Full));
        watched.leaves(&sheets[0], ada, now);
        assert_eq!(watched.looks(last, device(), now), Ok(true));
        assert!(watched.held(&sheets[0], None, 0).is_none());
        assert_eq!(watched.lock().sheets.len(), SHEETS);
    }

    #[test]
    fn one_community_leaves_room_for_the_others() {
        let (watched, now, theirs) = (Watched::default(), Instant::now(), WorkspaceId::new());
        let sheets: Vec<LiveSheet> = (0..=SHEETS_OF_ONE).map(|i| sheet(&i.to_string())).collect();
        let bo = device();
        watched.looks_in(theirs, &sheets[0], bo, now).unwrap();
        for at in &sheets[1..SHEETS_OF_ONE] {
            watched.looks_in(theirs, at, device(), now).unwrap();
        }
        let last = || watched.looks_in(theirs, &sheets[SHEETS_OF_ONE], device(), now);
        assert_eq!(last(), Err(Refused::Full));
        assert_eq!(watched.looks(&sheet("elsewhere"), device(), now), Ok(true));
        watched.leaves(&sheets[0], bo, now);
        assert_eq!(last(), Ok(true), "in place of the one that only stayed");
        assert!(watched.held(&sheets[0], None, 0).is_none());
    }

    #[test]
    fn lines_are_numbered_and_every_gap_is_told() {
        let (watched, now, log) = (Watched::default(), Instant::now(), sheet("log"));
        watched.looks(&log, device(), now).unwrap();
        let turn = watched.turn(&log.at).unwrap();
        let add = |start, skipped, lines| {
            let added = watched.add(&log, (turn, true), start, skipped, lines);
            added.unwrap()
        };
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
    fn whats_sent_while_a_sheet_is_closed_is_for_managers_alone() {
        let (watched, now, log) = (Watched::default(), Instant::now(), sheet("log"));
        let bo = device();
        watched.looks(&log, bo, now).unwrap();
        let turn = watched.turn(&log.at).unwrap();
        let add = |start, skipped, line, open| {
            let added = watched.add(&log, (turn, open), start, skipped, said([line]));
            added.unwrap().run
        };
        let parts = |run, after, all| {
            let answer = watched.answer(&log, bo.0, (run, after), all).unwrap();
            let LinesAnswer::Live { parts, .. } = answer else {
                panic!("{answer:?}")
            };
            told(&parts)
        };
        assert_eq!(parts(None, 0, false), []);
        add(false, 0, "a", false);
        let run = add(false, 5, "b", false);
        // Nothing yet, not even that something was; and the next line isn't one after a gap.
        assert_eq!(parts(None, 0, false), [(0, 8, 8)]);
        assert_eq!(parts(Some(run), 7, false), []);
        assert_eq!(parts(None, 0, true), [(0, 1, 2), (5, 7, 8)]);
        add(false, 3, "c", true);
        assert_eq!(parts(None, 0, false), [(3, 11, 12)]);
        assert_eq!(
            parts(Some(run), 1, false),
            [(3, 11, 12)],
            "a number he made up"
        );
        add(false, 0, "d", false);
        assert_eq!(
            parts(None, 0, false),
            [(0, 13, 13)],
            "closed and opened again"
        );
        add(true, 0, "e", true);
        assert_eq!(parts(None, 0, false), [(0, 1, 2)]);
    }

    /// It was open when the bot's lines came, and closed and opened again by the time they're
    /// held: who it's opened to gets what's sent from then on.
    #[test]
    fn a_line_from_before_it_was_closed_is_for_managers_alone() {
        let (watched, now, log) = (Watched::default(), Instant::now(), sheet("log"));
        let bo = device();
        watched.looks(&log, bo, now).unwrap();
        let sees = || {
            let answer = watched.answer(&log, bo.0, (None, 0), false).unwrap();
            let LinesAnswer::Live { parts, .. } = answer else {
                panic!("{answer:?}")
            };
            told(&parts)
        };
        watched.adds(&log, said(["held"])).unwrap();
        let before = watched.turn(&log.at).unwrap();
        watched.turned(&log.at);
        assert_eq!(sees(), [(0, 2, 2)], "nor what was held");
        (watched.add(&log, (before, true), false, 0, said(["late"]))).unwrap();
        assert_eq!(sees(), [(0, 3, 3)]);
        watched.adds(&log, said(["after"])).unwrap();
        assert_eq!(sees(), [(0, 3, 4)]);
        assert_eq!(watched.turn(&sheet("other").at), None);
    }

    #[test]
    fn the_newest_are_held_up_to_a_number_and_a_weight() {
        let (watched, now, log) = (Watched::default(), Instant::now(), sheet("log"));
        watched.looks(&log, device(), now).unwrap();
        for _ in 0..3 {
            let many = said((0..200).map(|i| i.to_string()));
            watched.adds(&log, many).unwrap();
        }
        let held = |after| told(&watched.held(&log, None, after).unwrap().1);
        assert_eq!(held(0), [(100, 101, 601)]);
        for _ in 0..10 {
            let long = said(vec!["x".repeat(400); 40]);
            watched.adds(&log, long).unwrap();
        }
        let looking = watched.lock();
        let held = &looking.sheets[&log].lines;
        assert!(held.bytes <= LINES_HELD_BYTES && held.bytes > LINES_HELD_BYTES - 500);
        assert_eq!(
            held.bytes,
            held.lines.iter().map(|(_, l)| l.len()).sum::<usize>()
        );
        assert!(
            !format!("{looking:?}").contains("xxx"),
            "no words when it's printed"
        );
    }
}
