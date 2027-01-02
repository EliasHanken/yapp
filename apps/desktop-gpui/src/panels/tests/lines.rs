//! Lines on a panel: what's said of each, the tabs, the keys, the mouse, and what's copied.

use gpui::{Modifiers, MouseButton, point};
use yapp_protocol::lines::{Ink, Line, LineMark, Run, Sheet};

use super::rows::{at, lit, on, shows};
use super::*;
use crate::panels::lines::GOES_ON;

fn sheet(id: &str, lines: Vec<Line>) -> Sheet {
    Sheet {
        id: id.into(),
        title: format!("{id}.rs"),
        lines,
        ..Sheet::default()
    }
}

fn lines(sheets: Vec<Sheet>) -> WidgetNode {
    WidgetNode::Lines { sheets }
}

fn numbered(n: u32, mark: Option<LineMark>, words: &str) -> Line {
    Line {
        n: Some(n),
        mark,
        ..Line::plain(words)
    }
}

/// A change of three lines, and a sheet of `long`.
fn change(long: usize) -> WidgetNode {
    let inked = Line {
        text: vec![Run::inked("let", Ink::Purple), Run::plain(" seats = 10;")],
        ..numbered(41, Some(LineMark::Added), "")
    };
    let server = vec![
        numbered(40, None, "    fn open() {"),
        numbered(41, Some(LineMark::Removed), "let seats = 8;"),
        inked,
    ];
    let log = (0..long).map(|i| Line::plain(format!("row {i}"))).collect();
    lines(vec![sheet("server", server), sheet("log", log)])
}

fn copied(o: &mut Opened<'_>) -> Option<String> {
    o.cx.read_from_clipboard()?.text()
}

/// The names of the lines a screen reader finds.
fn heard(o: &mut Opened<'_>) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let lists = tree.with_role("List").into_iter();
    let mut texts = lists.filter(|list| {
        let label = list.label.as_deref().unwrap_or_default();
        label.contains(".rs, ")
    });
    let items = tree.children_of(texts.next().expect("the lines"));
    items.iter().filter_map(|item| item.label.clone()).collect()
}

/// The text of the panel's first lines has the keys.
fn into_the_text(o: &mut Opened<'_>) {
    o.tab_to("server.rs, 3 lines");
}

fn small(text: &str) -> WidgetNode {
    WidgetNode::Text {
        text: text.into(),
        small: true,
        stands_in: false,
    }
}

#[gpui::test]
fn a_remark_after_lines_is_at_the_foot_of_their_box(cx: &mut TestAppContext) {
    let remark = "Green lines are new. The bot chose the colours.";
    let mut o = on(cx, vec![change(1), small(remark), text("After it")]);
    let (all, foot) = (at(&mut o, "lines-box"), at(&mut o, "lines-remark"));
    assert!(all.contains(&foot.center()) && foot.bottom() <= all.bottom());
    assert!(a11y_tree::tree(o.cx).has("Note", remark));
    // The next page has none.
    shows(&mut o, vec![change(1), text(remark)]);
    assert!(o.cx.debug_bounds("lines-remark").is_none());
}

/// YAPP's own words are at the foot of lines that come live.
#[gpui::test]
fn no_remark_of_a_bot_is_at_the_foot_of_live_lines(cx: &mut TestAppContext) {
    let live = Sheet {
        live: true,
        ..sheet("log", Vec::new())
    };
    let o = on(cx, vec![lines(vec![live]), small("Mira is watching")]);
    assert!(o.cx.debug_bounds("lines-remark").is_none());
    assert!(
        a11y_tree::tree(o.cx).has("Group", "Mira is watching."),
        "it's under the box"
    );
}

