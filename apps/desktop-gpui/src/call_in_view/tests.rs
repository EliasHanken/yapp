//! Your call in the corner while you read something else.

use gpui::{Modifiers, MouseButton, Point, TestAppContext, WindowVisibility, point, size};
use yapp_client_core::ClientEvent;
use yapp_client_core::call::{Picture, ShareStarted, ShareTarget, Speaker};
use yapp_domain::{ChannelMedium, Role as Standing, UserId};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::{ShareDto, ShareKind};

use super::*;
use crate::a11y_tree;
use crate::at_rest;
use crate::palette::Command;
use crate::shell_fixture::{Opened, message, open, person, seq, workspace};
use crate::ui::sheet::AROUND;

const PICTURE: &str = "call-in-view";

fn share() -> ShareDto {
    ShareDto {
        kind: Some(ShareKind::Screen),
        since: time::OffsetDateTime::UNIX_EPOCH,
        sound: false,
    }
}

pub(super) fn seat(room: ChannelId, user: UserId, shares: usize) -> VoiceStateDto {
    VoiceStateDto {
        user_id: user,
        channel_id: room,
        self_mute: false,
        self_deaf: false,
        sharing: (shares > 0).then(share),
        camera: false,
        muted_by_staff: false,
        terminal: None,
        aside: None,
        second_share: (shares > 1).then(share),
        asking: None,
    }
}

struct InCall<'a> {
    o: Opened<'a>,
    lounge: ChannelId,
    general: ChannelId,
    /// Shares, and you watch.
    ada: UserId,
}

/// You're in a call in `room` with someone whose screen you watch.
pub(crate) fn watch_someone(s: &mut Shell, room: ChannelId, cx: &mut Context<Shell>) {
    let ada = UserId::new();
    let you = seat(room, s.client.user_id(), 0);
    (s.client).pretend_in_voice(room, vec![seat(room, ada, 1), you]);
    s.client.watch_share(ada);
    s.client.pretend_share_frame(ada, frame());
    s.share_frame_came(ada.into(), cx);
    cx.notify();
}

pub(super) fn frame() -> ShareFrame {
    ShareFrame {
        width: 32,
        height: 18,
        picture: Picture::Bgra(std::sync::Arc::new(vec![128; 32 * 18 * 4])),
    }
}

/// Their share is over.
pub(crate) fn share_ends(s: &mut Shell, room: ChannelId, cx: &mut Context<Shell>) {
    let you = seat(room, s.client.user_id(), 0);
    s.client.pretend_in_voice(room, vec![you]);
    cx.notify();
}

/// How long a press waits after the picture came or went.
pub(crate) const WAITS: Duration = NOT_YET;

/// You're in the lounge with Ada, whose `shares` you watch, and read #general.
fn reading(cx: &mut TestAppContext, shares: usize) -> InCall<'_> {
    let mut home = workspace("Home", Standing::Member, &["general", "lounge", "plans"]);
    home.channels[1].medium = ChannelMedium::Voice;
    let (general, lounge) = (home.channels[0].id, home.channels[1].id);
    let bo = person("Bo");
    let said = message(general, 1, &bo, "The list is in Docs.");
    let mut o = open(cx, vec![home], vec![said]);
    let ada = UserId::new();
    o.shell(|s, _, cx| {
        let seats = vec![
            seat(lounge, ada, shares),
            seat(lounge, s.client.user_id(), 0),
        ];
        s.client.pretend_in_voice(lounge, seats);
        for share in ShareId::both(ada).into_iter().take(shares) {
            s.client.watch_share(share);
        }
        s.select_channel(general, cx);
        cx.notify();
    });
    o.cx.simulate_resize(size(px(1300.0), px(900.0)));
    o.cx.run_until_parked();
    let mut call = InCall {
        o,
        lounge,
        general,
        ada,
    };
    for share in ShareId::both(ada).into_iter().take(shares) {
        call.sends(share);
    }
    call
}

