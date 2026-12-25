//! What a chart ([`Chart`]) says to the person reading it: where its axis ends, where each
//! number stands, the moments under it, and all of it in words. Low and high are always
//! written, so a chart can't make little look like much without showing it. Pure, so every app
//! says the same.

use serde_json::Number;
use time::{Duration, OffsetDateTime};
use yapp_protocol::chart::{Chart, ChartShape};

use crate::cards::Reader;

const DAY: Duration = Duration::DAY;
/// Between a number and its unit: they stay on one line.
const GLUE: char = '\u{a0}';
/// What's said of a step without a number.
pub const NO_NUMBER: &str = "no number";

/// Further from zero than any server lets a number be. One that is gets no place: with it the
/// rest would be a flat line, or the sums run out of numbers.
const LARGEST: f64 = 1e15;

/// How many decimals a number is written with at most, and what the last of them is worth.
const DECIMALS: usize = 9;
const FINEST: f64 = 1e-9;
/// Numbers nearer each other than this part of their size can't be told apart on an axis: the
/// sums that place them have too few digits left.
const NEAREST: f64 = 1e-12;

/// A chart ready to draw.
#[derive(Debug, Clone, PartialEq)]
pub struct ChartView {
    /// Drawn as bars, from zero.
    pub bars: bool,
    /// Lines across with their number, from the lowest to the highest, which are the ends.
    pub ticks: Vec<Mark>,
    /// Moments under it: the first, one between and the last.
    pub times: Vec<Mark>,
    /// Where zero is, or the end nearest to it: bars grow from there.
    pub zero: f32,
    pub limit: Option<LimitView>,
    pub series: Vec<SeriesView>,
    /// All of it in words.
    pub said: String,
}

impl ChartView {
    pub fn steps(&self) -> usize {
        let lengths = self.series.iter().map(|one| one.points.len());
        lengths.max().unwrap_or(0)
    }

    /// How far along the axis a step is, from 0 to 1.
    pub fn place_of(&self, step: usize) -> f32 {
        place_of(step, self.steps(), self.bars)
    }
}

/// Words at a place on an axis, from 0 to 1.
#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    pub at: f32,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LimitView {
    pub at: f32,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SeriesView {
    pub name: String,
    /// How high each number stands, from 0 to 1.
    pub points: Vec<Option<f32>>,
    /// The last number, if the series ends with it.
    pub end: Option<Mark>,
}

/// A number and which step it's from.
type Point = (usize, f64);

struct Axis {
    low: f64,
    high: f64,
}

impl Axis {
    fn place(&self, number: f64) -> f32 {
        let at = (number - self.low) / (self.high - self.low);
        // An axis always has room ([`axis`]). If one hadn't, this would be no number, and
        // nothing may be drawn there.
        match at.is_nan() {
            true => 0.0,
            false => at.clamp(0.0, 1.0) as f32,
        }
    }
}

/// How a chart's numbers are written.
struct Written<'a> {
    unit: Option<&'a str>,
    decimals: usize,
}

impl Written<'_> {
    fn number(&self, number: f64) -> String {
        let mut text = format!("{:.*}", self.decimals, number.abs());
        if text.contains('.') {
            text.truncate(text.trim_end_matches('0').trim_end_matches('.').len());
        }
        let whole = text.find('.').unwrap_or(text.len());
        // Four digits read well as they are.
        if whole > 4 {
            for at in (1..whole).rev().filter(|at| (whole - at) % 3 == 0) {
                text.insert(at, ',');
            }
        }
        if number < 0.0 && text != "0" {
            text.insert(0, '−');
        }
        if let Some(unit) = self.unit {
            text.push(GLUE);
            text.push_str(unit);
        }
        text
    }
}

