//! Rows on a panel: how they line up, move to a new place, take the keys and the mouse, and
//! what's said of them.

use std::time::Duration;

use gpui::{
    Bounds, Modifiers, MouseButton, Pixels, Point, ScrollDelta, ScrollEvent, Styled as _, point,
};

use super::*;

/// One for each name, first to last, each with a button.
fn ladder(names: &[&str]) -> WidgetNode {
    let row = |(i, name): (usize, &&str)| PanelRow {
        lead: Some((i + 1).to_string()),
        title: Some((*name).into()),
        value: Some("3".into()),
        button: Some(RowButton::new("cheer", format!("Cheer {name}"))),
        ..PanelRow::new(name.to_lowercase())
    };
    WidgetNode::Rows {
        rows: names.iter().enumerate().map(row).collect(),
    }
}

/// The open panel shows `content` now.
pub(super) fn shows(o: &mut Opened<'_>, content: Vec<WidgetNode>) {
    let rev = o.shell(|s, _, _| s.panels.asked) + 10;
    answers(o, Ok(page(rev, content)));
    o.cx.run_until_parked();
}

/// A window on a panel that shows `content`.
pub(super) fn on<'a>(cx: &'a mut TestAppContext, content: Vec<WidgetNode>) -> Opened<'a> {
    let (mut o, _) = games(cx, &["Scores", "Thursday"]);
    open_nth(&mut o, 0);
    shows(&mut o, content);
    o
}

pub(super) fn at(o: &mut Opened<'_>, what: &str) -> Bounds<Pixels> {
    maybe_at(o, what).unwrap_or_else(|| panic!("{what} isn't drawn"))
}

fn maybe_at(o: &mut Opened<'_>, what: &str) -> Option<Bounds<Pixels>> {
    // The name of something on screen lives as long as the test.
    o.cx.debug_bounds(Box::leak(what.to_owned().into_boxed_str()))
}

/// What a screen reader is on.
pub(super) fn lit(o: &mut Opened<'_>) -> String {
    let tree = a11y_tree::tree(o.cx);
    let on = tree.active.clone().or(tree.focus.clone());
    let node = tree.nodes.into_iter().find(|n| Some(&n.key) == on.as_ref());
    node.and_then(|n| n.label).unwrap_or_default()
}

/// Whose button was pressed since this was last asked.
fn cheered(o: &mut Opened<'_>) -> Option<String> {
    o.shell(|s, _, _| {
        let pressed = s.panels.open.as_mut().expect("open").pressed.take()?;
        pressed.row().map(str::to_owned)
    })
}

/// A machine whose button does `what` now.
fn mill(what: &str) -> WidgetNode {
    let row = PanelRow {
        title: Some("The mill".into()),
        button: Some(RowButton::new(what, what)),
        ..PanelRow::new("mill")
    };
    WidgetNode::Rows { rows: vec![row] }
}

/// What was pressed since this was last asked.
fn did(o: &mut Opened<'_>) -> Option<String> {
    o.shell(|s, _, _| {
        let pressed = s.panels.open.as_mut().expect("open").pressed.take()?;
        Some(pressed.custom_id().to_owned())
    })
}

fn moves_to(o: &mut Opened<'_>, to: Point<Pixels>) {
    o.cx.simulate_mouse_move(to, None, Modifiers::default());
}

/// Down and up where the pointer is.
fn clicks(o: &mut Opened<'_>, at: Point<Pixels>) -> Option<String> {
    o.cx.simulate_click(at, Modifiers::default());
    cheered(o)
}

/// Time goes by, and it's drawn again.
fn waits(o: &mut Opened<'_>, ms: u64) {
    o.cx.executor().advance_clock(Duration::from_millis(ms));
    o.shell(|_, _, cx| cx.notify());
}

