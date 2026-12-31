//! Ringing someone again from their tile: whom it asks for, when it's offered, by mouse and
//! by keys, and that a screen reader hears what comes of it once.

use gpui::{App, Global, Modifiers, TestAppContext};
use yapp_client_core::ConnectionState;
use yapp_client_core::cache::DirectView;
use yapp_client_core::call::YourCamera;
use yapp_domain::{Role, Seq, Status};

use super::*;
use crate::a11y_tree::{A11yNode, tree};
use crate::person_menu::MenuPlace;
use crate::shell_fixture::{Opened, TIGHT, open, person, workspace};
use crate::stage::shell_tests::{bounds, resize, seat};

/// Whom the server would have been asked to ring.
#[derive(Default)]
struct Rung(Vec<(ChannelId, UserId)>);

impl Global for Rung {}

/// There's no server to ask: it's only noted.
pub(super) fn asks_nobody(channel: ChannelId, user: UserId, cx: &mut App) -> bool {
    cx.default_global::<Rung>().0.push((channel, user));
    true
}

/// A long time ago for a ring, and for the moment after it.
fn long_ago() -> Instant {
    let ago = Duration::from_secs(50);
    Instant::now().checked_sub(ago).expect("up for longer")
}

struct Call<'a> {
    o: Opened<'a>,
    id: ChannelId,
    mira: UserDto,
    noa: UserDto,
}

/// You called Mira and Noa a while ago, on a server that rings again, and nobody came.
fn nobody_came(cx: &mut TestAppContext) -> Call<'_> {
    let mut o = open(
        cx,
        vec![workspace("Home", Role::Member, &["general"])],
        vec![],
    );
    let (id, mira, noa) = (ChannelId::new(), person("Mira"), person("Noa"));
    let others = vec![mira.clone(), noa.clone()];
    o.shell(|s, _, cx| {
        s.directs = vec![DirectView {
            id,
            others,
            latest_seq: Seq::ZERO,
            unread: 0,
            waiting: 0,
            muted: false,
            muted_until: None,
        }];
        s.client.pretend_rings_again(true);
        let yours = seat(id, s.client.user_id());
        s.client.pretend_in_call(id, vec![yours], YourCamera::Off);
        s.ring_clock.started(id, long_ago());
        s.select_channel(id, cx);
    });
    resize(&mut o, [1200.0, 1000.0]);
    Call { o, id, mira, noa }
}

impl Call<'_> {
    fn asked(&mut self) -> Vec<UserId> {
        let rung = (self.o.cx).update(|_, cx| std::mem::take(&mut cx.default_global::<Rung>().0));
        assert!(rung.iter().all(|(call, _)| *call == self.id));
        rung.into_iter().map(|(_, user)| user).collect()
    }

    /// The server says that `user` is rung, or was at `at`.
    fn rung(&mut self, user: UserId, at: Instant) {
        self.rung_to_rest(user, at, REST_UNANSWERED[0]);
    }

    /// And that they are left in peace for `rest` after it.
    fn rung_to_rest(&mut self, user: UserId, at: Instant, rest: Duration) {
        let id = self.id;
        self.o.shell(|s, _, cx| {
            s.client.pretend_rung_again(id, user, at, rest);
            cx.notify();
        });
    }

    fn declines(&mut self, user: UserId) {
        let id = self.id;
        self.o.shell(|s, _, cx| {
            s.client.pretend_declined(id, user);
            cx.notify();
        });
    }

    fn button(&mut self) -> Option<A11yNode> {
        let tree = tree(self.o.cx);
        let of = |n: &&A11yNode| n.label.as_deref() == Some("Ring Mira again");
        tree.nodes.iter().find(of).cloned()
    }

    /// What a screen reader is told of either of them now.
    fn said(&mut self) -> Option<String> {
        let tree = tree(self.o.cx);
        let said = tree.with_role("Status").into_iter();
        let mut said = said.filter_map(|n| n.label.clone());
        said.find(|words| {
            // Not the chat's own line, which names them too.
            let chat = words.starts_with("This is the start");
            !chat && (words.contains("Mira") || words.contains("Noa"))
        })
    }

    fn selector(&self) -> String {
        TileId::Person(self.mira.id).part("ring").to_string()
    }
}