impl Reader<'_> {
    /// `chart` as this reader sees it, on their own clock.
    pub fn chart(&self, chart: &Chart) -> ChartView {
        let bars = chart.shape == ChartShape::Bars;
        let series: Vec<Vec<Point>> = chart.series.iter().map(|s| numbers(&s.values)).collect();
        let limit = chart.limit.as_ref();
        let limit = limit.and_then(|limit| Some((drawable(&limit.at)?, limit.label.as_str())));
        let axis = axis(chart, &series, limit.map(|(at, _)| at), bars);
        let written = written(chart, &axis);
        let steps = steps(chart);
        let ticks = ticks(&axis).into_iter().map(|number| Mark {
            at: axis.place(number),
            text: written.number(number),
        });
        let views = chart.series.iter().zip(&series).map(|(one, numbers)| {
            let mut points = vec![None; one.values.len()];
            for (i, number) in numbers {
                points[*i] = Some(axis.place(*number));
            }
            let end = (numbers.last()).filter(|(i, _)| i + 1 == steps);
            SeriesView {
                name: one.name.clone(),
                points,
                end: end.map(|(_, number)| Mark {
                    at: axis.place(*number),
                    text: written.number(*number),
                }),
            }
        });
        let limit_view = limit.map(|(at, label)| LimitView {
            at: axis.place(at),
            label: label.to_owned(),
        });
        ChartView {
            bars,
            ticks: ticks.collect(),
            times: self.times(chart, steps, bars),
            zero: axis.place(0.0),
            limit: limit_view,
            series: views.collect(),
            said: self.say_chart(chart, &series, limit, &written),
        }
    }

    /// What `chart` says at one step: "14:05 · 36 %".
    pub fn chart_at(&self, chart: &Chart, step: usize) -> String {
        let bars = chart.shape == ChartShape::Bars;
        let series: Vec<Vec<Point>> = chart.series.iter().map(|s| numbers(&s.values)).collect();
        let limit = chart.limit.as_ref().and_then(|limit| drawable(&limit.at));
        let written = written(chart, &axis(chart, &series, limit, bars));
        let alone = chart.series.len() == 1;
        let parts = chart.series.iter().map(|one| {
            let number = one.values.get(step).and_then(Option::as_ref);
            let number = number.and_then(drawable);
            let number = number.map_or_else(|| NO_NUMBER.to_owned(), |n| written.number(n));
            match alone {
                true => number,
                false => format!("{} {number}", one.name),
            }
        });
        let when = self.step_time(chart, step);
        (std::iter::once(when).chain(parts))
            .collect::<Vec<_>>()
            .join(" · ")
    }

    /// The first moment, one between and the last, which is "now" while it is.
    fn times(&self, chart: &Chart, steps: usize, bars: bool) -> Vec<Mark> {
        let Some(last) = steps.checked_sub(1) else {
            return Vec::new();
        };
        let mut shown = vec![0, steps / 2, last];
        shown.dedup();
        (shown.into_iter())
            .map(|step| Mark {
                at: place_of(step, steps, bars),
                text: match step == last && self.goes_on(chart, steps) && !by_day(chart) {
                    true => "now".to_owned(),
                    false => self.step_time(chart, step),
                },
            })
            .collect()
    }

    /// Whether the chart's last step is the newest there can be: it hasn't been over for as
    /// long as one takes.
    fn goes_on(&self, chart: &Chart, steps: usize) -> bool {
        let Some(last) = steps.checked_sub(1) else {
            return false;
        };
        let begins = moment(chart, last);
        let every = Duration::seconds(chart.every_seconds.into());
        begins <= self.now && self.now < begins.saturating_add(every * 2)
    }

    fn step_time(&self, chart: &Chart, step: usize) -> String {
        let at = moment(chart, step);
        match by_day(chart) {
            true => self.day(at),
            false if !chart.every_seconds.is_multiple_of(60) => self.since_to_the_second(at),
            false => self.since(at),
        }
    }

    /// "How wet the soil is. Now 36 %, lowest 36 %, highest 62 %. Line at 30 %, Too dry:
    /// above it."
    fn say_chart(
        &self,
        chart: &Chart,
        series: &[Vec<Point>],
        limit: Option<(f64, &str)>,
        written: &Written<'_>,
    ) -> String {
        let steps = steps(chart);
        let goes_on = self.goes_on(chart, steps);
        let mut said = vec![chart.label.clone()];
        for (one, numbers) in chart.series.iter().zip(series) {
            let named = |upper: &str, lower: &str| match chart.series.len() {
                1 => upper.to_owned(),
                _ => format!("{}: {lower}", one.name),
            };
            let Some((step, last)) = numbers.last() else {
                said.push(named("No numbers yet", "no numbers yet"));
                continue;
            };
            let now = written.number(*last);
            let now = match goes_on && step + 1 == steps {
                true => format!("{} {now}", named("Now", "now")),
                false => {
                    let when = self.step_time(chart, *step);
                    format!("{} {now} ({when})", named("Last", "last"))
                }
            };
            let (low, high) = ends(numbers.iter().map(|(_, n)| *n)).unwrap_or((*last, *last));
            let (low, high) = (written.number(low), written.number(high));
            said.push(format!("{now}, lowest {low}, highest {high}"));
        }
        if let Some((at, label)) = limit {
            let sides: Vec<(&str, &str)> = (chart.series.iter().zip(series))
                .filter_map(|(one, numbers)| {
                    let (_, last) = numbers.last()?;
                    let side = match last.total_cmp(&at) {
                        std::cmp::Ordering::Greater => "above it",
                        std::cmp::Ordering::Less => "below it",
                        std::cmp::Ordering::Equal => "right on it",
                    };
                    Some((one.name.as_str(), side))
                })
                .collect();
            let where_now = match sides.as_slice() {
                [] => String::new(),
                [(_, side)] => format!(": {side}"),
                [(_, first), rest @ ..] if rest.iter().all(|(_, side)| side == first) => {
                    format!(": all {first}")
                }
                sides => {
                    let sides: Vec<String> = (sides.iter())
                        .map(|(name, side)| format!("{name} {side}"))
                        .collect();
                    format!(": {}", sides.join(", "))
                }
            };
            said.push(format!(
                "Line at {}, {label}{where_now}",
                written.number(at)
            ));
        }
        format!("{}.", said.join(". "))
    }
}