#[gpui::test]
fn a_list_is_one_stop_and_the_arrows_walk_it(cx: &mut TestAppContext) {
    let names = ["Ada", "Bo", "Cy"];
    let mut o = on(cx, vec![ladder(&names), button("a")]);
    o.cx.simulate_keystrokes("tab");
    assert_eq!(lit(&mut o), "1, Ada, 3");
    o.cx.simulate_keystrokes("down");
    assert_eq!(lit(&mut o), "2, Bo, 3");
    o.cx.simulate_keystrokes("end");
    assert_eq!(lit(&mut o), "3, Cy, 3");
    o.cx.simulate_keystrokes("home");
    assert_eq!(lit(&mut o), "1, Ada, 3");
    // To its button, back, and on from there.
    o.cx.simulate_keystrokes("right");
    assert_eq!(lit(&mut o), "Cheer Ada");
    o.cx.simulate_keystrokes("left");
    assert_eq!(lit(&mut o), "1, Ada, 3");
    o.cx.simulate_keystrokes("right down");
    assert_eq!(lit(&mut o), "2, Bo, 3");
    // Enter goes to the button before it presses it.
    o.press("enter");
    assert_eq!(cheered(&mut o), None);
    assert_eq!(lit(&mut o), "Cheer Bo");
    o.press("enter");
    assert_eq!(cheered(&mut o).as_deref(), Some("bo"));
    // From a button Tab leaves the list, as from a row.
    o.cx.simulate_keystrokes("tab");
    assert_eq!(lit(&mut o), "Press a");
    o.cx.simulate_keystrokes("shift-tab");
    assert_eq!(lit(&mut o), "2, Bo, 3");
}

#[gpui::test]
fn a_rows_button_says_its_row(cx: &mut TestAppContext) {
    let row = |name: &str, does: &str| PanelRow {
        title: Some(name.into()),
        button: Some(RowButton::new("do", does)),
        ..PanelRow::new(name.to_lowercase())
    };
    let rows = vec![
        row("shop", "Restart"),
        row("letters", "Restart"),
        // The bot has said it already.
        row("Ada", "Cheer Ada"),
    ];
    let mut o = on(cx, vec![WidgetNode::Rows { rows }]);
    let said = |o: &mut Opened<'_>| -> Vec<String> {
        let tree = a11y_tree::tree(o.cx);
        let all = tree.with_role("Button").into_iter();
        let all = all.filter_map(|n| n.label.clone());
        all.filter(|l| l.starts_with("Restart") || l.starts_with("Cheer"))
            .collect()
    };
    assert_eq!(
        said(&mut o),
        ["Restart, shop", "Restart, letters", "Cheer Ada"]
    );
    o.shell(|s, _, cx| {
        s.connection = yapp_client_core::ConnectionState::Offline {
            retry_in_ms: 60_000,
        };
        cx.notify();
    });
    let off = "Restart, shop, not while you're offline";
    assert_eq!(said(&mut o)[0], off);
}

#[gpui::test]
fn the_keys_stay_on_a_row_that_moves(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![ladder(&["Ada", "Bo", "Cy", "Di"])]);
    o.cx.simulate_keystrokes("tab down down");
    assert_eq!(lit(&mut o), "3, Cy, 3");
    shows(&mut o, vec![ladder(&["Cy", "Ada", "Bo", "Di"])]);
    assert_eq!(lit(&mut o), "1, Cy, 3");
    o.cx.simulate_keystrokes("right");
    shows(&mut o, vec![ladder(&["Ada", "Bo", "Di", "Cy"])]);
    assert_eq!(lit(&mut o), "Cheer Cy");
    o.press("enter");
    assert_eq!(cheered(&mut o).as_deref(), Some("cy"));
    // Also when another list comes before its own.
    let other = WidgetNode::Rows {
        rows: vec![PanelRow::new("other")],
    };
    let list = ladder(&["Ada", "Bo", "Cy", "Di"]);
    shows(&mut o, vec![other, text("And"), list]);
    assert_eq!(lit(&mut o), "Cheer Cy");
}

#[gpui::test]
fn the_nearest_row_gets_the_keys_of_one_that_goes(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![ladder(&["Ada", "Bo", "Cy"])]);
    o.cx.simulate_keystrokes("tab down");
    shows(&mut o, vec![ladder(&["Ada", "Cy"])]);
    assert_eq!(lit(&mut o), "2, Cy, 3");
    // Not its button: Enter would press what nobody chose.
    o.cx.simulate_keystrokes("right");
    shows(&mut o, vec![ladder(&["Ada"])]);
    assert_eq!(lit(&mut o), "1, Ada, 3");
    // A row that lost its button keeps them itself.
    o.cx.simulate_keystrokes("right");
    let mut plain = ladder(&["Ada"]);
    if let WidgetNode::Rows { rows } = &mut plain {
        rows[0].button = None;
    }
    shows(&mut o, vec![plain]);
    assert_eq!(lit(&mut o), "1, Ada, 3");
    shows(&mut o, vec![text("All done")]);
    assert_eq!(lit(&mut o), "Scores, from Game night, a bot");
}