#[gpui::test]
fn the_button_on_a_quiet_tile_rings_only_that_person(cx: &mut TestAppContext) {
    let mut call = nobody_came(cx);
    let (selector, mira) = (call.selector(), call.mira.id);
    for size in [[1200.0, 1000.0], [720.0, 600.0]] {
        resize(&mut call.o, size);
        let button = bounds(&mut call.o, &selector);
        let tile = bounds(&mut call.o, &format!("tile-{mira}"));
        assert!(
            tile.contains(&button.origin) && tile.contains(&button.bottom_right()),
            "{button:?} in {tile:?}"
        );
        let name = bounds(&mut call.o, &format!("tile-name-{mira}"));
        assert!(!name.intersects(&button), "{name:?} under {button:?}");
    }
    let at = bounds(&mut call.o, &selector).center();
    call.o.cx.simulate_click(at, Modifiers::none());
    call.o.cx.run_until_parked();
    assert_eq!(call.asked(), [mira]);

    // On its way, and while it rings, there's nothing more to ask for.
    call.o.cx.simulate_click(at, Modifiers::none());
    call.rung(mira, Instant::now());
    call.o.cx.simulate_click(at, Modifiers::none());
    call.o.cx.run_until_parked();
    assert_eq!(call.asked(), []);
    let said = tree(call.o.cx);
    said.labelled("Mira, Ringing…");
    said.labelled("Noa, No answer");
}

#[gpui::test]
fn by_the_keys_it_stays_where_it_is_and_says_once_what_comes_of_it(cx: &mut TestAppContext) {
    let mut call = nobody_came(cx);
    let mira = call.mira.id;
    call.o.keys_to_tile(TileId::Person(mira));
    call.o.tab_to("Ring Mira again");
    call.o.press("enter");
    assert_eq!(call.asked(), [mira]);
    assert_eq!(call.said(), None, "the server hasn't said so yet");

    call.rung(mira, Instant::now());
    assert_eq!(call.said().as_deref(), Some("Ringing Mira."));
    let on = |call: &mut Call<'_>| {
        let tree = tree(call.o.cx);
        let on = tree
            .nodes
            .iter()
            .find(|n| Some(&n.key) == tree.focus.as_ref());
        on.and_then(|n| n.label.clone())
    };
    assert_eq!(on(&mut call).as_deref(), Some("Ring Mira again"));
    call.o.press("enter");
    assert_eq!(call.asked(), [], "it rings already");

    call.declines(mira);
    assert_eq!(call.said().as_deref(), Some("Mira declined."));
    assert_eq!(on(&mut call).as_deref(), Some("Ring Mira again"));
}

#[gpui::test]
fn no_answer_is_said_too_and_nothing_once_they_come(cx: &mut TestAppContext) {
    let mut call = nobody_came(cx);
    let (id, mira) = (call.id, call.mira.clone());
    let ring = |call: &mut Call<'_>| {
        let mira = mira.clone();
        call.o.shell(|s, _, cx| s.ring_again(&mira, cx));
        call.rung(mira.id, Instant::now());
        assert_eq!(call.said().as_deref(), Some("Ringing Mira."));
    };
    ring(&mut call);
    call.rung(mira.id, long_ago());
    assert_eq!(call.said().as_deref(), Some("Mira didn't answer."));

    ring(&mut call);
    call.o.shell(|s, _, cx| {
        let seats = vec![seat(id, s.client.user_id()), seat(id, mira.id)];
        s.client.pretend_in_call(id, seats, YourCamera::Off);
        cx.notify();
    });
    assert_eq!(call.said(), None);
}

/// Someone else rang her: her tile shows it, and that's all you notice.
#[gpui::test]
fn what_others_ring_is_shown_and_not_said(cx: &mut TestAppContext) {
    let mut call = nobody_came(cx);
    let mira = call.mira.id;
    call.rung(mira, Instant::now());
    assert_eq!(call.said(), None);
    tree(call.o.cx).labelled("Mira, Ringing…");
    call.declines(mira);
    assert_eq!(call.said(), None);
    tree(call.o.cx).labelled("Mira, Declined");
}

