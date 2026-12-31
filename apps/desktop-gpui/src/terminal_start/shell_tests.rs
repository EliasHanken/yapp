//! "Share a terminal" in the shell: where it's offered, and what pressing it does. No test
//! opens a terminal: the opening is the test's own.

use std::cell::RefCell;

use gpui::{TestAppContext, px, size};
use time::OffsetDateTime;
use yapp_client_core::HeldBack;
use yapp_client_core::call::{CallState, TerminalStop, YourCamera, YourTerminal};
use yapp_domain::{ChannelMedium, Role, Standing};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::voice_host::HeldBackBy;

use super::*;
use crate::a11y_tree::tree;
use crate::palette::Command;
use crate::shell_fixture::{Opened, open, workspace};
use crate::updates;

/// What was opened, in order.
type Asked = Rc<RefCell<Vec<PathBuf>>>;

struct Call<'a> {
    app: Opened<'a>,
    /// Where the app is, with its helper.
    bundle: tempfile::TempDir,
}

fn starts(bundle: &tempfile::TempDir, how: How) -> TerminalStart {
    TerminalStart {
        app: bundle.path().join("yapp-gpui"),
        appimage: None,
        data: None,
        how,
    }
}

/// You alone in the open voice room of a server that knows of terminals, with an app that
/// gets the helper going by `how`.
fn in_call(cx: &mut TestAppContext, how: Option<How>) -> Call<'_> {
    let bundle = tempfile::tempdir().expect("a bundle");
    std::fs::write(bundle.path().join(HELPER), "").expect("a helper");
    if let Some(how) = how {
        cx.update(|cx| cx.set_global(starts(&bundle, how)));
    }
    let mut studio = workspace("Studio", Role::Owner, &["lounge"]);
    studio.channels[0].medium = ChannelMedium::Voice;
    let room = studio.channels[0].id;
    let mut app = open(cx, vec![studio], Vec::new());
    app.shell(move |s, _, cx| {
        let seat = VoiceStateDto {
            user_id: s.client.user_id(),
            channel_id: room,
            self_mute: false,
            self_deaf: false,
            sharing: None,
            camera: false,
            muted_by_staff: false,
            terminal: None,
            aside: None,
            second_share: None,
            asking: None,
        };
        s.client.pretend_online();
        s.client.pretend_server_has_terminals(true);
        s.client.pretend_in_call(room, vec![seat], YourCamera::Off);
        s.select_channel(room, cx);
        cx.notify();
    });
    Call { app, bundle }
}

/// The system opens what it's asked to, or doesn't.
fn opens(works: bool) -> (Asked, How) {
    let asked = Asked::default();
    let told = asked.clone();
    let open = move |_: &TerminalStart, helper: &Path| {
        told.borrow_mut().push(helper.to_owned());
        works
    };
    (asked, How::Opens(Rc::new(open)))
}

impl Call<'_> {
    /// To More in the call's bar, by keyboard; whether it's there.
    fn reach_more(&mut self) -> bool {
        self.app.cx.run_until_parked();
        if !tree(self.app.cx).has("Button", "More") {
            return false;
        }
        self.app.tab_to("Leave");
        self.app.cx.simulate_keystrokes("shift-tab end");
        true
    }

    /// To the button of one that runs, first in the call's bar.
    fn reach_running(&mut self) {
        self.app.tab_to("Leave");
        self.app.cx.simulate_keystrokes("shift-tab home");
    }

    /// Share one from More, where it's the first there.
    fn share_from_more(&mut self) {
        assert!(self.reach_more());
        self.app.press("enter");
        self.app.cx.simulate_keystrokes("down");
        self.app.press("enter");
    }

    /// Whether More has it, to share one; the palette always says the same.
    fn offers(&mut self) -> bool {
        let shown = self.reach_more() && {
            self.app.press("enter");
            let shown = tree(self.app.cx).has("MenuItem", LABEL);
            self.app.cx.simulate_keystrokes("escape");
            shown
        };
        let listed = self.app.shell(|s, _, cx| offered(&s.client, cx));
        assert_eq!(shown, listed);
        shown
    }

    /// The button among the call's controls: whether it's on, and what a press does if that
    /// isn't its name.
    fn button(&mut self) -> Option<(bool, Option<String>)> {
        self.app.cx.run_until_parked();
        let tree = tree(self.app.cx);
        let mut buttons = tree.with_role("Button").into_iter();
        buttons
            .find(|b| b.label.as_deref() == Some(LABEL))
            .map(|b| (b.toggled.as_deref() == Some("True"), b.description.clone()))
    }

    fn yours_is(&mut self, state: YourTerminal) {
        self.app.shell(move |s, _, cx| {
            s.client.pretend_your_terminal(state);
            s.on_event(Some(yapp_client_core::ClientEvent::TerminalChanged), cx);
            cx.notify();
        });
    }

    fn held_back(&mut self, by: HeldBackBy) {
        self.app.shell(move |s, _, cx| {
            let until = Some(OffsetDateTime::now_utc() + time::Duration::hours(1));
            s.client.pretend_held_back(HeldBack { by, until });
            cx.notify();
        });
    }

    fn says(&mut self, what: &str) -> bool {
        let tree = tree(self.app.cx);
        let mut said = tree.with_role("Status").into_iter();
        said.any(|n| n.label.as_deref().is_some_and(|label| label.contains(what)))
    }

    fn dialog_is_open(&mut self) -> bool {
        tree(self.app.cx).has("Dialog", LABEL)
    }
}

