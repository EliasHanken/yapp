//! The one sign that you share, inside the shell: one line, wherever you are, with a Stop
//! that ends all of it.

use gpui::{Context, Modifiers, MouseButton, TestAppContext, Window, px, size};
use yapp_client_core::ClientEvent;
use yapp_client_core::call::{
    ChatPlace, PretendAnswers, PretendShareSound, ScreenShare, ShareStarted, ShareTarget, SoundOf,
    YourCamera, YourTerminal,
};
use yapp_protocol::share::ShareSlot;

use crate::a11y_tree::{A11yTree, tree};
use crate::call_controls::shell_tests::in_call;
use crate::screen_lock::TellsOfLocks;
use crate::shell::Shell;
use crate::shell_fixture::Opened;

const LINE: &str = "Sharing Films and a terminal in lounge";

/// Another page than your call's, where the line is.
pub(crate) fn elsewhere(app: &mut Opened<'_>) {
    app.shell(|s, window, cx| s.open_requests(window, cx));
    app.cx.run_until_parked();
    assert!(app.cx.debug_bounds("sharing-bar").is_some(), "the line");
}

/// Back to the call's own page.
pub(crate) fn back(app: &mut Opened<'_>) {
    app.shell(|s, _, cx| {
        s.close_pages(cx);
        cx.notify();
    });
    app.cx.run_until_parked();
}

struct Sharing<'a> {
    app: Opened<'a>,
    share: PretendShareSound,
    terminal: PretendAnswers,
}

/// You share a window of Films, picked in the system's picker, and a terminal, in "lounge".
fn sharing(cx: &mut TestAppContext) -> Sharing<'_> {
    let mut app = in_call(cx, YourCamera::Off);
    app.cx.update(|_, cx| cx.set_global(TellsOfLocks(true)));
    let (share, terminal) = app.shell(|s, _, cx| {
        let started = ShareStarted {
            sound: Some(SoundOf::App(Some("Films".into()))),
            ..ShareStarted::default()
        };
        s.client.pretend_sharing(ShareTarget::SystemPicker, started);
        let on = YourTerminal::On { watchers: vec![] };
        s.client.pretend_your_terminal(on);
        s.on_event(Some(ClientEvent::ShareChanged), cx);
        (s.client.pretend_share_sound(), s.client.pretend_answers())
    });
    app.cx.run_until_parked();
    elsewhere(&mut app);
    Sharing {
        app,
        share,
        terminal,
    }
}

impl Sharing<'_> {
    fn tree(&mut self) -> A11yTree {
        self.app.cx.run_until_parked();
        tree(self.app.cx)
    }

    fn click(&mut self, what: &'static str, button: MouseButton) {
        let at = self.app.cx.debug_bounds(what).expect(what).center();
        let none = Modifiers::none();
        self.app.cx.simulate_mouse_move(at, None, none);
        self.app.cx.simulate_mouse_down(at, button, none);
        self.app.cx.simulate_mouse_up(at, button, none);
        self.app.cx.run_until_parked();
    }

    /// Stop, and all of it in the menu that asks.
    fn stop_all(&mut self) {
        self.click("sharing-stop", MouseButton::Left);
        self.app.cx.simulate_keystrokes("end enter");
        self.app.cx.run_until_parked();
    }

    /// Whether your share, and your terminal, were told to stop since the last look.
    fn stopped(&mut self) -> [bool; 2] {
        let terminal = self.terminal.next_answer() == Some(false);
        [self.share.was_stopped(), terminal]
    }

    fn rows(&mut self) -> Vec<String> {
        let tree = self.tree();
        let rows = tree.nodes.iter().filter(|n| n.role.starts_with("MenuItem"));
        rows.filter_map(|n| n.label.clone()).collect()
    }
}