#[gpui::test]
fn someone_left_in_peace_cant_be_rung_and_it_says_why(cx: &mut TestAppContext) {
    let mut call = nobody_came(cx);
    let (id, mira) = (call.id, call.mira.id);
    let ready = call.button().expect("a button");
    assert!(!ready.disabled, "{ready:?}");
    assert_eq!(ready.description, None);

    // Just after the call's first ring.
    call.o.shell(|s, _, cx| {
        let ago = Duration::from_secs(33);
        let since = Instant::now().checked_sub(ago).expect("up for longer");
        s.ring_clock.started(id, since);
        cx.notify();
    });
    let rests = call.button().expect("a button");
    assert!(rests.disabled);
    let why = "You can ring Mira again in a moment";
    assert_eq!(rests.description.as_deref(), Some(why));

    call.declines(mira);
    let rests = call.button().expect("a button");
    assert!(rests.disabled);
    let why = "Mira declined. You can ring them again in a few minutes";
    assert_eq!(rests.description.as_deref(), Some(why));
    call.o.keys_to_tile(TileId::Person(mira));
    call.o.tab_to("Ring Mira again");
    call.o.press("enter");
    assert_eq!(call.asked(), []);
}

#[gpui::test]
fn it_waits_as_long_as_the_server_said_and_says_about_how_long(cx: &mut TestAppContext) {
    let mut call = nobody_came(cx);
    let mira = call.mira.id;
    let ago = RING_FOR + Duration::from_secs(1);
    let rung = Instant::now().checked_sub(ago).expect("up for longer");
    for (rest, when) in
        REST_UNANSWERED
            .into_iter()
            .zip(["in a moment", "in a minute", "in a few minutes"])
    {
        call.rung_to_rest(mira, rung, rest);
        let button = call.button().expect("a button");
        assert!(button.disabled, "{when}");
        let why = format!("You can ring Mira again {when}");
        assert_eq!(button.description, Some(why));
    }
}

#[gpui::test]
fn its_offered_only_where_it_would_ring(cx: &mut TestAppContext) {
    let mut call = nobody_came(cx);
    let (id, mira) = (call.id, call.mira.id);
    assert!(call.button().is_some());
    call.o.shell(|s, _, cx| {
        s.ring_clock.started(id, Instant::now());
        cx.notify();
    });
    assert!(call.button().is_none(), "the call's first ring goes on");
    call.o.shell(|s, _, cx| {
        s.ring_clock.started(id, long_ago());
        s.client.pretend_blocked(mira);
        cx.notify();
    });
    assert!(call.button().is_none(), "you blocked her");
    assert!(tree(call.o.cx).has("Button", "Ring Noa again"));
}

#[gpui::test]
fn an_older_server_offers_nothing(cx: &mut TestAppContext) {
    let mut call = nobody_came(cx);
    call.o.shell(|s, _, cx| {
        s.client.pretend_rings_again(false);
        cx.notify();
    });
    assert!(call.button().is_none());
    let mira = call.mira.clone();
    let asks = call.o.shell(|s, _, cx| {
        s.ring_again(&mira, cx);
        s.may_ring_again(mira.id)
    });
    assert_eq!(asks, None);
    assert_eq!(call.asked(), []);
}

/// Where the tile has no room for a button its menu has it, and says whom it rings.
#[gpui::test]
fn the_tiles_menu_has_it_where_theres_no_room_for_a_button(cx: &mut TestAppContext) {
    let mut call = nobody_came(cx);
    let mira = call.mira.clone();
    call.o.shell(|s, _, cx| {
        let crowd = (0..20).map(|nth| person(&format!("Guest {nth}")));
        s.directs[0].others.extend(crowd);
        cx.notify();
    });
    resize(&mut call.o, [TIGHT, 400.0]);
    assert!(call.button().is_none(), "no room");
    let open = |call: &mut Call<'_>| {
        let user = mira.clone();
        call.o.shell(|s, window, cx| {
            let place = MenuPlace::Stage(user.id);
            s.person_keyed(user, place, window, cx)
        });
        let tree = tree(call.o.cx);
        let items = tree.with_role("MenuItem").into_iter();
        let mut row = items.filter(|n| n.label.as_deref() == Some("Ring Mira again"));
        row.next().cloned().expect("in the menu")
    };
    assert!(!open(&mut call).disabled);
    call.o.press("escape");
    call.o
        .shell(|s, window, cx| s.keys_to_tile(TileId::Person(mira.id), window, cx));
    let user = mira.clone();
    call.o.shell(|s, _, cx| s.ring_again(&user, cx));
    assert_eq!(call.asked(), [mira.id]);
    call.rung(mira.id, Instant::now());
    assert!(open(&mut call).disabled, "it rings already");
    call.o.press("escape");
}