#[gpui::test]
fn a_key_press_opens_the_helper_beside_the_app_and_shares_nothing(cx: &mut TestAppContext) {
    let (asked, how) = opens(true);
    let mut call = in_call(cx, Some(how));
    assert!(call.offers());
    call.share_from_more();
    assert_eq!(*asked.borrow(), [call.bundle.path().join(HELPER)]);
    let yours = call.app.shell(|s, _, _| s.client.your_terminal());
    assert_eq!(yours, YourTerminal::Off, "the helper asks, not the button");
    assert!(!call.dialog_is_open());
    assert!(!call.says("terminal"));
}

#[gpui::test]
fn the_palette_does_the_same(cx: &mut TestAppContext) {
    let (asked, how) = opens(true);
    let mut call = in_call(cx, Some(how));
    (call.app).shell(|s, window, cx| s.run_command(Command::ShareTerminal, window, cx));
    assert_eq!(asked.borrow().len(), 1);
    let here = crate::palette::Here {
        terminal: true,
        ..Default::default()
    };
    let found = |here: &_| crate::palette::commands("share a terminal", here);
    assert_eq!(found(&here), [Command::ShareTerminal]);
    assert!(!found(&crate::palette::Here::default()).contains(&Command::ShareTerminal));
}

/// From the button and from the palette alike, before anything is opened.
#[gpui::test]
fn while_trying_out_a_role_nothing_is_opened_and_you_read_why(cx: &mut TestAppContext) {
    let (asked, how) = opens(true);
    let mut call = in_call(cx, Some(how));
    (call.app).shell(|s, _, _| {
        let studio = s.workspaces[0].id;
        s.client
            .try_out(studio, Standing::built_in(Role::Member), Vec::new());
    });
    call.share_from_more();
    assert!(call.says("You're trying out a role"));
    (call.app).shell(|s, window, cx| s.run_command(Command::ShareTerminal, window, cx));
    assert!(asked.borrow().is_empty());
    (call.app).shell(|s, window, cx| {
        s.client.stop_trying_out();
        s.start_terminal(window, cx);
    });
    assert_eq!(asked.borrow().len(), 1);
    assert!(!call.says("You're trying out a role"));
}

#[gpui::test]
fn a_missing_helper_is_said_and_nothing_is_opened(cx: &mut TestAppContext) {
    let (asked, how) = opens(true);
    let mut call = in_call(cx, Some(how));
    let helper = call.bundle.path().join(HELPER);
    std::fs::remove_file(&helper).expect("gone");
    call.share_from_more();
    assert!(call.says("yapp-term, which belongs beside the app, is missing"));

    // A link in its place leads out of the app: that isn't its helper either.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/bin/sh", &helper).expect("a link");
        (call.app).shell(|s, window, cx| s.start_terminal(window, cx));
        assert!(call.says("is missing"));
    }
    assert!(asked.borrow().is_empty());
}

