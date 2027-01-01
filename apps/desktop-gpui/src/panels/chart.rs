//! A chart on a panel or in a message's card (`WidgetNode::Chart`): lines or bars in our colours, with the axis, the
//! moments under it and the bot's limit. What's written comes from
//! [`yapp_client_core::chart`], so it's the same in every app.
//!
//! It's one Tab stop: ← and → go through its steps and Home and End to the ends, and what's
//! read there is what a screen reader hears. The pointer reads the step it's over. Series are
//! told apart by how their line goes too, not only by colour.

pub(super) mod words;

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Background, Bounds, Context, Corners, FocusHandle, Font, FontWeight, Hsla,
    InteractiveElement as _, IntoElement, LineCap, LineJoin, MouseMoveEvent, ParentElement as _,
    PathBuilder, PathStyle, Pixels, Point, Role, SharedString, Size,
    StatefulInteractiveElement as _, StrokeOptions, Styled as _, Window, actions, canvas, div,
    fill, pattern_slash, point, prelude::FluentBuilder as _, px, relative, size,
};
use time::OffsetDateTime;
use yapp_client_core::chart::{ChartView, Level, LimitView, SeriesView, moment, step_of, steps};
use yapp_domain::ChannelId;
use yapp_protocol::chart::Chart;
use yapp_protocol::widgets::WidgetNode;

use self::words::{by_the_limit, ends_apart, fitting};
use crate::message_card::CardAt;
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
/// What stands for a line beside its name.
const SWATCH: f32 = 12.0;
/// How each series' line goes: so long drawn, then so long not.
const DASHES: [Option<[f32; 2]>; 3] = [None, Some([7.0, 4.0]), Some([2.0, 3.0])];

/// What a chart keeps between draws.
pub(crate) struct ChartStop {
    focus: FocusHandle,
    /// The step the keys are on, by its moment: it stays on that when newer ones come. `None`
    /// for the last, whichever that is.
    at: Option<OffsetDateTime>,
    /// The step the pointer is over.
    pointed: Option<usize>,
    /// Where the plot was drawn.
    plot: Rc<Cell<Bounds<Pixels>>>,
}

/// Which chart it is: the open panel's `n`th, or that of a card in a message.
#[derive(Clone, Copy)]
pub(crate) enum ChartAt {
    Page(usize),
    Card(CardAt, usize),
}

impl ChartAt {
    /// The start of its elements' ids.
    fn key(self) -> String {
        match self {
            ChartAt::Page(n) => format!("panel-chart-{n}"),
            ChartAt::Card(card, n) => format!("{}-chart-{n}", card.key()),
        }
    }
}

/// Where a chart is drawn.
pub(crate) struct ChartOn {
    pub at: ChartAt,
    /// How wide it can be.
    pub room: f32,
    pub ground: Hsla,
    /// Whether the keys can come to it: not while it's folded away.
    pub reachable: bool,
}

