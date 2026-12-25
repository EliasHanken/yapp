//! Your share in the shell as nobody is at the computer any more: it ends, and you read why.

use std::sync::Arc;

use gpui::TestAppContext;
use yapp_client_core::call::{
    CallState, PretendCall, ScreenShare, ShareStarted, ShareStop, ShareTarget, YourCamera,
};
#[cfg(unix)]
use yapp_client_core::call::{TerminalStop, YourTerminal};

use super::ShareAction;
use crate::a11y_tree::tree;
#[cfg(unix)]
use crate::call_controls::shell_tests::terminal_is;
use crate::call_controls::shell_tests::{in_call, seated};
use crate::camera_view::shell_tests::OneCamera;
use crate::lifecycle::PutAway;
use crate::shell_fixture::Opened;

const WINDOW: ShareTarget = ShareTarget::Window(7);

/// You alone in a call on a computer that can share.
pub(crate) fn can_share(cx: &mut TestAppContext, camera: YourCamera) -> (Opened<'_>, PretendCall) {
    let mut o = in_call(cx, camera);
    let call = o.shell(|s, _, _| {
        let engine = Arc::new(OneCamera::that_shares());
        s.client.pretend_engine(engine)
    });
    (o, call)
}

pub(crate) fn share_is(o: &mut Opened<'_>, share: ScreenShare) {
    o.shell(|s, _, _| match share {
        ScreenShare::On(target) => s.client.pretend_sharing(target, ShareStarted::default()),
        off => s.client.pretend_share(off),
    });
    o.run_jobs();
}

fn goes(o: &mut Opened<'_>, away: PutAway) {
    o.cx.update(|_, cx| cx.set_global(away));
    o.cx.run_until_parked();
}

/// The call does what it was asked, and the shell hears of it.
pub(crate) fn catch_up(o: &mut Opened<'_>, call: &mut PretendCall) -> ScreenShare {
    o.run_jobs();
    call.catch_up();
    o.run_jobs();
    o.shell(|s, _, _| s.client.screen_share())
}

/// What is said at the top about something that ended.
fn told(o: &mut Opened<'_>) -> Vec<String> {
    let tree = tree(o.cx);
    let said = tree.with_role("Status").into_iter();
    said.filter_map(|note| note.label.clone())
        .filter(|label| label.starts_with("Your "))
        .collect()
}

#[gpui::test]
fn your_share_ends_when_nobody_is_there_and_you_read_why_until_you_share_again(
    cx: &mut TestAppContext,
) {
    let (mut o, mut call) = can_share(cx, YourCamera::Off);
    seated(&mut o, true, false);
    let client = o.shell(|s, _, _| s.client.clone());
    let (choice, room) = (client.voice_choice(), client.my_voice_channel());
    for (away, why) in [
        (PutAway::ScreenLocked, "when the screen locked"),
        (PutAway::Asleep, "went to sleep"),
        (PutAway::SwitchedUser, "when you switched users"),
    ] {
        share_is(&mut o, ScreenShare::On(WINDOW));
        assert!(told(&mut o).is_empty(), "{away:?}: read and done with");
        goes(&mut o, away);
        assert!(told(&mut o).is_empty(), "{away:?}: it's still captured");
        let share = catch_up(&mut o, &mut call);
        assert_eq!(share, ScreenShare::Stopped(ShareStop::You), "{away:?}");
        // The screens go to sleep some time after a lock.
        goes(&mut o, PutAway::Asleep);
        catch_up(&mut o, &mut call);
        let told = told(&mut o);
        assert_eq!(told.len(), 1, "{away:?}: {told:?}");
        assert!(told[0].contains(why), "{away:?}: {told:?}");
        assert_eq!(client.voice_choice(), choice, "heard as before");
        assert_eq!(client.my_voice_channel(), room, "still in the call");
    }
}

#[gpui::test]
fn a_closed_window_leaves_your_share_on(cx: &mut TestAppContext) {
    let (mut o, mut call) = can_share(cx, YourCamera::Off);
    share_is(&mut o, ScreenShare::On(WINDOW));
    goes(&mut o, PutAway::WindowClosed);
    assert_eq!(catch_up(&mut o, &mut call), ScreenShare::On(WINDOW));
    assert!(told(&mut o).is_empty());
}

/// The call gets round to the press only after the lock.
#[gpui::test]
fn a_share_asked_for_just_before_a_lock_never_starts(cx: &mut TestAppContext) {
    let (mut o, mut call) = can_share(cx, YourCamera::Off);
    o.shell(|s, window, cx| s.press_share(ShareAction::SystemPicker, window, cx));
    goes(&mut o, PutAway::ScreenLocked);
    let share = catch_up(&mut o, &mut call);
    assert_eq!(share.target(), None);

    o.shell(|s, window, cx| s.press_share(ShareAction::SystemPicker, window, cx));
    let share = catch_up(&mut o, &mut call);
    assert_eq!(share, ScreenShare::On(ShareTarget::SystemPicker), "back");
}

#[gpui::test]
fn a_share_on_its_way_ends_with_the_lock_too(cx: &mut TestAppContext) {
    let (mut o, mut call) = can_share(cx, YourCamera::Off);
    share_is(&mut o, ScreenShare::Starting(WINDOW));
    goes(&mut o, PutAway::ScreenLocked);
    let share = catch_up(&mut o, &mut call);
    assert_eq!(share, ScreenShare::Stopped(ShareStop::You));
    assert!(told(&mut o)[0].contains("when the screen locked"));
}

/// The call may come back, or be another one: your share doesn't.
#[gpui::test]
fn a_lock_while_the_call_reconnects_ends_your_share(cx: &mut TestAppContext) {
    for dropped in [false, true] {
        let (mut o, mut call) = can_share(cx, YourCamera::Off);
        share_is(&mut o, ScreenShare::On(WINDOW));
        let line = |o: &mut Opened<'_>, state| {
            o.shell(|s, _, _| s.client.pretend_call_state(state));
        };
        line(&mut o, CallState::Reconnecting);
        goes(&mut o, PutAway::ScreenLocked);
        if dropped {
            share_is(&mut o, ScreenShare::Stopped(ShareStop::CallLost));
        }
        line(&mut o, CallState::Connected);
        assert_eq!(catch_up(&mut o, &mut call).target(), None);
        let told = told(&mut o);
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].contains("when the screen locked"), "{told:?}");
    }
}

#[cfg(unix)]
#[gpui::test]
fn one_lock_ends_all_you_send_and_you_read_it_once(cx: &mut TestAppContext) {
    let (mut o, mut call) = can_share(cx, YourCamera::On);
    let mut answers = o.shell(|s, _, _| s.client.pretend_answers());
    share_is(&mut o, ScreenShare::On(WINDOW));
    terminal_is(&mut o, YourTerminal::On { watchers: vec![] });
    goes(&mut o, PutAway::ScreenLocked);
    let share = catch_up(&mut o, &mut call);
    assert_eq!(share, ScreenShare::Stopped(ShareStop::You));
    assert_eq!(answers.next_answer(), Some(false));
    terminal_is(&mut o, YourTerminal::Stopped(TerminalStop::You));
    assert_ne!(o.shell(|s, _, _| s.client.camera()), YourCamera::On);
    assert_eq!(
        told(&mut o),
        ["Your camera, screen share and shared terminal stopped when the screen locked."]
    );
    o.tab_to("Close");
    o.press("enter");
    o.cx.run_until_parked();
    assert!(told(&mut o).is_empty());
}
