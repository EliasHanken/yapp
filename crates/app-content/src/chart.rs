//! What a chart may hold (`WidgetNode::Chart`), beyond what each of its fields may.

use serde_json::Number;
use time::{Duration, OffsetDateTime};
use yapp_protocol::chart::Chart;

use crate::text::Wrong;

/// Charts on a panel's page: each is drawn and measured anew whenever the page is.
pub const CHARTS: usize = 8;
/// Series in one chart.
pub const SERIES: (usize, usize) = (1, 3);
/// Numbers in one series, those that are missing included.
pub const POINTS: (usize, usize) = (2, 120);
/// The longest step, in seconds: a year.
pub const LONGEST_STEP: u32 = 31_536_000;
/// No number is further from zero: an app can write each in the room it has.
pub const LARGEST: u64 = 1_000_000_000_000;
/// Nor nearer to it, unless it is zero: sums with so little in them go wrong.
pub const SMALLEST: f64 = 1e-300;
/// What it's about, in characters.
pub const CHART_CHARS: usize = 80;
/// What a series or the line across is called, in characters.
pub const NAME_CHARS: usize = 40;
/// What's written after a number, in characters.
pub const UNIT_CHARS: usize = 8;

/// Why an app can't draw and write `number`, if it can't.
fn cant_show(number: &Number) -> Option<Wrong> {
    let size = number.as_f64().map_or(f64::NAN, f64::abs);
    let (what, fix) = if size == 0.0 || (SMALLEST..=LARGEST as f64).contains(&size) {
        return None;
    } else if size < SMALLEST {
        (
            "This number is too near zero to show.",
            "Send 0, or use a smaller unit.",
        )
    } else {
        ("This number is too large to show.", "Use a larger unit.")
    };
    Some(Wrong::new(what, what, fix))
}

/// When its last number was.
pub(crate) fn last(chart: &Chart) -> OffsetDateTime {
    let counts = chart.series.iter().map(|series| series.values.len());
    moment(
        chart,
        counts.max().unwrap_or(0).saturating_sub(1).min(POINTS.1),
    )
}

/// When a step of it begins.
pub(crate) fn moment(chart: &Chart, step: usize) -> OffsetDateTime {
    let long = i64::from(chart.every_seconds) * step as i64;
    chart.from.saturating_add(Duration::seconds(long))
}

/// Its words on one line: what it's about, its unit, its series and its limit.
pub(crate) fn words(chart: &Chart) -> String {
    let names = chart.series.iter().map(|series| series.name.as_str());
    let limit = chart.limit.iter().map(|limit| limit.label.as_str());
    let about = std::iter::once(chart.label.as_str());
    about
        .chain(chart.unit.as_deref())
        .chain(names)
        .chain(limit)
        .collect::<Vec<_>>()
        .join(" · ")
}

/// All that's wrong with `chart` apart from its words and moments, each with the field it's in.
pub(crate) fn problems(chart: &Chart) -> Vec<(String, Wrong)> {
    let mut found = Vec::new();
    let mut wrong = |at: String, wrong: Wrong| found.push((at, wrong));
    let said = |what: String, fix: String| Wrong::new(what.clone(), what, fix);
    let ends = [("low", &chart.low), ("high", &chart.high)];
    let limit = chart.limit.as_ref().map(|limit| &limit.at);
    let single = ends
        .into_iter()
        .filter_map(|(at, n)| Some((at, n.as_ref()?)));
    for (at, number) in single.chain(limit.map(|n| ("limit.at", n))) {
        if let Some(why) = cant_show(number) {
            wrong(at.into(), why);
        }
    }
    let as_f64 = |n: &Option<Number>| n.as_ref().and_then(Number::as_f64);
    if let (Some(low), Some(high)) = (as_f64(&chart.low), as_f64(&chart.high))
        && low >= high
    {
        let fix = "Use a number over `low`, or leave both out.";
        wrong(
            "high".into(),
            said("This isn't over `low`.".into(), fix.into()),
        );
    }
    if !(1..=LONGEST_STEP).contains(&chart.every_seconds) {
        let what = format!("This isn't a whole number from 1 to {LONGEST_STEP}.");
        wrong(
            "every_seconds".into(),
            said(what, "Use one that is.".into()),
        );
    }
    let (least, most) = SERIES;
    let count = chart.series.len();
    if !(least..=most).contains(&count) {
        let what = format!("There are {count} series in here.");
        let fix = format!("Show {least} to {most}. More go in another chart.");
        wrong("series".into(), said(what, fix));
    }
    let (least, most) = POINTS;
    let first = chart.series.first().map_or(0, |s| s.values.len());
    for (i, series) in chart.series.iter().enumerate() {
        let at = format!("series[{i}].values");
        let count = series.values.len();
        if !(least..=most).contains(&count) {
            let what = format!("There are {count} numbers in here.");
            let fix = match count > most {
                true => format!("Send {most} at most: take longer steps, or a shorter time."),
                false => format!("Send {least} at least, or leave the chart out until then."),
            };
            wrong(at.clone(), said(what, fix));
        } else if count != first && (least..=most).contains(&first) {
            let what = format!("There are {count} numbers in here, and {first} in the first.");
            let fix = "Give each as many, with null where there's none.";
            wrong(at.clone(), said(what, fix.into()));
        }
        // The first of them: one is enough to know what to change.
        let cant = |(j, n): (usize, &Option<Number>)| Some((j, cant_show(n.as_ref()?)?));
        if let Some((j, why)) = series.values.iter().enumerate().find_map(cant) {
            wrong(format!("{at}[{j}]"), why);
        }
    }
    found
}
