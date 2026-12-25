//! Where a chart's words go so that they always read: apart from each other, and never over
//! what's drawn.

use gpui::{Bounds, Pixels, Point, point, px, size};
use yapp_client_core::chart::{ChartView, Level, Mark, SeriesView};

use super::{APART, DOT, HIGH, LINE, ROUND_DOT, WORDS, bars, line};
use crate::theme::Theme;

/// Between the limit's line and its words.
const TO_LIMIT: f32 = 2.0;

/// Where the limit's words begin in a plot `room` wide, `wide` as they are: by their line, over
/// it if they can, with nothing drawn behind them. None if there's no such place.
pub(in crate::panels) fn by_the_limit(
    view: &ChartView,
    room: f32,
    wide: f32,
) -> Option<Point<Pixels>> {
    let across = HIGH * (1.0 - view.limit.as_ref()?.at);
    if wide > room {
        return None;
    }
    let plot = size(px(room), px(HIGH));
    let drawn = match view.bars {
        true => Vec::new(),
        false => view.series.iter().map(|one| line(one, plot)).collect(),
    };
    let bars = bars(view, plot);
    let (above, below) = (across - TO_LIMIT - WORDS, across + TO_LIMIT);
    let places = [
        (0.0, above),
        (0.0, below),
        (room - wide, above),
        (room - wide, below),
    ];
    let free = |but_for_the_grid: bool| {
        let free = |(x, y): &(f32, f32)| {
            let words = Bounds::new(point(px(*x), px(*y)), size(px(wide), px(WORDS)));
            let on_grid = |tick: &Level| {
                let y = px(HIGH * (1.0 - tick.at));
                words.top() < y && y < words.bottom()
            };
            *y >= 0.0
                && y + WORDS <= HIGH
                && (but_for_the_grid || !view.ticks.iter().any(on_grid))
                && !bars.iter().any(|(_, bar, _)| bar.intersects(&words))
                && !drawn.iter().any(|line| touches(line, words))
        };
        places.into_iter().find(free)
    };
    let (x, y) = free(false).or_else(|| free(true))?;
    Some(point(px(x), px(y)))
}

/// Whether a line as it's drawn, its last dot too, goes through `words`.
fn touches(line: &[Option<Point<Pixels>>], words: Bounds<Pixels>) -> bool {
    let near = words.dilate(px(LINE / 2.0));
    let round = words.dilate(px(DOT / 2.0 + ROUND_DOT));
    let last = line.iter().rev().flatten().next();
    last.is_some_and(|dot| round.contains(dot))
        || line.iter().flatten().any(|at| near.contains(at))
        || (line.windows(2)).any(|two| matches!(two, [Some(a), Some(b)] if crosses(*a, *b, near)))
}

/// Whether the way from `a` to `b` goes through `place`.
fn crosses(a: Point<Pixels>, b: Point<Pixels>, place: Bounds<Pixels>) -> bool {
    let (mut from, mut until) = (0.0f32, 1.0f32);
    for (start, end, least, most) in [
        (a.x, b.x, place.left(), place.right()),
        (a.y, b.y, place.top(), place.bottom()),
    ] {
        let way = end - start;
        if way == px(0.0) {
            if start < least || start > most {
                return false;
            }
            continue;
        }
        let (one, other) = ((least - start) / way, (most - start) / way);
        from = from.max(one.min(other));
        until = until.min(one.max(other));
    }
    from <= until
}

/// The numbers at the lines' ends that don't touch one before them. The rest are read with the
/// pointer or the keys.
pub(in crate::panels) fn ends_apart(series: &[SeriesView]) -> Vec<Level> {
    let mut shown: Vec<Level> = Vec::new();
    for end in series.iter().filter_map(|one| one.end.as_ref()) {
        if shown
            .iter()
            .all(|other| (other.at - end.at).abs() * HIGH >= APART)
        {
            shown.push(end.clone());
        }
    }
    shown
}

/// Where each of `times` begins on an axis `room` long, the first and the last within it. One
/// between them that would touch either isn't there.
pub(in crate::panels) fn fitting(
    times: &[Mark],
    room: f32,
    wide: impl Fn(&str) -> f32,
) -> Vec<(f32, String)> {
    let last = times.len().saturating_sub(1);
    let placed: Vec<(f32, f32, &str)> = (times.iter().enumerate())
        .map(|(i, time)| {
            let wide = wide(&time.text);
            let from = match i {
                0 => 0.0,
                i if i == last => room - wide,
                _ => time.at * room - wide / 2.0,
            };
            (from, from + wide, time.text.as_str())
        })
        .collect();
    let fits = |i: usize| {
        let gap = Theme::space(2).into();
        i == 0
            || i == last
            || (placed[i].0 - placed[0].1 >= gap && placed[last].0 - placed[i].1 >= gap)
    };
    (placed.iter().enumerate())
        .filter(|(i, _)| fits(*i))
        .map(|(_, (from, _, words))| (*from, (*words).to_owned()))
        .collect()
}