/// A press is for the row that was under the pointer when it went down.
#[gpui::test]
fn a_press_goes_to_the_row_it_began_on(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![ladder(&["Ada", "Bo", "Cy"])]);
    let (left, none) = (MouseButton::Left, Modifiers::default());
    let button = at(&mut o, "panel-row-bo-button").center();
    o.cx.simulate_mouse_move(button, None, none);
    o.cx.simulate_mouse_down(button, left, none);
    shows(&mut o, vec![ladder(&["Bo", "Ada", "Cy"])]);
    o.cx.simulate_mouse_up(button, left, none);
    assert_eq!(cheered(&mut o).as_deref(), Some("bo"));
    // Once, when nothing moved.
    let button = at(&mut o, "panel-row-cy-button").center();
    o.cx.simulate_click(button, none);
    assert_eq!(cheered(&mut o).as_deref(), Some("cy"));
    o.cx.simulate_mouse_up(button, left, none);
    assert_eq!(cheered(&mut o), None);
    // Drawn away from it, it's no press, on it or on another.
    o.cx.simulate_mouse_down(button, left, none);
    let away = at(&mut o, "panel-row-ada-button").center();
    o.cx.simulate_mouse_move(away, left, none);
    o.cx.simulate_mouse_up(away, left, none);
    assert_eq!(cheered(&mut o), None);
}

/// The row stays and its button becomes another: what was there when you began is pressed,
/// which its bot no longer has, or nothing.
#[gpui::test]
fn a_press_never_goes_to_what_its_button_became(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![mill("stop")]);
    let (left, none) = (MouseButton::Left, Modifiers::default());
    let button = at(&mut o, "panel-row-mill-button").center();
    moves_to(&mut o, button);
    o.cx.simulate_mouse_down(button, left, none);
    shows(&mut o, vec![mill("start")]);
    o.cx.simulate_mouse_up(button, left, none);
    assert_eq!(did(&mut o).as_deref(), Some("stop"));

    o.cx.simulate_keystrokes("tab right enter");
    assert_eq!(lit(&mut o), "start, The mill");
    shows(&mut o, vec![mill("stop")]);
    assert_eq!(lit(&mut o), "stop, The mill", "the keys stay");
    o.comes_up("enter");
    assert_eq!(did(&mut o), None);
    // Held on, it's still that one press.
    o.cx.simulate_keystrokes("enter");
    shows(&mut o, vec![mill("start")]);
    o.goes_on("enter", 3);
    o.comes_up("enter");
    assert_eq!(did(&mut o), None);
    o.press("enter");
    assert_eq!(did(&mut o).as_deref(), Some("start"));
}

/// What you were about to press went, and another row's button is there: you saw the old one.
#[gpui::test]
fn a_button_that_came_under_a_still_pointer_waits_a_moment(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![ladder(&["Ada", "Bo", "Cy"])]);
    o.cx.update(|_, cx| cx.set_reduce_motion(true));
    let pointer = at(&mut o, "panel-row-bo-button").center();
    let below = at(&mut o, "panel-row-cy-button").center();
    moves_to(&mut o, pointer);
    waits(&mut o, 1000);
    shows(&mut o, vec![ladder(&["Bo", "Ada", "Cy"])]);
    assert_eq!(clicks(&mut o, pointer), None);
    waits(&mut o, 100);
    assert_eq!(clicks(&mut o, pointer), None);
    waits(&mut o, 250);
    assert_eq!(clicks(&mut o, pointer).as_deref(), Some("ada"));

    // One you move to is pressed at once, and one that stayed.
    shows(&mut o, vec![ladder(&["Ada", "Bo", "Cy"])]);
    moves_to(&mut o, below);
    assert_eq!(clicks(&mut o, below).as_deref(), Some("cy"));
    shows(&mut o, vec![ladder(&["Bo", "Ada", "Cy"])]);
    assert_eq!(clicks(&mut o, below).as_deref(), Some("cy"));

    // The keys were on their row all the time.
    o.cx.simulate_keystrokes("tab right");
    let on = lit(&mut o);
    shows(&mut o, vec![ladder(&["Cy", "Ada", "Bo"])]);
    o.press("enter");
    let pressed = cheered(&mut o).expect("a press");
    assert_eq!(on.to_lowercase(), format!("cheer {pressed}"));
}