impl InCall<'_> {
    fn shows(&mut self, what: &'static str) -> bool {
        self.o.cx.debug_bounds(what).is_some()
    }

    fn at(&mut self, what: &'static str) -> Bounds<Pixels> {
        let at = self.o.cx.debug_bounds(what);
        at.unwrap_or_else(|| panic!("no {what}"))
    }

    /// A new picture of `share` arrives.
    fn sends(&mut self, share: impl Into<ShareId>) {
        let share = share.into();
        self.o.shell(|s, _, cx| {
            s.client.pretend_share_frame(share, frame());
            s.share_frame_came(share, cx);
        });
    }

    fn passes(&mut self, time: Duration) {
        self.o.cx.executor().advance_clock(time);
        self.o.cx.run_until_parked();
    }

    fn click(&mut self, at: Point<Pixels>) {
        self.o.cx.simulate_mouse_move(at, None, Modifiers::none());
        self.o.cx.simulate_click(at, Modifiers::none());
        self.o.cx.run_until_parked();
    }

    fn reads(&mut self, channel: ChannelId) {
        self.o.shell(|s, _, cx| s.select_channel(channel, cx));
    }

    fn open_now(&mut self) -> Option<ChannelId> {
        self.o.shell(|s, _, _| s.channel)
    }

    /// Something of the call changed.
    fn news(&mut self) {
        self.o
            .shell(|s, _, cx| s.on_event(Some(ClientEvent::VoiceChanged), cx));
    }

    fn keep(&mut self, on: bool) {
        self.o.shell(|s, _, cx| {
            s.client.set_keeps_call_in_view(on);
            cx.notify();
        });
    }

    /// Which share the corner has.
    fn shown(&mut self) -> Option<ShareId> {
        self.o
            .shell(|s, _, _| s.share_in_corner().map(|(share, ..)| share))
    }

    fn offers(&mut self) -> bool {
        self.o.shell(|s, _, cx| s.here(&[], cx).call_put_away)
    }

    fn drawn(&mut self) -> [usize; 4] {
        self.o.shell(|s, _, cx| {
            let all = &s.sections;
            let parts = [&all.rail, &all.sidebar, &all.messages, &all.side];
            parts.map(|part| part.read(cx).drawn)
        })
    }
}

#[gpui::test]
fn it_comes_when_you_leave_the_call_and_a_press_goes_back(cx: &mut TestAppContext) {
    let mut call = reading(cx, 1);
    let lounge = call.lounge;
    assert!(call.shows(PICTURE));
    call.reads(lounge);
    assert!(!call.shows(PICTURE), "the call is on screen");
    let general = call.general;
    call.reads(general);
    assert!(
        call.shows(PICTURE),
        "at once, with the last picture there was"
    );
    call.passes(NOT_YET);
    let at = call.at(PICTURE);
    call.click(at.center());
    assert_eq!(call.open_now(), Some(lounge));
}

/// "3 new · Go to the first · Mark as read" lies along the top of the messages: its buttons
/// can be pressed.
#[gpui::test]
fn it_lies_under_the_bar_with_whats_new(cx: &mut TestAppContext) {
    let mut home = workspace("Home", Standing::Member, &["general", "lounge"]);
    home.channels[1].medium = ChannelMedium::Voice;
    let (general, lounge) = (home.channels[0].id, home.channels[1].id);
    home.channels[0].last_read_seq = seq(5);
    let bo = person("Bo");
    let said = (1..=60).map(|n| message(general, n, &bo, "one\nmore\nof\nmany"));
    let mut o = open(cx, vec![home], said.collect());
    let ada = UserId::new();
    o.shell(|s, _, cx| {
        s.window_active = true;
        let you = seat(lounge, s.client.user_id(), 0);
        (s.client).pretend_in_voice(lounge, vec![seat(lounge, ada, 1), you]);
        s.client.watch_share(ada);
        s.mark_seen_if_watching(cx);
        cx.notify();
    });
    o.cx.simulate_resize(size(px(1300.0), px(900.0)));
    o.cx.run_until_parked();
    let mut call = InCall {
        o,
        lounge,
        general,
        ada,
    };
    call.sends(ada);
    assert!(call.o.shell(|s, _, _| s.new_bar_shows()));
    let bar = call.at("new-messages-bar");
    let under = call.at(PICTURE);
    assert!(under.top() >= bar.bottom(), "{under:?} under {bar:?}");
    call.o.shell(|s, _, cx| s.mark_open_channel_read(cx));
    assert!(call.o.until(|s| !s.new_bar_shows()));
    assert!(call.at(PICTURE).top() < under.top());
}

/// It comes by itself, right where you may be about to press.
#[gpui::test]
fn a_press_just_after_it_came_goes_to_the_page(cx: &mut TestAppContext) {
    let mut call = reading(cx, 1);
    let general = call.general;
    let at = call.at(PICTURE);
    let presses = |call: &mut InCall<'_>| {
        // The messages have the keys once they are pressed.
        call.o.shell(|s, window, cx| s.focus_composer(window, cx));
        let to = at.center();
        let none = Modifiers::none();
        (call.o.cx).simulate_mouse_down(to, MouseButton::Left, none);
        call.o.cx.run_until_parked();
        let on_picture = call
            .o
            .shell(|s, window, _| s.call_in_view.keys.is_focused(window));
        assert!(!on_picture, "a press never moves the keys to it");
        (call.o.cx).simulate_mouse_up(to, MouseButton::Left, none);
        call.o.cx.run_until_parked();
    };
    presses(&mut call);
    assert_eq!(call.open_now(), Some(general));
    call.passes(NOT_YET);
    presses(&mut call);
    assert_ne!(call.open_now(), Some(general));
}

