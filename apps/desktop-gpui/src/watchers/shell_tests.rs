//! Who watches a screen, in the shell: on your own share, on someone else's before and after
//! you open it, by pointer and by keys.

use gpui::{Modifiers, TestAppContext, point, px};
use yapp_client_core::call::{PretendCall, ScreenShare, ShareTarget, YourCamera};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::company::{VoiceCompanyDto, WatchedShareDto};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::{ShareDto, ShareKind};

use crate::a11y_tree::tree;
use crate::share::shell_tests::{can_share, share_is};
use crate::shell_fixture::{Opened, person};
use crate::watchers::Watchers;

const SCREEN: ShareTarget = ShareTarget::Screen(1);

/// You in a call with two others the app knows; you share, or the first of them does.
struct Call<'a> {
    o: Opened<'a>,
    _call: PretendCall,
    lounge: ChannelId,
    me: UserId,
    others: [UserId; 2],
    names: [String; 2],
}

fn call(cx: &mut TestAppContext, yours: bool) -> Call<'_> {
    let (mut o, call) = can_share(cx, YourCamera::Off);
    let people = [person("Ada"), person("Bo")];
    let others = [people[0].id, people[1].id];
    let known = o.shell(|s, _, _| s.client.clone());
    o.rt.block_on(known.pretend_people(people.to_vec()))
        .expect("kept");
    let (lounge, me) = o.shell(|s, _, cx| {
        let lounge = s.channel.expect("the lounge");
        let me = s.client.user_id();
        let you = s.client.voice_in(lounge)[0];
        let seat = |user_id, sharing| VoiceStateDto {
            user_id,
            sharing,
            ..you
        };
        let share = ShareDto {
            kind: Some(ShareKind::Screen),
            since: time::OffsetDateTime::UNIX_EPOCH,
        };
        let seats = vec![
            seat(me, None),
            seat(others[0], (!yours).then_some(share)),
            seat(others[1], None),
        ];
        s.client.pretend_server_says_who_watches(true);
        s.client.pretend_in_voice(lounge, seats);
        cx.notify();
        (lounge, me)
    });
    if yours {
        share_is(&mut o, ScreenShare::On(SCREEN));
    }
    let names = o.shell(|s, _, _| others.map(|other| s.name_in_call(other)));
    let mut call = Call {
        o,
        _call: call,
        lounge,
        me,
        others,
        names,
    };
    call.watched(&[], &[]);
    call
}

impl Call<'_> {
    fn sharer(&mut self) -> UserId {
        let me = self.me;
        let yours = self.o.shell(|s, _, _| s.client.screen_share());
        match yours {
            ScreenShare::On(_) => me,
            _ => self.others[0],
        }
    }

    fn watched(&mut self, watchers: &[UserId], silent: &[UserId]) {
        let now = VoiceCompanyDto {
            shares: vec![WatchedShareDto {
                user_id: self.sharer(),
                watchers: watchers.to_vec(),
            }],
            silent: silent.to_vec(),
            ..VoiceCompanyDto::none(self.lounge)
        };
        self.o.shell(|s, _, cx| {
            s.client.pretend_company(now);
            cx.notify();
        });
        self.o.run_jobs();
    }

    /// What a screen reader says of the control called `label` after its name.
    fn described(&mut self, label: &str) -> Option<String> {
        tree(self.o.cx).labelled(label).description.clone()
    }

    fn hovered(&mut self, what: &'static str) -> bool {
        let at = self.o.cx.debug_bounds(what).expect("drawn").center();
        for x in [1.0, 0.0] {
            let to = at + point(px(x), px(0.0));
            self.o.cx.simulate_mouse_move(to, None, Modifiers::none());
            self.o.cx.run_until_parked();
        }
        let rests = std::time::Duration::from_millis(600);
        self.o.cx.executor().advance_clock(rests);
        self.o.cx.run_until_parked();
        self.o.cx.debug_bounds("tooltip").is_some()
    }
}

#[gpui::test]
fn your_own_share_says_who_watches(cx: &mut TestAppContext) {
    let mut call = call(cx, true);
    let [ada, bo] = call.names.clone();
    let described = |call: &mut Call<'_>| call.described("Your screen, enlarge").expect("said");
    assert_eq!(described(&mut call), "Nobody's watching yet.");
    assert!(call.o.cx.debug_bounds("watched-by").is_some(), "said too");

    let [a, b] = call.others;
    call.watched(&[a], &[]);
    assert_eq!(described(&mut call), format!("{ada} is watching."));
    assert!(call.hovered("watched-by"), "and by name under the pointer");
    call.watched(&[a, b], &[]);
    assert_eq!(
        described(&mut call),
        format!("{ada} and {bo} are watching.")
    );

    // One app can't say.
    call.watched(&[a], &[b]);
    assert_eq!(
        described(&mut call),
        format!("{ada} is watching. {bo}'s app is too old to say if they watch.")
    );
}

