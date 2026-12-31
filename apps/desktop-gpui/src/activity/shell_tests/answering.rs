//! Friend requests answered on their lines, inside the shell.

use yapp_client_core::ClientError;
use yapp_client_core::friends::REQUEST_GONE;

use super::*;
use crate::friends::{FriendAction, OFFLINE};

/// For you on a server with friends, with the keys on Ola's request.
fn open_at_ola(cx: &mut TestAppContext) -> Opened<'_> {
    let mut o = open(cx, true);
    o.read(|s| s.client.pretend_server_has(true, false));
    o.open_for_you();
    o.press("end");
    assert!(o.on().contains("Ola wants to be friends"));
    o
}

impl Opened<'_> {
    fn ola(&mut self) -> yapp_protocol::http::UserDto {
        self.read(|s| s.client.friend_lists().incoming[0].user.clone())
    }

    /// On a button: it acts as the key comes up.
    fn press_enter(&mut self) {
        self.cx.simulate_keystrokes("enter");
        let keystroke = gpui::Keystroke::parse("enter").expect("a key");
        self.cx.simulate_event(gpui::KeyUpEvent { keystroke });
    }

    /// The name of what has the keys, in the list or not.
    fn at_keys(&mut self) -> String {
        let tree = self.tree();
        let node = tree
            .nodes
            .iter()
            .find(|n| Some(&n.key) == tree.focus.as_ref());
        node.and_then(|n| n.label.clone()).unwrap_or_default()
    }

    /// Wait until the line says `says`.
    fn wait_until_on(&mut self, says: &str) {
        let is = |cx: &mut VisualTestContext| {
            let tree = a11y_tree::tree(cx);
            let mut names = tree.nodes.iter().filter_map(|n| n.label.as_deref());
            names.any(|name| name.contains("Ola wants") && name.contains(says))
        };
        assert!(run_jobs_until(&self.rt, self.cx, is), "never says {says}");
    }
}

/// Tab goes from the line to its own answers, and Enter on one presses that.
#[gpui::test]
fn the_keys_get_to_the_answers_and_what_went_wrong_is_on_the_line(cx: &mut TestAppContext) {
    let mut o = open_at_ola(cx);
    let why = format!("Couldn't accept: {OFFLINE}");
    for (keys, why) in [
        ("tab", why.clone()),
        ("tab tab", why.replace("accept", "decline")),
    ] {
        o.press(keys);
        o.press_enter();
        o.wait_until_on(&why);
        assert!(
            o.on().contains(&why),
            "the keys are on the line: {}",
            o.on()
        );
        assert!(o.read(|s| s.activity_open()), "nothing was opened");
        assert_eq!(o.toast(), None, "it's said once");
    }
    // Enter on the line opens it, as ever.
    o.press("enter");
    assert!(o.read(|s| s.requests_open()));
}

/// The arrows go on from the line, also from one of its answers.
#[gpui::test]
fn the_arrows_lead_back_to_the_list_from_an_answer(cx: &mut TestAppContext) {
    let mut o = open_at_ola(cx);
    o.press("tab");
    assert_eq!(o.at_keys(), "Accept Ola's friend request");
    o.press("up");
    assert!(o.on().contains("mentioned you"), "{}", o.on());
    // From here Tab has no answers to get to.
    o.press("tab");
    assert_ne!(o.at_keys(), "Accept Ola's friend request");
}

#[gpui::test]
fn an_answer_that_comes_after_you_left_is_said_in_a_toast(cx: &mut TestAppContext) {
    let mut o = open_at_ola(cx);
    o.press("tab");
    o.press_enter();
    let general = o.general;
    let shell = o.shell.clone();
    (o.cx).update(|_, cx| shell.update(cx, |s, cx| s.select_channel(general, cx)));
    o.wait_for_toast();
    assert_eq!(
        o.toast(),
        Some(format!("Couldn't accept Ola's request: {OFFLINE}"))
    );
}

/// The Requests page, or their menu, on this device.
#[gpui::test]
fn answered_on_another_page_the_line_says_how(cx: &mut TestAppContext) {
    let mut o = open_at_ola(cx);
    let ola = o.ola();
    o.press("enter");
    let page = o.read(|s| s.requests.as_ref().expect("open").page.clone());
    let from = ola.clone();
    (o.cx).update(|_, cx| {
        page.update(cx, |_, cx| {
            let answered = crate::dm_requests::RequestsEvent::Answered(from, FriendAction::Decline);
            cx.emit(answered)
        })
    });
    o.settle();
    o.click("back-to-activity");
    assert!(o.on().ends_with("Declined Ola's request."), "{}", o.on());
    assert!(!o.has("Accept Ola's friend request"));
}

/// On another device, or taken back: the number goes down with it.
#[gpui::test]
fn a_request_thats_gone_counts_no_more_and_keeps_its_line(cx: &mut TestAppContext) {
    let mut o = open_at_ola(cx);
    let ola = o.ola();
    o.shell(|s, _, _| s.window_active = true);
    let before = o.read(|s| s.activity.number);
    o.read(|s| s.client.pretend_friends(lists(&[&ola])));
    let listed = listing(&o.messages);
    o.server_lists(Some(listed));
    o.shell(|s, _, cx| s.activity_changed(cx));
    assert_eq!(o.read(|s| s.activity.number), before - 1);
    assert!(
        o.on().ends_with("You and Ola are friends now."),
        "{}",
        o.on()
    );
    // Blocked since: nothing of theirs stays.
    o.read(|s| s.client.pretend_blocked(ola.id));
    o.shell(|_, _, cx| cx.notify());
    assert_eq!(o.on(), "No longer needs you");
}

/// Your answer came too late: the request is over, so it can't be tried again.
#[gpui::test]
fn an_answer_to_a_request_thats_gone_ends_it(cx: &mut TestAppContext) {
    let mut o = open_at_ola(cx);
    for action in [FriendAction::Accept, FriendAction::Decline] {
        let gone = Err(ClientError::Refused(REQUEST_GONE.into()));
        let told = o.read(|s| action.told("Ola", &gone, &s.client));
        assert_eq!(told, Some(Ok(REQUEST_GONE.to_owned())));
    }
}
