//! The restart's button pressed with a mouse, in the notice and in Settings. A test's app is
//! installed nowhere, so a restart gets as far as saying [`WHY`]: that's how one is seen here.

use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext, px, size};
use time::OffsetDateTime;
use yapp_client_core::ClientEvent;
use yapp_client_core::IncomingCall;
use yapp_client_core::call::{CallState, ScreenShare, ShareStop, ShareTarget};
use yapp_domain::{ChannelId, UserId};

use crate::a11y_tree;
use crate::shell_fixture::Opened;
use crate::update_notice::tests::{PUT_AWAY, RESTART, WHY, home};
use crate::updates::testing::ready;
use crate::updates::{AFTER_A_CALL, SLOW_AFTER};

const NOTICE: &str = "update-notice-restart";
const SETTINGS: &str = "update-restart";
const WHEN_IT_ENDS: &str = "Restart when the call ends";
const PLANNED: &str = "Restarts when the call ends";
const STILL_SAVING: &str = "Still saving your drafts";

impl Opened<'_> {
    /// Press what's called `button` in the code with the mouse, and with nothing over it.
    fn click_on(&mut self, button: &'static str) {
        self.click_times(button, 1);
    }

    fn click_times(&mut self, button: &'static str, times: usize) {
        let at = self.cx.debug_bounds(button);
        let position = at.unwrap_or_else(|| panic!("no {button}")).center();
        for click_count in 1..=times {
            self.cx.simulate_event(MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::none(),
                click_count,
                first_mouse: false,
            });
            self.cx.simulate_event(MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::none(),
                click_count,
            });
            self.cx.run_until_parked();
        }
    }

    fn passes(&mut self, time: std::time::Duration) {
        self.cx.executor().advance_clock(time);
        self.cx.run_until_parked();
    }

    /// Whether a restart was tried, once the shell's jobs had time for it.
    fn restarts(&mut self) -> bool {
        self.run_jobs();
        self.has("Alert", WHY)
    }

    /// The drafts are never saved from here on.
    fn disk_hangs(&mut self) {
        self.shell(|s, _, _| s.drafts.pretend_stuck());
    }

    fn share_is(&mut self, share: ScreenShare) {
        self.shell(|s, _, cx| {
            s.client.pretend_share(share);
            s.on_event(Some(ClientEvent::ShareChanged), cx);
        });
    }

    fn is_disabled(&mut self, label: &str) -> bool {
        a11y_tree::tree(self.cx).labelled(label).disabled
    }
}

/// Home with a version that's ready, and the room beside it.
fn waiting(cx: &mut TestAppContext) -> (Opened<'_>, ChannelId) {
    let (mut o, lounge) = home(cx);
    o.updater_says(ready("1.4.0"));
    (o, lounge)
}

/// [`waiting`], with Settings › About and updates open.
fn in_settings(cx: &mut TestAppContext) -> (Opened<'_>, ChannelId) {
    let (mut o, lounge) = waiting(cx);
    o.shell(|s, window, cx| s.check_for_updates(window, cx));
    (o, lounge)
}

#[gpui::test]
fn a_press_restarts_and_can_be_tried_again(cx: &mut TestAppContext) {
    let (mut o, _) = waiting(cx);
    o.click_on(NOTICE);
    assert!(o.restarts());
    assert!(o.has("Button", RESTART) && !o.is_disabled(RESTART));
}

/// Pressed, it says so in the same moment, however long the drafts take. This was silent.
#[gpui::test]
fn it_says_that_it_restarts_and_when_that_takes_long(cx: &mut TestAppContext) {
    let (mut o, _) = waiting(cx);
    o.disk_hangs();
    o.click_on(NOTICE);
    assert!(o.has("Status", "Version 1.4.0 is ready. Restarting…"));
    assert!(o.is_disabled("Restarting…"));
    assert!(!o.has("Button", PUT_AWAY), "it's said here");
    o.click_on(NOTICE);
    assert!(!o.has("Alert", WHY));
    o.passes(SLOW_AFTER);
    assert!(o.has("Status", STILL_SAVING));
    o.click_on(NOTICE);
    assert!(o.has("Alert", WHY), "without the drafts");
}

#[gpui::test]
fn one_that_takes_long_can_be_taken_back(cx: &mut TestAppContext) {
    let (mut o, _) = waiting(cx);
    o.disk_hangs();
    o.click_on(NOTICE);
    o.passes(SLOW_AFTER);
    o.click_on("update-notice-cancel");
    assert!(o.has("Button", RESTART) && o.has("Button", PUT_AWAY));
    o.passes(SLOW_AFTER);
    assert!(!o.has("Status", STILL_SAVING) && !o.restarts());
}

