//! Charts: what they say, reading them with the keys and the pointer, and that all that's
//! written stays where it belongs.

use gpui::{Modifiers, point};
use time::Duration as Span;
use yapp_client_core::chart::{ChartView, Level, LimitView, Mark, SeriesView};
use yapp_protocol::chart::{Chart, ChartLimit, ChartShape, Series};

use super::super::chart::step_under;
use super::super::chart::words::{by_the_limit, ends_apart, fitting};
use super::*;

/// Every five minutes, the last of them just now.
fn soil(series: &[(&str, &[Option<i32>])]) -> Chart {
    let steps = series[0].1.len() as i64;
    let now = OffsetDateTime::now_utc();
    Chart {
        label: "How wet the soil is".into(),
        unit: Some("%".into()),
        shape: Default::default(),
        from: now - Span::seconds(300 * (steps - 1) + 30),
        every_seconds: 300,
        low: Some(0.into()),
        high: Some(80.into()),
        limit: Some(ChartLimit {
            at: 30.into(),
            label: "Too dry below 30 %".into(),
        }),
        series: (series.iter())
            .map(|(name, values)| Series {
                name: (*name).into(),
                values: values.iter().map(|v| v.map(Into::into)).collect(),
            })
            .collect(),
    }
}

const BED: &[Option<i32>] = &[Some(62), Some(48), None, Some(36)];

fn on<'a>(cx: &'a mut TestAppContext, charts: Vec<Chart>) -> Opened<'a> {
    let (mut o, _) = games(cx, &["Greenhouse"]);
    open_nth(&mut o, 0);
    shows(&mut o, charts);
    o
}

fn shows(o: &mut Opened<'_>, charts: Vec<Chart>) {
    let rev = o.shell(|s, _, _| s.panels.asked) + 10;
    let content = charts.into_iter().map(WidgetNode::Chart).collect();
    answers(o, Ok(page(rev, content)));
    o.cx.run_until_parked();
}

/// What the `n`th chart says at the step that's read, its number alone.
fn heard(o: &mut Opened<'_>, n: usize) -> String {
    let tree = a11y_tree::tree(o.cx);
    let charts: Vec<_> = tree.with_role("Slider");
    let said = charts[n].value.clone().unwrap_or_default();
    let number = said.split(" · ").last().unwrap_or_default();
    number.replace('\u{a0}', " ")
}

fn reads(o: &mut Opened<'_>) -> bool {
    o.cx.debug_bounds("panel-chart-0-reads").is_some()
}

#[gpui::test]
fn it_says_now_lowest_highest_and_where_the_limit_is(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![soil(&[("Bed 1", BED)])]);
    let said = said(&mut o).join("\n").replace('\u{a0}', " ");
    let all = "“How wet the soil is”. Now 36 %, lowest 36 %, highest 62 %. \
               Above the line at 30 %, “Too dry below 30 %”.";
    assert!(said.contains(all), "{said}");
}

#[gpui::test]
fn it_is_one_stop_and_the_arrows_read_it(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![soil(&[("Bed 1", BED)]), soil(&[("Bed 2", BED)])]);
    assert!(!reads(&mut o), "nobody reads it yet");
    o.cx.simulate_keystrokes("tab");
    assert!(reads(&mut o));
    assert_eq!(heard(&mut o, 0), "36 %");
    o.cx.simulate_keystrokes("left");
    assert_eq!(heard(&mut o, 0), "no number");
    o.cx.simulate_keystrokes("left left left left");
    assert_eq!(heard(&mut o, 0), "62 %");
    o.cx.simulate_keystrokes("right");
    assert_eq!(heard(&mut o, 0), "48 %");
    o.cx.simulate_keystrokes("end");
    assert_eq!(heard(&mut o, 0), "36 %");
    o.cx.simulate_keystrokes("home");
    assert_eq!(heard(&mut o, 0), "62 %");
    assert_eq!(heard(&mut o, 1), "36 %", "the other stayed");
    o.cx.simulate_keystrokes("tab left left");
    assert_eq!(
        (heard(&mut o, 0), heard(&mut o, 1)),
        ("62 %".into(), "48 %".into())
    );
    assert!(!reads(&mut o), "the keys went on");
}