#[gpui::test]
fn x_puts_it_away_for_this_call_and_the_search_has_it_back(cx: &mut TestAppContext) {
    let mut call = reading(cx, 1);
    let (lounge, general) = (call.lounge, call.general);
    assert!(!call.offers());
    call.passes(NOT_YET);
    let at = call.at(PICTURE).center();
    assert!(
        !call.shows("call-in-view-close"),
        "only with the pointer on it"
    );
    (call.o.cx).simulate_mouse_move(at, None, Modifiers::none());
    call.o.cx.run_until_parked();
    let x = call.at("call-in-view-close").center();
    call.click(x);
    assert!(!call.shows(PICTURE));
    assert_eq!(
        call.open_now(),
        Some(general),
        "X doesn't go back to the call"
    );
    assert!(call.shows("live-call-picture") || call.shows("share-line"));
    call.reads(lounge);
    call.reads(general);
    assert!(!call.shows(PICTURE), "it stays away");

    assert!(call.offers());
    call.o
        .shell(|s, window, cx| s.run_command(Command::ShowCallPicture, window, cx));
    assert!(call.shows(PICTURE) && !call.offers());

    // Away again, and in the next call it's there.
    call.o.shell(|s, _, cx| s.put_call_away(cx));
    assert!(!call.shows(PICTURE));
    let ada = call.ada;
    call.o.shell(|s, _, _| s.client.pretend_left_call());
    call.news();
    call.o.shell(|s, _, cx| {
        let you = seat(lounge, s.client.user_id(), 0);
        (s.client).pretend_in_voice(lounge, vec![seat(lounge, ada, 1), you]);
        s.client.watch_share(ada);
        cx.notify();
    });
    call.sends(ada);
    call.passes(EVERY);
    call.sends(ada);
    assert!(call.shows(PICTURE));
}

#[gpui::test]
fn the_setting_turns_it_off_for_good(cx: &mut TestAppContext) {
    let mut call = reading(cx, 1);
    call.keep(false);
    assert!(!call.shows(PICTURE) && !call.offers());
    call.keep(true);
    assert!(call.shows(PICTURE));
}

/// The window is drawn up to 120 times a second: the choice is read once, and in no call never.
#[gpui::test]
fn drawing_doesnt_read_the_choice_again(cx: &mut TestAppContext) {
    let mut call = reading(cx, 1);
    let client = call.o.shell(|s, _, _| s.client.clone());
    let draws = |call: &mut InCall<'_>| {
        for _ in 0..100 {
            call.o.shell(|_, _, cx| cx.notify());
        }
    };
    draws(&mut call);
    // Whoever reads the preferences from here on finds it off.
    call.o.rt.block_on(client.pretend_kept_call_in_view(false));
    draws(&mut call);
    assert!(call.shows(PICTURE), "read again");
}

#[gpui::test]
fn in_no_call_the_choice_isnt_read_at_all(cx: &mut TestAppContext) {
    let home = workspace("Home", Standing::Member, &["general"]);
    let mut o = open(cx, vec![home], vec![]);
    for _ in 0..100 {
        o.shell(|_, _, cx| cx.notify());
    }
    let client = o.shell(|s, _, _| s.client.clone());
    o.rt.block_on(client.pretend_kept_call_in_view(false));
    assert!(!client.keeps_call_in_view(), "it had been read");
}

/// Its row turned off with the settings open: at once, under them too.
#[gpui::test]
fn the_picture_goes_as_the_setting_is_pressed(cx: &mut TestAppContext) {
    let mut call = reading(cx, 1);
    call.o.shell(|s, window, cx| s.toggle_settings(window, cx));
    assert!(call.shows(PICTURE), "under the settings");
    let panel = call.o.shell(|s, _, _| s.settings_panel());
    let panel = panel.expect("the settings");
    call.o.cx.update(|_, cx| {
        panel.update(cx, |p, cx| p.keep_call_in_view(false, cx));
    });
    call.o.cx.run_until_parked();
    assert!(!call.shows(PICTURE));
}

/// It has the box's picture while it's there.
#[gpui::test]
fn the_calls_box_has_no_picture_meanwhile(cx: &mut TestAppContext) {
    let mut call = reading(cx, 1);
    let ada = call.ada;
    assert!(call.shows(PICTURE));
    assert!(!call.shows("live-call-picture") && !call.shows("share-line"));
    call.keep(false);
    call.sends(ada);
    assert!(call.shows("live-call-picture") && !call.shows(PICTURE));
}

