//! Friend requests answered on their lines ([`super::super::answering`]).

use gpui::{MouseButton, point, px, size};
use yapp_protocol::friends::FriendsResponse;

use super::*;
use crate::friends::FriendAction;
use crate::friends::tests::{incoming, lists};

/// The page on a server with friends.
fn open_with_friends(cx: &mut TestAppContext, inbox: Arc<Inbox>) -> Opened<'_> {
    let mut o = open(cx, inbox);
    o.page(|p, _| p.client.pretend_server_has(true, false));
    o
}

fn asker(row: &InboxRow) -> UserDto {
    match &row.about {
        InboxAbout::FriendRequest { from } => from.clone(),
        _ => panic!("a friend request"),
    }
}

impl Opened<'_> {
    fn page<R>(&mut self, f: impl FnOnce(&mut ActivityPage, &mut Context<ActivityPage>) -> R) -> R {
        let page = self.page.clone();
        let did = (self.cx).update(|_, cx| {
            page.update(cx, |p, cx| {
                cx.notify();
                f(p, cx)
            })
        });
        self.cx.run_until_parked();
        did
    }

    /// What came of answering `from`, as the shell tells it.
    fn came(&mut self, from: &UserDto, came: Result<&str, &str>) -> bool {
        let came = came.map(str::to_owned).map_err(str::to_owned);
        self.page(|p, cx| p.friend_answered(from.id, came, cx))
    }

    /// The buttons that answer the row numbered `ix`, by what a screen reader calls them.
    fn answers(&mut self) -> Vec<String> {
        let tree = self.tree();
        let buttons = tree.with_role("Button").into_iter();
        let names = buttons.filter_map(|b| b.label.clone());
        names
            .filter(|name| name.contains("friend request"))
            .collect()
    }

    /// Client-core holds `friends`, with these waiting.
    fn holds_friends(&mut self, friends: &[&UserDto], waiting: &[&UserDto]) {
        let held = FriendsResponse {
            incoming: waiting.iter().map(|u| incoming(u)).collect(),
            ..lists(friends)
        };
        self.page(|p, _| p.client.pretend_friends(held));
    }
}

#[gpui::test]
fn one_press_answers_once_and_the_line_says_what_came_of_it(cx: &mut TestAppContext) {
    let (a, b) = (friend_request("Ola"), mention("Mira", "hey"));
    let ola = asker(&a);
    for (press, action, meanwhile, said) in [
        (
            "activity-accept-1",
            FriendAction::Accept,
            "Accepting…",
            "You and Ola are friends now.",
        ),
        (
            "activity-decline-1",
            FriendAction::Decline,
            "Declining…",
            "Declined Ola's request.",
        ),
    ] {
        let mut o = open_with_friends(cx, inbox(&[&a, &b], &[], &[]));
        assert_eq!(
            o.answers(),
            [
                "Accept Ola's friend request",
                "Decline Ola's friend request"
            ]
        );
        assert!(o.rows()[0].ends_with("@ola"), "{:?}", o.rows());
        o.press("down");
        o.click(press);
        assert_eq!(o.asks(), [ActivityEvent::Answer(ola.clone(), action)]);
        assert!(o.on().unwrap().ends_with(meanwhile), "{:?}", o.on());
        // Neither does anything until it's answered.
        o.click("activity-accept-1");
        o.click("activity-decline-1");
        assert_eq!(o.asks(), []);

        let before = o.at("activity-row-2");
        assert!(o.came(&ola, Ok(&action.done("Ola", None))));
        assert_eq!(o.answers(), [""; 0]);
        let line = o.on().expect("the keys are on the line still");
        assert!(line.starts_with("Ola wanted to be friends"), "{line}");
        assert!(line.ends_with(said), "{line}");
        // Client-core says it later, and then nothing moves either.
        o.comes(inbox(&[&a, &b], &[], &[]));
        assert_eq!(o.answers(), [""; 0], "it lists it a moment longer");
        o.comes(inbox(&[&b], &[], &[]));
        assert!(o.rows()[0].ends_with(said));
        assert_eq!(o.at("activity-row-2"), before);
        // There's nothing to open.
        o.press("enter");
        assert_eq!(o.asks(), [ActivityEvent::Say(GONE)]);
        // It goes as you tidy up.
        o.click("activity-fresh");
        assert_eq!(o.rows().len(), 1);
    }
}

