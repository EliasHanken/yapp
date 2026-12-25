//! A panel you're trying, looked at as it will be one day.

use super::*;
use crate::panels::looks::Look;

/// The mill and Ada on a panel, `yours` alone to see or everyone's.
fn mill(cx: &mut TestAppContext, yours: bool) -> (Opened<'_>, PanelKey) {
    let (mut o, channel) = games_as(cx, Role::Owner, &["Machines"]);
    if yours {
        o.shell(|s, _, cx| {
            let mut mine = s.panels.lists[&channel][0].clone();
            (mine.state, mine.added_by) = (PanelState::Trying, Some(s.client.user_id()));
            s.panels_listed(channel, vec![mine], cx);
        });
    }
    let key = open_nth(&mut o, 0);
    let row = PanelRow {
        title: Some("The mill".into()),
        value: Some("On".into()),
        button: Some(RowButton::new("stop", "Stop")),
        ..PanelRow::new("mill")
    };
    let rows = WidgetNode::Rows { rows: vec![row] };
    answers(&mut o, Ok(page(2, vec![text("All of them run."), rows])));
    resize(&mut o, WIDE);
    (o, key)
}

fn looks(o: &mut Opened<'_>, look: Look) {
    o.shell(|s, _, cx| s.look_at_it(look, cx));
}

#[gpui::test]
fn you_see_how_it_looks_and_nobody_is_asked(cx: &mut TestAppContext) {
    let (mut o, _) = mill(cx, true);
    let asked = o.shell(|s, _, _| s.panels.asked);

    looks(&mut o, Look::Quiet);
    assert!(says(&mut o, "This is how it looks when its program stops."));
    assert!(says(&mut o, "Not heard from since"));
    assert!(says(&mut o, "The mill"));

    looks(&mut o, Look::Empty);
    let words = o.shell(|s, _, _| s.panel_words().map(|words| words.to_string()));
    assert_eq!(words.as_deref(), Some("Nothing here right now."));
    assert!(!says(&mut o, "The mill"));

    looks(&mut o, Look::LongNames);
    assert!(says(&mut o, "The mill The mill The mill"));
    let row = o.cx.debug_bounds("panel-row-mill-drawn").expect("a row");
    let whole = o.cx.debug_bounds("panel-content").expect("a page");
    assert!(row.right() <= whole.right(), "{row:?} in {whole:?}");

    let wide = whole.size.width;
    looks(&mut o, Look::Narrow);
    let narrow =
        o.cx.debug_bounds("panel-content")
            .expect("a page")
            .size
            .width;
    resize(&mut o, NARROW);
    let there =
        o.cx.debug_bounds("panel-content")
            .expect("a page")
            .size
            .width;
    assert!(narrow < wide);
    // The window's own edge takes a pixel or two.
    assert!(
        (narrow - there).abs() <= px(3.0),
        "as wide as in the smallest window: {narrow:?}, {there:?}"
    );

    resize(&mut o, WIDE);
    o.tab_to("Back to how it is");
    o.press("enter");
    assert!(says(&mut o, "Only you see this while you try it."));
    assert!(!says(&mut o, "This is how it looks"));
    let on_page = o.shell(|s, window, _| s.panels.page.is_focused(window));
    assert!(on_page, "{:?}", focused(&mut o));
    assert_eq!(o.shell(|s, _, _| s.panels.asked), asked);
}

/// Pressing goes to the bot as ever: it's the same button.
#[gpui::test]
fn a_new_page_is_looked_at_the_same_way_and_buttons_work(cx: &mut TestAppContext) {
    let (mut o, _) = mill(cx, true);
    looks(&mut o, Look::Quiet);
    answers(&mut o, Ok(page(3, vec![button("a")])));
    assert!(says(&mut o, "Not heard from since"));
    o.tab_to("Press a");
    o.press("enter");
    let pressed = o.shell(|s, _, _| s.panels.open.as_ref().expect("open").pressed.is_some());
    assert!(pressed);
}

/// Others look at it now, so it's only what it is.
#[gpui::test]
fn only_one_you_try_is_looked_at_otherwise(cx: &mut TestAppContext) {
    let (mut o, key) = mill(cx, true);
    looks(&mut o, Look::Empty);
    o.shell(|s, window, cx| {
        let channel = s.channel.expect("a channel");
        let mut now = s.panel_here(&key).expect("there").clone();
        now.state = PanelState::Shown;
        s.panel_shown(channel, now, window, cx);
    });
    assert!(says(&mut o, "The mill"));

    for yours in [true, false] {
        let (mut o, _) = mill(cx, yours);
        o.tab_to("More");
        o.press("enter");
        assert_eq!(says(&mut o, "See how it looks"), yours);
    }
}

#[gpui::test]
fn the_ways_to_look_are_in_the_menu_by_keyboard(cx: &mut TestAppContext) {
    let (mut o, _) = mill(cx, true);
    o.tab_to("More");
    o.press("enter");
    // Past Show to everyone, and into it.
    o.cx.simulate_keystrokes("down down right");
    assert!(says(&mut o, "With long names"));
    o.cx.simulate_keystrokes("down enter");
    assert!(says(&mut o, "This is how it looks when its program stops."));
}