/// By keyboard, and in the smallest window. What was said stays, to be read beside the page.
#[gpui::test]
fn a_missing_helper_says_how_to_get_it_with_a_button_to_the_download(cx: &mut TestAppContext) {
    let mut call = in_call(cx, Some(opens(true).1));
    std::fs::remove_file(call.bundle.path().join(HELPER)).expect("gone");
    let (narrow, low) = (px(crate::NARROWEST_WINDOW), px(400.0));
    call.share_from_more();
    call.app.cx.simulate_resize(size(narrow, low));
    call.app.cx.run_until_parked();
    assert!(call.says(updates::HOW_TO_GET_IT));
    let button = (call.app.cx.debug_bounds("terminal-get-yapp")).expect("a button");
    assert!(button.left() >= px(0.0) && button.right() <= narrow);
    assert!(button.bottom() <= low, "{button:?}");
    call.app.tab_to("Go to the download");
    call.app.press("enter");
    let opened = call.app.cx.opened_url();
    assert_eq!(opened.as_deref(), Some(updates::DOWNLOAD_PAGE));
    assert!(call.says("is missing"));
}

/// A new download helps with nothing else that is said there.
#[gpui::test]
fn only_a_missing_helper_offers_the_download(cx: &mut TestAppContext) {
    let mut call = in_call(cx, Some(opens(false).1));
    (call.app).shell(|s, window, cx| s.start_terminal(window, cx));
    assert!(call.says("Couldn't open a terminal"));
    assert!(!tree(call.app.cx).has("Button", "Go to the download"));
}

#[gpui::test]
fn if_the_system_wont_open_it_you_read_what_to_run(cx: &mut TestAppContext) {
    let (_, how) = opens(false);
    let mut call = in_call(cx, Some(how));
    (call.app).shell(|s, window, cx| s.start_terminal(window, cx));
    assert!(call.says("Couldn't open a terminal"));
    assert!(call.says("yapp-term"));
}

#[gpui::test]
fn not_offered_by_a_server_without_terminals_nor_before_the_app_can_start_one(
    cx: &mut TestAppContext,
) {
    let mut call = in_call(cx, None);
    assert!(!call.offers());
    let start = starts(&call.bundle, opens(true).1);
    call.app.cx.update(|_, cx| cx.set_global(start));
    (call.app).shell(|s, _, cx| {
        s.client.pretend_server_has_terminals(false);
        cx.notify();
    });
    assert!(!call.offers());
}

#[gpui::test]
fn not_offered_while_you_may_not_share_here(cx: &mut TestAppContext) {
    let mut call = in_call(cx, Some(opens(true).1));
    for by in [
        HeldBackBy::TimeOut,
        HeldBackBy::Lockdown,
        HeldBackBy::Rules,
        HeldBackBy::Unknown,
    ] {
        call.held_back(by);
        assert!(!call.offers(), "{by:?}");
    }
    call.held_back(HeldBackBy::Mute);
    assert!(call.offers(), "only your microphone is held back");
}

#[gpui::test]
fn while_one_of_yours_asks_or_is_shared_the_button_stops_it(cx: &mut TestAppContext) {
    let (asked, how) = opens(true);
    let mut call = in_call(cx, Some(how));
    let mut answers = call.app.shell(|s, _, _| s.client.pretend_answers());
    for (state, on) in [
        (YourTerminal::Asking, true),
        (YourTerminal::Starting, true),
        (YourTerminal::On { watchers: vec![] }, true),
        (YourTerminal::Stopping, false),
    ] {
        call.yours_is(state.clone());
        let (is_on, hint) = call.button().expect("it doesn't go away");
        assert_eq!(is_on, on, "{state:?}");
        assert!(hint.is_some_and(|hint| hint != LABEL), "{state:?}");
        call.reach_running();
        call.app.press("enter");
        assert_eq!(answers.next_answer(), Some(false), "{state:?}");
        (call.app).shell(|s, window, cx| s.start_terminal(window, cx));
    }
    assert!(asked.borrow().is_empty());
    call.yours_is(YourTerminal::Stopped(TerminalStop::You));
    assert!(call.offers(), "and again once it's over");
}

/// More has its place before the call is connected, so the row doesn't move then.
#[gpui::test]
fn before_the_call_is_connected_its_in_more_and_cant_be_chosen(cx: &mut TestAppContext) {
    let (asked, how) = opens(true);
    let mut call = in_call(cx, Some(how));
    (call.app).shell(|s, _, cx| {
        s.client.pretend_call_state(CallState::Connecting);
        cx.notify();
    });
    call.share_from_more();
    assert!(tree(call.app.cx).has("MenuItem", LABEL), "still open");
    assert!(asked.borrow().is_empty());
    call.app.cx.simulate_keystrokes("escape");
    (call.app).shell(|s, _, cx| {
        s.client.pretend_call_state(CallState::Connected);
        cx.notify();
    });
    call.share_from_more();
    assert_eq!(asked.borrow().len(), 1);
}