/// Each of these by itself.
#[gpui::test]
fn it_goes_with_the_share_the_call_and_whoever_shares(cx: &mut TestAppContext) {
    type Ends = fn(&mut Shell, ChannelId, UserId);
    let ends: [(&str, Ends); 5] = [
        ("the share ends", |s, lounge, ada| {
            s.client.pretend_voice_joined(seat(lounge, ada, 0))
        }),
        ("they leave", |s, lounge, ada| {
            s.client.pretend_voice_left(ada, lounge)
        }),
        ("you leave", |s, _, _| s.client.pretend_left_call()),
        ("you block them", |s, _, ada| s.client.pretend_blocked(ada)),
        ("you stop watching", |s, _, ada| s.client.unwatch_share(ada)),
    ];
    for (why, end) in ends {
        let mut call = reading(cx, 1);
        assert!(call.shows(PICTURE), "{why}");
        let (lounge, ada) = (call.lounge, call.ada);
        call.o.shell(|s, _, _| end(s, lounge, ada));
        call.news();
        assert!(!call.shows(PICTURE), "{why}");
    }
}

/// Whoever watches yours would see Ada's screen, and Ada doesn't know.
#[gpui::test]
fn it_stays_away_while_others_can_see_yapp_in_your_share(cx: &mut TestAppContext) {
    let mut call = reading(cx, 1);
    let shares = |call: &mut InCall<'_>, started| {
        let screen = ShareTarget::Screen(1);
        call.o
            .shell(|s, _, _| s.client.pretend_sharing(screen, started));
        call.news();
    };
    let left_out = ShareStarted {
        leaves_app_out: true,
        ..ShareStarted::default()
    };
    shares(&mut call, left_out.clone());
    assert!(call.shows(PICTURE), "nobody sees it");
    let seen = ShareStarted {
        shows_this_app: true,
        ..left_out
    };
    shares(&mut call, seen);
    assert!(!call.shows(PICTURE));
    call.passes(EVERY);
    call.o.shell(|s, _, _| {
        assert!(s.share_in_corner().is_none());
        assert!(!s.call_picture_is_away(), "nor can the search bring it");
    });
}

#[gpui::test]
fn it_stays_away_while_a_tile_is_popped_out(cx: &mut TestAppContext) {
    let mut call = reading(cx, 2);
    let ada = call.ada;
    let target = crate::pop_out::Target::Person(ada);
    call.o.shell(|s, _, cx| s.pretend_popped_out(target, cx));
    assert!(!call.shows(PICTURE));
    call.o.shell(|s, _, cx| s.put_tiles_back(cx));
    assert!(call.shows(PICTURE));
}

#[gpui::test]
fn it_never_lies_on_the_box_a_thread_or_the_details(cx: &mut TestAppContext) {
    let mut call = reading(cx, 1);
    // Room for it beside a thread too.
    call.o.cx.simulate_resize(size(px(1600.0), px(900.0)));
    let inside = |call: &mut InCall<'_>, what: &str| {
        let messages = call.o.shell(|s, _, _| s.call_in_view.messages.get());
        let at = call.at(PICTURE);
        assert!(
            messages.contains(&at.origin),
            "{what}: {at:?} in {messages:?}"
        );
        assert!(messages.contains(&at.bottom_right()), "{what}: {at:?}");
        assert_eq!(at.size, size(px(WIDE), px(HIGH)));
        at
    };
    call.o.shell(|s, _, cx| {
        s.left_at.details_open = false;
        cx.notify();
    });
    let alone = inside(&mut call, "alone");
    call.o.shell(|s, _, cx| {
        s.left_at.details_open = true;
        cx.notify();
    });
    let beside = inside(&mut call, "beside the details");
    assert!(beside.right() < alone.right());
    call.o.shell(|s, window, cx| {
        let list = s.list.as_ref().expect("messages");
        let root = list.loaded_rows().next().cloned().expect("a message");
        s.open_thread(&root, window, cx);
    });
    let beside = inside(&mut call, "beside a thread");
    assert!(beside.right() < alone.right());

    // Much written: the messages get lower, and it goes before it would be on the box.
    call.o.shell(|s, window, cx| s.close_thread(window, cx));
    for high in [700.0, 560.0, 480.0, 420.0] {
        call.o.cx.simulate_resize(size(px(1300.0), px(high)));
        call.o.cx.run_until_parked();
        if call.shows(PICTURE) {
            inside(&mut call, "a lower window");
        }
    }
    assert!(!call.shows(PICTURE), "too low");
}

#[gpui::test]
fn a_small_page_has_none_and_the_box_has_it(cx: &mut TestAppContext) {
    let mut call = reading(cx, 1);
    let ada = call.ada;
    call.o.cx.simulate_resize(size(px(820.0), px(900.0)));
    call.o.cx.run_until_parked();
    assert!(!call.shows(PICTURE));
    call.o.shell(|s, _, _| s.call_card_pictured = None);
    call.sends(ada);
    assert!(call.shows("live-call-picture"));
}