#[gpui::test]
fn a_remark_after_a_button_is_beside_it_where_theres_room(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![button("water"), small("Twice a day at most")]);
    let page = at(&mut o, "panel-content");
    let remark = at(&mut o, "panel-remark");
    assert!(remark.left() > page.left() && remark.top() < page.bottom() - px(8.0));
    assert!(a11y_tree::tree(o.cx).has("Group", "Twice a day at most."));
    let many = (0..4).map(|n| button(&format!("a-long-name-{n}")));
    shows(&mut o, many.chain([small("Twice a day at most")]).collect());
    resize(&mut o, NARROW);
    let (remark, page) = (at(&mut o, "panel-remark"), at(&mut o, "panel-content"));
    assert!(remark.right() <= page.right());
}

#[gpui::test]
fn a_line_is_said_with_its_number_and_what_it_is(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![change(1)]);
    let said = [
        "Line 40: fn open() {",
        "Line 41, removed: let seats = 8;",
        "Line 41, added: let seats = 10;",
    ];
    assert_eq!(heard(&mut o), said);

    let mark = |mark| Line {
        mark: Some(mark),
        ..Line::plain("x")
    };
    let marks = [LineMark::Here, LineMark::Bad, LineMark::Fine].map(mark);
    let mut all = marks.to_vec();
    all.extend([Line::default(), mark(LineMark::Unknown)]);
    shows(&mut o, vec![lines(vec![sheet("other", all)])]);
    let said = [
        "look here: x",
        "something's wrong: x",
        "fine: x",
        "empty",
        "x",
    ];
    assert_eq!(heard(&mut o), said);
}

#[gpui::test]
fn you_stay_on_your_tab_and_line_when_a_new_page_comes(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![change(3)]);
    o.tab_to("Sheets");
    o.cx.simulate_keystrokes("right");
    assert_eq!(heard(&mut o), ["row 0", "row 1", "row 2"]);
    o.tab_to("log.rs, 3 lines");
    o.cx.simulate_keystrokes("down");
    assert_eq!(lit(&mut o), "row 1");
    shows(&mut o, vec![text("Something above"), change(5)]);
    assert_eq!(lit(&mut o), "row 1");
    // It's shorter now, then gone: another sheet, and the keys aren't lost.
    shows(&mut o, vec![change(1)]);
    assert_eq!(lit(&mut o), "row 0");
    let only = lines(vec![sheet("server", vec![Line::plain("only")])]);
    shows(&mut o, vec![only]);
    assert_eq!(lit(&mut o), "only");
    shows(&mut o, vec![text("No lines any more")]);
    let on_page = o.shell(|s, window, _| s.panels.page.is_focused(window));
    assert!(on_page);
}

#[gpui::test]
fn whats_marked_is_copied_without_numbers_and_signs(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![change(1)]);
    into_the_text(&mut o);
    o.cx.simulate_keystrokes("down cmd-c");
    assert_eq!(copied(&mut o).as_deref(), Some("let seats = 8;"));
    assert!(says(&mut o, "Copied"));
    o.cx.simulate_keystrokes("shift-down cmd-c");
    let both = "let seats = 8;\nlet seats = 10;";
    assert_eq!(copied(&mut o).as_deref(), Some(both));
    // Up without Shift is on that line alone again.
    o.cx.simulate_keystrokes("up up cmd-c");
    assert_eq!(copied(&mut o).as_deref(), Some("    fn open() {"));
    let all = format!("    fn open() {{\n{both}");
    o.cx.simulate_keystrokes("cmd-a cmd-c");
    assert_eq!(copied(&mut o), Some(all.clone()));

    o.cx.write_to_clipboard(gpui::ClipboardItem::new_string("x".into()));
    let copy = at(&mut o, "lines-copy").center();
    o.cx.simulate_click(copy, Modifiers::default());
    assert_eq!(copied(&mut o), Some(all));
}