#[gpui::test]
fn where_it_cant_be_opened_the_line_to_run_is_there_to_copy(cx: &mut TestAppContext) {
    let mut call = in_call(cx, Some(How::Told));
    let line = starts(&call.bundle, How::Told).command(&call.bundle.path().join(HELPER));
    call.share_from_more();
    assert!(call.dialog_is_open());
    assert!(tree(call.app.cx).labelled(&line).role == "Code");
    assert!(call.app.cx.read_from_clipboard().is_none(), "not by itself");
    call.app.tab_to("Copy");
    call.app.press("enter");
    let copied = call.app.cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied, Some(line));
    assert!(tree(call.app.cx).has("Button", "Copied"));

    call.app.cx.simulate_keystrokes("escape");
    call.app.cx.run_until_parked();
    assert!(!call.dialog_is_open());
}

#[gpui::test]
fn the_line_makes_room_for_the_question(cx: &mut TestAppContext) {
    let mut call = in_call(cx, Some(How::Told));
    (call.app).shell(|s, window, cx| s.start_terminal(window, cx));
    assert!(call.dialog_is_open());
    call.yours_is(YourTerminal::Asking);
    assert!(!call.dialog_is_open());
}

#[gpui::test]
fn everything_fits_a_narrow_window(cx: &mut TestAppContext) {
    let mut call = in_call(cx, Some(How::Told));
    call.yours_is(YourTerminal::On { watchers: vec![] });
    let (narrow, low) = (px(crate::NARROWEST_WINDOW), px(400.0));
    call.app.cx.simulate_resize(size(narrow, low));
    call.app.cx.run_until_parked();
    let bar = call.app.cx.debug_bounds("call-controls").expect("the bar");
    let dock = call.app.cx.debug_bounds("call-dock").expect("the dock");
    let button = call
        .app
        .cx
        .debug_bounds("stage-terminal")
        .expect("a button");
    let leave = call.app.cx.debug_bounds("stage-leave").expect("Leave");
    let fold = call.app.cx.debug_bounds("stage-fold").expect("fold");
    assert!(button.left() >= bar.left() && button.right() <= dock.left());
    assert!(dock.right() <= leave.left() && leave.right() <= fold.left());
    assert!(fold.right() <= bar.right() && bar.right() <= narrow);
    call.yours_is(YourTerminal::Off);

    // An ordinary line leaves the whole dialog in view.
    (call.app).shell(|s, window, cx| s.start_terminal(window, cx));
    let copy = (call.app.cx.debug_bounds("start-terminal-copy")).expect("Copy");
    assert!(copy.right() <= narrow && copy.bottom() <= low, "{copy:?}");
    call.app.cx.simulate_keystrokes("escape");
    call.app.cx.run_until_parked();
    assert!(!call.dialog_is_open());

    // One with a long path, without a space to break at, goes on below, and the keys reach
    // Copy where it can be seen. How many rows it takes differs between systems, by their
    // letters and folders: the longest is too much for this window on all of them.
    for (letters, too_long) in [(100, false), (200, false), (400, true)] {
        call.app.cx.update(|_, cx| {
            let path = format!("/{}", "a".repeat(letters));
            cx.global_mut::<TerminalStart>().data = Some(path.into())
        });
        (call.app).shell(|s, window, cx| s.start_terminal(window, cx));
        let command = (call.app.cx.debug_bounds("start-terminal-command")).expect("the line");
        let copy = (call.app.cx.debug_bounds("start-terminal-copy")).expect("Copy");
        assert!(command.left() >= px(0.0) && command.right() <= narrow);
        assert!(command.bottom() <= copy.top(), "{command:?} {copy:?}");
        assert!(copy.bottom() > low || !too_long, "{copy:?}");
        call.app.tab_to("Copy");
        call.app.cx.run_until_parked();
        let copy = (call.app.cx.debug_bounds("start-terminal-copy")).expect("Copy");
        assert!(copy.top() >= px(0.0) && copy.bottom() <= low, "{copy:?}");
        assert!(copy.left() >= px(0.0) && copy.right() <= narrow, "{copy:?}");
        call.app.cx.simulate_keystrokes("escape");
        call.app.cx.run_until_parked();
        assert!(!call.dialog_is_open());
    }
}
