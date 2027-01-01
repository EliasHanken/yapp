//! Lines that come live on a panel: that you know who sees you before you watch, that nothing
//! is followed that isn't seen, where you read as more come, and what's left once you may not
//! see them. What the server says is made up here.

use gpui::{Modifiers, MouseButton, WindowVisibility};
use yapp_client_core::live_lines::LinesPlace;
use yapp_protocol::lines::{Line, LineMark, Sheet};
use yapp_protocol::live_lines::{LinesAnswer, LinesPart};

use super::lines::goes_on;
use super::rows::{at, lit, shows};
use super::*;

const LOG: &str = "log";

fn live(id: &str, title: &str) -> Sheet {
    Sheet {
        id: id.into(),
        title: title.into(),
        live: true,
        ..Sheet::default()
    }
}

fn sheets(sheets: Vec<Sheet>) -> WidgetNode {
    WidgetNode::Lines { sheets }
}

/// A panel with a live log and a kept file, where you're `role`; Mira wrote in the chat.
struct Watching<'a> {
    o: Opened<'a>,
    place: LinesPlace,
    mira: UserId,
    rev: u64,
}

fn watching(cx: &mut TestAppContext, role: Role) -> Watching<'_> {
    let home = workspace("Home", role, &["games", "plans"]);
    let channel = home.channels[0].id;
    let mira = person("Mira");
    let said = message(channel, 1, &mira, "hello");
    let mut o = open(cx, vec![home], vec![said]);
    o.shell(|s, _, cx| {
        s.connection = yapp_client_core::ConnectionState::Online;
        s.client.pretend_server_has_panels(true);
        s.select_channel(channel, cx);
        s.panels_listed(channel, vec![panel("Server"), panel("Other")], cx);
    });
    o.bring_to_front();
    let panel = open_nth(&mut o, 0);
    let kept = Sheet {
        lines: vec![Line::plain("port = 25565")],
        ..Sheet {
            live: false,
            ..live("config", "config")
        }
    };
    shows(&mut o, vec![sheets(vec![live(LOG, "Game log"), kept])]);
    let place = LinesPlace {
        channel,
        panel,
        sheet: LOG.into(),
    };
    Watching {
        o,
        place,
        mira: mira.id,
        rev: 0,
    }
}

impl Watching<'_> {
    fn follows(&mut self) -> bool {
        let place = self.place.clone();
        self.o.cx.run_until_parked();
        self.o.shell(|s, _, _| s.client.follows_lines(&place))
    }

    fn starts(&mut self) {
        self.o.tab_to("Watch");
        self.o.press("enter");
        assert!(self.follows());
    }

    fn answers(&mut self, answer: LinesAnswer) {
        let place = self.place.clone();
        self.o.shell(|s, _, cx| {
            s.client.pretend_lines(&place, answer);
            s.on_event(Some(ClientEvent::LiveLinesChanged(Box::new(place))), cx);
        });
        self.o.cx.run_until_parked();
    }

    /// Lines `from` to `to` come, and Mira watches too.
    fn come(&mut self, from: u64, to: u64) {
        let lines = (from..=to).map(|n| Line::plain(format!("row {n}")));
        self.writes(from, lines.collect());
    }

    fn writes(&mut self, first: u64, lines: Vec<Line>) {
        self.rev += 1;
        let me = self.o.shell(|s, _, _| s.client.user_id());
        let part = LinesPart {
            first,
            skipped: 0,
            lines,
        };
        self.answers(LinesAnswer::Live {
            run: 1,
            parts: vec![part],
            watching: vec![me, self.mira],
            watching_rev: self.rev,
        });
    }

    fn rows(&mut self) -> Vec<String> {
        let said = said(&mut self.o).into_iter();
        said.filter(|line| line.starts_with("row ")).collect()
    }

    fn right_clicks(&mut self, what: &str) {
        let at = at(&mut self.o, what).center();
        let none = Modifiers::default();
        self.o.cx.simulate_mouse_down(at, MouseButton::Right, none);
        self.o.cx.simulate_mouse_up(at, MouseButton::Right, none);
        self.o.cx.run_until_parked();
    }

    fn menu(&mut self) -> Vec<String> {
        let tree = a11y_tree::tree(self.o.cx);
        let items = tree.with_role("MenuItem").into_iter();
        items.filter_map(|item| item.label.clone()).collect()
    }
}