#[gpui::test]
fn the_mouse_marks_lines(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![change(1)]);
    let line = |o: &mut Opened<'_>, i: usize| at(o, &format!("line-{i}")).center();
    let [first, second, last] = [0, 1, 2].map(|i| line(&mut o, i));
    let none = Modifiers::default();
    o.cx.simulate_mouse_down(last, MouseButton::Left, none);
    o.cx.simulate_mouse_move(second, MouseButton::Left, none);
    o.cx.simulate_mouse_up(second, MouseButton::Left, none);
    o.cx.simulate_mouse_move(first, None, none);
    o.cx.simulate_keystrokes("cmd-c");
    let both = "let seats = 8;\nlet seats = 10;";
    assert_eq!(copied(&mut o).as_deref(), Some(both));
    o.cx.simulate_click(first, none);
    o.cx.simulate_keystrokes("cmd-c");
    assert_eq!(copied(&mut o).as_deref(), Some("    fn open() {"));
    o.cx.simulate_click(last, Modifiers::shift());
    o.cx.simulate_keystrokes("cmd-c");
    let all = format!("    fn open() {{\n{both}");
    assert_eq!(copied(&mut o), Some(all));
}

#[gpui::test]
fn many_lines_scroll_in_their_box_and_esc_goes_back_to_the_panel(cx: &mut TestAppContext) {
    let long = (0..200).map(|i| Line::plain(format!("row {i}"))).collect();
    let mut o = on(cx, vec![lines(vec![sheet("server", long)])]);
    let height = at(&mut o, "lines-box").size.height;
    assert!(height < px(330.0), "{height:?}");
    assert!(heard(&mut o).len() < 20, "only those in view are drawn");
    o.tab_to("server.rs, 200 lines");
    o.cx.simulate_keystrokes("end");
    assert_eq!(lit(&mut o), "row 199");
    o.cx.simulate_keystrokes("pageup");
    assert_eq!(lit(&mut o), "row 186");
    o.cx.simulate_keystrokes("home down");
    assert_eq!(lit(&mut o), "row 1");
    o.cx.simulate_keystrokes("escape");
    let on_page = o.shell(|s, window, _| s.panels.page.is_focused(window));
    assert!(on_page);
}

/// Who reads the end of a log goes on reading it; it opens on what the bot points at.
#[gpui::test]
fn it_opens_on_the_line_to_look_at_and_stays_at_the_end(cx: &mut TestAppContext) {
    let log = |rows: usize, here: Option<usize>| {
        let line = |i| Line {
            mark: (Some(i) == here).then_some(LineMark::Here),
            ..Line::plain(format!("row {i}"))
        };
        lines(vec![sheet("server", (0..rows).map(line).collect())])
    };
    let mut o = on(cx, vec![log(100, Some(60))]);
    let has = |o: &mut Opened<'_>, what: &str| heard(o).iter().any(|line| line == what);
    assert!(has(&mut o, "look here: row 60"));
    o.tab_to("server.rs, 100 lines");
    o.cx.simulate_keystrokes("end");
    assert!(has(&mut o, "row 99"));
    shows(&mut o, vec![log(120, None)]);
    assert!(has(&mut o, "row 119"));
    // Further up, nothing moves.
    o.cx.simulate_keystrokes("home");
    shows(&mut o, vec![log(140, None)]);
    assert!(has(&mut o, "row 0") && !has(&mut o, "row 139"));
}

#[gpui::test]
fn a_sheet_without_lines_says_so(cx: &mut TestAppContext) {
    let mut o = on(cx, vec![lines(vec![sheet("server", vec![])])]);
    assert!(says(&mut o, "Nothing here yet"));
}

#[gpui::test]
fn a_long_line_goes_on_to_the_side_and_the_page_stays_as_wide(cx: &mut TestAppContext) {
    let long = numbered(7, Some(LineMark::Bad), &"wide ".repeat(80));
    let mut o = on(cx, vec![lines(vec![sheet("server", vec![long])])]);
    resize(&mut o, NARROW);
    let (all, whole) = (at(&mut o, "lines-box"), at(&mut o, "panel-content"));
    assert!(all.right() <= whole.right(), "{all:?} in {whole:?}");
    o.tab_to("server.rs, 1 line");
    let before = at(&mut o, "line-0").left();
    o.cx.simulate_keystrokes("right right");
    let after = at(&mut o, "line-0").left();
    assert!(after < before, "{after:?} {before:?}");
    o.cx.simulate_keystrokes("left left left");
    assert_eq!(at(&mut o, "line-0").left(), before);
    // By the mouse too, and no further than it goes.
    let over = at(&mut o, "lines-text").center();
    o.cx.simulate_event(gpui::ScrollEvent {
        position: over,
        delta: gpui::ScrollDelta::Pixels(point(px(-9_000.0), px(0.0))),
        ..Default::default()
    });
    let text = at(&mut o, "lines-text");
    assert!(at(&mut o, "line-0").right() >= text.right() - px(2.0));
}