/// Which step of `chart` has `at` in it, or is the nearest.
pub fn step_of(chart: &Chart, at: OffsetDateTime) -> usize {
    let since = (at - chart.from).whole_seconds().max(0);
    let step = since / i64::from(chart.every_seconds.max(1));
    let last = steps(chart).saturating_sub(1);
    usize::try_from(step).map_or(last, |step| step.min(last))
}

/// How many steps `chart` has.
pub fn steps(chart: &Chart) -> usize {
    let lengths = chart.series.iter().map(|one| one.values.len());
    lengths.max().unwrap_or(0)
}

/// When a step of `chart` begins.
pub fn moment(chart: &Chart, step: usize) -> OffsetDateTime {
    let seconds = i64::from(chart.every_seconds) * i64::try_from(step).unwrap_or(0);
    chart.from.saturating_add(Duration::seconds(seconds))
}

/// Bars stand in the middle of their step, and a line goes from end to end.
fn place_of(step: usize, steps: usize, bars: bool) -> f32 {
    match bars {
        true => (step as f32 + 0.5) / steps.max(1) as f32,
        false => step as f32 / steps.saturating_sub(1).max(1) as f32,
    }
}

/// A step is a day or longer: the time of day says nothing.
fn by_day(chart: &Chart) -> bool {
    i64::from(chart.every_seconds) >= DAY.whole_seconds()
}

fn drawable(number: &Number) -> Option<f64> {
    number.as_f64().filter(|n| n.abs() <= LARGEST)
}

fn numbers(values: &[Option<Number>]) -> Vec<Point> {
    (values.iter().enumerate())
        .filter_map(|(i, value)| Some((i, drawable(value.as_ref()?)?)))
        .collect()
}

/// The lowest and the highest of `numbers`.
fn ends(numbers: impl Iterator<Item = f64>) -> Option<(f64, f64)> {
    numbers.fold(None, |ends, n| {
        let (low, high) = ends.unwrap_or((n, n));
        Some((low.min(n), high.max(n)))
    })
}