/// Those who watch see you, invisible or not: you're told before the server is asked, and it's
/// remembered until you stop.
#[gpui::test]
fn you_know_who_sees_you_before_you_watch(cx: &mut TestAppContext) {
    let mut w = watching(cx, Role::Member);
    assert!(says(&mut w.o, "Those who watch see each other's names"));
    assert!(says(&mut w.o, "Nothing here is kept"));
    assert!(!says(&mut w.o, "Nothing here yet"));
    assert!(!w.follows(), "nobody was asked");
    w.starts();
    assert!(says(&mut w.o, "One moment"));
    w.come(1, 3);
    assert!(says(&mut w.o, "Live"));
    assert!(says(
        &mut w.o,
        "You and Mira are watching. Nothing here is kept."
    ));
    assert_eq!(w.rows(), ["row 1", "row 2", "row 3"]);

    // The keys went on to what came, and the menu says what else there is.
    w.o.cx.simulate_keystrokes("shift-f10");
    let offered = ["Copy this line", "Copy all lines", "Stop watching"];
    assert_eq!(w.menu(), offered);
    w.o.cx.simulate_keystrokes("end enter");
    assert!(!w.follows());
    assert!(w.rows().is_empty(), "nothing stays");
    assert!(says(&mut w.o, "Those who watch see each other's names"));
}

/// Nothing is held while nobody watches, so the first lines take a moment for whoever comes
/// first: that isn't said as if there were none.
#[gpui::test]
fn the_first_lines_are_waited_for_before_it_says_that_there_are_none(cx: &mut TestAppContext) {
    let mut w = watching(cx, Role::Member);
    w.starts();
    w.writes(1, Vec::new());
    assert!(says(&mut w.o, "Waiting for the first lines"));
    assert!(!says(&mut w.o, "Nothing yet"));
    (w.o.cx.executor()).advance_clock(std::time::Duration::from_secs(2));
    w.o.cx.run_until_parked();
    assert!(says(&mut w.o, "Nothing yet"));
    assert!(!says(&mut w.o, "Waiting for the first lines"));
    w.come(1, 2);
    assert_eq!(w.rows(), ["row 1", "row 2"]);
}

#[gpui::test]
fn only_what_you_see_is_followed(cx: &mut TestAppContext) {
    let mut w = watching(cx, Role::Member);
    w.starts();
    w.come(1, 3);
    // Another tab, and back.
    let tab = |w: &mut Watching<'_>, what: &str| {
        let tab = at(&mut w.o, what).center();
        w.o.cx.simulate_click(tab, Modifiers::default());
    };
    tab(&mut w, "lines-tab-1");
    assert!(!w.follows());
    assert!(says(&mut w.o, "port = 25565"));
    tab(&mut w, "lines-tab-0");
    assert!(w.follows(), "you said so already");
    // A window that nobody sees. One beside another app's is seen.
    w.o.cx.simulate_visibility_change(WindowVisibility::Hidden);
    assert!(!w.follows());
    w.o.cx.simulate_visibility_change(WindowVisibility::Visible);
    assert!(w.follows());
    w.o.shell(|s, _, cx| {
        s.window_active = false;
        cx.notify();
    });
    assert!(w.follows());
    // Another panel, and the chat.
    open_nth(&mut w.o, 1);
    assert!(!w.follows());
    open_nth(&mut w.o, 0);
    assert!(w.follows());
    w.o.shell(|s, _, cx| s.leave_panel(cx));
    assert!(!w.follows());
}