#[gpui::test]
fn the_keys_stay_on_a_moment_when_newer_numbers_come(cx: &mut TestAppContext) {
    let mut chart = soil(&[("Bed 1", BED)]);
    let mut o = on(cx, vec![chart.clone()]);
    o.cx.simulate_keystrokes("tab left left");
    assert_eq!(heard(&mut o, 0), "48 %");
    let values = &mut chart.series[0].values;
    values.remove(0);
    values.push(Some(20.into()));
    chart.from += Span::seconds(300);
    shows(&mut o, vec![chart.clone()]);
    assert_eq!(heard(&mut o, 0), "48 %");
    // On the last one they stay on the last.
    o.cx.simulate_keystrokes("end");
    let values = &mut chart.series[0].values;
    values.remove(0);
    values.push(Some(18.into()));
    chart.from += Span::seconds(300);
    shows(&mut o, vec![chart]);
    assert_eq!(heard(&mut o, 0), "18 %");
}

#[gpui::test]
fn a_chart_that_goes_leaves_the_keys_on_the_page(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![soil(&[("Bed 1", BED)])]);
    o.cx.simulate_keystrokes("tab");
    shows(&mut o, vec![]);
    assert!(o.shell(|s, window, _| s.panels.page.is_focused(window)));
}

#[gpui::test]
fn the_pointer_reads_the_step_its_over(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![soil(&[("Bed 1", BED)])]);
    let plot = o.cx.debug_bounds("panel-chart-0-plot").expect("a plot");
    for part in [0.02, 0.5, 0.98] {
        let at = point(plot.left() + plot.size.width * part, plot.center().y);
        o.cx.simulate_mouse_move(at, None, Modifiers::default());
        o.cx.run_until_parked();
        let bubble = o.cx.debug_bounds("panel-chart-0-reads").expect("read");
        let inside = bubble.left() >= plot.left() && bubble.right() <= plot.right();
        assert!(inside, "{part}: {bubble:?} in {plot:?}");
    }
    let away = point(plot.left(), plot.bottom() + px(80.0));
    o.cx.simulate_mouse_move(away, None, Modifiers::default());
    o.cx.run_until_parked();
    assert!(!reads(&mut o));
}

#[gpui::test]
fn a_limits_words_are_never_over_whats_drawn(cx: &mut TestAppContext) {
    let low = soil(&[("Bed 1", &[Some(20), Some(10), Some(12)])]);
    let high = Chart {
        shape: ChartShape::Bars,
        ..soil(&[("Bed 1", &[Some(70); 40])])
    };
    let long = |mut chart: Chart| {
        if let Some(limit) = &mut chart.limit {
            limit.label = "Long words ".repeat(4).trim_end().into();
        }
        chart
    };
    let charts = vec![low.clone(), high.clone(), long(low), long(high)];
    let o = on(cx, charts);
    for (wide, tall) in [WIDE, (crate::shell_fixture::TIGHT, 400.0)] {
        o.cx.simulate_resize(size(px(wide), px(tall)));
        o.cx.run_until_parked();
        let bounds = |cx: &mut gpui::VisualTestContext, n: usize, part: &str| {
            let name: &'static str = format!("panel-chart-{n}{part}").leak();
            cx.debug_bounds(name).expect(name)
        };
        for n in 0..4 {
            let words = bounds(o.cx, n, "-limit");
            let (plot, all) = (bounds(o.cx, n, "-plot"), bounds(o.cx, n, ""));
            assert!(words.left() >= all.left(), "{n} at {wide}: {words:?}");
            assert!(words.right() <= all.right(), "{n} at {wide}: {words:?}");
            // By its line where the numbers are low, else beside the title.
            match n == 0 || (n == 2 && wide == WIDE.0) {
                true => assert!(plot.contains(&words.center()), "{n} at {wide}"),
                false => assert!(words.bottom() <= plot.top(), "{n} at {wide}"),
            }
        }
    }
}