#[gpui::test]
fn one_slim_line_says_all_you_share_and_its_stop_asks_which(cx: &mut TestAppContext) {
    let mut o = sharing(cx);
    for wide in [1440.0, 1100.0, 720.0, 560.0] {
        o.app.cx.simulate_resize(size(px(wide), px(500.0)));
        assert!(o.tree().has("Region", LINE), "{wide} wide");
        let bar = o.app.cx.debug_bounds("sharing-bar").expect("the sign");
        assert!(
            bar.size.height <= px(crate::theme::LAYOUT.header_height),
            "one line, {wide} wide: {bar:?}"
        );
        for button in ["sharing-sound", "sharing-more", "sharing-stop"] {
            let button = o.app.cx.debug_bounds(button).expect(button);
            assert!(button.left() >= bar.left() && button.right() <= bar.right());
        }
    }
    let rows = [
        "Stop sharing Films",
        "Stop sharing your terminal",
        "Stop both",
    ];
    for (keys, stopped) in [
        ("escape", [false, false]),
        ("home enter", [true, false]),
        ("home down enter", [false, true]),
        ("end enter", [true, true]),
    ] {
        o.click("sharing-stop", MouseButton::Left);
        assert_eq!(o.rows(), rows);
        assert_eq!(o.stopped(), [false, false], "it only asks");
        o.app.cx.simulate_keystrokes(keys);
        o.app.cx.run_until_parked();
        assert_eq!(o.stopped(), stopped, "{keys}");
    }
}

#[gpui::test]
fn it_is_there_wherever_you_are(cx: &mut TestAppContext) {
    let mut o = sharing(cx);
    let stop = |o: &mut Sharing<'_>, place: &str| {
        assert!(o.tree().has("Region", LINE), "{place}");
        o.stop_all();
        assert_eq!(o.stopped(), [true, true], "{place}");
    };
    let client = o.app.shell(|s, _, _| s.client.clone());
    client.pretend_server_has(true, true);
    let inbox = client.pretend_inbox(Some(Vec::new()));
    o.app.rt.block_on(inbox).expect("an empty list kept");
    client.pretend_events(Some(Vec::new()), &[]);
    type Page = fn(&mut Shell, &mut Window, &mut Context<Shell>);
    client.pretend_docs(true);
    let pages: [(&str, Page); 5] = [
        ("Activity", |s, window, cx| s.open_activity(window, cx)),
        ("Requests", |s, window, cx| s.open_requests(window, cx)),
        ("Friends", |s, window, cx| s.open_friends(window, cx)),
        ("Events", |s, window, cx| s.open_events(window, cx)),
        ("Docs", |s, window, cx| s.open_docs(window, cx)),
    ];
    for (page, open) in pages {
        o.app.shell(open);
        assert!(o.app.shell(|s, _, _| s.page_open()), "{page}");
        stop(&mut o, page);
    }
    o.app.shell(|s, window, cx| s.leave_page(window, cx));
    o.app.shell(|s, _, cx| {
        let me = s.client.user_id();
        s.enlarge_share(Some(me.into()), cx);
    });
    stop(&mut o, "beside a large picture");
    for place in ChatPlace::ALL {
        (o.app).shell(|s, window, cx| s.place_chat(place, window, cx));
        stop(&mut o, "wherever the chat is");
    }
    o.app.cx.simulate_resize(size(px(480.0), px(320.0)));
    stop(&mut o, "a small window");
}