/// How far apart the ends of an axis are at least: so that they never read the same, and
/// that every number between them has a place of its own.
fn room_between(low: f64, high: f64) -> f64 {
    (low.abs().max(high.abs()) * NEAREST).max(2.0 * FINEST)
}

/// From where to where the axis goes: as the bot said, further if a number or the limit is,
/// and to round numbers where it said nothing. Bars always have zero on it, or the higher of
/// two would look many times the other.
///
/// Whatever the numbers are, its low end is under its high end with [`room_between`] them.
fn axis(chart: &Chart, series: &[Vec<Point>], limit: Option<f64>, bars: bool) -> Axis {
    let zero = bars.then_some(0.0);
    let all = series.iter().flatten().map(|(_, n)| *n);
    let (least, most) = ends(all.chain(limit).chain(zero)).unwrap_or((0.0, 0.0));
    let wish = |number: &Option<Number>| number.as_ref().and_then(drawable);
    let (low, high) = match (wish(&chart.low), wish(&chart.high)) {
        // Ends with nothing between them are no wish.
        (Some(low), Some(high)) if high - low < room_between(low, high) => (None, None),
        wishes => wishes,
    };
    let low = low.filter(|low| *low <= least);
    let high = high.filter(|high| *high >= most);
    let (mut from, mut to) = (low.unwrap_or(least), high.unwrap_or(most));
    // Near enough to zero to begin there.
    if low.is_none() && from > 0.0 && from <= to * 0.5 {
        from = 0.0;
    }
    if to - from < room_between(from, to) {
        // The same all along, or as good as: with zero, it can be seen how much that is.
        if low.is_none() && from > 0.0 {
            from = 0.0;
        } else if high.is_none() && to < 0.0 {
            to = 0.0;
        }
    }
    let room = room_between(from, to);
    if to - from < room {
        // Nothing but zero, or as good as: the end nobody wished makes room for a whole one.
        match high {
            None => to = from + room.max(1.0),
            Some(_) => from = to - room.max(1.0),
        }
    }
    let step = round_step((to - from) / 3.0);
    Axis {
        low: low.unwrap_or_else(|| (from / step).floor() * step),
        high: high.unwrap_or_else(|| (to / step).ceil() * step),
    }
}

/// The next number from `least` that's easy to count in: 1, 2, 2.5 or 5, times ten and so on.
fn round_step(least: f64) -> f64 {
    let ten = 10f64.powf(least.log10().floor());
    let easy = [1.0, 2.0, 2.5, 5.0, 10.0].into_iter().map(|n| n * ten);
    let mut enough = easy.filter(|step| *step >= least * 0.999_999);
    enough.next().unwrap_or(10.0 * ten)
}

/// The numbers written on the axis: both ends, and some between.
fn ticks(axis: &Axis) -> Vec<f64> {
    let Axis { low, high } = *axis;
    let whole = |number: f64| (number - number.round()).abs() < 1e-6;
    let easy = |step: f64| {
        let digits = step / 10f64.powf(step.log10().floor());
        whole(digits) || (digits - 2.5).abs() < 1e-6
    };
    let even = (2..=5).find_map(|parts| {
        let step = (high - low) / f64::from(parts);
        (easy(step) && whole(low / step)).then_some((step, low))
    });
    let (step, start) = even.unwrap_or_else(|| {
        let step = round_step((high - low) / 3.0);
        (step, (low / step).floor() * step)
    });
    let mut all = vec![low];
    // Not so near an end that the words would touch.
    let between = (1..=8).map(|n| start + step * f64::from(n));
    all.extend(between.filter(|n| *n > low + step * 0.45 && *n < high - step * 0.45));
    all.push(high);
    all
}