impl ChartStop {
    /// Whether its plot was drawn above `y`, all of it.
    pub(crate) fn is_above(&self, y: Pixels) -> bool {
        self.plot.get().bottom() <= y
    }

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

/// The room around a chart's plot, and what's written at places of its own.
struct Frame {
    left: f32,
    right: f32,
    /// The numbers beside it are written short: whole, the plot would have under half the room.
    short: bool,
    /// From where each stands under it.
    times: Vec<(f32, String)>,
    /// Where the limit's words begin, if there's a place for them in the plot.
    limit: Option<Point<Pixels>>,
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
    fn of(c: &ThemeColors, ground: Hsla) -> Self {
        Inks {
            series: [c.series_1, c.series_2, c.series_3],
            ground,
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
        if settle_stops(&mut open.charts, content, window, cx) {
            window.focus(&self.panels.page, cx);
        }
    }

    fn chart_stop(&mut self, at: ChartAt) -> Option<&mut ChartStop> {
        match at {
            ChartAt::Page(n) => self.panels.open.as_mut()?.charts.get_mut(n),
            ChartAt::Card(card, n) => self.nodes.cards.get_mut(&card)?.charts.get_mut(n),
        }
    }

    /// A chart in `channel`. Its stop is settled before.
    pub(crate) fn render_chart(
        &mut self,
        channel: ChannelId,
        on: ChartOn,
        chart: &Chart,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The newest number is "now" for a while.
        self.keep_times_fresh(cx);
        let t = self.theme;
        let c = t.colors;
        let ChartOn { at, room, .. } = on;
        let Some(stop) = self.chart_stop(at) else {
            return div().into_any_element();
        };
        let steps = steps(chart);
        let focus = stop.focus.clone();
        let has_keys = focus.is_focused(window);
        let held = stop.step(chart);
        let read = stop.pointed.or(has_keys.then_some(held));
        let drawn_at = stop.plot.clone();
        let reader = self.node_reader(channel);
        let view = reader.chart(chart);
        let read = read.filter(|step| *step < steps);
        let says = |step| SharedString::from(reader.chart_at(chart, step));
        let (heard, reads) = (
            says(held),
            read.map(|step| (view.place_of(step), says(step))),
        );
        let inks = Inks::of(&c, on.ground);
        let frame = self.chart_frame(&view, room, window);
        let by_its_line = frame.limit.is_some();
        let plot = self.plot(&on, &view, frame, reads, drawn_at, cx);
        let named = |part: &str| {
            let name = format!("{}{part}", at.key());
            move || name
        };
        let whole = Rc::new(chart.clone());
        let listens = |go: Go| {
            let (shell, chart) = (cx.entity().downgrade(), whole.clone());
            move |cx: &mut App| {
                let _ = shell.update(cx, |this, cx| this.go_in_chart(at, &chart, go, cx));
            }
        };
        let (before, after) = (listens(Go::Before), listens(Go::After));
        let (first, last) = (listens(Go::First), listens(Go::Last));
        let key = |swatch: gpui::Div, name: &str| {
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .min_w_0()
                .text_size(px(t.size.small))
                .text_color(c.soft)
                .child(swatch)
                .child(div().min_w_0().child(name.to_owned()))
        };
        let legend = (view.series.iter().enumerate())
            .filter(|_| view.series.len() > 1)
            .map(|(k, series)| key(swatch(k, view.bars, inks.series[k % 3]), &series.name));
        // Where there's no free place by its line, its words go up here.
        let limit = (view.limit.as_ref()).filter(|_| !by_its_line).map(|limit| {
            let dashes = pieces(&[5.0, 5.0], LIMIT, inks.limit);
            key(dashes, &limit.label).debug_selector(named("-limit"))
        });
        keeps_focus(div().id(SharedString::from(at.key())))
            .debug_selector(named(""))
            .role(Role::Slider)
            .aria_label(SharedString::from(view.said.clone()))
            .aria_value(heard)
            .track_focus(&focus.tab_stop(on.reachable))
            .key_context(KEY_CONTEXT)
            .on_action(move |_: &StepBefore, _, cx| before(cx))
            .on_action(move |_: &StepAfter, _, cx| after(cx))
            .on_action(move |_: &FirstStep, _, cx| first(cx))
            .on_action(move |_: &LastStep, _, cx| last(cx))
            .relative()
            .pb(px(UNDER))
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
                    .children(legend)
                    .children(limit),
            )
            .child(plot)
            .when(has_keys, |d| d.child(ring(&t).inset(px(-4.0))))
            .into_any_element()
    }

