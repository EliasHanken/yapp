//! The question after a call inside the shell, on an offline client: when it comes, what it
//! says, and what each press does.

use std::time::Duration;

use gpui::{TestAppContext, px, size};
use yapp_client_core::ClientEvent;
use yapp_client_core::call::{CallState, YourCamera};
use yapp_domain::{ChannelId, ChannelMedium, Role, UserId};
use yapp_protocol::http::VoiceStateDto;

use super::QUESTION;
use super::kept::Kept;
use crate::a11y_tree::tree;
use crate::shell_fixture::{Opened, open, workspace};

const LONG: Duration = Duration::from_secs(6 * 60);

/// A shell whose server takes answers, with nothing asked on this device yet.
struct Home<'a> {
    o: Opened<'a>,
    lounge: ChannelId,
    kim: UserId,
    kept: tempfile::TempDir,
}

fn home(cx: &mut TestAppContext) -> Home<'_> {
    let kept = tempfile::tempdir().expect("a folder");
    cx.update(|cx| cx.set_global(Kept::in_dir(kept.path())));
    let mut home = workspace("Home", Role::Owner, &["general", "lounge"]);
    home.channels[1].medium = ChannelMedium::Voice;
    let (general, lounge) = (home.channels[0].id, home.channels[1].id);
    let mut o = open(cx, vec![home], Vec::new());
    o.cx.simulate_resize(size(px(1200.0), px(900.0)));
    o.shell(|s, _, cx| {
        s.client.pretend_online();
        s.client.pretend_server_takes_call_answers(true);
        s.select_channel(general, cx);
    });
    o.bring_to_front();
    Home {
        o,
        lounge,
        kim: UserId::new(),
        kept,
    }
}

impl Home<'_> {
    /// You're in the lounge's call, with Kim or by yourself.
    fn in_call(&mut self, with_kim: bool) {
        let (lounge, kim) = (self.lounge, self.kim);
        self.o.shell(|s, _, cx| {
            let seat = |user_id| VoiceStateDto {
                user_id,
                channel_id: lounge,
                self_mute: false,
                self_deaf: false,
                sharing: None,
                second_share: None,
                asking: None,
                camera: false,
                muted_by_staff: false,
                terminal: None,
                aside: None,
            };
            let mut seats = vec![seat(s.client.user_id())];
            seats.extend(with_kim.then(|| seat(kim)));
            s.client.pretend_in_call(lounge, seats, YourCamera::Off);
            s.on_event(Some(ClientEvent::VoiceChanged), cx);
            s.on_event(Some(ClientEvent::CallChanged), cx);
        });
    }

    fn wait(&mut self, time: Duration) {
        self.o.cx.executor().advance_clock(time);
        self.o.cx.run_until_parked();
    }

    /// The call ends: you leave it, or it's ended for you.
    fn over(&mut self, you_leave: bool) {
        self.o.shell(|s, _, cx| {
            if you_leave {
                s.last_call.leaving();
            }
            s.client.pretend_left_call();
            s.on_event(Some(ClientEvent::VoiceChanged), cx);
            s.on_event(Some(ClientEvent::CallChanged), cx);
        });
    }

    /// A call with Kim of `time`, which you then leave.
    fn call_of(&mut self, time: Duration) {
        self.in_call(true);
        self.wait(time);
        self.over(true);
    }

    fn asks(&mut self) -> bool {
        let tree = tree(self.o.cx);
        let said = tree.with_role("Status");
        (said.iter()).any(|n| n.label.as_deref().is_some_and(|l| l.starts_with(QUESTION)))
    }

    fn press(&mut self, button: &str) {
        self.o.tab_to(button);
        self.o.press("enter");
        self.o.cx.run_until_parked();
    }

    fn toast(&mut self) -> Option<String> {
        (self.o).shell(|s, _, _| s.toasts.showing().map(|(t, _)| t.to_string()))
    }
}

#[gpui::test]
fn after_a_call_you_left_it_asks_once_and_goes_by_itself(cx: &mut TestAppContext) {
    let mut h = home(cx);
    h.in_call(true);
    h.wait(LONG);
    assert!(!h.asks(), "not in the call");
    h.over(true);
    assert!(h.asks());
    let said = tree(h.o.cx);
    let status = said.with_role("Status");
    let kept = |l: &str| l.contains("with the date") && l.contains("not who said it");
    assert!((status.iter()).any(|n| n.label.as_deref().is_some_and(kept)));
    h.wait(Duration::from_secs(21));
    assert!(!h.asks(), "it goes by itself");
    assert_eq!(h.toast(), None, "and nothing was sent");
    h.call_of(LONG);
    assert!(!h.asks(), "once a week at most");
}