#[gpui::test]
fn in_a_call_it_restarts_once_the_call_is_over(cx: &mut TestAppContext) {
    let (mut o, lounge) = waiting(cx);
    o.join(lounge);
    assert!(o.has("Button", WHEN_IT_ENDS));
    o.click_on(NOTICE);
    assert!(o.has("Status", PLANNED));
    o.passes(AFTER_A_CALL * 10);
    assert!(!o.restarts(), "the call goes on");
    o.leave();
    assert!(o.has("Status", "Restarts in a moment"));
    assert!(!o.restarts());
    o.passes(AFTER_A_CALL);
    assert!(o.restarts());
}

#[gpui::test]
fn taken_back_it_stays_when_the_call_ends(cx: &mut TestAppContext) {
    let (mut o, lounge) = waiting(cx);
    o.join(lounge);
    o.click_on(NOTICE);
    o.click_on(NOTICE);
    assert!(o.has("Button", WHEN_IT_ENDS), "taken back");
    o.leave();
    o.passes(AFTER_A_CALL);
    assert!(!o.restarts());
    assert!(o.has("Button", RESTART));
}

#[gpui::test]
fn taken_back_after_the_call_it_stays_too(cx: &mut TestAppContext) {
    let (mut o, lounge) = waiting(cx);
    o.join(lounge);
    o.click_on(NOTICE);
    o.leave();
    o.click_on(NOTICE);
    o.passes(AFTER_A_CALL);
    assert!(!o.restarts());
}

/// "Cancel" comes where the first click was.
#[gpui::test]
fn a_double_click_doesnt_take_it_back(cx: &mut TestAppContext) {
    let (mut o, lounge) = waiting(cx);
    o.join(lounge);
    o.click_times(NOTICE, 2);
    assert!(o.has("Status", PLANNED));
}

#[gpui::test]
fn another_call_right_after_holds_it(cx: &mut TestAppContext) {
    let (mut o, lounge) = waiting(cx);
    o.join(lounge);
    o.click_on(NOTICE);
    o.leave();
    o.passes(AFTER_A_CALL / 2);
    o.join(lounge);
    o.passes(AFTER_A_CALL * 2);
    assert!(!o.restarts());
    assert!(o.has("Status", PLANNED));
    o.leave();
    o.passes(AFTER_A_CALL);
    assert!(o.restarts());
}

/// While the server is asked for a seat, or someone calls you, there's no call yet.
#[gpui::test]
fn one_that_only_starts_holds_it_too(cx: &mut TestAppContext) {
    let (mut o, lounge) = waiting(cx);
    o.join(lounge);
    o.click_on(NOTICE);
    o.leave();
    o.shell(|s, _, cx| {
        s.voice_jobs += 1;
        s.restart_may_wait(cx);
    });
    o.passes(AFTER_A_CALL * 2);
    assert!(!o.restarts(), "a join is on its way");
    o.shell(|s, _, cx| {
        s.voice_jobs -= 1;
        s.restart_may_wait(cx);
        s.client.pretend_rings(vec![IncomingCall {
            channel: lounge,
            from: UserId::new(),
            since: OffsetDateTime::now_utc(),
        }]);
    });
    o.passes(AFTER_A_CALL * 2);
    assert!(!o.restarts(), "someone calls");
    o.shell(|s, _, _| s.client.pretend_rings(Vec::new()));
    o.passes(AFTER_A_CALL);
    assert!(o.restarts());
}

#[gpui::test]
fn a_share_holds_it_until_its_stopped(cx: &mut TestAppContext) {
    let (mut o, _) = waiting(cx);
    let screen = ShareTarget::Screen(1);
    for share in [
        ScreenShare::Starting(screen),
        ScreenShare::On(screen),
        ScreenShare::Stopping,
    ] {
        o.share_is(share);
        assert!(o.has("Button", WHEN_IT_ENDS));
    }
    o.click_on(NOTICE);
    o.passes(AFTER_A_CALL);
    assert!(!o.restarts());
    o.share_is(ScreenShare::Stopped(ShareStop::You));
    o.passes(AFTER_A_CALL);
    assert!(o.restarts());
}