/// With only a picture in the window the sign is on the picture: whatever takes the
/// picture's place has the line over it again.
#[gpui::test]
fn what_takes_the_place_of_a_picture_alone_has_the_line(cx: &mut TestAppContext) {
    let mut o = sharing(cx);
    let alone = |o: &mut Sharing<'_>| {
        o.app.shell(|s, _, cx| {
            s.close_pages(cx);
            let me = s.client.user_id();
            s.enlarge_share(Some(me.into()), cx);
            s.toggle_only_picture(cx);
        });
        assert!(!o.tree().has("Region", LINE), "on the picture");
    };
    let stops = |o: &mut Sharing<'_>, place: &str| {
        assert!(o.tree().has("Region", LINE), "{place}");
        o.stop_all();
        assert_eq!(o.stopped(), [true, true], "{place}");
    };
    alone(&mut o);
    o.app
        .shell(|s, _, _| s.load_error = Some("Reading workspaces failed".into()));
    o.app.shell(|_, _, cx| cx.notify());
    stops(&mut o, "what's kept here can't be read");
    o.app.shell(|s, _, cx| {
        s.load_error = None;
        cx.notify();
    });
    assert!(!o.tree().has("Region", LINE), "the picture again");

    // Its channel goes, with the picture.
    o.app.shell(|s, _, cx| {
        let before = s.workspaces.clone();
        s.notice_gone(&before, |_| false, cx);
        cx.notify();
    });
    assert!(o.tree().nodes.iter().any(|n| {
        let label = n.label.as_deref().unwrap_or_default();
        label.contains("lounge") && n.role == "Status"
    }));
    // The call's name went with the channel.
    let tree = o.tree();
    let mut labels = tree
        .with_role("Region")
        .into_iter()
        .filter_map(|n| n.label.clone());
    assert!(labels.any(|l| l.starts_with("Sharing Films and a terminal in ")));
    o.stop_all();
    assert_eq!(o.stopped(), [true, true], "no longer here");
}

/// It calls off what only starts, and leaves alone what is ending already.
#[gpui::test]
fn one_press_is_for_both_also_while_one_starts_or_stops(cx: &mut TestAppContext) {
    let mut o = sharing(cx);
    for (now, words, stopped) in [
        (YourTerminal::Starting, "Stop sharing…", [true, true]),
        (YourTerminal::Stopping, "Stop sharing", [true, false]),
    ] {
        o.app.shell(|s, _, cx| {
            s.client.pretend_your_terminal(now.clone());
            s.on_event(Some(ClientEvent::ShareChanged), cx);
        });
        assert!(o.tree().has("Button", words), "{now:?}");
        o.stop_all();
        assert_eq!(o.stopped(), stopped, "{now:?}");
    }
}

#[gpui::test]
fn the_menu_stays_for_the_one_thats_left(cx: &mut TestAppContext) {
    let mut o = sharing(cx);
    o.click("sharing-more", MouseButton::Left);
    o.app.shell(|s, _, cx| {
        s.client.pretend_your_terminal(YourTerminal::Off);
        s.on_event(Some(ClientEvent::ShareChanged), cx);
    });
    assert_eq!(o.rows(), ["Sound of Films", "Stop sharing Films"]);
    o.app.cx.simulate_keystrokes("end enter");
    assert_eq!(o.stopped(), [true, false]);
}

#[gpui::test]
fn info_and_a_right_click_open_what_there_is_to_know_with_a_stop_for_each(cx: &mut TestAppContext) {
    let mut o = sharing(cx);
    let all = [
        "Sound of Films",
        "Stop sharing Films",
        "Stop sharing your terminal",
    ];
    o.click("sharing-more", MouseButton::Left);
    assert_eq!(o.rows(), all);
    let tree = o.tree();
    let says = |words: &str| {
        let mut labels = tree.nodes.iter().filter_map(|n| n.label.as_deref());
        labels.any(|label| label.contains(words))
    };
    assert!(says("Nobody's watching your terminal yet."));
    assert!(says("Use headphones"));
    o.app.cx.simulate_keystrokes("escape");
    assert_eq!(o.rows(), [""; 0]);

    o.click("sharing-bar", MouseButton::Right);
    assert_eq!(o.rows(), all);
    o.app.cx.simulate_keystrokes("end enter");
    assert_eq!(o.stopped(), [false, true], "only the terminal");

    o.app.tab_to("More about what you share");
    o.app.press("enter");
    o.app.cx.simulate_keystrokes("home down enter");
    assert_eq!(o.stopped(), [true, false], "only the window");

    // It goes with what it's of.
    o.app.press("shift-f10");
    assert_eq!(o.rows(), all);
    o.app.shell(|s, _, cx| {
        s.client.pretend_share(ScreenShare::Off);
        s.client.pretend_your_terminal(YourTerminal::Off);
        s.on_event(Some(ClientEvent::ShareChanged), cx);
    });
    assert_eq!(o.rows(), [""; 0]);
}

