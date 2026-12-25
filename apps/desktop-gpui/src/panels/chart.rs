//! A chart on a panel (`WidgetNode::Chart`): lines or bars in our colours, with the axis, the
//! moments under it and the bot's limit. What's written comes from
//! [`yapp_client_core::chart`], so it's the same in every app.
//!
//! It's one Tab stop: ← and → go through its steps and Home and End to the ends, and what's
//! read there is what a screen reader hears. The pointer reads the step it's over. Series are
//! told apart by how their line goes too, not only by colour.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Background, Bounds, Context, Corners, FocusHandle, Font, FontWeight, Hsla,
    InteractiveElement as _, IntoElement, LineCap, LineJoin, MouseMoveEvent, ParentElement as _,
    PathBuilder, PathStyle, Pixels, Point, Role, SharedString, StatefulInteractiveElement as _,
    StrokeOptions, Styled as _, Window, actions, canvas, div, fill, pattern_slash, point,
    prelude::FluentBuilder as _, px, relative, size,
};
use time::OffsetDateTime;
use yapp_client_core::chart::{ChartView, LimitView, Mark, SeriesView, moment, step_of, steps};
use yapp_domain::ChannelId;
use yapp_protocol::chart::Chart;
use yapp_protocol::widgets::WidgetNode;

use crate::shell::Shell;
use crate::theme::{Theme, ThemeColors};
use crate::ui::focus::keeps_focus;
use crate::ui::grid::ring;
use crate::ui_font::{number_font, width_of};

actions!(yapp_chart, [StepBefore, StepAfter, FirstStep, LastStep]);

pub(crate) const KEY_CONTEXT: &str = "Chart";

/// How high the plot is.
const HIGH: f32 = 120.0;
/// Beside it at least, so charts under one another line up.
const LEFT: f32 = 34.0;
const RIGHT: f32 = 44.0;
/// Between the plot and what's written beside it.
const TO_TICKS: f32 = 7.0;
const TO_ENDS: f32 = 9.0;
/// Under it, for the moments.
const UNDER: f32 = 20.0;
/// A line of small words.
const WORDS: f32 = 16.0;
/// Two numbers nearer than this would touch.
const APART: f32 = 13.0;
/// A line, and the line across.
const LINE: f32 = 2.0;
const LIMIT: f32 = 1.5;
/// The last number's dot, and what it stands out of the line by.
const DOT: f32 = 9.0;
const ROUND_DOT: f32 = 2.0;
/// The widest a bar gets, and the room between two.
const BAR: f32 = 24.0;
const BETWEEN_BARS: f32 = 2.0;
/// How each series' line goes: so long drawn, then so long not.
const DASHES: [Option<[f32; 2]>; 3] = [None, Some([7.0, 4.0]), Some([2.0, 3.0])];

/// What a chart keeps between draws.
pub(super) struct ChartStop {
    focus: FocusHandle,
    /// The step the keys are on, by its moment: it stays on that when newer ones come. `None`
    /// for the last, whichever that is.
    at: Option<OffsetDateTime>,
    /// The step the pointer is over.
    pointed: Option<usize>,
    /// Where the plot was drawn.
    plot: Rc<Cell<Bounds<Pixels>>>,
}

impl ChartStop {
    fn new(cx: &mut App) -> Self {
        ChartStop {
            focus: cx.focus_handle(),
            at: None,
            pointed: None,
            plot: Rc::default(),
        }
    }

    fn step(&self, chart: &Chart) -> usize {
        match self.at {
            Some(at) => step_of(chart, at),
            None => steps(chart).saturating_sub(1),
        }
    }
}

#[derive(Clone, Copy)]
enum Go {
    Before,
    After,
    First,
    Last,
}

/// What a chart is painted with.
#[derive(Clone, Copy)]
struct Inks {
    series: [Hsla; 3],
    ground: Hsla,
    grid: Hsla,
    limit: Hsla,
}

impl Inks {
    fn of(c: &ThemeColors) -> Self {
        Inks {
            series: [c.series_1, c.series_2, c.series_3],
            ground: c.bg,
            grid: c.line,
            limit: c.soft.opacity(0.75),
        }
    }
}

