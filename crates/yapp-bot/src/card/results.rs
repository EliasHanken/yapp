//! Numbers and results that a program has, as rows of a card: how tests went, and things side by
//! side. They're words from somewhere else, so what doesn't fit is cut here: a card with one line
//! too long would be refused whole.

use std::time::Duration;

use serde_json::Number;
use yapp_domain::without_hidden_characters;
use yapp_protocol::chart::digits;
use yapp_protocol::panels::RowTone;

use crate::panel::{Point, Row};

/// What the server takes of a row's title, its note and its value, in characters.
const TITLE_CHARS: usize = 80;
const NOTE_CHARS: usize = 120;
const VALUE_CHARS: usize = 24;
/// Failed tests that are named. With the first row and the last they're fewer than a card holds.
const NAMED: usize = 20;
/// Decimals of a number beside its bar.
const DECIMALS: usize = 2;

/// How tests went ([`Card::tests`](super::Card::tests)): a build's, or any checks that pass or fail.
///
/// ```
/// # use std::time::Duration;
/// # use yapp_bot::{Card, Message, TestRun};
/// let run = TestRun::new(212)
///     .failed("an empty basket can't be paid", "expected 409, got 200")
///     .skipped(3)
///     .took(Duration::from_secs(64));
/// let message = Message::text("The build of `main` failed.").card(Card::new().tests(run));
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TestRun {
    passed: u32,
    named: Vec<(String, String)>,
    more_failed: u32,
    skipped: u32,
    took: Option<Duration>,
}

impl TestRun {
    /// So many passed, and none failed so far.
    pub fn new(passed: u32) -> TestRun {
        TestRun {
            passed,
            ..TestRun::default()
        }
    }

    /// One that failed, and in a few words why, which may be empty.
    pub fn failed(mut self, name: impl Into<String>, why: impl Into<String>) -> TestRun {
        self.named.push((name.into(), why.into()));
        self
    }

    /// So many more failed, whose names aren't known.
    pub fn more_failed(mut self, count: u32) -> TestRun {
        self.more_failed = count;
        self
    }

    pub fn skipped(mut self, count: u32) -> TestRun {
        self.skipped = count;
        self
    }

    pub fn took(mut self, time: Duration) -> TestRun {
        self.took = Some(time);
        self
    }

    /// A row for all of them, then one for each that failed. `key` begins their ids, which no
    /// other row of the card may have.
    pub(super) fn rows(self, key: &str) -> Vec<Row> {
        let named = u32::try_from(self.named.len()).unwrap_or(u32::MAX);
        let failed = named.saturating_add(self.more_failed);
        let ran = self.passed.saturating_add(failed);
        let (tone, title) = match (ran, failed) {
            (0, _) => (RowTone::Unsure, "No tests ran".to_owned()),
            (1, 0) => (RowTone::Good, "1 test passed".to_owned()),
            (_, 0) => (RowTone::Good, format!("All {ran} tests passed")),
            _ => (RowTone::Bad, format!("{failed} of {ran} tests failed")),
        };
        let passed = (failed > 0).then(|| format!("{} passed", self.passed));
        let skipped = (self.skipped > 0).then(|| format!("{} skipped", self.skipped));
        let notes: Vec<String> = passed.into_iter().chain(skipped).collect();
        let mut all = Row::new(format!("{key}-tests")).tone(tone).title(title);
        if !notes.is_empty() {
            all = all.note(notes.join(", "));
        }
        if let Some(took) = self.took {
            all = all.value(length(took));
        }
        let mut rows = vec![all];
        for (n, (name, why)) in self.named.into_iter().take(NAMED).enumerate() {
            let name = fitting(&name, TITLE_CHARS).unwrap_or_else(|| "A test".to_owned());
            let row = Row::new(format!("{key}-failed-{n}"))
                .tone(RowTone::Bad)
                .title(name);
            rows.push(match fitting(&why, NOTE_CHARS) {
                Some(why) => row.note(why),
                None => row,
            });
        }
        let told = u32::try_from(rows.len() - 1).unwrap_or(u32::MAX);
        if told > 0 && failed > told {
            let more = format!("and {} more failed", failed - told);
            rows.push(
                Row::new(format!("{key}-more"))
                    .tone(RowTone::Bad)
                    .title(more),
            );
        }
        rows
    }
}

/// A row for each of `things`, with its number and a bar as long as that is beside the largest.
/// Below zero there's no such length, so then there are no bars. `key` as for the tests.
pub(super) fn compared<P: Into<Point>>(
    key: &str,
    unit: &str,
    things: impl IntoIterator<Item = (impl Into<String>, P)>,
) -> Vec<Row> {
    let things: Vec<(String, Option<f64>)> = things
        .into_iter()
        .map(|(name, number)| {
            let number: Option<Number> = number.into().into_number();
            (name.into(), number.and_then(|number| number.as_f64()))
        })
        .collect();
    let numbers = || things.iter().filter_map(|(_, number)| *number);
    let largest = numbers().fold(0.0, f64::max);
    let has_bars = largest > 0.0 && numbers().all(|number| number >= 0.0);
    let row = |(n, (name, number)): (usize, &(String, Option<f64>))| {
        let name = fitting(name, TITLE_CHARS).unwrap_or_else(|| "–".to_owned());
        let row = Row::new(format!("{key}-thing-{n}")).title(name);
        let Some(number) = *number else {
            return row.value("–");
        };
        let value = format!("{} {unit}", digits(number, DECIMALS));
        let row = row.value(fitting(&value, VALUE_CHARS).unwrap_or_default());
        match has_bars {
            true => row.bar((number / largest * 100.0).round() as u64, 100),
            false => row,
        }
    };
    things.iter().enumerate().map(row).collect()
}

