//! The list with what you opened from it beside it, in a wide window and a narrow one.

use gpui::{px, size};

use super::*;

/// Room for both, and for one at a time.
const WIDE: f32 = 1280.0;
const NARROW: f32 = 900.0;

impl Opened<'_> {
    fn is_wide(&mut self, width: f32) {
        self.cx.simulate_resize(size(px(width), px(800.0)));
        self.settle();
    }

    /// Whether the list, and what's beside it, are drawn.
    fn drawn(&mut self) -> (bool, bool) {
        let mut drawn = |what| self.cx.debug_bounds(what).is_some();
        (drawn("activity-list"), drawn("beside-title"))
    }

    /// The keys go to the list.
    fn keys_to_the_list(&mut self) {
        self.shell(|s, window, cx| {
            let page = s.activity.open.as_ref().expect("For you").page.clone();
            window.focus(&page.focus_handle(cx), cx);
        });
    }

    fn writing(&mut self) -> bool {
        let shell = self.shell.clone();
        self.cx.update(|window, cx| {
            let s = shell.read(cx);
            let writes = |input: &Entity<crate::text_input::TextInput>| {
                input.focus_handle(cx).is_focused(window)
            };
            writes(&s.composer.input)
        })
    }
}

#[gpui::test]
fn what_you_open_is_beside_the_list_in_your_place(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.is_wide(WIDE);
    o.open_for_you();
    assert!(o.read(|s| s.in_your_place()), "opened from Acme's sidebar");
    assert_eq!(o.drawn(), (true, false));
    o.press("down enter");
    assert_eq!(o.channel(), Some(o.design));
    assert_eq!(o.drawn(), (true, true));
    assert!(o.read(|s| s.in_your_place()));
    assert!(o.cx.debug_bounds("your-place").is_some());
    assert!(o.cx.debug_bounds("back-to-activity").is_none());
    assert_eq!(o.tree().labelled("design, in Acme").role, "Heading");
    assert!(o.writing());
    assert!(!o.read(|s| s.room_for_details()));

    // Close leaves the list, with the keys on what you opened.
    o.click("beside-close");
    assert_eq!(o.drawn(), (true, false));
    assert!(o.on().ends_with("@offline two"), "{}", o.on());
}

#[gpui::test]
fn the_arrows_read_nothing_and_what_you_open_is_read_as_far_as_you_see(cx: &mut TestAppContext) {
    let mut o = open_long(cx, 20, 1..=90);
    o.is_wide(WIDE);
    o.open_for_you();
    o.press("down down up up end home");
    o.wait();
    assert_eq!((o.unread(), o.red()), (70, 3));
    assert_ne!(o.channel(), Some(o.design));

    o.press("down down enter");
    o.wait_until_red(2);
    o.wait();
    let unread = o.unread();
    assert!(
        (31..70).contains(&unread),
        "{unread}: as far as the screen shows"
    );
    // Through the others, with the channel beside them.
    o.keys_to_the_list();
    o.press("up up");
    assert!(o.on().contains("message 90"), "{}", o.on());
    o.wait();
    assert_eq!((o.unread(), o.red()), (unread, 2));
    // The one you opened keeps its words.
    o.press("down down");
    assert!(o.on().contains("message 21"), "{}", o.on());
}

#[gpui::test]
fn with_the_window_away_whats_beside_isnt_read(cx: &mut TestAppContext) {
    let mut o = open_long(cx, 20, 1..=90);
    o.is_wide(WIDE);
    o.open_for_you();
    o.shell(|s, _, _| s.window_active = false);
    o.press("down down enter");
    o.wait();
    assert_eq!((o.unread(), o.red()), (70, 3));
}

#[gpui::test]
fn in_a_narrow_window_theres_one_at_a_time_and_back_is_where_you_were(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.is_wide(NARROW);
    o.open_for_you();
    assert_eq!(o.drawn(), (true, false));
    o.press("down enter");
    assert_eq!(o.drawn(), (false, false));
    assert!(o.writing());
    assert!(!o.read(|s| s.room_for_details()));
    o.click("back-to-activity");
    assert_eq!(o.drawn(), (true, false));
    assert!(o.on().ends_with("@offline two"));

    // The keys are never on a list that isn't there.
    o.is_wide(WIDE);
    o.press("enter");
    o.keys_to_the_list();
    assert_eq!(o.drawn(), (true, true));
    o.is_wide(NARROW);
    assert_eq!(o.drawn(), (false, false));
    assert!(o.writing());
    o.is_wide(WIDE);
    assert_eq!(o.drawn(), (true, true));
}

#[gpui::test]
fn a_thread_has_the_messages_place_until_its_channel_is_opened(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.is_wide(WIDE);
    o.open_for_you();
    o.press("enter");
    assert!(o.read(|s| s.thread.is_some()));
    assert_eq!(o.drawn(), (true, true));
    o.keys_to_the_list();
    o.press("down enter");
    assert!(o.read(|s| s.thread.is_none()), "its message, where that is");
    assert!(o.writing());
}