#[test]
fn a_page_has_room_from_640_by_420() {
    assert!(has_room(640.0, 300.0, 420.0));
    assert!(!has_room(639.0, 300.0, 420.0));
    assert!(!has_room(640.0, 300.0, 419.0));
    assert!(!has_room(640.0, 240.0, 420.0), "much written in the box");
}

type Opens = fn(&mut Shell, &mut Window, &mut Context<Shell>);

const PAGES: [(&str, Opens); 5] = [
    ("Docs", |s, window, cx| s.open_docs(window, cx)),
    ("For you", |s, window, cx| s.open_activity(window, cx)),
    ("Events", |s, window, cx| s.open_events(window, cx)),
    ("Friends", |s, window, cx| s.open_friends(window, cx)),
    ("Requests", |s, window, cx| s.open_requests(window, cx)),
];

/// The same, on a server that has all of these pages.
fn with_pages(cx: &mut TestAppContext, shares: usize) -> InCall<'_> {
    let mut call = reading(cx, shares);
    call.o.shell(|s, _, _| {
        s.client.pretend_server_has(true, true);
        s.client.pretend_events(Some(Vec::new()), &[]);
        s.client.pretend_docs(true);
        s.friends_shown = true;
    });
    let client = call.o.shell(|s, _, _| s.client.clone());
    (call.o.rt)
        .block_on(client.pretend_inbox(Some(Vec::new())))
        .expect("kept");
    call.passes(NOT_YET);
    call
}

impl InCall<'_> {
    fn page_drawn(&mut self) -> usize {
        self.o.shell(|s, _, cx| s.sections.page.read(cx).drawn)
    }

    /// The open page itself says that it changed, and not the shell.
    fn page_changes(&mut self) {
        self.o.shell(|s, _, cx| {
            if let Some(page) = s.docs_page().cloned() {
                page.update(cx, |_, cx| cx.notify());
            } else if let Some(page) = s.events_page().cloned() {
                page.update(cx, |_, cx| cx.notify());
            } else if let Some(page) = s.activity_page().cloned() {
                page.update(cx, |_, cx| cx.notify());
            } else if let Some(open) = &s.requests {
                open.page.clone().update(cx, |_, cx| cx.notify());
            } else if let Some(open) = &s.friends {
                open.page.clone().update(cx, |_, cx| cx.notify());
            }
        });
    }
}

/// These have buttons where it lies: what's under their header is narrower while it's there, and never under it.
#[gpui::test]
fn each_page_makes_room_for_it(cx: &mut TestAppContext) {
    for (page, opens) in PAGES {
        let mut call = with_pages(cx, 1);
        let (lounge, general) = (call.lounge, call.general);
        call.o.shell(opens);
        call.passes(NOT_YET);
        assert!(call.o.shell(|s, _, _| s.page_open()), "{page} is open");
        assert!(!call.shows("live-call-picture"), "{page}: the box has none");
        let (at, beside) = (call.at(PICTURE), call.at("beside-call"));
        assert!(at.left() >= beside.right(), "{page}: {at:?}, {beside:?}");
        assert_eq!(at.size, size(px(WIDE), px(HIGH)), "{page}");
        let header = call.o.shell(|s, _, _| s.theme.layout.header_height);
        // Under its header, which is as wide as ever.
        let whole = call.at("the-page");
        assert!(at.top() >= whole.top() + px(header), "{page}");
        assert_eq!(whole.right(), px(1300.0 - AROUND), "{page}");

        // Away with the keys: they're on the page, which is as wide as before.
        call.o
            .shell(|s, window, cx| window.focus(&s.call_in_view.keys, cx));
        call.o.cx.simulate_keystrokes("h");
        call.o.cx.run_until_parked();
        assert!(!call.shows(PICTURE), "{page}");
        let alone = call.at("beside-call");
        assert_eq!(alone.right(), whole.right(), "{page}");
        assert_eq!((alone.top(), alone.left()), (beside.top(), beside.left()));
        assert!(
            call.o.shell(|s, _, _| s.page_open()),
            "{page} is open still"
        );
        let on_page = call
            .o
            .shell(|s, window, _| s.call_in_view.keys.is_focused(window));
        assert!(!on_page, "{page}");
        assert!(call.offers(), "{page}: the search has it");
        call.o
            .shell(|s, window, cx| s.run_command(Command::ShowCallPicture, window, cx));
        call.passes(NOT_YET);

        // A press goes back to the call.
        let at = call.at(PICTURE).center();
        call.click(at);
        assert!(!call.o.shell(|s, _, _| s.page_open()), "{page}");
        assert_eq!(call.open_now(), Some(lounge), "{page}");
        call.reads(general);
        assert!(call.shows(PICTURE), "back from {page}");
    }
}