#[gpui::test]
fn a_call_that_starts_while_the_drafts_are_saved_isnt_cut(cx: &mut TestAppContext) {
    let (mut o, lounge) = waiting(cx);
    o.disk_hangs();
    o.click_on(NOTICE);
    o.join(lounge);
    assert!(o.has("Status", PLANNED));
    o.passes(SLOW_AFTER);
    assert!(o.has("Status", PLANNED) && !o.has("Alert", WHY));
}

/// The call is up before the app has heard of it: the restart looks again right before.
#[gpui::test]
fn it_looks_again_for_a_call_right_before(cx: &mut TestAppContext) {
    let (mut o, _) = waiting(cx);
    o.shell(|s, _, _| s.client.pretend_call_state(CallState::Connecting));
    o.click_on(NOTICE);
    assert!(!o.restarts());
    assert!(o.has("Status", PLANNED));
}

#[gpui::test]
fn it_fits_and_can_be_pressed_in_the_smallest_window(cx: &mut TestAppContext) {
    let (mut o, lounge) = waiting(cx);
    o.cx.simulate_resize(size(px(crate::NARROWEST_WINDOW), px(400.0)));
    o.lay_sidebar_over();
    o.cx.run_until_parked();
    let fits = |o: &mut Opened<'_>, button| {
        let notice = o.cx.debug_bounds("update-notice").expect("the notice");
        let button = o.cx.debug_bounds(button).expect("the button");
        let inside = button.intersect(&notice) == button;
        assert!(inside, "{button:?} in {notice:?}");
    };
    fits(&mut o, NOTICE);
    o.join(lounge);
    fits(&mut o, NOTICE);
    o.click_on(NOTICE);
    fits(&mut o, NOTICE);
    assert!(o.has("Status", PLANNED));
    o.click_on(NOTICE);
    o.leave();
    o.disk_hangs();
    o.click_on(NOTICE);
    o.passes(SLOW_AFTER);
    fits(&mut o, NOTICE);
    fits(&mut o, "update-notice-cancel");
}

/// The same button, so the keys stay on it through all it says.
#[gpui::test]
fn the_keys_stay_on_the_button(cx: &mut TestAppContext) {
    let (mut o, lounge) = waiting(cx);
    o.join(lounge);
    o.tab_to(WHEN_IT_ENDS);
    o.press("enter");
    assert_eq!(o.focused().as_deref(), Some("Cancel"));
    o.press("enter");
    assert_eq!(o.focused().as_deref(), Some(WHEN_IT_ENDS));
}

#[gpui::test]
fn settings_has_the_same_button(cx: &mut TestAppContext) {
    let (mut o, lounge) = in_settings(cx);
    o.join(lounge);
    o.click_on(SETTINGS);
    assert!(o.has("Status", "YAPP restarts when the call ends."));
    o.click_on(SETTINGS);
    assert!(o.has("Button", WHEN_IT_ENDS));
    o.leave();
    o.disk_hangs();
    o.click_on(SETTINGS);
    assert!(o.is_disabled("Restarting…"));
    o.passes(SLOW_AFTER);
    assert!(o.has("Button", "Restart anyway"));
    o.click_on("update-cancel");
    assert!(o.has("Button", RESTART));
    o.click_on(SETTINGS);
    o.passes(SLOW_AFTER);
    o.click_on(SETTINGS);
    assert!(o.has("Alert", WHY));
}

/// Put away, the notice comes back to say how the restart goes.
#[gpui::test]
fn the_actions_list_shows_what_comes_of_it(cx: &mut TestAppContext) {
    let (mut o, _) = waiting(cx);
    let offered = |o: &mut Opened<'_>| o.shell(|s, _, cx| s.here(&[], cx).restart);
    o.click_on("update-notice-close");
    assert!(!o.shows_notice() && offered(&mut o));
    o.disk_hangs();
    o.shell(|s, window, cx| s.restart_from_search(window, cx));
    assert!(o.shows_notice() && !offered(&mut o));
}

#[gpui::test]
fn with_the_sidebar_hidden_the_actions_list_shows_it_in_settings(cx: &mut TestAppContext) {
    let (mut o, _) = waiting(cx);
    o.shell(|s, window, cx| s.toggle_sidebar(window, cx));
    assert!(!o.shows_notice());
    o.disk_hangs();
    o.shell(|s, window, cx| s.restart_from_search(window, cx));
    assert!(o.is_disabled("Restarting…"));
}

#[gpui::test]
fn it_goes_with_the_session_that_asked(cx: &mut TestAppContext) {
    let (mut o, lounge) = waiting(cx);
    o.join(lounge);
    o.click_on(NOTICE);
    o.restart();
    assert!(o.has("Button", RESTART));
}