/// The longest there may be, in the smallest window and a wide one.
#[gpui::test]
fn the_longest_words_stay_inside_the_page(cx: &mut TestAppContext) {
    let name = "Long name ".repeat(4);
    let many: Vec<Option<i32>> = (0..120).map(|i| Some(i * 7 % 80)).collect();
    let mut chart = soil(&[(&name, &many), (&name, &many), (&name, &many)]);
    chart.label = "What it is about ".repeat(5);
    chart.unit = Some("mm/hour".into());
    let o = on(cx, vec![chart]);
    for (wide, high) in [NARROW, WIDE] {
        o.cx.simulate_resize(size(px(wide), px(high)));
        o.cx.run_until_parked();
        o.cx.simulate_keystrokes("tab");
        let all = o.cx.debug_bounds("panel-chart-0").expect("a chart");
        assert!(all.right() <= px(wide), "{all:?} at {wide}");
        let plot = o.cx.debug_bounds("panel-chart-0-plot").expect("a plot");
        assert!(plot.size.width > px(60.0), "{plot:?} at {wide}");
        // The ring goes around the moments too.
        assert!(all.bottom() >= plot.bottom() + px(16.0), "{all:?}");
        for key in ["home", "end"] {
            o.cx.simulate_keystrokes(key);
            let bubble = o.cx.debug_bounds("panel-chart-0-reads").expect("read");
            assert!(bubble.left() >= plot.left(), "{key} at {wide}");
            assert!(bubble.right() <= plot.right(), "{key} at {wide}");
        }
        o.cx.simulate_keystrokes("shift-tab");
    }
}

/// Numbers as long as there are, with the longest unit, in the smallest window: the plot keeps
/// its room, and what stands beside it is all there. With room for them they're whole.
#[gpui::test]
fn long_numbers_leave_the_plot_its_room(cx: &mut TestAppContext) {
    let long = |unit: &str, low: f64, high: f64| {
        let number = |n: f64| serde_json::Number::from_f64(n);
        let mut chart = soil(&[("Bed 1", &[])]);
        chart.unit = Some(unit.into());
        (chart.low, chart.high, chart.limit) = (number(low), number(high), None);
        chart.series[0].values = vec![number(low), number(high)];
        chart
    };
    let charts = vec![
        long("mm/hours", 999_999_999_998.0, 1e12),
        long("mm/hours", -123_456.123_456_7, -123_456.123_456_5),
        long("mm/hours", -99_940_000_000.0, -99_900_000_000.0),
        long("%", 0.0, 10_000_000.0),
    ];
    let o = on(cx, charts);
    let parts = |cx: &mut gpui::VisualTestContext, n: usize| {
        let all = cx.debug_bounds(format!("panel-chart-{n}").leak());
        let plot = cx.debug_bounds(format!("panel-chart-{n}-plot").leak());
        (all.expect("a chart"), plot.expect("a plot"))
    };
    let (wide, high) = NARROW;
    o.cx.simulate_resize(size(px(wide), px(high)));
    o.cx.run_until_parked();
    for n in 0..4 {
        let (all, plot) = parts(o.cx, n);
        assert!(all.right() <= px(wide), "{n}: {all:?}");
        assert!(
            plot.size.width >= all.size.width * 0.4,
            "{n}: {plot:?} in {all:?}"
        );
    }
    let (_, short) = parts(o.cx, 3);
    let (wide, high) = WIDE;
    o.cx.simulate_resize(size(px(wide), px(high)));
    o.cx.run_until_parked();
    let (all, whole) = parts(o.cx, 3);
    assert!(whole.size.width >= all.size.width * 0.5, "{whole:?}");
    assert!(
        whole.left() - all.left() > short.left() - all.left() + px(20.0),
        "{whole:?}, and {short:?} in the smallest window"
    );
}

#[test]
fn a_step_is_found_under_the_pointer() {
    let line = |at| step_under(at, 5, false);
    assert_eq!([0.0, 0.12, 0.13, 1.0].map(line), [0, 0, 1, 4].map(Some));
    let bars = |at| step_under(at, 5, true);
    assert_eq!([-1.0, 0.19, 0.21, 1.0].map(bars), [0, 0, 1, 4].map(Some));
    assert_eq!(step_under(0.5, 0, false), None);
}