/// So large YAPP opens the first time: these have room for it. Friends and a page of text
/// would be laid out anew, and have it once the sidebar is folded.
#[gpui::test]
fn the_first_window_has_room_for_it(cx: &mut TestAppContext) {
    for (page, opens) in PAGES {
        let mut call = with_pages(cx, 1);
        call.o.cx.simulate_resize(size(px(1240.0), px(840.0)));
        call.o.shell(opens);
        let has = !matches!(page, "Friends" | "Requests");
        assert_eq!(call.shows(PICTURE), has, "{page}");
        call.o.shell(|s, window, cx| s.toggle_sidebar(window, cx));
        assert!(call.shows(PICTURE), "{page}, with the sidebar folded");
    }
}

/// Too narrow for both: the page has all of it, and the call's box the picture.
#[gpui::test]
fn a_narrow_page_keeps_its_room(cx: &mut TestAppContext) {
    for (page, opens) in PAGES {
        let mut call = with_pages(cx, 1);
        let ada = call.ada;
        call.o.cx.simulate_resize(size(px(1000.0), px(900.0)));
        call.o.shell(opens);
        assert!(!call.shows(PICTURE), "{page}");
        assert_eq!(
            call.at("beside-call").right(),
            px(1000.0 - AROUND),
            "{page}"
        );
        call.o.shell(|s, _, _| s.call_card_pictured = None);
        call.sends(ada);
        assert!(call.shows("live-call-picture"), "{page}: the box has it");
    }
}

/// A new picture draws none of the page, and what the page says by itself is still drawn.
#[gpui::test]
fn a_new_picture_doesnt_draw_the_page_again(cx: &mut TestAppContext) {
    for (page, opens) in PAGES {
        let mut call = with_pages(cx, 1);
        let ada = call.ada;
        call.o.shell(opens);
        call.passes(NOT_YET);
        call.passes(NOT_YET);
        let before = (call.page_drawn(), call.drawn());
        assert!(before.0 > 0, "{page}: drawn at all");
        let first = call.o.shell(|s, _, _| s.call_in_view.pictured);
        for _ in 0..30 {
            call.sends(ada);
            call.passes(EVERY);
        }
        let last = call.o.shell(|s, _, _| s.call_in_view.pictured);
        assert_ne!(first, last, "{page}: new ones came");
        assert_eq!((call.page_drawn(), call.drawn()), before, "{page}");
        call.page_changes();
        assert!(call.page_drawn() > before.0, "{page}: its own change");
        // Who's online, what's new for you and the minutes going by come through the shell.
        let before = call.page_drawn();
        call.o.shell(|_, _, cx| cx.notify());
        assert!(call.page_drawn() > before, "{page}: the shell's change");
    }
}

/// What you type on a page is drawn as you type it.
#[gpui::test]
fn what_you_type_on_a_page_is_drawn(cx: &mut TestAppContext) {
    let mut call = with_pages(cx, 1);
    call.o.shell(PAGES[0].1);
    call.o.cx.simulate_keystrokes("cmd-f");
    call.o.cx.run_until_parked();
    for letter in ["a", "b", "c"] {
        let before = call.page_drawn();
        call.o.cx.simulate_input(letter);
        call.o.cx.run_until_parked();
        assert!(call.page_drawn() > before, "{letter}");
    }
}

/// The settings lie over the page: it stays under them, and rests.
#[gpui::test]
fn the_settings_lie_over_it(cx: &mut TestAppContext) {
    let mut call = reading(cx, 1);
    call.passes(EVERY);
    call.o.shell(|s, window, cx| s.toggle_settings(window, cx));
    assert!(call.o.shell(|s, _, _| s.window_covered()));
    assert!(call.shows(PICTURE));
    assert!(!call.shows("live-call-picture"));
}

/// The rest of the window isn't made again for it, and a fast share is slowed down.
#[gpui::test]
fn a_new_picture_draws_only_itself_fifteen_times_a_second(cx: &mut TestAppContext) {
    let mut call = reading(cx, 1);
    let ada = call.ada;
    call.passes(NOT_YET);
    call.passes(NOT_YET);
    let before = call.drawn();
    assert!(
        before[..3].iter().all(|n| *n > 0),
        "drawn at all: {before:?}"
    );
    let mut taken = 0;
    // Sixty a second, for a second.
    for _ in 0..60 {
        let id = |call: &mut InCall<'_>| call.o.shell(|s, _, _| s.call_in_view.pictured);
        let last = id(&mut call);
        call.sends(ada);
        call.passes(Duration::from_micros(16_667));
        taken += usize::from(id(&mut call) != last);
    }
    assert!((12..=15).contains(&taken), "{taken} in a second");
    assert_eq!(call.drawn(), before);
}

