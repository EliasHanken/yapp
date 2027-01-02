//! A chart on a page ([`super::PanelPage::chart`]) or a card ([`crate::Card::chart`]), and what the server would say of it.

use std::time::Duration;

use serde_json::Number;
use time::OffsetDateTime;
use yapp_protocol::chart::{Chart as Drawn, ChartLimit, ChartShape, Series};

use super::page::in_utc;

const SERIES: std::ops::RangeInclusive<usize> = 1..=3;
const POINTS: std::ops::RangeInclusive<usize> = 2..=120;
const LONGEST_STEP: u32 = 31_536_000;
const LARGEST: f64 = 1e12;
const SMALLEST: f64 = 1e-300;

/// Numbers over time, as a line or as bars: memory, how wet the soil is, who came each week.
///
/// ```
/// # use std::time::Duration;
/// # use yapp_bot::{Chart, PanelPage};
/// # let an_hour_ago = time::OffsetDateTime::now_utc() - time::Duration::HOUR;
/// let memory = [Some(1_200), Some(1_900), None, Some(3_600)];
/// let chart = Chart::line("Memory", an_hour_ago, Duration::from_secs(20 * 60))
///     .unit("MB")
///     .limit(4_096, "Full")
///     .series("Server", memory);
/// assert!(PanelPage::new().chart(chart).problems().is_empty());
/// ```
///
/// - **A step without a number is `None`:** a gap in the line. Zero is a number.
/// - **The app chooses the axis,** colours and size, and always writes the ends of the axis.
///   With [`low`](Self::low) and [`high`](Self::high) it stays the same from page to page.
/// - **At most:** 8 charts on a page and one on a card, each with 3 series of 120 numbers. For a longer time take
///   longer steps, each with its highest number, so nothing short is lost.
/// - **No number** is further from zero than 1,000,000,000,000, nor nearer to it than 1e-300
///   unless it is zero.
/// - **An older server** knows no charts. They're left out of the page there, the log says so
///   once, and the rest of the page is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chart(pub(crate) Drawn);

/// One number of a chart, or none: made from any number, and from an `Option` of one. What
/// isn't a number, like the result of `0.0 / 0.0`, is none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Point(Option<Number>);

macro_rules! whole_numbers {
    ($($int:ty)*) => {$(
        impl From<$int> for Point {
            fn from(number: $int) -> Point {
                Point(Some(number.into()))
            }
        }
    )*};
}

whole_numbers!(u8 u16 u32 u64 usize i8 i16 i32 i64 isize Number);

impl Point {
    pub(crate) fn into_number(self) -> Option<Number> {
        self.0
    }
}

impl From<f64> for Point {
    fn from(number: f64) -> Point {
        Point(Number::from_f64(number))
    }
}

impl From<f32> for Point {
    fn from(number: f32) -> Point {
        // By what it says, or 0.1 would be 0.10000000149.
        number
            .to_string()
            .parse::<f64>()
            .map_or(Point(None), Point::from)
    }
}

impl<T: Into<Point>> From<Option<T>> for Point {
    fn from(number: Option<T>) -> Point {
        number.map_or(Point(None), Into::into)
    }
}

impl Chart {
    /// A line for each series. `from` is when the first number was, `every` how long after it
    /// the next, in whole seconds. `label` is what the chart is about, up to 80 characters.
    pub fn line(label: impl Into<String>, from: OffsetDateTime, every: Duration) -> Chart {
        Chart(Drawn {
            label: label.into(),
            unit: None,
            shape: ChartShape::Line,
            from: in_utc(from),
            every_seconds: u32::try_from(every.as_secs()).unwrap_or(u32::MAX),
            low: None,
            high: None,
            limit: None,
            series: Vec::new(),
        })
    }

    /// The same with bars, which grow from zero: for what's counted anew each step.
    pub fn bars(label: impl Into<String>, from: OffsetDateTime, every: Duration) -> Chart {
        let mut chart = Chart::line(label, from, every);
        chart.0.shape = ChartShape::Bars;
        chart
    }

    /// Written after each number: "%", "GB". Up to 8 characters.
    pub fn unit(mut self, unit: impl Into<String>) -> Chart {
        self.0.unit = Some(unit.into());
        self
    }

    /// Where the axis begins, unless a number is lower.
    pub fn low(mut self, low: impl Into<Point>) -> Chart {
        self.0.low = low.into().0;
        self
    }

    /// Where the axis ends, unless a number is higher.
    pub fn high(mut self, high: impl Into<Point>) -> Chart {
        self.0.high = high.into().0;
        self
    }

    /// A line across that means something: "Full", "Too dry below 30 %". Up to 40 characters.
    pub fn limit(mut self, at: impl Into<Point>, label: impl Into<String>) -> Chart {
        self.0.limit = (at.into().0).map(|at| ChartLimit {
            at,
            label: label.into(),
        });
        self
    }