#[gpui::test]
fn an_answer_that_didnt_go_through_says_why_and_can_be_tried_again(cx: &mut TestAppContext) {
    let a = friend_request("Ola");
    let ola = asker(&a);
    let mut o = open_with_friends(cx, inbox(&[&a], &[], &[]));
    o.click("activity-accept-1");
    o.asks();
    assert!(o.came(&ola, Err("Couldn't accept: no")));
    assert_eq!(o.tree().labelled("Couldn't accept: no").role, "Alert");
    assert!(o.on().unwrap().ends_with("Couldn't accept: no"));
    o.click("activity-decline-1");
    let decline = ActivityEvent::Answer(ola.clone(), FriendAction::Decline);
    assert_eq!(o.asks(), [decline]);
    assert!(!o.tree().has("Alert", "Couldn't accept: no"));
    // One that failed somewhere else is said there.
    assert!(o.came(&ola, Err("Couldn't decline: no")));
    assert!(!o.came(&ola, Err("Couldn't accept: elsewhere")));
}

#[gpui::test]
fn a_request_thats_over_somewhere_else_says_so_on_its_line(cx: &mut TestAppContext) {
    let (a, b) = (friend_request("Ola"), friend_request("Ida"));
    let (ola, ida) = (asker(&a), asker(&b));
    let mut o = open_with_friends(cx, inbox(&[&a, &b], &[], &[]));
    // Accepted on another device; taken back, or declined there.
    o.holds_friends(&[&ola], &[]);
    o.comes(inbox(&[], &[], &[]));
    let rows = o.rows();
    assert!(
        rows[0].ends_with("You and Ola are friends now."),
        "{rows:?}"
    );
    assert!(rows[1].ends_with("That request is gone."), "{rows:?}");
    assert_eq!(o.answers(), [""; 0]);
    // Who asks again does so anew.
    o.holds_friends(&[], &[&ida]);
    o.comes(inbox(&[&b], &[], &[]));
    assert_eq!(o.answers().len(), 2);

    // While your own answer goes out, it's that which says what became of it.
    o.click("activity-decline-2");
    o.holds_friends(&[], &[]);
    o.comes(inbox(&[], &[], &[]));
    assert!(o.rows()[1].ends_with("Declining…"), "{:?}", o.rows());
    o.came(&ida, Ok("Declined Ida's request."));
    assert!(o.rows()[1].ends_with("Declined Ida's request."));
}

/// Somebody you answered asks again, once this one is no longer listed.
#[gpui::test]
fn whoever_asks_again_after_an_answer_can_be_answered_again(cx: &mut TestAppContext) {
    let (a, b) = (friend_request("Ola"), mention("Mira", "hey"));
    let mut o = open_with_friends(cx, inbox(&[&a, &b], &[], &[]));
    o.click("activity-decline-1");
    o.came(&asker(&a), Ok("Declined Ola's request."));
    o.comes(inbox(&[&b], &[], &[]));
    o.comes(inbox(&[&a, &b], &[], &[]));
    assert_eq!(o.answers().len(), 2);
}

/// More than three are one row that counts them, and each still waits.
#[gpui::test]
fn requests_that_are_counted_together_now_can_still_be_answered(cx: &mut TestAppContext) {
    let a = friend_request("Ola");
    let ola = asker(&a);
    let mut o = open_with_friends(cx, inbox(&[&a], &[], &[]));
    o.holds_friends(&[], &[&ola]);
    let all = row(InboxAbout::Requests { count: 4 }, None);
    o.comes(inbox(&[&all], &[], &[]));
    assert_eq!(o.answers().len(), 2);
}