/// The last picture of a screen that then stands still comes too, though it was too soon.
#[gpui::test]
fn the_last_picture_isnt_left_out(cx: &mut TestAppContext) {
    let mut call = reading(cx, 1);
    let ada = call.ada;
    call.passes(EVERY);
    call.sends(ada);
    let waits = |call: &mut InCall<'_>| {
        let frame = call.o.shell(|s, _, cx| {
            let frame = ShareFrame {
                width: 64,
                height: 36,
                picture: Picture::Bgra(std::sync::Arc::new(vec![9; 64 * 36 * 4])),
            };
            s.client.pretend_share_frame(ada, frame);
            s.share_frame_came(ada.into(), cx);
            s.share_videos.size(ada.into(), cx)
        });
        frame == Some((32, 18))
    };
    assert!(waits(&mut call), "too soon");
    call.passes(EVERY);
    let size = call.o.shell(|s, _, cx| s.share_videos.size(ada.into(), cx));
    assert_eq!(size, Some((64, 36)));
}

#[gpui::test]
fn no_picture_is_taken_while_nobody_could_see_it(cx: &mut TestAppContext) {
    let mut call = reading(cx, 1);
    let ada = call.ada;
    call.passes(EVERY);
    let taken = |call: &mut InCall<'_>| call.o.shell(|s, _, _| s.call_in_view.pictured);
    let last = taken(&mut call);
    (call.o.cx).simulate_visibility_change(WindowVisibility::Hidden);
    call.o.cx.run_until_parked();
    for _ in 0..5 {
        call.sends(ada);
        call.passes(EVERY);
    }
    assert_eq!(taken(&mut call), last, "all of the window is covered");
    (call.o.cx).simulate_visibility_change(WindowVisibility::Visible);
    call.o.cx.run_until_parked();
    call.sends(ada);
    call.passes(EVERY);
    let last = taken(&mut call);
    assert!(last.is_some());

    call.o.shell(|s, window, cx| s.new_channel(window, cx));
    if call.o.shell(|s, _, _| !s.has_modal()) {
        call.o.shell(|s, window, cx| s.toggle_settings(window, cx));
    }
    assert!(call.o.shell(|s, _, _| s.window_covered()));
    call.sends(ada);
    call.passes(EVERY);
    assert_eq!(taken(&mut call), last, "a dialog lies over it");
}

#[gpui::test]
fn with_less_motion_its_a_still_every_five_seconds(cx: &mut TestAppContext) {
    let mut call = reading(cx, 1);
    let ada = call.ada;
    call.o.cx.update(|_, cx| cx.set_reduce_motion(true));
    call.passes(EVERY_STILL);
    let taken = |call: &mut InCall<'_>| call.o.shell(|s, _, _| s.call_in_view.pictured);
    call.sends(ada);
    let last = taken(&mut call);
    for _ in 0..4 {
        call.passes(Duration::from_secs(1));
        call.sends(ada);
    }
    assert_eq!(taken(&mut call), last);
    call.passes(Duration::from_secs(1));
    assert_ne!(taken(&mut call), last);
}

#[test]
fn less_motion_and_a_screen_reader_have_fewer() {
    let last = Instant::now();
    let after = |ms| last + Duration::from_millis(ms);
    assert_eq!(wait(None, EVERY, last), None);
    assert_eq!(wait(Some(last), EVERY, after(67)), None);
    assert!(wait(Some(last), EVERY, after(30)).is_some());
    assert!(wait(Some(last), EVERY_READ_ALOUD, after(400)).is_some());
    assert!(wait(Some(last), EVERY_STILL, after(4_000)).is_some());
    assert_eq!(wait(Some(last), EVERY_STILL, after(5_000)), None);
}

#[gpui::test]
fn of_two_shares_it_has_the_one_you_had_large_and_a_press_shows_the_other(cx: &mut TestAppContext) {
    let mut call = reading(cx, 2);
    let [first, second] = ShareId::both(call.ada);
    let (lounge, general) = (call.lounge, call.general);
    assert_eq!(call.shown(), Some(first));
    call.reads(lounge);
    call.o.shell(|s, _, cx| s.enlarge_share(Some(second), cx));
    // Small again before you leave: it's still the one you had large.
    call.o.shell(|s, _, cx| s.enlarge_share(None, cx));
    call.reads(general);
    assert_eq!(call.shown(), Some(second));
    call.passes(NOT_YET);
    let other = call.at("call-in-view-other").center();
    call.click(other);
    assert_eq!(call.shown(), Some(first));
    assert_eq!(call.open_now(), Some(general), "and you stay");
    let other = call.at("call-in-view-other").center();
    call.click(other);
    assert_eq!(call.shown(), Some(second));
    // That one ends.
    let ada = call.ada;
    call.o
        .shell(|s, _, _| s.client.pretend_voice_joined(seat(lounge, ada, 1)));
    call.news();
    assert_eq!(call.shown(), Some(first));
    assert!(!call.shows("call-in-view-other"));
}