/// Scrolling is your own doing: what's under the pointer then is what you see there.
#[gpui::test]
fn a_press_right_after_scrolling_counts(cx: &mut TestAppContext) {
    let names: Vec<String> = (0..50).map(|n| format!("P{n}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut o = on(cx, vec![ladder(&names)]);
    let pointer = at(&mut o, "panel-row-p4-button").center();
    let row = at(&mut o, "panel-row-p5").top() - at(&mut o, "panel-row-p4").top();
    moves_to(&mut o, pointer);
    waits(&mut o, 1000);
    o.cx.simulate_event(ScrollEvent {
        position: pointer,
        delta: ScrollDelta::Pixels(point(px(0.0), -row * 3.0)),
        ..ScrollEvent::default()
    });
    assert_eq!(clicks(&mut o, pointer).as_deref(), Some("p7"));
}

/// Let go beside the button it began on, a press is taken back.
#[gpui::test]
fn a_press_is_taken_back_off_its_button_or_by_another(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![ladder(&["Ada", "Bo", "Cy"])]);
    let (left, none) = (MouseButton::Left, Modifiers::default());
    let button = at(&mut o, "panel-row-bo-button");
    let edge = point(button.left() + px(2.0), button.center().y);
    o.cx.simulate_mouse_down(edge, left, none);
    o.cx.simulate_mouse_up(edge - point(px(4.0), px(0.0)), left, none);
    assert_eq!(cheered(&mut o), None);

    o.cx.simulate_mouse_down(edge, left, none);
    let beside = at(&mut o, "panel-row-cy-name").center();
    o.cx.simulate_mouse_down(beside, MouseButton::Right, none);
    shows(&mut o, vec![ladder(&["Bo", "Ada", "Cy"])]);
    o.cx.simulate_mouse_up(edge, left, none);
    assert_eq!(cheered(&mut o), None);
}

#[gpui::test]
fn tab_comes_back_to_the_row_it_left_wherever_that_is(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![ladder(&["Ada", "Bo", "Cy"]), button("a")]);
    o.cx.simulate_keystrokes("tab down tab");
    assert_eq!(lit(&mut o), "Press a");
    let list = ladder(&["Bo", "Cy", "Ada"]);
    shows(&mut o, vec![list, button("a")]);
    o.cx.simulate_keystrokes("shift-tab");
    assert_eq!(lit(&mut o), "1, Bo, 3");
}

#[gpui::test]
fn a_row_glides_to_its_new_place_unless_motion_is_less(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![ladder(&["Ada", "Bo", "Cy"])]);
    let top = |o: &mut Opened<'_>, what: &str| at(o, what).top();
    let was = top(&mut o, "panel-row-cy-drawn");
    let first = top(&mut o, "panel-row-ada-drawn");
    shows(&mut o, vec![ladder(&["Cy", "Ada", "Bo"])]);
    let place = top(&mut o, "panel-row-cy");
    assert_eq!(place, first, "its place is the new one at once");
    assert_eq!(
        top(&mut o, "panel-row-cy-drawn"),
        was,
        "it leaves from the old"
    );
    let later = |o: &mut Opened<'_>, ms: u64| {
        o.cx.executor()
            .advance_clock(std::time::Duration::from_millis(ms));
        o.shell(|_, _, cx| cx.notify());
        at(o, "panel-row-cy-drawn").top()
    };
    let half = later(&mut o, 40);
    assert!(first < half && half < was, "{first:?} < {half:?} < {was:?}");
    assert_eq!(later(&mut o, 200), first);
    // What only grew above the list isn't a move.
    let list = ladder(&["Cy", "Ada", "Bo"]);
    shows(&mut o, vec![text("Hello"), list]);
    let drawn = top(&mut o, "panel-row-cy-drawn");
    assert_eq!(drawn, top(&mut o, "panel-row-cy"));

    o.cx.update(|_, cx| cx.set_reduce_motion(true));
    shows(&mut o, vec![ladder(&["Ada", "Bo", "Cy"])]);
    let drawn = top(&mut o, "panel-row-cy-drawn");
    assert_eq!(drawn, top(&mut o, "panel-row-cy"));
}