/// Whoever may not look any more, or not yet, has nothing left on screen and is told why.
#[gpui::test]
fn nothing_is_left_of_what_isnt_for_you(cx: &mut TestAppContext) {
    let mut w = watching(cx, Role::Member);
    w.starts();
    w.come(1, 3);
    w.answers(LinesAnswer::NotForYou);
    assert!(w.rows().is_empty());
    assert!(says(
        &mut w.o,
        "Only those who look after this channel can watch"
    ));
    assert!(!says(&mut w.o, "Mira"));
    w.answers(LinesAnswer::Full);
    assert!(says(&mut w.o, "As many people watch as can at once"));
    w.come(4, 5);
    assert_eq!(w.rows(), ["row 4", "row 5"]);
    // The bot takes the sheet off its page.
    shows(&mut w.o, vec![text("The server is off")]);
    assert!(!w.follows());
}

#[gpui::test]
fn it_goes_on_at_the_end_until_you_go_up(cx: &mut TestAppContext) {
    let mut w = watching(cx, Role::Member);
    w.starts();
    let height = at(&mut w.o, "lines-instead").size.height;
    w.come(1, 40);
    assert_eq!(
        at(&mut w.o, "lines-text").size.height,
        height,
        "nothing jumps"
    );
    assert_eq!(lit(&mut w.o), "row 40");
    w.come(41, 60);
    assert_eq!(lit(&mut w.o), "row 60");
    assert!(!says(&mut w.o, "New lines"));

    w.o.cx.simulate_keystrokes("up up");
    assert_eq!(lit(&mut w.o), "row 58");
    w.come(61, 80);
    assert_eq!(lit(&mut w.o), "row 58");
    assert!(says(&mut w.o, "New lines"));
    w.o.cx.simulate_keystrokes("end");
    assert_eq!(lit(&mut w.o), "row 80");
    assert!(!says(&mut w.o, "New lines"));
    w.come(81, 90);
    assert_eq!(lit(&mut w.o), "row 90");

    // Up again, and to the end by its button and by the menu.
    w.o.cx.simulate_keystrokes("pageup");
    w.come(91, 100);
    let newer = at(&mut w.o, "lines-newer").center();
    w.o.cx.simulate_click(newer, Modifiers::default());
    assert_eq!(lit(&mut w.o), "row 100");
    w.o.cx.simulate_keystrokes("pageup");
    w.right_clicks("lines-text");
    assert!(w.menu().contains(&"Go to the newest".to_owned()));
}

/// Only so many are held: the oldest go, and the line you're on stays the one you're on.
#[gpui::test]
fn the_line_you_read_stays_though_older_ones_go(cx: &mut TestAppContext) {
    let mut w = watching(cx, Role::Member);
    w.starts();
    w.come(1, 2_000);
    w.o.cx.simulate_keystrokes("pageup pageup");
    let on = lit(&mut w.o);
    let before = at(&mut w.o, "lines-text");
    let shown = w.rows();
    w.come(2_001, 2_050);
    assert_eq!(lit(&mut w.o), on);
    assert_eq!(w.rows(), shown);
    assert_eq!(at(&mut w.o, "lines-text"), before);
    w.o.cx.simulate_keystrokes("cmd-c");
    let copied = w.o.cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied, Some(on));
}

/// A long line can be read to its end, also one that isn't in view as it comes, and what comes
/// after it moves nothing aside.
#[gpui::test]
fn a_long_line_in_a_live_log_says_where_it_goes_on(cx: &mut TestAppContext) {
    let mut w = watching(cx, Role::Member);
    w.starts();
    let long = format!("row 1{}end", " ".repeat(200));
    let rows = (2..=40).map(|n| Line::plain(format!("row {n}")));
    let lines = std::iter::once(Line::plain(long.clone())).chain(rows);
    w.writes(1, lines.collect());
    assert_eq!(goes_on(&mut w.o, 39), [false, false]);
    let wide = at(&mut w.o, "line-39").size.width;
    assert!(wide > at(&mut w.o, "lines-text").size.width * 1.5, "{wide}");

    w.o.cx.simulate_keystrokes("home");
    assert_eq!(goes_on(&mut w.o, 0), [false, true]);
    w.o.cx.simulate_keystrokes("right");
    assert_eq!(goes_on(&mut w.o, 0), [true, true]);
    assert_eq!(goes_on(&mut w.o, 1), [true, false]);
    let before = at(&mut w.o, "line-0");
    w.come(41, 50);
    assert_eq!(at(&mut w.o, "line-0"), before);
    w.o.cx.simulate_keystrokes(&["right"; 60].join(" "));
    assert_eq!(goes_on(&mut w.o, 0), [true, false]);
    w.o.cx.simulate_keystrokes("cmd-c");
    let copied = w.o.cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied, Some(long));
}