/// The channel is behind the thread, in a wide window too: what comes there is news.
#[gpui::test]
fn a_channel_behind_its_thread_isnt_looked_at(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let open_now = |o: &mut Opened<'_>| o.read(|s| s.notice_situation().open);
    // In the smaller one there's no list beside it, and the thread has no room beside the chat.
    for width in [WIDE, 620.0] {
        o.is_wide(width);
        o.shell(|s, window, cx| s.open_activity(window, cx));
        o.press("home enter");
        assert!(o.read(|s| s.thread.is_some()));
        assert_eq!(open_now(&mut o), None, "{width}");
    }
    o.is_wide(WIDE);
    o.shell(|s, window, cx| s.open_activity(window, cx));
    o.press("down enter");
    assert_eq!(open_now(&mut o), Some(o.design), "its messages are there");
}

#[gpui::test]
fn opened_whole_its_in_its_community_with_the_way_back(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.is_wide(WIDE);
    o.open_for_you();
    o.press("down enter");
    o.click("beside-whole");
    assert_eq!(o.drawn(), (false, false));
    assert!(o.read(|s| !s.in_your_place()));
    assert_eq!(o.channel(), Some(o.design));
    assert!(o.cx.debug_bounds("channels").is_some());
    o.click("back-to-activity");
    assert_eq!(o.drawn(), (true, false));
    assert!(o.on().ends_with("@offline two"));
}

#[gpui::test]
fn done_beside_what_you_opened_leaves_it_open(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.is_wide(WIDE);
    o.open_for_you();
    o.press("down enter");
    o.keys_to_the_list();
    o.press("e");
    assert_eq!(o.rows(), 2);
    assert_eq!(o.drawn(), (true, true));
    assert_eq!(o.channel(), Some(o.design));
}

/// Your call's picture has its own place over the chat there: the chat is too narrow to lie on.
#[gpui::test]
fn your_call_is_over_the_chat_beside_the_list(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.is_wide(WIDE);
    o.cx.simulate_resize(size(px(WIDE), px(900.0)));
    o.open_for_you();
    let room = yapp_domain::ChannelId::new();
    o.shell(|s, _, cx| crate::call_in_view::tests::watch_someone(s, room, cx));
    o.settle();
    let at = |o: &mut Opened<'_>, what: &'static str| o.cx.debug_bounds(what);
    let list = at(&mut o, "activity-list").expect("the list");
    let picture = at(&mut o, "call-in-view").expect("beside the list");
    assert!(picture.left() >= list.right());

    o.press("down enter");
    assert_eq!(o.drawn(), (true, true));
    let picture = at(&mut o, "call-in-view").expect("over the chat");
    let list = at(&mut o, "activity-list").expect("the list");
    let chat = at(&mut o, "section-Messages").expect("the chat");
    let gives = at(&mut o, "beside-call").expect("the list");
    assert_eq!(gives, list, "the list has all of its own width again");
    assert!(picture.left() >= list.right());
    assert!(picture.bottom() <= chat.top(), "{picture:?} over {chat:?}");
}

/// Your call's picture comes or goes by itself, with the pointer on a row: no row is higher
/// or lower than it was, and a press just then is on nothing else.
#[gpui::test]
fn a_press_is_on_nothing_else_when_your_call_moves_the_rows(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    // Wide enough for the picture beside the list, and for a channel there.
    o.cx.simulate_resize(size(px(1440.0), px(900.0)));
    o.open_for_you();
    let room = yapp_domain::ChannelId::new();
    let at = |o: &mut Opened<'_>, what: &'static str| o.cx.debug_bounds(what).expect(what);
    let rows = ["activity-row-1", "activity-row-2", "activity-row-3"];
    let tops = |o: &mut Opened<'_>| rows.map(|row| (at(o, row).top(), at(o, row).size.height));
    let (before, done) = (tops(&mut o), at(&mut o, "activity-done-3").center());
    let presses = |o: &mut Opened<'_>, there| {
        o.cx.simulate_click(there, Modifiers::none());
        o.settle();
    };

    o.shell(|s, _, cx| crate::call_in_view::tests::watch_someone(s, room, cx));
    assert_eq!(tops(&mut o), before);
    let beside = at(&mut o, "activity-done-3").center();
    assert!(beside.x < done.x && beside.y == done.y);
    presses(&mut o, done);
    assert_eq!(tops(&mut o), before, "nothing is done");
    assert_eq!(o.drawn(), (true, false), "nothing is opened");
    o.cx.executor()
        .advance_clock(crate::call_in_view::tests::WAITS);

    // And back: where the tick was is the row now, which opens what it's about.
    o.shell(|s, _, cx| crate::call_in_view::tests::share_ends(s, room, cx));
    assert!(o.cx.debug_bounds("call-in-view").is_none());
    assert_eq!(tops(&mut o), before);
    presses(&mut o, beside);
    assert_eq!(tops(&mut o), before);
    assert_eq!(o.drawn(), (true, false), "nothing is opened");
    o.cx.executor()
        .advance_clock(crate::call_in_view::tests::WAITS);
    presses(&mut o, beside);
    assert!(o.drawn().1, "a press after that counts");
}

/// Everything that can be pressed is reached by key.
#[gpui::test]
fn for_you_and_whats_beside_it_can_be_walked(cx: &mut TestAppContext) {
    for is_open in [false, true] {
        let mut o = open(cx, true);
        o.cx.update(|window, _| window.activate_window());
        o.is_wide(WIDE);
        o.open_for_you();
        if is_open {
            o.keys_to_the_list();
            o.press("down enter");
        }
        assert_eq!(o.drawn(), (true, is_open));
        let wrong = crate::reach_tests::pages::wrongs(o.cx);
        assert!(wrong.is_empty(), "one beside it, {is_open}: {wrong:#?}");
    }
}