#[gpui::test]
fn another_panels_rows_stand_still(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![ladder(&["Ada", "Bo", "Cy"])]);
    open_nth(&mut o, 1);
    shows(&mut o, vec![ladder(&["Cy", "Ada", "Bo"])]);
    let drawn = at(&mut o, "panel-row-cy-drawn");
    assert_eq!(drawn.top(), at(&mut o, "panel-row-cy").top());
}

/// A bot can write "You" where it likes; the mark is ours.
#[gpui::test]
fn your_own_row_is_marked_and_said(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![text("Hello")]);
    let me = o.shell(|s, _, _| s.client.user_id());
    let mine = PanelRow {
        person: Some(me),
        title: Some("Ada".into()),
        value: Some("14".into()),
        ..PanelRow::new("mine")
    };
    let pretends = PanelRow {
        title: Some("You".into()),
        person: Some(UserId::new()),
        ..PanelRow::new("another")
    };
    let rows = vec![mine, pretends];
    shows(&mut o, vec![WidgetNode::Rows { rows }]);
    let tree = a11y_tree::tree(o.cx);
    let ours = "Your row, marked by YAPP";
    let marks = (tree.nodes.iter()).filter(|n| n.label.as_deref() == Some(ours));
    assert_eq!(marks.count(), 1);
    // Said with the row when the arrows come to it, and never as the row's own words.
    let described: Vec<_> = (tree.nodes.iter())
        .filter(|n| n.description.as_deref() == Some(ours))
        .map(|n| n.label.clone().unwrap_or_default())
        .collect();
    assert_eq!(described, ["Ada, 14"]);
    assert!(maybe_at(&mut o, "panel-row-mine-you").is_some());
    assert!(maybe_at(&mut o, "panel-row-another-you").is_none());
    // It reaches out past what a bot fills.
    let mark = at(&mut o, "panel-row-mine-you");
    assert!(mark.left() < at(&mut o, "panel-row-mine").left());
}

#[gpui::test]
fn the_columns_line_up_and_bars_can_be_compared(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![text("Hello")]);
    let me = o.shell(|s, _, _| s.client.user_id());
    let row = |id: &str, value: &str| PanelRow {
        title: Some(id.into()),
        value: Some(value.into()),
        bar: Some(50),
        ..PanelRow::new(id)
    };
    let rows = vec![
        PanelRow {
            lead: Some("9".into()),
            person: Some(me),
            ..row("picture", "1")
        },
        PanelRow {
            lead: Some("10".into()),
            icon: Some(yapp_protocol::panels::RowIcon::Car),
            button: Some(RowButton::new("go", "Go")),
            ..row("icon", "No answer yet")
        },
        PanelRow {
            tone: Some(RowTone::Warning),
            ..row("neither", "")
        },
    ];
    shows(&mut o, vec![WidgetNode::Rows { rows }]);
    let bars = ["picture", "icon", "neither"].map(|id| at(&mut o, &format!("panel-row-{id}-bar")));
    for bar in bars {
        assert_eq!((bar.left(), bar.right()), (bars[0].left(), bars[0].right()));
    }
    let leads = ["picture", "icon"].map(|id| at(&mut o, &format!("panel-row-{id}-lead")));
    assert_eq!(leads[0].right(), leads[1].right(), "numbers end together");
}

#[gpui::test]
fn the_value_of_a_row_without_a_button_is_at_the_edge(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![text("Hello")]);
    let row = |id: &str, bar: Option<u8>, button: bool| PanelRow {
        title: Some(id.into()),
        value: Some("Nobody yet".into()),
        button: button.then(|| RowButton::new("go", "I'll look")),
        bar,
        ..PanelRow::new(id)
    };
    // One that prints has a bar, one that's done a button, and neither has both.
    let rows = vec![
        row("change", None, false),
        row("looks", None, true),
        row("short", None, true),
        row("prints", Some(50), false),
    ];
    shows(&mut o, vec![WidgetNode::Rows { rows }]);
    // The page's words end where its rows do.
    let edge = at(&mut o, "panel-row-change-drawn").right();
    let [change, looks, short, prints] = ["change", "looks", "short", "prints"]
        .map(|id| at(&mut o, &format!("panel-row-{id}-value")));
    assert_eq!((change.right(), prints.right()), (edge, edge));
    assert_eq!(looks.right(), short.right(), "beside buttons they line up");
    assert!(looks.right() < edge - px(40.0), "{looks:?}");
}