#[gpui::test]
fn gaps_are_told_and_so_is_trouble(cx: &mut TestAppContext) {
    let mut w = watching(cx, Role::Member);
    w.starts();
    let bad = |words: &str| Line {
        mark: Some(LineMark::Bad),
        ..Line::plain(words)
    };
    w.writes(1, vec![Line::plain("row 1"), bad("an old one")]);
    assert!(
        !says(&mut w.o, "Something's wrong in"),
        "from before you came"
    );
    w.rev += 1;
    let me = w.o.shell(|s, _, _| s.client.user_id());
    let part = |first, skipped, line| LinesPart {
        first,
        skipped,
        lines: vec![line],
    };
    let parts = vec![part(3, 0, bad("it fell")), part(1_244, 1_240, bad("again"))];
    w.answers(LinesAnswer::Live {
        run: 1,
        parts,
        watching: vec![me],
        watching_rev: w.rev,
    });
    assert!(says(&mut w.o, "Something's wrong in Game log"));
    assert!(says(&mut w.o, "· 1,240 lines skipped ·"));
    assert!(says(&mut w.o, "Only you are watching."));
}

/// Who may manage the channel lets everyone watch, once they've read what that means; nobody
/// else is offered it.
#[gpui::test]
fn who_manages_the_channel_says_who_may_watch(cx: &mut TestAppContext) {
    let mut w = watching(cx, Role::Admin);
    w.right_clicks("lines-instead");
    let last = "Let everyone here watch…";
    assert_eq!(w.menu().last().map(String::as_str), Some(last));
    w.o.cx.simulate_keystrokes("end enter");
    assert!(says(&mut w.o, "Let everyone in #games watch Game log?"));
    let asked = w.o.shell(|s, _, cx| {
        let asked = s.confirming.as_ref().expect("a question");
        asked.dialog.read(cx).asks().detail.clone()
    });
    assert!(asked.contains("A log can hold passwords"), "{asked}");
    w.o.cx.simulate_keystrokes("escape");

    let channel = w.place.channel;
    w.o.shell(|s, _, cx| {
        let mut panels = s.panels_here().to_vec();
        panels[0].open_sheets = vec![LOG.into()];
        s.panels_listed(channel, panels, cx);
    });
    w.right_clicks("lines-instead");
    let last = "Only let those who manage it watch";
    assert_eq!(w.menu().last().map(String::as_str), Some(last));
}

#[gpui::test]
fn more_on_a_panel_and_on_its_lines_closes_what_it_opened(cx: &mut TestAppContext) {
    let w = watching(cx, Role::Owner);
    for button in ["panel-more", "lines-more"] {
        crate::menu_button_tests::toggles(w.o.cx, button);
    }
}

#[gpui::test]
fn of_many_sheets_the_open_ones_tab_is_in_sight(cx: &mut TestAppContext) {
    let mut w = watching(cx, Role::Member);
    resize(&mut w.o, (900.0, 600.0));
    let many = (0..14).map(|n| live(&format!("log-{n}"), &format!("Log of week {n}")));
    shows(&mut w.o, vec![sheets(many.collect())]);
    w.o.tab_to("Sheets");
    w.o.press("end");
    w.o.cx.run_until_parked();
    let row = w.o.cx.debug_bounds("lines-tabs").expect("the row");
    let last = w.o.cx.debug_bounds("lines-tab-13").expect("a tab");
    let whole = row.left() <= last.left() && last.right() <= row.right();
    assert!(whole, "{last:?} in {row:?}");
}