impl Shell {
    /// Call before `content` is drawn: each chart on it has a place for the keys.
    pub(super) fn settle_charts(
        &mut self,
        content: &[WidgetNode],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = &mut self.panels.open else {
            return;
        };
        let count = charts(content).count();
        let gone = open.charts.iter().skip(count);
        if gone.into_iter().any(|stop| stop.focus.is_focused(window)) {
            window.focus(&self.panels.page, cx);
        }
        open.charts.truncate(count);
        while open.charts.len() < count {
            open.charts.push(ChartStop::new(cx));
        }
    }

    /// The `n`th chart of the open panel's page in `channel`.
    pub(super) fn render_chart(
        &mut self,
        channel: ChannelId,
        n: usize,
        chart: &Chart,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The newest number is "now" for a while.
        self.keep_times_fresh(cx);
        let t = self.theme;
        let c = t.colors;
        let reader = self.node_reader(channel);
        let view = reader.chart(chart);
        let Some(stop) = self.panels.open.as_ref().and_then(|o| o.charts.get(n)) else {
            return div().into_any_element();
        };
        let steps = steps(chart);
        let has_keys = stop.focus.is_focused(window);
        let on = stop.step(chart);
        let read = stop.pointed.or(has_keys.then_some(on));
        let read = read.filter(|step| *step < steps);
        let says = |step| SharedString::from(reader.chart_at(chart, step));
        let (heard, reads) = (says(on), read.map(|step| (view.place_of(step), says(step))));
        let plot = self.plot(n, &view, reads, stop.plot.clone(), window, cx);
        let named = |part: &str| {
            let name = format!("panel-chart-{n}{part}");
            move || name
        };
        let listens = |go: Go| {
            let shell = cx.entity().downgrade();
            move |cx: &mut App| drop(shell.update(cx, |this, cx| this.go_in_chart(n, go, cx)))
        };
        let (before, after) = (listens(Go::Before), listens(Go::After));
        let (first, last) = (listens(Go::First), listens(Go::Last));
        let legend = (view.series.iter().enumerate())
            .filter(|_| view.series.len() > 1)
            .map(|(k, series)| {
                let ink = Inks::of(&c).series[k % 3];
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .min_w_0()
                    .text_size(px(t.size.small))
                    .text_color(c.soft)
                    .child(swatch(k, view.bars, ink))
                    .child(div().min_w_0().truncate().child(series.name.clone()))
            });
        keeps_focus(div().id(("panel-chart", n)))
            .debug_selector(named(""))
            .role(Role::Slider)
            .aria_label(SharedString::from(view.said.clone()))
            .aria_value(heard)
            .track_focus(&stop.focus.clone().tab_stop(true))
            .key_context(KEY_CONTEXT)
            .on_action(move |_: &StepBefore, _, cx| before(cx))
            .on_action(move |_: &StepAfter, _, cx| after(cx))
            .on_action(move |_: &FirstStep, _, cx| first(cx))
            .on_action(move |_: &LastStep, _, cx| last(cx))
            .relative()
            .font(number_font())
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(Theme::space(4))
                    .gap_y(px(6.0))
                    .mb(Theme::space(2))
                    .child(
                        div()
                            .min_w_0()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(chart.label.clone()),
                    )
                    .children(legend),
            )
            .child(plot)
            .when(has_keys, |d| {
                d.child(ring(&t).left(px(-4.0)).right(px(-4.0)).top(px(-4.0)))
            })
            .into_any_element()
    }

    /// The plot with all that's written around it. `reads`: where the step is that's read,
    /// and its words.
    fn plot(
        &self,
        n: usize,
        view: &ChartView,
        reads: Option<(f32, SharedString)>,
        drawn_at: Rc<Cell<Bounds<Pixels>>>,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let text = window.text_system();
        let wide = |words: &str, size: f32, weight| {
            let font = Font {
                weight,
                ..number_font()
            };
            f32::from(width_of(text, words, size, font))
        };
        let caption = |words: &str| wide(words, t.size.caption, FontWeight::NORMAL);
        let widest = |widths: &mut dyn Iterator<Item = f32>| widths.fold(0.0, f32::max);
        let left = widest(&mut view.ticks.iter().map(|tick| caption(&tick.text) + TO_TICKS));
        let ends = ends_apart(&view.series);
        let right = widest(
            &mut (ends.iter()).map(|end| wide(&end.text, t.size.small, FontWeight::SEMIBOLD)),
        );
        let (left, right) = (left.max(LEFT), (right + TO_ENDS + 2.0).max(RIGHT));
        let room = (self.page_room(window) - left - right).max(1.0);
        let times = fitting(&view.times, room, caption);

        let small = |d: gpui::Div| d.text_size(px(t.size.caption)).whitespace_nowrap();
        let ticks = view.ticks.iter().map(|tick| {
            small(div())
                .absolute()
                .right(relative(1.0))
                .mr(px(TO_TICKS))
                .top(relative(1.0 - tick.at))
                .mt(px(-WORDS / 2.0))
                .h(px(WORDS))
                .text_color(c.muted)
                .child(tick.text.clone())
        });
        let times = times.into_iter().map(|(from, words)| {
            small(div())
                .absolute()
                .left(px(from))
                .top(relative(1.0))
                .mt(px(4.0))
                .text_color(c.muted)
                .child(words)
        });
        let ends = ends.into_iter().map(|end| {
            div()
                .absolute()
                .left(relative(1.0))
                .ml(px(TO_ENDS))
                .top(relative(1.0 - end.at))
                .mt(px(-WORDS / 2.0))
                .h(px(WORDS))
                .whitespace_nowrap()
                .text_size(px(t.size.small))
                .font_weight(FontWeight::SEMIBOLD)
                .child(end.text)
        });
        let limit = view.limit.as_ref().map(|limit| {
            let words = small(div()).absolute().left_0().max_w_full().truncate();
            let words = match limit.words_above {
                true => words.bottom(relative(limit.at)).mb(px(2.0)),
                false => words.top(relative(1.0 - limit.at)).mt(px(3.0)),
            };
            words.text_color(c.soft).child(limit.label.clone())
        });
        let reads = reads.map(|(at, words)| {
            let line = div().absolute().top_0().bottom_0().left(relative(at));
            let line = line.w(px(1.0)).bg(c.soft);
            let bubble = div()
                .debug_selector(move || format!("panel-chart-{n}-reads"))
                .absolute()
                .top(px(-4.0))
                .px(px(7.0))
                .py(px(2.0))
                .rounded(px(5.0))
                .bg(c.text)
                .text_color(c.bg)
                .text_size(px(t.size.caption))
                .child(words);
            // On the side where there's more room.
            let bubble = match at > 0.6 {
                true => bubble
                    .right(relative(1.0 - at))
                    .mr(px(7.0))
                    .max_w(relative(at)),
                false => bubble
                    .left(relative(at))
                    .ml(px(7.0))
                    .max_w(relative(1.0 - at)),
            };
            [line, bubble]
        });
        let inks = Inks::of(&c);
        let painted = view.clone();
        let pointed = drawn_at.clone();
        let bars = view.bars;
        let steps = view.steps();
        div()
            .id(("panel-chart-plot", n))
            .debug_selector(move || format!("panel-chart-{n}-plot"))
            .relative()
            .h(px(HIGH))
            .ml(px(left))
            .mr(px(right))
            .mb(px(UNDER))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let plot = pointed.get();
                let over = f32::from(event.position.x - plot.left()) / f32::from(plot.size.width);
                this.point_at_chart(n, step_under(over, steps, bars), cx);
            }))
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                if !over {
                    this.point_at_chart(n, None, cx);
                }
            }))
            .child(
                canvas(
                    move |at, _, _| drawn_at.set(at),
                    move |at, (), window, _| paint(&painted, at, &inks, window),
                )
                .absolute()
                .inset_0(),
            )
            .children(ticks)
            .children(times)
            .children(limit)
            .children(ends)
            .children(reads.into_iter().flatten())
            .into_any_element()
    }

    fn point_at_chart(&mut self, n: usize, step: Option<usize>, cx: &mut Context<Self>) {
        let stop = (self.panels.open.as_mut()).and_then(|open| open.charts.get_mut(n));
        if let Some(stop) = stop.filter(|stop| stop.pointed != step) {
            stop.pointed = step;
            cx.notify();
        }
    }

    /// A key on chart `n`.
    fn go_in_chart(&mut self, n: usize, go: Go, cx: &mut Context<Self>) {
        let Some(open) = &mut self.panels.open else {
            return;
        };
        let page = self.panels.held.get(&open.key).and_then(|s| s.page());
        let chart = page.and_then(|page| charts(&page.content).nth(n));
        let (Some(chart), Some(stop)) = (chart, open.charts.get_mut(n)) else {
            return;
        };
        let last = steps(chart).saturating_sub(1);
        let on = stop.step(chart);
        let to = match go {
            Go::Before => on.saturating_sub(1),
            Go::After => (on + 1).min(last),
            Go::First => 0,
            Go::Last => last,
        };
        stop.at = (to != last).then(|| moment(chart, to));
        // The pointer may lie where it was.
        stop.pointed = None;
        cx.notify();
    }
}