    fn chart_frame(&self, view: &ChartView, all: f32, window: &Window) -> Frame {
        let text = window.text_system();
        let sizes = self.theme.size;
        let small = |words: &str| f32::from(width_of(text, words, sizes.caption, number_font()));
        let bold = Font {
            weight: FontWeight::SEMIBOLD,
            ..number_font()
        };
        let bold = |words: &str| f32::from(width_of(text, words, sizes.small, bold.clone()));
        let ends = ends_apart(&view.series);
        let beside = |short: bool| {
            let left = view.ticks.iter();
            let left = left.map(|tick| small(written(tick, short)) + TO_TICKS);
            let right = ends.iter();
            let right = right.map(|end| bold(written(end, short)) + TO_ENDS + 2.0);
            (left.fold(LEFT, f32::max), right.fold(RIGHT, f32::max))
        };
        let (left, right) = beside(false);
        let short = left + right > all / 2.0;
        let (left, right) = if short { beside(true) } else { (left, right) };
        let room = (all - left - right).max(1.0);
        let limit = view.limit.as_ref();
        Frame {
            left,
            right,
            short,
            times: fitting(&view.times, room, small),
            limit: limit.and_then(|limit| by_the_limit(view, room, small(&limit.label).ceil())),
        }
    }

    /// The plot with all that's written around it. `reads`: where the step is that's read,
    /// and its words.
    fn plot(
        &self,
        on: &ChartOn,
        view: &ChartView,
        frame: Frame,
        reads: Option<(f32, SharedString)>,
        drawn_at: Rc<Cell<Bounds<Pixels>>>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let at = on.at;
        let inks = Inks::of(&c, on.ground);
        let ends = ends_apart(&view.series);
        let short = frame.short;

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
                .child(written(tick, short).to_owned())
        });
        let times = frame.times.into_iter().map(|(from, words)| {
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
                .child(written(&end, short).to_owned())
        });
        let limit = view.limit.as_ref().zip(frame.limit).map(|(limit, place)| {
            small(div())
                .debug_selector(move || format!("{}-limit", at.key()))
                .absolute()
                .left(place.x)
                .top(place.y)
                .h(px(WORDS))
                .line_height(px(WORDS))
                .text_color(c.soft)
                .child(limit.label.clone())
        });
        let reads = reads.map(|(share, words)| {
            let line = div().absolute().top_0().bottom_0().left(relative(share));
            let line = line.w(px(1.0)).bg(c.soft);
            let bubble = div()
                .debug_selector(move || format!("{}-reads", at.key()))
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
            let bubble = match share > 0.6 {
                true => bubble
                    .right(relative(1.0 - share))
                    .mr(px(7.0))
                    .max_w(relative(share)),
                false => bubble
                    .left(relative(share))
                    .ml(px(7.0))
                    .max_w(relative(1.0 - share)),
            };
            [line, bubble]
        });
        let painted = view.clone();
        let pointed = drawn_at.clone();
        let bars = view.bars;
        let steps = view.steps();
        div()
            .id(SharedString::from(format!("{}-over", at.key())))
            .debug_selector(move || format!("{}-plot", at.key()))
            .relative()
            .h(px(HIGH))
            .ml(px(frame.left))
            .mr(px(frame.right))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let plot = pointed.get();
                let over = f32::from(event.position.x - plot.left()) / f32::from(plot.size.width);
                this.point_at_chart(at, step_under(over, steps, bars), cx);
            }))
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                if !over {
                    this.point_at_chart(at, None, cx);
                }
            }))
            .child(
                canvas(
                    move |plot, _, _| drawn_at.set(plot),
                    move |plot, (), window, _| paint(&painted, plot, &inks, window),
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

    fn point_at_chart(&mut self, at: ChartAt, step: Option<usize>, cx: &mut Context<Self>) {
        if let Some(stop) = self.chart_stop(at).filter(|stop| stop.pointed != step) {
            stop.pointed = step;
            cx.notify();
        }
    }

    /// A key on `chart`, which is there.
    fn go_in_chart(&mut self, at: ChartAt, chart: &Chart, go: Go, cx: &mut Context<Self>) {
        let Some(stop) = self.chart_stop(at) else {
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

/// A number beside the plot, as there's room for it.
fn written(level: &Level, short: bool) -> &str {
    match short {
        true => &level.short,
        false => &level.text,
    }
}

/// A stop for each chart of `content`. Whether the keys were on one that went.
pub(crate) fn settle_stops(
    stops: &mut Vec<ChartStop>,
    content: &[WidgetNode],
    window: &Window,
    cx: &mut App,
) -> bool {
    let charts = content.iter();
    let count = charts
        .filter(|node| matches!(node, WidgetNode::Chart(_)))
        .count();
    let mut gone = stops.iter().skip(count);
    let lost = gone.any(|stop| stop.focus.is_focused(window));
    stops.truncate(count);
    while stops.len() < count {
        stops.push(ChartStop::new(cx));
    }
    lost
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

/// What stands for series `k` beside its name, drawn like it.
fn swatch(k: usize, bars: bool, ink: Hsla) -> gpui::Div {
    if bars {
        let bar = div().size(px(10.0)).rounded(px(2.0)).bg(filling(k, ink));
        return div().flex_none().w(px(SWATCH)).child(bar);
    }
    match k {
        0 => pieces(&[SWATCH], 3.0, ink),
        1 => pieces(&[5.0, 5.0], 3.0, ink),
        _ => pieces(&[2.0, 2.0, 2.0], 3.0, ink),
    }
}

/// A swatch of a line in pieces this wide.
fn pieces(wide: &[f32], high: f32, ink: Hsla) -> gpui::Div {
    let round = px(if wide.len() == 1 { high / 2.0 } else { 0.0 });
    let pieces = (wide.iter()).map(|w| div().h(px(high)).w(px(*w)).rounded(round).bg(ink));
    let swatch = div().flex_none().w(px(SWATCH)).flex().items_center();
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
    let placed: Vec<Option<Point<Pixels>>> = (line(series, at.size).into_iter())
        .map(|place| place.map(|place| at.origin + place))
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

/// Where a series' numbers stand in a plot so large.
fn line(series: &SeriesView, plot: Size<Pixels>) -> Vec<Option<Point<Pixels>>> {
    let last = series.points.len().saturating_sub(1).max(1) as f32;
    (series.points.iter().enumerate())
        .map(|(i, high)| {
            let x = plot.width * (i as f32 / last);
            high.map(|high| point(x, plot.height * (1.0 - high)))
        })
        .collect()
}

/// Every bar in a plot so large: whose it is, where, and whether it goes up from zero. Those
/// of one step stand side by side. Zero is a flat bar, and no number is none at all.
fn bars(view: &ChartView, plot: Size<Pixels>) -> Vec<(usize, Bounds<Pixels>, bool)> {
    if !view.bars {
        return Vec::new();
    }
    let slot = f32::from(plot.width) / view.steps().max(1) as f32;
    let many = view.series.len().max(1) as f32;
    let between = BETWEEN_BARS.min(slot / many * 0.3);
    let wide = (slot / many - between).min(BAR);
    let group = many * (wide + between) - between;
    let all = view.series.iter().enumerate().flat_map(|(k, series)| {
        let numbers = series.points.iter().enumerate();
        numbers.filter_map(move |(i, high)| Some((k, i, (*high)?)))
    });
    all.map(|(k, i, high)| {
        let x = slot * (i as f32 + 0.5) - group / 2.0 + k as f32 * (wide + between);
        let (low, top) = (view.zero.min(high), view.zero.max(high));
        let tall = (f32::from(plot.height) * (top - low)).max(1.5);
        let y = f32::from(plot.height) * (1.0 - low) - tall;
        let bar = Bounds::new(point(px(x), px(y)), size(px(wide), px(tall)));
        (k, bar, high >= view.zero)
    })
    .collect()
}

fn paint_bars(view: &ChartView, at: Bounds<Pixels>, inks: &Inks, window: &mut Window) {
    for (k, bar, up) in bars(view, at.size) {
        let round = px(4.0).min(bar.size.width / 2.0).min(bar.size.height);
        let corners = match up {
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
        let bar = Bounds::new(at.origin + bar.origin, bar.size);
        let ink = filling(k, inks.series[k % 3]);
        window.paint_quad(fill(bar, ink).corner_radii(corners));
    }
}