#[gpui::test]
fn the_keyboard_goes_back_puts_it_away_and_shows_the_other(cx: &mut TestAppContext) {
    let mut call = reading(cx, 2);
    let (lounge, general) = (call.lounge, call.general);
    let [first, second] = ShareId::both(call.ada);
    let has_keys = |call: &mut InCall<'_>| {
        call.o
            .shell(|s, window, _| s.call_in_view.keys.is_focused(window))
    };
    assert!(!has_keys(&mut call), "not by coming");
    call.passes(NOT_YET);
    assert!(!has_keys(&mut call));
    let named = |of: &str| format!("The call in lounge, Someone's {of}. Back to the call");
    call.o.tab_to(&named("screen"));
    call.o.cx.simulate_keystrokes("right");
    assert_eq!(call.shown(), Some(second));
    call.o.cx.simulate_keystrokes("left");
    assert_eq!(call.shown(), Some(first));
    call.o.press("enter");
    assert_eq!(call.open_now(), Some(lounge));

    call.reads(general);
    call.passes(NOT_YET);
    call.o.tab_to(&named("screen"));
    call.o.cx.simulate_keystrokes("h");
    call.o.cx.run_until_parked();
    assert!(!call.shows(PICTURE));
    assert_eq!(call.open_now(), Some(general));
    let writes = call.o.shell(|s, window, cx| {
        let input = s.composer.input.read(cx);
        gpui::Focusable::focus_handle(input, cx).is_focused(window)
    });
    assert!(writes, "the keys are where you write");
}

/// One Tab stop: X and "1 of 2" have keys of their own on it.
#[gpui::test]
fn it_is_one_stop_and_says_what_it_is(cx: &mut TestAppContext) {
    let mut call = reading(cx, 2);
    call.passes(NOT_YET);
    let tree = a11y_tree::tree(call.o.cx);
    let it = tree.labelled("The call in lounge, Someone's screen. Back to the call");
    assert_eq!(it.role, "Button");
    let keys = it.description.as_deref().unwrap_or_default();
    assert!(keys.contains("H puts it away") && keys.contains("Left and Right"));
    assert!(tree.has("Button", "Someone's screen, 1 of 2. Show another"));
}

#[gpui::test]
fn it_says_who_talks_without_drawing_the_rest(cx: &mut TestAppContext) {
    let mut call = reading(cx, 1);
    let ada = call.ada;
    call.passes(NOT_YET);
    let before = call.drawn();
    let speak = |call: &mut InCall<'_>, who: Option<UserId>| {
        call.o.shell(|s, _, cx| {
            let speakers = who.map(|user| Speaker { user, level: 0.5 });
            s.client.pretend_speakers(speakers.into_iter().collect());
            s.on_event(Some(ClientEvent::SpeakingChanged), cx);
        });
    };
    assert!(!call.shows("call-in-view-talker"));
    speak(&mut call, Some(ada));
    assert!(call.shows("call-in-view-talker"));
    let me = call.o.shell(|s, _, _| s.client.user_id());
    speak(&mut call, Some(me));
    assert!(!call.shows("call-in-view-talker"), "you know that you talk");
    // What's at the side marks who talks by itself, as before.
    assert_eq!(call.drawn()[..3], before[..3]);
}

#[gpui::test]
fn it_lies_beside_the_edge_of_the_page(cx: &mut TestAppContext) {
    let mut call = reading(cx, 1);
    let messages = call.o.shell(|s, _, _| s.call_in_view.messages.get());
    let at = call.at(PICTURE);
    let corner = point(at.right() + px(FROM_EDGE), at.top() - px(FROM_EDGE));
    assert_eq!(corner, messages.top_right());
}

/// Home with what waits for you, Events, Friends, Requests and Docs, beside the picture of your
/// call.
#[gpui::test]
fn each_page_rests_while_nothing_comes(cx: &mut TestAppContext) {
    let mut call = with_pages(cx, 1);
    at_rest::watch(&call.o.shell, call.o.cx);
    let mut wrong = Vec::new();
    for (page, opens) in PAGES {
        call.o.shell(opens);
        let may = match page {
            "Docs" => &[at_rest::TIME_IN_CALL, at_rest::SINCE_WHEN][..],
            _ => &[at_rest::TIME_IN_CALL],
        };
        wrong.extend(at_rest::wrongs(call.o.cx, page, may));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