/// No more than their status and the rooms you see say of them anyway, and never which call.
#[gpui::test]
fn a_quiet_tile_says_where_they_show_to_be(cx: &mut TestAppContext) {
    let mut call = nobody_came(cx);
    let (id, mira, noa) = (call.id, call.mira.id, call.noa.clone());
    call.o.shell(|s, _, cx| {
        let yours = seat(id, s.client.user_id());
        s.client.pretend_in_voice(id, vec![yours]);
        s.client.pretend_shown(mira, Status::Online, None);
        s.client.pretend_shown(noa.id, Status::Offline, None);
        cx.notify();
    });
    let said = tree(call.o.cx);
    said.labelled("Mira, No answer");
    said.labelled("Noa, Offline");

    call.o.shell(|s, _, cx| {
        s.client.pretend_voice_joined(seat(ChannelId::new(), mira));
        cx.notify();
    });
    tree(call.o.cx).labelled("Mira, In another call");

    // While it rings them they look like anyone, and what comes of it is said with it.
    let person = noa.clone();
    call.o.shell(|s, _, cx| s.ring_again(&person, cx));
    call.rung(noa.id, Instant::now());
    tree(call.o.cx).labelled("Noa, Ringing…");
    call.rung(noa.id, long_ago());
    let outcome = "Noa didn't answer. They're offline.";
    assert_eq!(call.said().as_deref(), Some(outcome));

    // The server is away: nobody is said to be anywhere.
    call.o.shell(|s, _, cx| {
        s.client.pretend_connection(ConnectionState::Connecting);
        cx.notify();
    });
    let said = tree(call.o.cx);
    said.labelled("Call, The server is away. Your call goes on.");
    for gone in ["Noa, Offline", "Mira, Offline", "Mira, In another call"] {
        assert!(!said.nodes.iter().any(|n| n.label.as_deref() == Some(gone)));
    }
}

#[test]
fn what_came_of_it_is_told_once_and_only_in_time() {
    let start = Instant::now();
    let asked = || Asked {
        channel: ChannelId::new(),
        user: UserId::new(),
        at: start,
        rings: false,
    };
    let soon = start + Duration::from_secs(1);
    let mut a = asked();
    assert_eq!(
        a.see(Some(Ghost::NoAnswer(None)), soon),
        News::None,
        "as before"
    );
    assert_eq!(a.see(Some(Ghost::Declined), soon), News::None, "as before");
    assert_eq!(a.see(Some(Ghost::Ringing), soon), News::Rings);
    assert_eq!(a.see(Some(Ghost::Ringing), soon), News::None, "once");
    assert_eq!(a.see(Some(Ghost::Declined), soon), News::Declined);
    let rung_out = start + RING_FOR + Duration::from_secs(1);
    assert_eq!(
        a.see(Some(Ghost::NoAnswer(None)), rung_out),
        News::NoAnswer(None)
    );
    assert_eq!(a.see(None, soon), News::Over, "they came in");
    let much_later = start + RING_FOR * 2;
    assert_eq!(a.see(Some(Ghost::NoAnswer(None)), much_later), News::Over);
}

#[test]
fn its_there_once_the_first_ring_is_over_and_waits_while_they_rest() {
    let (none, some) = (Duration::ZERO, Duration::from_secs(5));
    assert_eq!(again(Ghost::Ringing, false, some), None);
    assert_eq!(again(Ghost::Ringing, true, some), Some(Again::Rings));
    for quiet in [Ghost::NoAnswer(None), Ghost::Away(None), Ghost::Declined] {
        assert_eq!(again(quiet, true, none), Some(Again::Now));
    }
    assert_eq!(
        again(Ghost::NoAnswer(None), false, some),
        Some(Again::Rests(some))
    );
    assert_eq!(
        again(Ghost::Declined, true, some),
        Some(Again::Declined(some))
    );
}