#[test]
fn numbers_that_would_touch_arent_written() {
    let ends = |all: &[f32]| {
        let series: Vec<SeriesView> = (all.iter())
            .map(|at| SeriesView {
                name: String::new(),
                points: Vec::new(),
                end: Some(Level {
                    at: *at,
                    text: at.to_string(),
                    short: String::new(),
                }),
            })
            .collect();
        let shown = ends_apart(&series).into_iter().map(|end| end.text);
        shown.collect::<Vec<_>>()
    };
    assert_eq!(ends(&[0.7, 0.5, 0.2]), ["0.7", "0.5", "0.2"]);
    assert_eq!(ends(&[0.7, 0.65, 0.2]), ["0.7", "0.2"]);

    let time = |at: f32| Mark {
        at,
        text: "20:41".into(),
    };
    let times = [time(0.0), time(0.5), time(1.0)];
    let from = |room| {
        let placed = fitting(&times, room, |_| 30.0);
        placed.into_iter().map(|(from, _)| from).collect::<Vec<_>>()
    };
    assert_eq!(from(200.0), [0.0, 85.0, 170.0]);
    assert_eq!(from(80.0), [0.0, 50.0]);
}

/// A chart with these numbers, from 0 to 1, and its limit at `limit`.
fn drawn(bars: bool, limit: f32, series: &[&[f32]]) -> ChartView {
    let mark = |at: f32| Level {
        at,
        text: String::new(),
        short: String::new(),
    };
    ChartView {
        bars,
        ticks: [0.0, 0.5, 1.0].map(mark).into(),
        times: Vec::new(),
        zero: 0.0,
        limit: Some(LimitView {
            at: limit,
            label: "Full".into(),
        }),
        series: (series.iter())
            .map(|points| SeriesView {
                name: String::new(),
                points: points.iter().map(|at| Some(*at)).collect(),
                end: None,
            })
            .collect(),
        said: String::new(),
    }
}

/// The plot is 120 high and 300 wide here, and the words 80.
#[test]
fn a_limits_words_go_where_nothing_is_drawn() {
    let at = |bars, limit, points: &[f32]| {
        let place = by_the_limit(&drawn(bars, limit, &[points]), 300.0, 80.0);
        place.map(|at| (f32::from(at.x).round(), f32::from(at.y).round()))
    };
    let (above, below) = (30.0 - 18.0, 30.0 + 2.0);
    for bars in [false, true] {
        assert_eq!(at(bars, 0.75, &[0.1; 9]), Some((0.0, above)), "over it");
    }
    let begins_high = [1.0, 0.7, 0.9, 0.2, 0.2, 0.2, 0.2, 0.2, 0.2];
    assert_eq!(at(false, 0.75, &begins_high), Some((220.0, above)));
    assert_eq!(
        at(false, 0.75, &[1.0; 9]),
        Some((0.0, above)),
        "under the line"
    );
    assert_eq!(at(false, 0.75, &[0.8; 9]), Some((0.0, below)));
    assert_eq!(
        at(false, 1.0, &[0.1; 9]),
        Some((0.0, 2.0)),
        "none over the plot"
    );
    assert_eq!(
        at(false, 0.02, &[0.9; 9]),
        Some((0.0, 100.0)),
        "nor on the moments"
    );
    let up_and_down: Vec<f32> = (0..60).map(|i| (i % 2) as f32).collect();
    assert_eq!(at(false, 0.75, &up_and_down), None);
    assert_eq!(at(true, 0.75, &[1.0; 9]), None);
    let few = by_the_limit(&drawn(false, 0.75, &[&[0.1; 9]]), 60.0, 80.0);
    assert_eq!(few, None, "there isn't room for all of it");
    // With a gap where they'd stand.
    let mut gap = drawn(
        false,
        0.75,
        &[&[0.8, 0.8, 0.8, 0.8, 0.8, 0.7, 0.7, 0.8, 0.8]],
    );
    gap.series[0].points[..4].fill(None);
    assert_eq!(
        by_the_limit(&gap, 300.0, 80.0).map(|at| at.x),
        Some(px(0.0))
    );
}
