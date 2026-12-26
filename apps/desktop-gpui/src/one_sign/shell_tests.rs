//! The one sign that you share, inside the shell: one line, wherever you are, with a Stop
//! that ends all of it.

use gpui::{Modifiers, MouseButton, TestAppContext, px, size};
use yapp_client_core::ClientEvent;
use yapp_client_core::call::{
    PretendAnswers, PretendShareSound, ScreenShare, ShareStarted, ShareTarget, SoundOf, YourCamera,
    YourTerminal,
};

use crate::a11y_tree::{A11yTree, tree};
use crate::call_controls::shell_tests::in_call;
use crate::screen_lock::TellsOfLocks;
use crate::shell_fixture::Opened;

const LINE: &str = "Sharing Films and a terminal in lounge";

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
fn one_line_says_all_you_share_and_one_press_stops_it(cx: &mut TestAppContext) {
    let mut o = sharing(cx);
    for wide in [1440.0, 1100.0, 720.0, 560.0] {
        o.app.cx.simulate_resize(size(px(wide), px(500.0)));
        assert!(o.tree().has("Region", LINE), "{wide} wide");
        let bar = o.app.cx.debug_bounds("sharing-bar").expect("the sign");
        assert!(
            bar.size.height <= px(42.0),
            "one line, {wide} wide: {bar:?}"
        );
        for button in ["sharing-sound", "sharing-info", "sharing-stop"] {
            let button = o.app.cx.debug_bounds(button).expect(button);
            assert!(button.left() >= bar.left() && button.right() <= bar.right());
        }
    }
    assert_eq!(o.stopped(), [false, false]);
    o.click("sharing-stop", MouseButton::Left);
    assert_eq!(o.stopped(), [true, true]);
}

#[gpui::test]
fn it_is_there_wherever_you_are(cx: &mut TestAppContext) {
    let mut o = sharing(cx);
    let stop = |o: &mut Sharing<'_>, place: &str| {
        assert!(o.tree().has("Region", LINE), "{place}");
        o.click("sharing-stop", MouseButton::Left);
        assert_eq!(o.stopped(), [true, true], "{place}");
    };
    o.app.shell(|s, window, cx| s.open_friends(window, cx));
    stop(&mut o, "Friends");
    o.app.shell(|s, window, cx| s.leave_page(window, cx));
    o.app.shell(|s, _, cx| {
        let me = s.client.user_id();
        s.enlarge_share(Some(me), cx);
    });
    stop(&mut o, "beside a large picture");
    o.app.cx.simulate_resize(size(px(480.0), px(320.0)));
    stop(&mut o, "a small window");
}

#[gpui::test]
fn info_and_a_right_click_open_what_there_is_to_know_with_a_stop_for_each(cx: &mut TestAppContext) {
    let mut o = sharing(cx);
    let all = [
        "Sound of Films",
        "Stop sharing Films",
        "Stop sharing your terminal",
    ];
    o.click("sharing-info", MouseButton::Left);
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

    o.app.tab_to("About what you share");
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
        o.click("sharing-info", MouseButton::Left);
        let tree = o.tree();
        let mut labels = tree.nodes.iter().filter_map(|n| n.label.as_deref());
        assert_eq!(labels.any(|l| l == crate::terminals::UNNOTICED), !told);
        o.app.cx.simulate_keystrokes("escape");
    }
}