#[gpui::test]
fn in_little_room_a_rows_button_has_its_own_line(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![ladder(&["Ada", "Bo"])]);
    for (window, below) in [(WIDE, false), (NARROW, true)] {
        resize(&mut o, window);
        let button = at(&mut o, "panel-row-ada-button");
        let about = at(&mut o, "panel-row-ada-name");
        assert_eq!(button.top() >= about.bottom(), below, "{window:?}");
    }
}

#[gpui::test]
fn fifty_long_rows_fit_the_smallest_window(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![text("Hello")]);
    resize(&mut o, NARROW);
    let row = |n: usize| PanelRow {
        lead: Some(format!("{}", n + 1)),
        title: Some("a name with no end ".repeat(4)),
        note: Some("and a note that goes on as long".repeat(3)),
        value: Some("3.6 of 4 GB and more".into()),
        value_note: Some("a note under it that is long too".into()),
        bar: Some(90),
        button: Some(RowButton::new("in", "I'm in for it")),
        ..PanelRow::new(n.to_string())
    };
    let rows = (0..50).map(row).collect();
    shows(&mut o, vec![WidgetNode::Rows { rows }]);
    let inside = |o: &mut Opened<'_>, what: &str| {
        let (it, page) = (at(o, what), at(o, "panel-content"));
        assert!(
            it.left() >= page.left() && it.right() <= page.right(),
            "{what}: {it:?} in {page:?}"
        );
    };
    for part in ["name", "bar", "value", "button"] {
        inside(&mut o, &format!("panel-row-49-{part}"));
    }
    // The keys take what scrolls along.
    o.cx.simulate_keystrokes("tab end");
    let (last, page) = (at(&mut o, "panel-row-49"), at(&mut o, "panel-page"));
    assert!(last.bottom() <= page.bottom(), "{last:?} in {page:?}");
    o.cx.simulate_keystrokes("pageup");
    let before = lit(&mut o);
    assert!(!before.starts_with("50,"), "{before}");
}

/// Our own line: the time goes first, then the bot's name, the title last.
#[gpui::test]
fn our_line_keeps_the_title_in_a_narrow_window(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![text("Hello")]);
    let line = at(&mut o, "panel-title");
    let time = at(&mut o, "panel-changed");
    assert!(time.top() < line.bottom(), "there's room for the time");
    let whole = line.size.width;
    resize(&mut o, NARROW);
    assert_eq!(at(&mut o, "panel-title").size.width, whole);
}

#[gpui::test]
fn the_open_tab_is_in_sight_and_doesnt_push_the_others(cx: &mut TestAppContext) {
    let names = ["Scores", "Thursday", "Machines", "Ladder", "Plans"];
    let (mut o, _) = games(cx, &names);
    let lefts = |o: &mut Opened<'_>| [1, 2, 3].map(|i| at(o, &format!("panel-tab-{i}")).left());
    let before = lefts(&mut o);
    open_nth(&mut o, 0);
    assert_eq!(lefts(&mut o), before);
    // It stays in sight when the window gets narrow under it.
    open_nth(&mut o, 4);
    resize(&mut o, NARROW);
    let tab = at(&mut o, "panel-tab-5");
    assert!(tab.right() <= px(NARROW.0), "{tab:?}");
}

/// A test can't read drawn words, so this asks how they're drawn.
#[test]
fn words_cut_after_two_lines_end_in_dots() {
    let mut words = crate::panels::rows::two_lines(gpui::div());
    let style = words.text_style();
    assert_eq!(style.line_clamp, Some(2));
    let dots = gpui::TextOverflow::Truncate("…".into());
    assert_eq!(style.text_overflow, Some(dots));
}

#[gpui::test]
fn what_a_row_cut_off_is_in_a_tooltip_of_a_few_lines(cx: &mut TestAppContext) {
    let row = PanelRow {
        title: Some("Everyone who said they would come ".repeat(2)),
        note: Some("and what each of them brings along, ".repeat(3)),
        ..PanelRow::new("all")
    };
    let mut o = on(cx, vec![WidgetNode::Rows { rows: vec![row] }]);
    let name = at(&mut o, "panel-row-all-name");
    o.cx.simulate_mouse_move(name.center(), None, Modifiers::none());
    o.cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    o.cx.run_until_parked();
    let tip = at(&mut o, "tooltip").size;
    assert!(tip.width <= px(380.0), "{tip:?}");
    assert!(tip.height > px(40.0), "{tip:?}");
}