fn charts(content: &[WidgetNode]) -> impl Iterator<Item = &Chart> {
    content.iter().filter_map(|node| match node {
        WidgetNode::Chart(chart) => Some(chart),
        _ => None,
    })
}

/// The step a pointer is over that's `at` of the plot's width in it.
pub(super) fn step_under(at: f32, steps: usize, bars: bool) -> Option<usize> {
    let last = steps.checked_sub(1)?;
    let at = at.clamp(0.0, 1.0);
    let step = match bars {
        true => (at * steps as f32).floor(),
        false => (at * last as f32).round(),
    };
    Some((step as usize).min(last))
}

/// The numbers at the lines' ends that don't touch one before them. The rest are read with the
/// pointer or the keys.
pub(super) fn ends_apart(series: &[SeriesView]) -> Vec<Mark> {
    let mut shown: Vec<Mark> = Vec::new();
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
pub(super) fn fitting(times: &[Mark], room: f32, wide: impl Fn(&str) -> f32) -> Vec<(f32, String)> {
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

/// What stands for series `k` beside its name, drawn like it.
fn swatch(k: usize, bars: bool, ink: Hsla) -> gpui::Div {
    let swatch = div().flex_none().w(px(12.0)).flex().items_center();
    if bars {
        return swatch.child(div().size(px(10.0)).rounded(px(2.0)).bg(filling(k, ink)));
    }
    let pieces: &[f32] = match k {
        0 => &[12.0],
        1 => &[5.0, 5.0],
        _ => &[2.0, 2.0, 2.0],
    };
    let pieces = pieces.iter().map(|wide| {
        let piece = div().h(px(3.0)).w(px(*wide)).bg(ink);
        piece.when(k == 0, |d| d.rounded(px(1.5)))
    });
    swatch.justify_between().children(pieces)
}

/// What series `k`'s bars are filled with: all of it, stripes, or a third of the ink.
fn filling(k: usize, ink: Hsla) -> Background {
    match k {
        0 => ink.into(),
        1 => pattern_slash(ink, 2.0, 2.0),
        _ => ink.opacity(0.35).into(),
    }
}

// ---- painting ------------------------------------------------------------------------

fn paint(view: &ChartView, at: Bounds<Pixels>, inks: &Inks, window: &mut Window) {
    for tick in &view.ticks {
        let y = (at.bottom() - at.size.height * tick.at).round();
        let line = Bounds::new(point(at.left(), y), size(at.size.width, px(1.0)));
        window.paint_quad(fill(line, inks.grid));
    }
    if view.bars {
        paint_bars(view, at, inks, window);
    }
    if let Some(LimitView { at: high, .. }) = view.limit {
        let y = at.bottom() - at.size.height * high;
        let mut line = PathBuilder::stroke(px(LIMIT)).dash_array(&[px(6.0), px(4.0)]);
        line.move_to(point(at.left(), y));
        line.line_to(point(at.right(), y));
        paint_path(line, inks.limit, window);
    }
    if !view.bars {
        // The first is on top: it's what the chart is most about.
        for (k, series) in view.series.iter().enumerate().rev() {
            paint_line(k, series, view.series.len() == 1, at, inks, window);
        }
    }
}

fn paint_path(path: PathBuilder, ink: Hsla, window: &mut Window) {
    if let Ok(path) = path.build() {
        window.paint_path(path, ink);
    }
}

/// One series as a line, with a hole where there's no number.
fn paint_line(
    k: usize,
    series: &SeriesView,
    alone: bool,
    at: Bounds<Pixels>,
    inks: &Inks,
    window: &mut Window,
) {
    let ink = inks.series[k % 3];
    let last = series.points.len().saturating_sub(1).max(1) as f32;
    let placed: Vec<Option<Point<Pixels>>> = (series.points.iter().enumerate())
        .map(|(i, high)| {
            let x = at.left() + at.size.width * (i as f32 / last);
            high.map(|high| point(x, at.bottom() - at.size.height * high))
        })
        .collect();
    for piece in placed.split(Option::is_none) {
        let piece: Vec<Point<Pixels>> = piece.iter().copied().flatten().collect();
        let (Some(first), Some(end)) = (piece.first(), piece.last()) else {
            continue;
        };
        if piece.len() == 1 {
            dot(*first, 2.0 * LINE, ink, window);
            continue;
        }
        if alone {
            let mut under = PathBuilder::fill();
            under.move_to(point(first.x, at.bottom()));
            piece.iter().for_each(|to| under.line_to(*to));
            under.line_to(point(end.x, at.bottom()));
            under.close();
            paint_path(under, ink.opacity(0.1), window);
        }
        let dashes = DASHES[k % 3];
        let mut line = PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
            line_width: LINE,
            line_join: LineJoin::Round,
            line_cap: match dashes {
                None => LineCap::Round,
                Some(_) => LineCap::Butt,
            },
            ..StrokeOptions::default()
        }));
        if let Some(dashes) = dashes {
            line = line.dash_array(&dashes.map(px));
        }
        line.move_to(*first);
        piece[1..].iter().for_each(|to| line.line_to(*to));
        paint_path(line, ink, window);
    }
    if let Some(end) = placed.iter().rev().flatten().next() {
        dot(*end, DOT + 2.0 * ROUND_DOT, inks.ground, window);
        dot(*end, DOT, ink, window);
    }
}