#[gpui::test]
fn you_read_that_your_name_shows_before_you_watch(cx: &mut TestAppContext) {
    let mut call = call(cx, false);
    let [ada, bo] = call.names.clone();
    let [a, b] = call.others;
    call.watched(&[b], &[]);
    let watch = format!("{ada}'s screen, watch");
    assert_eq!(
        call.described(&watch).expect("said"),
        format!("Everyone in the call sees that you watch. {bo} is watching.")
    );
    assert!(call.o.cx.debug_bounds("your-name-shows").is_some(), "seen");
    assert!(call.hovered("share-tile"), "and under the pointer");
    // Too small for its buttons, as with a few more in the call.
    let small = (24..36).rev().find_map(|high| {
        let high = px(20.0 * high as f32);
        call.o.cx.simulate_resize(gpui::size(px(1100.0), high));
        let tile = call.o.cx.debug_bounds("share-tile").expect("a tile").size;
        (tile.width < px(205.0)).then_some(tile)
    });
    let small = small.expect("a window that makes it small");
    assert!(small.width > px(165.0), "{small:?}");
    assert!(call.o.cx.debug_bounds("your-name-shows").is_some(), "seen");

    // Opened, it says who does, you first.
    let me = call.me;
    call.o.shell(|s, _, _| s.client.watch_share(a));
    call.watched(&[b, me], &[]);
    let enlarge = format!("{ada}'s screen, enlarge");
    assert_eq!(
        call.described(&enlarge).expect("said"),
        format!("You and {bo} are watching.")
    );
    assert!(call.o.cx.debug_bounds("your-name-shows").is_none());
    let names = call.o.shell(|s, _, _| s.share_watched_by(a));
    assert_eq!(names, Some(Watchers::named(vec!["You".to_owned(), bo])));
    call.watched(&[me], &[]);
    let described = call.described(&enlarge).expect("said");
    assert_eq!(described, "You are watching.");
}

#[gpui::test]
fn the_names_are_written_while_the_keys_are_on_the_tile(cx: &mut TestAppContext) {
    let mut call = call(cx, true);
    let a = call.others[0];
    call.watched(&[a], &[]);
    let written = |call: &mut Call<'_>| call.o.cx.debug_bounds("words-by-keys").is_some();
    assert!(!written(&mut call));
    call.o.tab_to("Your screen, enlarge");
    call.o.cx.run_until_parked();
    assert!(written(&mut call));
}

#[gpui::test]
fn on_a_server_from_before_nothing_is_said(cx: &mut TestAppContext) {
    let mut call = call(cx, false);
    let a = call.others[0];
    call.o.shell(|s, _, cx| {
        s.client.pretend_server_says_who_watches(false);
        cx.notify();
    });
    call.o.run_jobs();
    let watch = format!("{}'s screen, watch", call.names[0]);
    assert_eq!(call.described(&watch), None);
    assert!(call.o.cx.debug_bounds("your-name-shows").is_none());
    assert_eq!(call.o.shell(|s, _, _| s.share_watched_by(a)), None);
}

#[gpui::test]
fn the_line_that_you_share_says_who_watches_and_so_does_its_menu(cx: &mut TestAppContext) {
    let mut call = call(cx, true);
    let [ada, bo] = call.names.clone();
    let [a, b] = call.others;
    call.watched(&[a, b], &[]);
    let says = format!("{ada} and {bo} are watching.");
    let described = |call: &mut Call<'_>| {
        let tree = tree(call.o.cx);
        let mut lines = tree.with_role("Region").into_iter();
        let line = lines.find(|n| n.label.as_deref().is_some_and(|l| l.starts_with("Sharing")));
        line.expect("the line").description.clone()
    };
    assert_eq!(described(&mut call).as_deref(), Some(&*says));

    call.o.tab_to("About what you share");
    call.o.press("enter");
    let tree = tree(call.o.cx);
    let mut labels = tree.nodes.iter().filter_map(|n| n.label.as_deref());
    assert!(labels.any(|label| label.contains(&says)));
}

#[gpui::test]
fn nothing_is_said_of_a_share_of_someone_you_blocked(cx: &mut TestAppContext) {
    let mut call = call(cx, false);
    let [a, b] = call.others;
    call.watched(&[b], &[]);
    assert!(call.o.cx.debug_bounds("watched-by").is_some());
    call.o.shell(|s, _, cx| {
        s.client.pretend_blocked(a);
        cx.notify();
    });
    call.o.run_jobs();
    assert!(call.o.cx.debug_bounds("watched-by").is_none());
    assert!(call.o.cx.debug_bounds("your-name-shows").is_none());
}