#[gpui::test]
fn where_a_lock_could_go_unnoticed_the_menu_says_so(cx: &mut TestAppContext) {
    let mut o = sharing(cx);
    for told in [true, false] {
        o.app.cx.update(|_, cx| cx.set_global(TellsOfLocks(told)));
        o.click("sharing-more", MouseButton::Left);
        let tree = o.tree();
        let mut labels = tree.nodes.iter().filter_map(|n| n.label.as_deref());
        assert_eq!(labels.any(|l| l == crate::terminals::UNNOTICED), !told);
        o.app.cx.simulate_keystrokes("escape");
    }
}

/// What a screen reader hears of it in the line, and what the menu says.
pub(crate) const VISIBLE: &str =
    "Others can see YAPP in what you share, with the chats and names in it.";
pub(crate) const HIDDEN: &str =
    "Others can't see YAPP's own windows. Notifications and game windows still show.";

#[gpui::test]
fn the_line_warns_that_others_see_yapp_and_the_menu_says_they_dont(cx: &mut TestAppContext) {
    let mut o = sharing(cx);
    let has = |o: &mut Sharing<'_>, role: &str, words: &str| o.tree().has(role, words);
    assert!(!has(&mut o, "Status", HIDDEN), "a window");
    for (leaves_app_out, whole) in [(true, HIDDEN), (false, VISIBLE)] {
        let mut wides = Vec::new();
        let started = ShareStarted {
            shows_this_app: !leaves_app_out,
            leaves_app_out,
            sound: Some(SoundOf::Computer),
            ..ShareStarted::default()
        };
        o.app.shell(|s, _, cx| {
            s.client.pretend_sharing(ShareTarget::Screen(1), started);
            s.on_event(Some(ClientEvent::ShareChanged), cx);
        });
        for wide in [1440.0, 720.0, 560.0] {
            o.app.cx.simulate_resize(size(px(wide), px(500.0)));
            assert_eq!(has(&mut o, "Status", whole), !leaves_app_out, "{wide} wide");
            let bar = o.app.cx.debug_bounds("sharing-bar").expect("the sign");
            assert!(
                bar.size.height <= px(crate::theme::LAYOUT.header_height),
                "one line, {wide} wide"
            );
            if leaves_app_out {
                assert!(o.app.cx.debug_bounds("sharing-yapp").is_none(), "no news");
                continue;
            }
            let said = o.app.cx.debug_bounds("sharing-yapp").expect("said");
            assert!(said.right() <= bar.right(), "{wide} wide: {said:?}");
            wides.push(said.size.width);
        }
        assert!(wides.iter().all(|w| *w > px(50.0)), "{wides:?}");
        assert!(wides.iter().all(|w| *w == wides[0]), "cut: {wides:?}");
        o.click("sharing-more", MouseButton::Left);
        let tree = o.tree();
        let mut labels = tree.nodes.iter().filter_map(|n| n.label.as_deref());
        assert!(labels.any(|label| label.contains(whole)), "{whole}");
        o.app.cx.simulate_keystrokes("escape");
    }
}

#[gpui::test]
fn yapp_in_only_your_second_share_is_said_in_the_line(cx: &mut TestAppContext) {
    let mut o = sharing(cx);
    for (seen_in_second, words) in [(true, VISIBLE), (false, HIDDEN)] {
        o.app.shell(|s, _, cx| {
            let started = |shows_this_app| ShareStarted {
                shows_this_app,
                leaves_app_out: !shows_this_app,
                ..ShareStarted::default()
            };
            (s.client).pretend_sharing(ShareTarget::Screen(1), started(false));
            let second = ScreenShare::On(ShareTarget::Screen(2));
            (s.client).pretend_share_in(ShareSlot::Second, second, started(seen_in_second));
            s.on_event(Some(ClientEvent::ShareChanged), cx);
        });
        assert_eq!(o.tree().has("Status", words), seen_in_second, "{words}");
    }
}
