//! Rows that run by themselves: the bar and the time left go on without a new page, only
//! while someone can see them, and end at "any moment now".

use std::time::{Duration, Instant};

use gpui::WindowVisibility;
use time::Duration as Span;
use yapp_protocol::panels::Runs;

use super::*;

/// Begun an hour ago, with so many seconds to go.
fn print(left: i64) -> PanelRow {
    let now = OffsetDateTime::now_utc();
    PanelRow {
        title: Some("The wing".into()),
        tone: Some(RowTone::Busy),
        bar: Some(5),
        runs: Some(Runs {
            from: now - Span::hours(1),
            until: now + Span::seconds(left),
        }),
        ..PanelRow::new("print")
    }
}

/// The open panel shows `rows`, sent when the server's clock was `ahead` of ours.
fn shows(o: &mut Opened<'_>, rows: Vec<PanelRow>, ahead: Span) {
    let rev = o.shell(|s, _, _| s.panels.asked) + 10;
    let mut answer = page(rev, vec![WidgetNode::Rows { rows }]);
    if let PanelAnswer::Page { now, .. } = &mut answer {
        *now = Some(OffsetDateTime::now_utc() + ahead);
    }
    answers(o, Ok(answer));
    o.cx.run_until_parked();
}

fn on<'a>(cx: &'a mut TestAppContext, rows: Vec<PanelRow>) -> Opened<'a> {
    let (mut o, _) = games(cx, &["Printers"]);
    open_nth(&mut o, 0);
    shows(&mut o, rows, Span::ZERO);
    o
}

/// When the page is drawn again by itself.
fn due(o: &mut Opened<'_>) -> Option<Instant> {
    o.shell(|s, _, _| s.panels.open.as_ref()?.tick.as_ref().map(|tick| tick.at))
}

fn waits(o: &mut Opened<'_>, seconds: u64) {
    o.cx.executor().advance_clock(Duration::from_secs(seconds));
    o.cx.run_until_parked();
}

/// How much of its bar is full.
fn full(o: &mut Opened<'_>) -> f32 {
    let bar = o.cx.debug_bounds("panel-row-print-bar").expect("a bar");
    let full = o.cx.debug_bounds("bar-full").expect("its fill");
    full.size.width / bar.size.width
}

#[gpui::test]
fn the_bar_and_the_time_left_are_the_apps(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![print(3 * 3600 + 30)]);
    assert!(says(&mut o, "The wing, 3 hours left, busy"));
    assert!(!says(&mut o, "5 %"), "what older apps show");
    assert!((full(&mut o) - 0.25).abs() < 0.01, "an hour of four");
}

#[gpui::test]
fn it_goes_by_the_servers_clock(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![]);
    shows(&mut o, vec![print(3 * 3600 + 30)], Span::hours(1));
    assert!(says(&mut o, "2 hours left"));
}

#[gpui::test]
fn it_moves_once_a_second_from_one_page(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![print(300)]);
    let mut last = due(&mut o).expect("drawn again");
    assert!(last <= o.cx.executor().now() + Duration::from_secs(1));
    for _ in 0..3 {
        waits(&mut o, 1);
        let next = due(&mut o).expect("and again");
        assert!(next > last);
        last = next;
    }
}

#[gpui::test]
fn nothing_goes_on_where_nobody_sees_it(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![print(300)]);
    o.cx.simulate_visibility_change(WindowVisibility::Hidden);
    waits(&mut o, 2);
    assert_eq!(due(&mut o), None, "in a window that's hidden");
    o.cx.simulate_visibility_change(WindowVisibility::Visible);
    o.cx.run_until_parked();
    assert!(due(&mut o).is_some());

    let rows = (0..40).map(|n| PanelRow {
        title: Some("A long queue".into()),
        ..PanelRow::new(n.to_string())
    });
    shows(&mut o, rows.chain([print(300)]).collect(), Span::ZERO);
    waits(&mut o, 2);
    assert_eq!(due(&mut o), None, "further down");
    o.shell(|s, _, cx| {
        let open = s.panels.open.as_ref().expect("open");
        open.scroll.scroll_to_bottom();
        cx.notify();
    });
    o.cx.run_until_parked();
    assert!(due(&mut o).is_some(), "scrolled to");

    o.shell(|s, _, cx| s.leave_panel(cx));
    waits(&mut o, 2);
    assert!(o.shell(|s, _, _| s.panels.open.is_none()));
}

#[gpui::test]
fn after_the_end_its_any_moment_now(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![print(-1)]);
    assert!(says(&mut o, "The wing, any moment now, busy"));
    assert_eq!(full(&mut o), 1.0);
    assert_eq!(due(&mut o), None);
}

/// What the keys are on isn't read out each second.
#[gpui::test]
fn the_time_left_is_said_when_the_keys_come_to_it(cx: &mut TestAppContext) {
    let rows = |left| {
        let other = PanelRow {
            title: Some("The lamp".into()),
            ..PanelRow::new("lamp")
        };
        vec![print(left), other]
    };
    let all = rows(1_810);
    let mut o = on(cx, all.clone());
    o.cx.simulate_keystrokes("tab");
    let lit = |o: &mut Opened<'_>| {
        let tree = a11y_tree::tree(o.cx);
        let on = tree.active.clone().or(tree.focus.clone());
        let node = tree.nodes.into_iter().find(|n| Some(&n.key) == on.as_ref());
        node.and_then(|n| n.label).unwrap_or_default()
    };
    assert_eq!(lit(&mut o), "The wing, 30 minutes left, busy");
    shows(&mut o, all.clone(), Span::minutes(10));
    assert_eq!(lit(&mut o), "The wing, 30 minutes left, busy", "as it was");
    o.cx.simulate_keystrokes("down up");
    assert_eq!(lit(&mut o), "The wing, 20 minutes left, busy");
    shows(&mut o, all, Span::hours(1));
    assert_eq!(lit(&mut o), "The wing, any moment now, busy", "that's news");
}