/// Which sides line `i` says it goes on to: left, right. The signs' ground hides what's under
/// it.
pub(super) fn goes_on(o: &mut Opened<'_>, i: usize) -> [bool; 2] {
    let (row, view) = (at(o, &format!("line-{i}")), at(o, "lines-text"));
    let signs: Vec<_> = o.shell(|_, window, _| {
        let scale = window.scale_factor();
        let quads = window.painted_quads().into_iter();
        quads
            .filter(|quad| {
                quad.background
                    .as_solid()
                    .is_some_and(|ground| ground.a == 1.0)
            })
            .map(|quad| quad.bounds.map(|at| px(at.as_f32() / scale)))
            .filter(|at| at.size.width == px(GOES_ON) && (at.top() - row.top()).abs() < px(1.0))
            .collect()
    });
    let middle = view.center().x;
    [
        signs.iter().any(|at| at.right() < middle),
        signs.iter().any(|at| at.left() > middle),
    ]
}

/// Else nobody would know of the words that are copied with it.
#[gpui::test]
fn a_line_that_goes_on_to_the_side_says_so(cx: &mut TestAppContext) {
    let long = format!("run{}now", " ".repeat(100));
    let all = vec![
        numbered(1, None, &long),
        numbered(2, None, "short"),
        numbered(3, Some(LineMark::Added), &long),
        numbered(4, None, ""),
    ];
    let mut o = on(cx, vec![lines(vec![sheet("server", all)])]);
    resize(&mut o, NARROW);
    let every = |o: &mut Opened<'_>| [0, 1, 2, 3].map(|i| goes_on(o, i));
    let (none, left, right) = ([false, false], [true, false], [false, true]);
    assert_eq!(every(&mut o), [right, none, right, none]);

    o.tab_to("server.rs, 4 lines");
    o.cx.simulate_keystrokes("right");
    let both = [true, true];
    assert_eq!(every(&mut o), [both, left, both, none]);
    // The sign isn't part of what's copied, and stays on a marked line.
    o.cx.simulate_keystrokes("cmd-c");
    assert_eq!(copied(&mut o), Some(long));
    o.cx.simulate_keystrokes("cmd-a");
    assert_eq!(every(&mut o), [both, left, both, none]);

    o.cx.simulate_keystrokes(&["right"; 20].join(" "));
    assert_eq!(every(&mut o), [left, left, left, none]);
}

/// Letters that another font draws aren't as wide as ours, so they're measured.
#[gpui::test]
fn it_scrolls_to_the_end_of_the_longest_line_whatever_its_letters(cx: &mut TestAppContext) {
    // In a test every letter is as wide.
    let of = |letter: &str| {
        vec![lines(vec![sheet(
            "server",
            vec![Line::plain(letter.repeat(200))],
        )])]
    };
    let mut o = on(cx, of("x"));
    let ours = at(&mut o, "line-0").size.width;
    assert!(ours > at(&mut o, "lines-text").size.width);
    shows(&mut o, of("語"));
    assert_eq!(at(&mut o, "line-0").size.width, ours);
    // One further down is measured when it comes in view.
    let mut far = vec![Line::plain("short"); 40];
    far.push(Line::plain("語".repeat(400)));
    shows(&mut o, vec![lines(vec![sheet("server", far)])]);
    o.tab_to("server.rs, 41 lines");
    o.cx.simulate_keystrokes("end");
    assert!(at(&mut o, "line-40").size.width > ours * 1.9);
}