fn written<'a>(chart: &'a Chart, axis: &Axis) -> Written<'a> {
    // Two, or as many as it takes to tell the ticks apart.
    let fine = 2.0 - (axis.high - axis.low).log10().floor();
    Written {
        unit: chart.unit.as_deref(),
        decimals: fine.clamp(2.0, DECIMALS as f64) as usize,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::tz::TimeZone;
    use proptest::collection::vec;
    use proptest::option;
    use proptest::prelude::*;
    use proptest::sample::select;
    use serde_json::json;
    use time::macros::datetime;
    use yapp_domain::UserId;

    const NOW: OffsetDateTime = datetime!(2026-12-25 12:02 UTC);

    fn reader(zone: &TimeZone) -> Reader<'_> {
        Reader {
            people: None,
            channels: &[],
            you: UserId::new(),
            now: NOW,
            ahead: Duration::ZERO,
            zone,
        }
    }

    /// Every five minutes, the last of them at noon.
    fn chart(more: serde_json::Value, series: &[&[Option<f64>]]) -> Chart {
        let steps = i64::try_from(series[0].len()).unwrap();
        let from = datetime!(2026-12-25 12:00 UTC) - Duration::minutes(5 * (steps - 1));
        let mut all = json!({ "label": "Soil", "unit": "%", "every_seconds": 300 });
        let names = ["Bed 1", "Bed 2", "Bed 3"];
        let series: Vec<_> = (series.iter().zip(names))
            .map(|(values, name)| json!({ "name": name, "values": values }))
            .collect();
        all["series"] = series.into();
        let from = from.format(&time::format_description::well_known::Rfc3339);
        all["from"] = from.unwrap().into();
        for (key, value) in more.as_object().unwrap() {
            all[key] = value.clone();
        }
        serde_json::from_value(all).unwrap()
    }

    fn view(chart: &Chart) -> ChartView {
        reader(&TimeZone::UTC).chart(chart)
    }

    fn texts(marks: &[Mark]) -> Vec<String> {
        let texts = marks.iter().map(|mark| mark.text.replace(GLUE, " "));
        texts.collect()
    }

    fn axis_of(more: serde_json::Value, values: &[f64]) -> Vec<String> {
        let values: Vec<_> = values.iter().copied().map(Some).collect();
        texts(&view(&chart(more, &[&values])).ticks)
    }

    #[test]
    fn both_ends_of_the_axis_are_always_written() {
        let ends = json!({ "low": 0, "high": 80 });
        assert_eq!(axis_of(ends, &[36.0, 62.0]), ["0 %", "40 %", "80 %"]);
        let ends = json!({ "low": 90, "high": 91 });
        assert_eq!(axis_of(ends, &[90.2, 90.8]), ["90 %", "90.5 %", "91 %"]);
        let odd = json!({ "low": 3, "high": 517 });
        assert_eq!(axis_of(odd, &[4.0]), ["3 %", "200 %", "400 %", "517 %"]);
        // It goes on to where the numbers are.
        let ends = json!({ "low": 0, "high": 50 });
        assert_eq!(
            axis_of(ends, &[36.0, 62.0]),
            ["0 %", "25 %", "50 %", "75 %"]
        );
    }

    #[test]
    fn without_a_wish_the_axis_goes_to_round_numbers() {
        let axis = |values: &[f64]| axis_of(json!({ "unit": null }), values);
        assert_eq!(axis(&[1.0, 14.0]), ["0", "5", "10", "15"]);
        assert_eq!(axis(&[1012.0, 1019.0]), ["1010", "1015", "1020"]);
        assert_eq!(axis(&[-4.0, 3.0]), ["−5", "0", "5"]);
        assert_eq!(axis(&[7.0, 7.0]), ["0", "2.5", "5", "7.5"]);
        assert_eq!(axis(&[0.0]), ["0", "0.5", "1"]);
        assert_eq!(axis(&[0.001, 0.004]), ["0", "0.002", "0.004"]);
        assert_eq!(axis(&[1.0, 36_000.0]), ["0", "20,000", "40,000"]);
    }

    #[test]
    fn bars_grow_from_zero_whatever_the_bot_wishes() {
        let bars = json!({ "shape": "bars", "low": 90, "high": 100, "unit": null });
        let drawn = view(&chart(bars, &[&[Some(95.0), Some(96.0)]]));
        assert!(drawn.bars);
        assert_eq!(texts(&drawn.ticks), ["0", "50", "100"]);
        assert_eq!(drawn.series[0].points, [Some(0.95), Some(0.96)]);
        assert_eq!(drawn.zero, 0.0);
    }

    #[test]
    fn a_gap_is_no_number_and_never_zero() {
        let gap = chart(json!({}), &[&[Some(40.0), None, Some(0.0), None]]);
        let drawn = view(&gap);
        assert_eq!(drawn.series[0].points, [Some(1.0), None, Some(0.0), None]);
        assert_eq!(drawn.series[0].end, None, "it doesn't end with a number");
        let zone = TimeZone::UTC;
        let at = |step| reader(&zone).chart_at(&gap, step).replace(GLUE, " ");
        assert_eq!([1, 2].map(at), ["11:50 · no number", "11:55 · 0 %"]);
        assert_eq!(
            drawn.said.replace(GLUE, " "),
            "Soil. Last 0 % (11:55), lowest 0 %, highest 40 %."
        );
        let none = view(&chart(json!({}), &[&[None, None]]));
        assert_eq!(none.said, "Soil. No numbers yet.");
        assert_eq!(texts(&none.ticks), ["0 %", "0.5 %", "1 %"]);
    }

    /// A server that checks less, or a broken one.
    #[test]
    fn numbers_no_server_should_send_still_draw() {
        let far: &[Option<f64>] = &[
            Some(1e300),
            Some(-1e300),
            Some(1.0),
            Some(1e15),
            Some(5e-324),
        ];
        for more in [
            json!({}),
            json!({ "every_seconds": u32::MAX, "shape": "bars", "low": 1e300, "high": -1e300 }),
            json!({ "every_seconds": 0, "low": 1e15, "limit": { "at": 1e300, "label": "x" } }),
        ] {
            let odd = chart(more, &[far, &[], &[Some(1e15), Some(1e15 + 0.125)]]);
            let drawn = view(&odd);
            let points = drawn.series.iter().flat_map(|one| &one.points).flatten();
            let places = points.chain(drawn.ticks.iter().map(|tick| &tick.at));
            assert!(
                places.clone().all(|at| (0.0..=1.0).contains(at)),
                "{drawn:?}"
            );
            assert_eq!(drawn.series[0].points[0], None);
            assert!(drawn.ticks.len() >= 2 && drawn.ticks.len() < 12);
        }
    }

    /// From where to where `chart`'s axis goes.
    fn axis_ends(chart: &Chart) -> (f64, f64) {
        let series: Vec<Vec<Point>> = chart.series.iter().map(|s| numbers(&s.values)).collect();
        let limit = chart.limit.as_ref().and_then(|limit| drawable(&limit.at));
        let Axis { low, high } = axis(chart, &series, limit, chart.shape == ChartShape::Bars);
        (low, high)
    }

    /// What's wrong with how `chart` is drawn and read, if anything: everything on it has a
    /// place from 0 to 1, and its axis two ends with room between them.
    fn unsound(chart: &Chart) -> Option<String> {
        let (low, high) = axis_ends(chart);
        if !(low.is_finite() && high.is_finite() && low < high) {
            return Some(format!("an axis from {low} to {high}"));
        }
        let drawn = view(chart);
        let points = drawn.series.iter().flat_map(|one| &one.points).flatten();
        let ends = drawn
            .series
            .iter()
            .filter_map(|one| Some(&one.end.as_ref()?.at));
        let limit = drawn.limit.iter().map(|limit| &limit.at);
        let ticks = drawn.ticks.iter().map(|tick| &tick.at);
        let mut places = points
            .chain(ends)
            .chain(limit)
            .chain(ticks)
            .chain([&drawn.zero]);
        if !places.all(|at| (0.0..=1.0).contains(at)) {
            return Some(format!("a place that's none: {drawn:?}"));
        }
        let (first, last) = (drawn.ticks.first()?, drawn.ticks.last()?);
        if drawn.ticks.len() >= 12 || (first.at, last.at) != (0.0, 1.0) || first.text == last.text {
            return Some(format!("its ends aren't written: {:?}", drawn.ticks));
        }
        let zone = TimeZone::UTC;
        let read = (0..steps(chart)).map(|step| reader(&zone).chart_at(chart, step));
        let words = read.chain([drawn.said]).collect::<Vec<_>>().join(" ");
        (words.contains("NaN") || words.contains("inf")).then_some(words)
    }

    /// Numbers a server lets through with nothing between them that an axis could show.
    #[test]
    fn numbers_with_nothing_between_them_still_have_an_axis() {
        let no_unit = json!({ "unit": null });
        let near: &[Option<f64>] = &[Some(123_456_789_012.3), Some(123_456_789_012.300_02)];
        let near = chart(no_unit.clone(), &[near]);
        assert_eq!(unsound(&near), None);
        // As good as the same all along: from zero, it can be seen how much that is.
        assert_eq!(
            texts(&view(&near).ticks),
            ["0", "50,000,000,000", "100,000,000,000", "150,000,000,000"]
        );
        let least = chart(no_unit.clone(), &[&[Some(0.0), Some(5e-324)]]);
        assert_eq!(unsound(&least), None);
        assert_eq!(texts(&view(&least).ticks), ["0", "0.5", "1"]);
        assert_eq!(view(&least).series[0].points, [Some(0.0), Some(0.0)]);
        // Ends a bot wished that are as near.
        for ends in [
            json!({ "low": 0, "high": 5e-324 }),
            json!({ "low": 90, "high": 90.000_000_000_01 }),
            json!({ "low": 7, "high": 7 }),
            json!({ "low": 123_456_789_012.3_f64, "high": 123_456_789_012.300_02_f64 }),
        ] {
            for values in [[0.0, 5e-324], [7.0, 7.0], [90.0, 90.0], [-1e-10, 0.0]] {
                let odd = chart(ends.clone(), &[&values.map(Some)]);
                assert_eq!(unsound(&odd), None, "{ends} {values:?}");
            }
        }
    }

    /// Whatever an axis is, nothing on it is without a place.
    #[test]
    fn an_axis_without_room_still_places_every_number() {
        for (low, high) in [
            (1.0, 1.0),
            (0.0, f64::NAN),
            (f64::NEG_INFINITY, f64::INFINITY),
        ] {
            let at = Axis { low, high }.place(1.0);
            assert!((0.0..=1.0).contains(&at), "{low} to {high}: {at}");
        }
    }

    /// A number as a server may send one, and some it may not: of any size, most of all the
    /// smallest and the largest there are.
    fn any_number() -> impl Strategy<Value = f64> {
        let edges = vec![
            0.0,
            5e-324,
            f64::MIN_POSITIVE,
            1e-300,
            1e-9,
            1.0,
            1e12,
            1e15,
            1e300,
        ];
        let sized = (-330..=13_i32, 1.0..10.0_f64).prop_map(|(ten, n)| n * 10f64.powi(ten));
        let size = prop_oneof![2 => select(edges), 3 => sized, 2 => 0.0..100.0_f64];
        (size, any::<bool>()).prop_map(|(size, below)| if below { -size } else { size })
    }

    /// Numbers that often have next to nothing between them: each is another one, the next
    /// few there are after the first, or `None`.
    fn any_numbers() -> impl Strategy<Value = Vec<Option<f64>>> {
        let near = |first: f64| (0..4_u64).prop_map(move |by| f64::from_bits(first.to_bits() + by));
        any_number().prop_flat_map(move |first| {
            let one = prop_oneof![3 => near(first), 2 => any_number()];
            vec(option::weighted(0.9, one), 2..6)
        })
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(2_000))]

        #[test]
        fn whatever_the_numbers_everything_has_a_place(
            series in vec(any_numbers(), 1..=3),
            ends in any_numbers(),
            wishes in any::<[bool; 3]>(),
            bars in any::<bool>(),
        ) {
            let mut more = json!({ "shape": if bars { "bars" } else { "line" } });
            let fields = ["low", "high", "limit"].into_iter().zip(ends).zip(wishes);
            for ((field, number), wished) in fields {
                match (field, number.filter(|_| wished)) {
                    (_, None) => {}
                    ("limit", Some(at)) => more[field] = json!({ "at": at, "label": "Full" }),
                    (_, Some(number)) => more[field] = number.into(),
                }
            }
            let series: Vec<&[Option<f64>]> = series.iter().map(Vec::as_slice).collect();
            prop_assert_eq!(unsound(&chart(more, &series)), None);
        }
    }

    #[test]
    fn it_says_now_lowest_highest_and_which_side_of_the_line_it_is() {
        let limit = json!({ "limit": { "at": 30, "label": "Too dry" } });
        let one = chart(limit.clone(), &[&[Some(62.0), Some(36.5), Some(41.0)]]);
        assert_eq!(
            view(&one).said.replace(GLUE, " "),
            "Soil. Now 41 %, lowest 36.5 %, highest 62 %. Line at 30 %, Too dry: above it."
        );
        let dry: &[Option<f64>] = &[Some(40.0), Some(20.0)];
        let wet: &[Option<f64>] = &[Some(40.0), Some(50.0)];
        let two = view(&chart(limit.clone(), &[dry, wet])).said;
        assert!(two.contains("Bed 2: now 50"), "{two}");
        assert!(
            two.ends_with("Too dry: Bed 1 below it, Bed 2 above it."),
            "{two}"
        );
        let both = view(&chart(limit, &[wet, wet])).said;
        assert!(both.ends_with("Too dry: all above it."), "{both}");
    }

    #[test]
    fn the_moments_are_on_the_readers_clock_and_the_newest_is_now() {
        let long = vec![Some(1.0); 13];
        let mut five_minutes = chart(json!({}), &[&long]);
        assert_eq!(texts(&view(&five_minutes).times), ["11:00", "11:30", "now"]);
        // Nothing new came for a while.
        five_minutes.from -= Duration::hours(12);
        assert_eq!(
            texts(&view(&five_minutes).times),
            ["Yesterday 23:00", "Yesterday 23:30", "00:00"]
        );
        let days = chart(
            json!({ "from": "2026-12-20T12:00:00Z", "every_seconds": 86_400, "shape": "bars" }),
            &[&[Some(1.0); 6]],
        );
        let drawn = view(&days);
        assert_eq!(texts(&drawn.times), ["Sun 20 Dec", "Wed 23 Dec", "Today"]);
        assert!(
            (drawn.times[2].at - 5.5 / 6.0).abs() < 1e-6,
            "under its bar"
        );
        let seconds = chart(json!({ "every_seconds": 10 }), &[&[Some(1.0), Some(2.0)]]);
        let said = reader(&TimeZone::UTC).chart_at(&seconds, 1);
        assert!(said.starts_with("11:55:10 · "), "{said}");
    }

    #[test]
    fn a_moment_finds_its_step_when_the_chart_moved_on() {
        let mut now = chart(json!({}), &[&vec![Some(1.0); 13]]);
        let noon = datetime!(2026-12-25 12:00 UTC);
        assert_eq!(step_of(&now, noon), 12);
        now.from += Duration::minutes(10);
        assert_eq!(step_of(&now, noon), 10);
        assert_eq!(step_of(&now, noon - Duration::DAY), 0);
        assert_eq!(step_of(&now, noon + Duration::DAY), 12);
    }

    #[test]
    fn several_series_are_named_at_a_step() {
        let two = chart(json!({}), &[&[Some(1.0), Some(74.0)], &[Some(2.0), None]]);
        let said = reader(&TimeZone::UTC).chart_at(&two, 1);
        assert_eq!(
            said.replace(GLUE, " "),
            "12:00 · Bed 1 74 % · Bed 2 no number"
        );
    }
}