#[gpui::test]
fn without_friends_on_the_server_a_request_is_only_opened(cx: &mut TestAppContext) {
    let a = friend_request("Ola");
    let mut o = open(cx, inbox(&[&a], &[], &[]));
    assert_eq!(o.answers(), [""; 0]);
    assert!(o.rows()[0].ends_with("Answer on the Requests page"));
    o.press("enter");
    assert_eq!(o.asks(), [ActivityEvent::Open(a.clone())]);
    // With them, E says where the answers are, and Enter opens it too.
    o.page(|p, _| p.client.pretend_server_has(true, false));
    o.press("e");
    let [ActivityEvent::Say(words)] = o.asks()[..] else {
        panic!("only said so");
    };
    assert_eq!(words, "Accept or decline it. Tab gets to the two.");
    o.press("enter");
    assert_eq!(o.asks(), [ActivityEvent::Open(a)]);
}

#[gpui::test]
fn a_right_click_or_the_menu_key_opens_the_menu_of_whoever_asks(cx: &mut TestAppContext) {
    let a = friend_request("Ola");
    let mut o = open_with_friends(cx, inbox(&[&a], &[], &[]));
    let row = o.at("activity-row-1");
    (o.cx).simulate_mouse_down(row.center(), MouseButton::Right, Modifiers::none());
    o.cx.run_until_parked();
    let menu = ActivityEvent::PersonMenu(asker(&a), row.center());
    assert_eq!(o.asks(), [menu]);
    o.press("shift-f10");
    let under = row.bottom_left();
    let asked = o.asks();
    let [ActivityEvent::PersonMenu(_, at)] = &asked[..] else {
        panic!("{asked:?}");
    };
    assert!((at.x - under.x).abs() < px(3.0) && (at.y - under.y).abs() < px(6.0));
}

#[gpui::test]
fn a_long_name_gives_way_and_the_answers_never_do(cx: &mut TestAppContext) {
    let a = friend_request("Someone With An Unusually Long Name That Goes On And On");
    let (from, b) = (asker(&a), mention("Mira", "hey"));
    let mut o = open_with_friends(cx, inbox(&[&a, &b], &[], &[]));
    let why = "Couldn't accept: You're offline. Try again once you're connected.";
    for width in [360.0, 420.0, 700.0, 1100.0] {
        o.cx.simulate_resize(size(px(width), px(500.0)));
        o.page(|p, _| p.is_as_wide_as(width));
        let row = o.at("activity-row-1");
        let inside = |o: &mut Opened<'_>, what: &'static str| {
            let at = o.at(what);
            assert!(row.contains(&at.origin), "{what} {at:?} in {row:?}");
            assert!(row.contains(&at.bottom_right()), "{what} {at:?} in {row:?}");
            at
        };
        let accept = inside(&mut o, "activity-accept-1");
        let decline = inside(&mut o, "activity-decline-1");
        assert!(accept.size.width > px(60.0) && decline.size.width > px(60.0));
        assert!(accept.right() < decline.left(), "one beside the other");
        // Why it didn't go through is there with both.
        o.click("activity-accept-1");
        o.came(&from, Err(why));
        inside(&mut o, "activity-accept-1");
        let said = inside(&mut o, "activity-why-1");
        assert!(said.size.width > px(150.0), "{said:?} at {width}");
        assert!(!said.contains(&point(decline.left(), decline.center().y)));
        assert_eq!(o.at("activity-row-1"), row, "nothing moves");
    }
    o.click("activity-accept-1");
    o.came(&from, Ok("You and they are friends now."));
    o.page(|p, _| p.is_as_wide_as(360.0));
    let row = o.at("activity-row-1");
    o.comes(inbox(&[&b], &[], &[]));
    assert_eq!(o.at("activity-row-1"), row, "nor once it's over");
}