#[gpui::test]
fn it_takes_no_keys_from_what_you_write(cx: &mut TestAppContext) {
    let mut h = home(cx);
    h.in_call(true);
    h.wait(LONG);
    h.o.shell(|s, window, cx| s.focus_composer(window, cx));
    h.o.cx.simulate_input("see ");
    h.over(true);
    assert!(h.asks());
    h.o.cx.simulate_input("you");
    let written = (h.o).shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
    assert_eq!(written, "see you");
}

#[gpui::test]
fn no_question_after_a_short_call_or_one_with_nobody_there(cx: &mut TestAppContext) {
    let mut h = home(cx);
    h.call_of(Duration::from_secs(4 * 60));
    assert!(!h.asks(), "short");
    h.in_call(false);
    h.wait(LONG);
    h.over(true);
    assert!(!h.asks(), "by yourself");
    h.in_call(true);
    let connecting = CallState::Connecting;
    h.o.shell(|s, _, cx| {
        s.client.pretend_call_state(connecting);
        s.on_event(Some(ClientEvent::CallChanged), cx);
    });
    h.wait(LONG);
    h.over(true);
    assert!(!h.asks(), "never connected");
    h.call_of(LONG);
    assert!(h.asks(), "and none of them spent the week's question");
}

#[gpui::test]
fn no_question_when_the_call_was_ended_for_you(cx: &mut TestAppContext) {
    let mut h = home(cx);
    h.in_call(true);
    h.wait(LONG);
    h.over(false);
    assert!(!h.asks());
}

#[gpui::test]
fn no_question_on_a_server_that_doesnt_take_answers(cx: &mut TestAppContext) {
    let mut h = home(cx);
    (h.o).shell(|s, _, _| s.client.pretend_server_takes_call_answers(false));
    h.call_of(LONG);
    assert!(!h.asks());
}

#[gpui::test]
fn it_doesnt_come_over_or_after_something_thats_open(cx: &mut TestAppContext) {
    let mut h = home(cx);
    h.in_call(true);
    h.wait(LONG);
    h.o.shell(|s, window, cx| s.toggle_settings(window, cx));
    h.over(true);
    assert!(!h.asks());
    h.o.shell(|s, window, cx| s.toggle_settings(window, cx));
    assert!(!h.asks(), "this call is past");
}

#[gpui::test]
fn it_doesnt_come_under_an_invite_that_is_asked_about(cx: &mut TestAppContext) {
    let mut h = home(cx);
    h.in_call(true);
    h.wait(LONG);
    h.o.shell(|s, _, cx| s.set_invite_over(true, cx));
    h.over(true);
    assert!(!h.asks());
}

#[gpui::test]
fn it_goes_for_good_when_you_open_something_over_it(cx: &mut TestAppContext) {
    let mut h = home(cx);
    h.call_of(LONG);
    assert!(h.asks());
    h.o.shell(|s, window, cx| s.toggle_settings(window, cx));
    h.o.cx.run_until_parked();
    assert!(!h.asks(), "not over the settings");
    h.o.shell(|s, window, cx| s.toggle_settings(window, cx));
    h.o.cx.run_until_parked();
    assert!(!h.asks(), "nor after them");
}

/// Those who gave up on a bad connection have the most to tell.
#[gpui::test]
fn it_asks_when_you_leave_while_the_call_is_reconnecting(cx: &mut TestAppContext) {
    let mut h = home(cx);
    h.in_call(true);
    h.wait(LONG);
    h.o.shell(|s, _, cx| {
        s.client.pretend_call_state(CallState::Reconnecting);
        s.on_event(Some(ClientEvent::CallChanged), cx);
    });
    h.over(true);
    assert!(h.asks());
}

#[gpui::test]
fn in_the_next_call_the_question_is_gone(cx: &mut TestAppContext) {
    let mut h = home(cx);
    h.call_of(LONG);
    assert!(h.asks());
    h.in_call(true);
    assert!(!h.asks());
}

#[gpui::test]
fn one_press_answers_and_offline_it_says_it_wasnt_sent(cx: &mut TestAppContext) {
    let mut h = home(cx);
    h.call_of(LONG);
    h.press("Bad sound");
    assert!(!h.asks());
    let couldnt = "Your answer couldn't be sent, and isn't kept.";
    let said = (h.o).until(|s| {
        let toast = s.toasts.showing().map(|(t, _)| t.to_string());
        toast.as_deref() == Some(couldnt)
    });
    assert!(said, "{:?}", h.toast());
}

#[gpui::test]
fn dont_ask_again_turns_it_off_for_good(cx: &mut TestAppContext) {
    let mut h = home(cx);
    h.call_of(LONG);
    h.press("Don't ask again");
    assert!(!h.asks());
    assert!(!Kept::in_dir(h.kept.path()).asks(), "on this device");
    let said = "You won't be asked again. Settings › Voice has the switch.";
    assert_eq!(h.toast().as_deref(), Some(said));
}