fn dot(at: Point<Pixels>, wide: f32, ink: Hsla, window: &mut Window) {
    let half = px(wide / 2.0);
    let place = Bounds::new(point(at.x - half, at.y - half), size(px(wide), px(wide)));
    window.paint_quad(fill(place, ink).corner_radii(half));
}

/// All series as bars, those of one step side by side. Zero is a flat bar, and no number is
/// none at all.
fn paint_bars(view: &ChartView, at: Bounds<Pixels>, inks: &Inks, window: &mut Window) {
    let slot = f32::from(at.size.width) / view.steps().max(1) as f32;
    let many = view.series.len().max(1) as f32;
    let between = BETWEEN_BARS.min(slot / many * 0.3);
    let wide = (slot / many - between).min(BAR);
    let group = many * (wide + between) - between;
    for (k, series) in view.series.iter().enumerate() {
        let ink = filling(k, inks.series[k % 3]);
        let bars = (series.points.iter().enumerate()).filter_map(|(i, high)| Some((i, (*high)?)));
        for (i, high) in bars {
            let x = slot * (i as f32 + 0.5) - group / 2.0 + k as f32 * (wide + between);
            let (low, top) = (view.zero.min(high), view.zero.max(high));
            let tall = ((top - low) * HIGH).max(1.5);
            let y = f32::from(at.size.height) * (1.0 - low) - tall;
            let bar = Bounds::new(at.origin + point(px(x), px(y)), size(px(wide), px(tall)));
            let round = px(4.0f32.min(wide / 2.0).min(tall));
            let corners = match high >= view.zero {
                true => Corners {
                    top_left: round,
                    top_right: round,
                    ..Corners::default()
                },
                false => Corners {
                    bottom_left: round,
                    bottom_right: round,
                    ..Corners::default()
                },
            };
            window.paint_quad(fill(bar, ink).corner_radii(corners));
        }
    }
}