/// `text` on one line of `most` characters, with nothing hidden in it; none if nothing is left.
fn fitting(text: &str, most: usize) -> Option<String> {
    let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = without_hidden_characters(&text);
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if text.chars().count() <= most {
        return Some(text.to_owned());
    }
    let cut: String = text.chars().take(most - 1).collect();
    Some(format!("{}…", cut.trim_end()))
}

/// "0.4 s", "58 s", "1 min 4 s", "2 h 5 min".
fn length(took: Duration) -> String {
    let seconds = took.as_secs();
    match seconds {
        0..10 => format!("{} s", digits(took.as_secs_f64(), 1)),
        10..60 => format!("{seconds} s"),
        60..3600 => format!("{} min {} s", seconds / 60, seconds % 60),
        _ => format!("{} h {} min", seconds / 3600, seconds % 3600 / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_protocol::panels::PanelRow;

    fn rows(run: TestRun) -> Vec<PanelRow> {
        run.rows("a").into_iter().map(Row::into_row).collect()
    }

    fn first(run: TestRun) -> (Option<RowTone>, String, Option<String>) {
        let row = rows(run).remove(0);
        (row.tone, row.title.unwrap(), row.note)
    }

    #[test]
    fn the_first_row_says_how_it_went() {
        let good = Some(RowTone::Good);
        assert_eq!(
            first(TestRun::new(214)),
            (good, "All 214 tests passed".into(), None)
        );
        assert_eq!(
            first(TestRun::new(1).skipped(2)),
            (good, "1 test passed".into(), Some("2 skipped".into()))
        );
        let failed = TestRun::new(212).failed("a", "").more_failed(1);
        assert_eq!(
            first(failed.skipped(3)),
            (
                Some(RowTone::Bad),
                "2 of 214 tests failed".into(),
                Some("212 passed, 3 skipped".into())
            )
        );
    }

    /// Nothing that ran isn't a success.
    #[test]
    fn no_tests_arent_a_tick() {
        let (tone, title, _) = first(TestRun::new(0).skipped(4));
        assert_eq!(
            (tone, title.as_str()),
            (Some(RowTone::Unsure), "No tests ran")
        );
    }

    #[test]
    fn each_that_failed_has_a_cross_and_the_rest_is_counted() {
        let run = (0..25).fold(TestRun::new(1), |run, n| {
            run.failed(format!("test {n}"), "why\nand\twhere")
        });
        let rows = rows(run.more_failed(5));
        assert_eq!(rows.len(), NAMED + 2);
        assert!(rows.iter().all(|row| row.tone == Some(RowTone::Bad)));
        assert_eq!(rows[1].note.as_deref(), Some("why and where"));
        assert_eq!(
            rows.last().unwrap().title.as_deref(),
            Some("and 10 more failed")
        );
        // Without a name to follow, the first row says it all.
        assert_eq!(super::tests::rows(TestRun::new(1).more_failed(5)).len(), 1);
    }

    #[test]
    fn what_doesnt_fit_is_cut() {
        let run = TestRun::new(0).failed("x".repeat(200), "\u{202e}\u{200b}");
        let row = rows(run).remove(1);
        let title = row.title.unwrap();
        assert_eq!(title.chars().count(), TITLE_CHARS);
        assert!(title.ends_with('…'));
        assert_eq!(row.note, None);
    }

    #[test]
    fn things_side_by_side_have_bars_by_the_largest() {
        let bars = |numbers: &[Option<f64>]| {
            let things = numbers.iter().map(|n| ("2.1", *n));
            let rows = compared("a", "ms", things).into_iter().map(Row::into_row);
            rows.map(|row| (row.value.unwrap(), row.bar))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            bars(&[Some(840.0), Some(420.0), None]),
            [
                ("840 ms".to_owned(), Some(100)),
                ("420 ms".to_owned(), Some(50)),
                ("–".to_owned(), None)
            ]
        );
        assert!(
            bars(&[Some(-1.0), Some(4.0)])
                .iter()
                .all(|(_, bar)| bar.is_none())
        );
        assert_eq!(bars(&[Some(0.0)]), [("0 ms".to_owned(), None)]);
    }

    #[test]
    fn a_time_reads_well() {
        let said = [400, 9_960, 58_000, 64_000, 7_500_000].map(Duration::from_millis);
        assert_eq!(
            said.map(length),
            ["0.4 s", "10 s", "58 s", "1 min 4 s", "2 h 5 min"]
        );
    }
}
