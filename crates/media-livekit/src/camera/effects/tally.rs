//! How an effect went: numbers only, for the log and for the app to ask about, nothing of the
//! picture. Without them nobody can say afterwards why somebody looked poor in a call.

use std::time::{Duration, Instant};

use yapp_client_core::call::{CameraFinder, CameraFinding};

use super::finder::By;

/// How often the app hears how it goes, when nothing changes.
const EVERY: Duration = Duration::from_secs(10);
/// A wait longer than this in milliseconds isn't told apart.
const LONGEST: usize = 100;

/// One picture sent.
pub(super) struct Sent {
    pub(super) by: By,
    /// With an outline of its own.
    pub(super) own: bool,
    /// How long it waited for that.
    pub(super) waited: Duration,
    /// How strong the blur was; `None`: a picture behind you.
    pub(super) strength: Option<u8>,
    pub(super) size: (usize, usize),
}

pub(super) struct Tally {
    /// The picture sent last; when the first one was, and that one.
    last: Option<Sent>,
    from: Option<(Instant, Instant)>,
    pictures: u64,
    own: u64,
    to_beside: u32,
    to_ours: u32,
    /// How many pictures waited how many milliseconds.
    waits: [u32; LONGEST + 1],
    told: Option<Instant>,
}

impl Default for Tally {
    fn default() -> Self {
        Tally {
            last: None,
            from: None,
            pictures: 0,
            own: 0,
            to_beside: 0,
            to_ours: 0,
            waits: [0; LONGEST + 1],
            told: None,
        }
    }
}

impl Tally {
    /// A picture went out. What to tell the app, if it's time.
    pub(super) fn sent(&mut self, now: Instant, sent: Sent) -> Option<CameraFinding> {
        self.pictures += 1;
        self.own += u64::from(sent.own);
        self.waits[(sent.waited.as_millis() as usize).min(LONGEST)] += 1;
        self.from = Some((self.from.map_or(now, |(first, _)| first), now));
        let by = sent.by;
        let before = self.last.replace(sent).map(|before| before.by);
        if before.is_some_and(|before| before != by) {
            self.to_beside += u32::from(by == By::Beside);
            self.to_ours += u32::from(by == By::Ours);
            tracing::info!(from = ?before, to = ?by, "camera effect: who finds you");
        }
        let lately = |at| now.saturating_duration_since(at) < EVERY;
        if before == Some(by) && self.told.is_some_and(lately) {
            return None;
        }
        self.told = Some(now);
        self.finding()
    }

    fn finding(&self) -> Option<CameraFinding> {
        let last = self.last.as_ref()?;
        let (first, now) = self.from?;
        let long = now.saturating_duration_since(first).as_secs_f64();
        let rate = (self.pictures - 1) as f64 / long.max(0.001);
        Some(CameraFinding {
            finder: match last.by {
                By::Own => CameraFinder::System,
                By::Beside => CameraFinder::SystemBeside,
                By::Ours => CameraFinder::Yapp,
            },
            pictures: self.pictures,
            in_time: self.own,
            to_beside: self.to_beside,
            to_yapp: self.to_ours,
            median_wait: self.within(50),
            most_wait: self.within(95),
            strength: last.strength,
            size: (last.size.0 as u32, last.size.1 as u32),
            rate: rate.round() as u32,
        })
    }

    /// Within what time `share` of 100 pictures went on.
    fn within(&self, share: u64) -> Duration {
        let mut so_far = 0;
        let enough = |n: &u32| {
            so_far += u64::from(*n);
            so_far * 100 >= self.pictures * share
        };
        let ms = self.waits.iter().position(enough).unwrap_or(0);
        Duration::from_millis(ms as u64)
    }

    /// The effect is over: says how it went, and begins anew.
    pub(super) fn over(&mut self) {
        if self.last.is_some() {
            // Letting go of the one before says it.
            *self = Tally::default();
        }
    }
}

impl Drop for Tally {
    fn drop(&mut self) {
        let Some(went) = self.finding() else {
            return;
        };
        tracing::info!(
            finder = ?went.finder,
            pictures = went.pictures,
            in_time = went.in_time,
            to_beside = went.to_beside,
            to_ours = went.to_yapp,
            median_wait_ms = went.median_wait.as_millis() as u64,
            p95_wait_ms = went.most_wait.as_millis() as u64,
            strength = ?went.strength,
            width = went.size.0,
            height = went.size.1,
            rate = went.rate,
            "camera effect: how it went"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_micros(33_333);

    fn picture(by: By, own: bool, waited: u64) -> Sent {
        Sent {
            by,
            own,
            waited: Duration::from_millis(waited),
            strength: Some(50),
            size: (1280, 720),
        }
    }

    #[test]
    fn the_app_hears_who_finds_you_and_how_many_were_in_time() {
        let (mut tally, start) = (Tally::default(), Instant::now());
        let first = tally.sent(start, picture(By::Own, true, 1)).expect("first");
        assert_eq!((first.finder, first.rate), (CameraFinder::System, 0));
        for n in 2..=100 {
            let at = start + FRAME * (n - 1);
            let one = picture(By::Own, n <= 90, n.into());
            assert_eq!(tally.sent(at, one), None);
        }
        let at = start + FRAME * 100;
        let went = tally.sent(at, picture(By::Beside, false, 0));
        let went = went.expect("a change");
        assert_eq!(went.finder, CameraFinder::SystemBeside);
        assert_eq!((went.pictures, went.in_time, went.rate), (101, 90, 30));
        assert_eq!((went.to_beside, went.to_yapp), (1, 0));
        assert_eq!(went.median_wait, Duration::from_millis(50));
        assert_eq!(went.most_wait, Duration::from_millis(95));
        assert_eq!((went.strength, went.size), (Some(50), (1280, 720)));
        let late = tally.sent(at + EVERY, picture(By::Beside, false, 0));
        assert!(late.is_some(), "and every now and then");
    }

    #[test]
    fn it_begins_anew_when_the_effect_is_over() {
        let (mut tally, now) = (Tally::default(), Instant::now());
        tally.sent(now, picture(By::Own, true, 9));
        tally.sent(now, picture(By::Ours, false, 0));
        tally.over();
        assert_eq!(tally.finding(), None);
        let again = tally.sent(now, picture(By::Ours, false, 0)).expect("first");
        assert_eq!(
            (again.pictures, again.to_yapp),
            (1, 0),
            "no change of hands"
        );
    }
}