    /// Numbers with a name of up to 40 characters, the oldest first: 2 to 120, and in each
    /// series as many.
    pub fn series<P: Into<Point>>(
        mut self,
        name: impl Into<String>,
        values: impl IntoIterator<Item = P>,
    ) -> Chart {
        self.0.series.push(Series {
            name: name.into(),
            values: values.into_iter().map(|value| value.into().0).collect(),
        });
        self
    }
}

/// Something wrong: in which field, what, and what to do.
pub(super) type Wrong = (String, String, String);

/// Why the steps' length can't be read, which hides all else that's wrong.
pub(super) fn wrong_step(chart: &Drawn) -> Option<Wrong> {
    let what = format!("This isn't a whole number from 1 to {LONGEST_STEP}.");
    let wrong = !(1..=LONGEST_STEP).contains(&chart.every_seconds);
    wrong.then(|| ("every_seconds".into(), what, "Use one that is.".into()))
}

/// When its last number was.
pub(super) fn last(chart: &Drawn) -> OffsetDateTime {
    let counts = chart.series.iter().map(|series| series.values.len());
    let steps = counts
        .max()
        .unwrap_or(0)
        .saturating_sub(1)
        .min(*POINTS.end());
    let long = i64::from(chart.every_seconds) * steps as i64;
    (chart.from).saturating_add(time::Duration::seconds(long))
}

/// All that's wrong with `chart` apart from its words, moments and steps.
pub(super) fn problems(chart: &Drawn) -> Vec<Wrong> {
    let mut found = Vec::new();
    let mut wrong = |at: String, what: String, fix: &str| found.push((at, what, fix.to_owned()));
    let as_f64 = |number: &Option<Number>| number.as_ref().and_then(Number::as_f64);
    let limit = chart.limit.as_ref().map(|limit| limit.at.clone());
    for (at, number) in [
        ("low", &chart.low),
        ("high", &chart.high),
        ("limit.at", &limit),
    ] {
        if let Some((what, fix)) = cant_show(number) {
            wrong(at.into(), what.into(), fix);
        }
    }
    if let (Some(low), Some(high)) = (as_f64(&chart.low), as_f64(&chart.high))
        && low >= high
    {
        let fix = "Use a number over `low`, or leave both out.";
        wrong("high".into(), "This isn't over `low`.".into(), fix);
    }
    let count = chart.series.len();
    if !SERIES.contains(&count) {
        let what = format!("There are {count} series in here.");
        wrong(
            "series".into(),
            what,
            "Show 1 to 3. More go in another chart.",
        );
    }
    let first = chart.series.first().map_or(0, |s| s.values.len());
    for (i, series) in chart.series.iter().enumerate() {
        let at = format!("series[{i}].values");
        let count = series.values.len();
        if !POINTS.contains(&count) {
            let fix = match count > *POINTS.end() {
                true => "Send 120 at most: take longer steps, or a shorter time.",
                false => "Send 2 at least, or leave the chart out until then.",
            };
            wrong(
                at.clone(),
                format!("There are {count} numbers in here."),
                fix,
            );
        } else if count != first && POINTS.contains(&first) {
            let what = format!("There are {count} numbers in here, and {first} in the first.");
            wrong(
                at.clone(),
                what,
                "Give each as many, with null where there's none.",
            );
        }
        let cant = |(j, number)| Some((j, cant_show(number)?));
        if let Some((j, (what, fix))) = series.values.iter().enumerate().find_map(cant) {
            wrong(format!("{at}[{j}]"), what.into(), fix);
        }
    }
    found
}

/// Why an app can't draw and write `number`, and what to do, if it can't.
fn cant_show(number: &Option<Number>) -> Option<(&'static str, &'static str)> {
    let size = number.as_ref()?.as_f64().map_or(f64::NAN, f64::abs);
    if size == 0.0 || (SMALLEST..=LARGEST).contains(&size) {
        None
    } else if size < SMALLEST {
        Some((
            "This number is too near zero to show.",
            "Send 0, or use a smaller unit.",
        ))
    } else {
        Some(("This number is too large to show.", "Use a larger unit."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_number_is_a_point_and_what_isnt_one_is_a_gap() {
        let chart = Chart::line("All", OffsetDateTime::UNIX_EPOCH, Duration::from_secs(60))
            .series("Whole", [1_u8, 2])
            .series("Maybe", vec![Some(3_u64), None])
            .series("Parts", [0.5, f64::NAN])
            .low(0.1_f32)
            .limit(f64::INFINITY, "Never");
        let values: Vec<_> = chart.0.series.iter().map(|s| &s.values).collect();
        let number = |text: &str| Some(text.parse::<Number>().unwrap());
        assert_eq!(*values[0], [number("1"), number("2")]);
        assert_eq!(*values[1], [number("3"), None]);
        assert_eq!(*values[2], [number("0.5"), None]);
        assert_eq!((chart.0.low, chart.0.limit), (number("0.1"), None));
    }
}
