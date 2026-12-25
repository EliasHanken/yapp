//! Charts: what they say, reading them with the keys and the pointer, and that all that's
//! written stays where it belongs.

use gpui::{Modifiers, point};
use time::Duration as Span;
use yapp_client_core::chart::{Mark, SeriesView};
use yapp_protocol::chart::{Chart, ChartLimit, Series};

use super::super::chart::{ends_apart, fitting, step_under};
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
    let all = "How wet the soil is. Now 36 %, lowest 36 %, highest 62 %. \
               Line at 30 %, Too dry below 30 %: above it.";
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

/// The longest there may be, in the smallest window and a wide one.
#[gpui::test]
fn the_longest_words_stay_inside_the_page(cx: &mut TestAppContext) {
    let name = "Long name ".repeat(4);
    let many: Vec<Option<i32>> = (0..120).map(|i| Some(i * 7 % 80)).collect();
    let mut chart = soil(&[(&name, &many), (&name, &many), (&name, &many)]);
    chart.label = "What it is about ".repeat(5);
    chart.unit = Some("mm/hour".into());
    let mut o = on(cx, vec![chart]);
    for (wide, high) in [NARROW, WIDE] {
        o.cx.simulate_resize(size(px(wide), px(high)));
        o.cx.run_until_parked();
        o.cx.simulate_keystrokes("tab");
        let all = o.cx.debug_bounds("panel-chart-0").expect("a chart");
        assert!(all.right() <= px(wide), "{all:?} at {wide}");
        let plot = o.cx.debug_bounds("panel-chart-0-plot").expect("a plot");
        assert!(plot.size.width > px(60.0), "{plot:?} at {wide}");
        for key in ["home", "end"] {
            o.cx.simulate_keystrokes(key);
            let bubble = o.cx.debug_bounds("panel-chart-0-reads").expect("read");
            assert!(bubble.left() >= plot.left(), "{key} at {wide}");
            assert!(bubble.right() <= plot.right(), "{key} at {wide}");
        }
        o.cx.simulate_keystrokes("shift-tab");
    }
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
                end: Some(Mark {
                    at: *at,
                    text: at.to_string(),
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
