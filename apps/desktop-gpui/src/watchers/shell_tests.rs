//! Who watches a screen, in the shell: on your own share, on someone else's before and after
//! you open it, by pointer and by keys.

use gpui::{Modifiers, MouseButton, Pixels, Size, TestAppContext, point, px};
use yapp_client_core::ClientEvent;
use yapp_client_core::call::{PretendCall, ScreenShare, ShareTarget, YourCamera};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::company::{VoiceCompanyDto, WatchedShareDto};
use yapp_protocol::http::{UserDto, VoiceStateDto};
use yapp_protocol::share::{ShareDto, ShareKind};

use crate::a11y_tree::tree;
use crate::one_sign::shell_tests::{back, elsewhere};
use crate::share::shell_tests::{can_share, share_is};
use crate::shell_fixture::{Opened, person};
use crate::stage::TileId;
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
            sound: false,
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
    crate::motion::frames::a_second(o.cx);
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
                up_to: None,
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

    /// The first of the others shares with sound, or without.
    fn sounds(&mut self, on: bool) {
        let (lounge, ada) = (self.lounge, self.others[0]);
        self.o.shell(|s, _, cx| {
            let mut seats = s.client.voice_in(lounge);
            let hers = seats.iter_mut().find(|seat| seat.user_id == ada);
            let share = hers.and_then(|seat| seat.sharing.as_mut());
            share.expect("a share").sound = on;
            s.client.pretend_in_voice(lounge, seats);
            cx.notify();
        });
        self.o.run_jobs();
    }

    /// The server restarted, and both others have their seats again.
    fn restarted(&mut self, watchers: &[UserId]) {
        self.o.shell(|s, _, _| {
            let here = s.client.voice_here().expect("a call");
            let seats = s.client.voice_in(here);
            s.client.pretend_server_restarted(seats);
        });
        self.watched(watchers, &[]);
    }

    /// What the line that you share says to a screen reader after its name.
    fn line(&mut self) -> Option<String> {
        elsewhere(&mut self.o);
        let tree = tree(self.o.cx);
        back(&mut self.o);
        let mut lines = tree.with_role("Region").into_iter();
        let line = lines.find(|n| n.label.as_deref().is_some_and(|l| l.starts_with("Sharing")));
        line.expect("the line").description.clone()
    }

    /// Whether something is called just `words`, such as a line in a menu.
    fn says(&mut self, words: &str) -> bool {
        let tree = tree(self.o.cx);
        (tree.nodes.iter()).any(|n| n.label.as_deref() == Some(words))
    }

    /// Have more and more people come in until the share's tile is as small as `is` says.
    fn shrunk(&mut self, is: impl Fn(Size<Pixels>) -> bool) -> Size<Pixels> {
        let lounge = self.lounge;
        for _ in 0..60 {
            let tile = self.o.cx.debug_bounds("share-tile").expect("a tile").size;
            if is(tile) {
                return tile;
            }
            self.o.shell(|s, _, cx| {
                let mut seats = s.client.voice_in(lounge);
                seats.push(VoiceStateDto {
                    user_id: UserId::new(),
                    sharing: None,
                    ..seats[0]
                });
                s.client.pretend_in_voice(lounge, seats);
                cx.notify();
            });
        }
        panic!("it never gets that small");
    }

    /// The keys go to the tile `id`, and it's them you use.
    fn keys_on(&mut self, id: TileId) {
        self.o.keys_to_tile(id);
        self.o.press("f12");
        self.o.shell(|_, _, cx| cx.notify());
        self.o.cx.run_until_parked();
    }

    /// What a screen reader says of the control called `label` after its name.
    fn described(&mut self, label: &str) -> Option<String> {
        tree(self.o.cx).labelled(label).description.clone()
    }

    /// Whether `words`, and nothing else, come up while the pointer rests on `what`.
    fn hovered(&mut self, what: &'static str, words: &str) -> bool {
        let at = self.o.cx.debug_bounds(what).expect("drawn").center();
        for x in [1.0, 0.0] {
            let to = at + point(px(x), px(0.0));
            self.o.cx.simulate_mouse_move(to, None, Modifiers::none());
            self.o.cx.run_until_parked();
        }
        let rests = std::time::Duration::from_millis(600);
        self.o.cx.executor().advance_clock(rests);
        self.o.cx.run_until_parked();
        let hint: &'static str = format!("tooltip: {words}").leak();
        self.o.cx.debug_bounds(hint).is_some()
    }

    /// Whether you have the first of the others' share open.
    fn watching(&mut self) -> bool {
        let a = self.others[0];
        self.o
            .shell(|s, _, _| s.client.watched_shares().contains(&a.into()))
    }

    /// The names in the call, of people with these (username, display name).
    fn called(&mut self, names: [(&str, &str); 2]) {
        let mut people = Vec::new();
        for (id, (username, display_name)) in self.others.into_iter().zip(names) {
            people.push(UserDto {
                id,
                username: username.to_owned(),
                display_name: display_name.to_owned(),
                ..person("")
            });
        }
        let known = self.o.shell(|s, _, _| s.client.clone());
        self.o
            .rt
            .block_on(known.pretend_people(people))
            .expect("kept");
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
    let by_name = format!("{ada} is watching.");
    assert!(
        call.hovered("watched-by", &by_name),
        "and by name under the pointer"
    );
    call.watched(&[a, b], &[]);
    assert_eq!(
        described(&mut call),
        format!("{ada} and {bo} are watching.")
    );

    // One app can't say.
    call.watched(&[a], &[b]);
    assert_eq!(
        described(&mut call),
        format!("At least {ada} is watching. {bo}'s app is too old to say if they watch.")
    );
}

#[gpui::test]
fn you_read_that_your_name_shows_before_you_watch(cx: &mut TestAppContext) {
    let mut call = call(cx, false);
    let [ada, bo] = call.names.clone();
    let [a, b] = call.others;
    call.watched(&[b], &[]);
    let watch = format!("{ada}'s screen, watch");
    let says = format!("Everyone in the call sees that you watch. {bo} is watching.");
    assert_eq!(call.described(&watch).expect("said"), says);
    assert!(call.o.cx.debug_bounds("your-name-shows").is_some(), "seen");
    assert!(call.hovered("share-tile", &says), "and under the pointer");
    // Too small for its buttons, as with a few more in the call.
    let small = call.shrunk(|tile| tile.width < px(205.0));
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
    let names = call.o.shell(|s, _, _| s.share_watched_by(a.into()));
    assert_eq!(names, Some(Watchers::named(vec!["You".to_owned(), bo])));
    call.watched(&[me], &[]);
    let described = call.described(&enlarge).expect("said");
    assert_eq!(described, "You are watching.");
}

#[gpui::test]
fn you_see_and_read_that_a_share_has_sound_before_you_watch(cx: &mut TestAppContext) {
    let mut call = call(cx, false);
    let (ada, [a, _]) = (call.names[0].clone(), call.others);
    let watch = format!("{ada}'s screen, watch");
    let shows = "Everyone in the call sees that you watch.";
    let signed = |call: &mut Call<'_>| call.o.cx.debug_bounds("with-sound").is_some();
    assert!(!signed(&mut call), "nobody said that it has any");

    call.sounds(true);
    assert!(signed(&mut call));
    let says = format!("With sound. {shows} Nobody's watching yet.");
    assert_eq!(call.described(&watch).expect("said"), says);
    assert!(call.hovered("with-sound", "With sound"));

    // Opened, it says so still: you may have turned it down.
    call.o.shell(|s, _, _| s.client.watch_share(a));
    call.o.run_jobs();
    assert!(signed(&mut call));
    call.sounds(false);
    assert!(!signed(&mut call));
}

#[gpui::test]
fn the_smallest_tile_says_in_its_menu_that_it_has_sound(cx: &mut TestAppContext) {
    let mut call = too_small(cx);
    call.sounds(true);
    let open = format!("{}'s screen, open its menu", call.names[0]);
    let says = call.described(&open).expect("said");
    assert!(says.starts_with("With sound. "), "{says}");
}

#[gpui::test]
fn nothing_is_said_of_the_sound_of_someone_you_blocked(cx: &mut TestAppContext) {
    let mut call = call(cx, false);
    call.sounds(true);
    let a = call.others[0];
    call.o.shell(|s, _, cx| {
        s.client.pretend_blocked(a);
        cx.notify();
    });
    call.o.run_jobs();
    assert!(call.o.cx.debug_bounds("with-sound").is_none());
}

#[gpui::test]
fn the_names_are_written_while_the_keys_are_on_the_tile(cx: &mut TestAppContext) {
    let mut call = call(cx, true);
    let a = call.others[0];
    call.watched(&[a], &[]);
    let written = |call: &mut Call<'_>| call.o.cx.debug_bounds("words-by-keys").is_some();
    assert!(!written(&mut call));
    let me = call.me;
    call.keys_on(TileId::Share(me.into()));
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
    assert_eq!(call.o.shell(|s, _, _| s.share_watched_by(a.into())), None);
}

#[gpui::test]
fn the_line_that_you_share_says_who_watches_and_so_does_its_menu(cx: &mut TestAppContext) {
    let mut call = call(cx, true);
    let [ada, bo] = call.names.clone();
    let [a, b] = call.others;
    call.watched(&[a, b], &[]);
    let says = format!("{ada} and {bo} are watching.");
    assert_eq!(call.line().as_deref(), Some(&*says));

    elsewhere(&mut call.o);
    call.o.tab_to("More about what you share");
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

/// Nobody named isn't nobody watching: someone's app can't say, and the line says so first.
#[gpui::test]
fn the_line_that_you_share_names_the_apps_that_cant_say(cx: &mut TestAppContext) {
    let mut call = call(cx, true);
    let [ada, bo] = call.names.clone();
    let [a, b] = call.others;
    call.watched(&[], &[b]);
    let unknown = format!("Not known for all: {bo}'s app is too old to say if they watch.");
    assert_eq!(call.line(), Some(unknown.clone()));
    elsewhere(&mut call.o);
    call.o.tab_to("More about what you share");
    call.o.press("enter");
    assert!(call.says(&unknown), "and its menu");
    call.watched(&[a], &[b]);
    assert_eq!(
        call.line(),
        Some(format!(
            "At least {ada} is watching. {bo}'s app is too old to say if they watch."
        ))
    );
}

/// The server restarted, and someone who watched all through it may not be back yet.
#[gpui::test]
fn just_after_a_restart_nobody_is_ruled_out(cx: &mut TestAppContext) {
    let mut call = call(cx, true);
    let ada = call.names[0].clone();
    let a = call.others[0];
    assert_eq!(call.line().as_deref(), Some("Nobody's watching yet."));
    call.restarted(&[]);
    let unknown = "Not known yet who's watching.";
    assert_eq!(call.line().as_deref(), Some(unknown));
    let tile = call.described("Your screen, enlarge");
    assert_eq!(tile.as_deref(), Some(unknown));
    call.restarted(&[a]);
    assert_eq!(
        call.line(),
        Some(format!(
            "At least {ada} is watching. Not known yet who else is."
        ))
    );
}

/// Whoever shares doesn't watch their own, so that their app is old leaves nothing open.
#[gpui::test]
fn whoever_shares_isnt_among_those_who_may_watch_it(cx: &mut TestAppContext) {
    let mut call = call(cx, false);
    let bo = call.names[1].clone();
    let [a, b] = call.others;
    call.watched(&[b], &[a]);
    let names = call.o.shell(|s, _, _| s.share_watched_by(a.into()));
    assert_eq!(names, Some(Watchers::named(vec![bo])));
}

#[gpui::test]
fn someone_you_blocked_is_named_when_they_watch_yours(cx: &mut TestAppContext) {
    let mut call = call(cx, true);
    let ada = call.names[0].clone();
    let a = call.others[0];
    call.o.shell(|s, _, cx| {
        s.client.pretend_blocked(a);
        cx.notify();
    });
    call.watched(&[a], &[]);
    let says = format!("{ada} is watching.");
    assert_eq!(call.line(), Some(says.clone()));
    assert_eq!(call.described("Your screen, enlarge"), Some(says));
}

#[gpui::test]
fn a_large_share_says_who_watches(cx: &mut TestAppContext) {
    let mut call = call(cx, false);
    let [ada, bo] = call.names.clone();
    let ([a, b], me) = (call.others, call.me);
    call.o.shell(|s, _, cx| {
        s.client.watch_share(a);
        s.enlarge_share(Some(a.into()), cx);
    });
    call.watched(&[me, b], &[]);
    let says = format!("You and {bo} are watching.");
    let name = format!("{ada}'s screen");
    let seen = tree(call.o.cx);
    let mut large = seen.with_role("Region").into_iter();
    let large = large.find(|n| n.label.as_deref() == Some(&*name));
    assert_eq!(large.expect("it's large").description, Some(says.clone()));
    let label = call.o.cx.debug_bounds("large-name").expect("its name");
    let names = call.o.cx.debug_bounds("watched-by").expect("who watches");
    assert!(label.contains(&names.center()), "beside its name");

    // By keyboard they are in its menu, which has room for all.
    call.o.tab_to("Back to the call");
    call.o.cx.simulate_keystrokes("shift-f10");
    call.o.cx.run_until_parked();
    assert!(call.says(&says));
}

#[gpui::test]
fn a_tiles_menu_says_who_watches(cx: &mut TestAppContext) {
    let mut call = call(cx, false);
    let bo = call.names[1].clone();
    let ([a, b], me) = (call.others, call.me);
    call.watched(&[b], &[]);
    // Before you watch, that your name will show, however small the tile is.
    call.keys_on(TileId::Share(a.into()));
    call.o.cx.simulate_keystrokes("shift-f10");
    call.o.cx.run_until_parked();
    let before = format!("Everyone in the call sees that you watch. {bo} is watching.");
    assert!(call.says(&before));
    call.o.press("escape");
    assert!(!call.says(&before));

    call.o.shell(|s, _, _| s.client.watch_share(a));
    call.watched(&[me, b], &[]);
    call.o.cx.simulate_keystrokes("shift-f10");
    call.o.cx.run_until_parked();
    assert!(call.says(&format!("You and {bo} are watching.")));
}

/// A tile with no room to say that your name will show doesn't open the share unread: a press
/// opens its menu, which says so and has Watch.
#[gpui::test]
fn a_press_on_a_tile_too_small_to_say_it_opens_the_menu_that_does(cx: &mut TestAppContext) {
    let mut call = call(cx, false);
    let ada = call.names[0].clone();
    let note = "Everyone in the call sees that you watch. Nobody's watching yet.";
    call.shrunk(|tile| tile.width < px(160.0) || tile.height < px(84.0));
    assert!(call.o.cx.debug_bounds("your-name-shows").is_none());
    let pressed = |call: &mut Call<'_>| {
        let at = call.o.cx.debug_bounds("share-tile").expect("a tile");
        call.o.cx.simulate_click(at.center(), Modifiers::none());
        call.o.cx.run_until_parked();
    };
    pressed(&mut call);
    assert!(!call.watching() && call.says(note));
    // Pressed again it goes, as any menu.
    pressed(&mut call);
    assert!(!call.watching() && !call.says(note));

    // By keyboard too, and a screen reader says what a press does.
    assert!(call.says(&format!("{ada}'s screen, open its menu")));
    let a = call.others[0];
    call.keys_on(TileId::Share(a.into()));
    call.o.press("enter");
    assert!(!call.watching() && call.says(note));
    call.o.press("down");
    call.o.press("enter");
    assert!(call.watching(), "Watch comes first in it");
}

/// Where it's written on the tile, or nobody will see it, one press is enough.
#[gpui::test]
fn a_press_opens_a_share_where_theres_nothing_more_to_say(cx: &mut TestAppContext) {
    let mut call = call(cx, false);
    let a = call.others[0];
    let press = |call: &mut Call<'_>| {
        let at = call.o.cx.debug_bounds("share-tile").expect("a tile");
        call.o.cx.simulate_click(at.center(), Modifiers::none());
        call.o.cx.run_until_parked();
    };
    assert!(call.o.cx.debug_bounds("your-name-shows").is_some());
    press(&mut call);
    assert!(call.watching());

    call.o.shell(|s, _, cx| {
        s.client.unwatch_share(a);
        s.client.pretend_server_says_who_watches(false);
        cx.notify();
    });
    call.shrunk(|tile| tile.width < px(90.0));
    press(&mut call);
    assert!(call.watching(), "a server from before this");
}

/// A name that is one of the words said here would make a false sentence of it.
#[gpui::test]
fn someone_called_nobody_or_you_goes_by_their_username(cx: &mut TestAppContext) {
    let mut call = call(cx, true);
    let [a, b] = call.others;
    call.called([("ada", "Nobody"), ("bo", " YOU ")]);
    call.watched(&[a], &[]);
    assert_eq!(call.line().as_deref(), Some("@ada is watching."));
    call.watched(&[b], &[a]);
    assert_eq!(
        call.line().as_deref(),
        Some("At least @bo is watching. @ada's app is too old to say if they watch.")
    );
    // Whatever else is said here in place of a name.
    for word in [
        "No one",
        "no-one",
        "Everyone",
        "Someone",
        "Not known yet",
        "Nobody's watching",
        "Nobody's listening",
        // What's drawn as nothing doesn't tell them apart.
        "Nobody\u{3164}",
        "\u{FFA0}No\u{115F}body",
    ] {
        call.called([("ada", word), ("bo", "Bo")]);
        call.watched(&[a], &[]);
        assert_eq!(call.line().as_deref(), Some("@ada is watching."), "{word}");
    }
    // Theirs may be one of the words as well.
    call.called([("nobody", "nobody"), ("you", "")]);
    call.watched(&[a, b], &[]);
    assert_eq!(
        call.line().as_deref(),
        Some("@nobody and @you are watching.")
    );
    call.called([("ada", "Nobody Special"), ("bo", "Youna")]);
    call.watched(&[a, b], &[]);
    assert_eq!(
        call.line().as_deref(),
        Some("Nobody Special and Youna are watching.")
    );
}

/// `Call` with the first of the others' share closed, in a tile with no room to say that your
/// name will show, and the others' names.
fn too_small(cx: &mut TestAppContext) -> Call<'_> {
    let mut call = call(cx, false);
    call.watched(&[], &[]);
    call.shrunk(|tile| tile.width < px(160.0) || tile.height < px(84.0));
    call
}

const NOTE: &str = "Everyone in the call sees that you watch. Nobody's watching yet.";

#[gpui::test]
fn a_press_that_slips_on_a_small_tile_opens_no_share_either(cx: &mut TestAppContext) {
    let mut call = too_small(cx);
    let at = call.o.cx.debug_bounds("share-tile").expect("a tile");
    let at = at.center();
    let slipped = at + point(px(4.0), px(0.0));
    let (left, none) = (MouseButton::Left, Modifiers::none());
    call.o.cx.simulate_mouse_down(at, left, none);
    call.o.cx.simulate_mouse_move(slipped, left, none);
    call.o.cx.simulate_mouse_up(slipped, left, none);
    call.o.cx.run_until_parked();
    assert!(!call.watching() && call.says(NOTE));
}

/// H opens a share as a press does. One you stopped watching a moment ago it only brings back;
/// the next one is another.
#[gpui::test]
fn h_opens_what_you_havent_watched_no_faster_than_a_press(cx: &mut TestAppContext) {
    let mut call = too_small(cx);
    let a = call.others[0];
    call.keys_on(TileId::Share(a.into()));
    call.o.press("h");
    assert!(!call.watching() && call.says(NOTE));
    call.o.press("down");
    call.o.press("enter");
    assert!(call.watching());

    call.keys_on(TileId::Share(a.into()));
    call.o.press("h");
    assert!(!call.watching());
    call.o.press("h");
    assert!(call.watching(), "back as it was");
    call.o.press("h");
    assert!(!call.watching());

    let lounge = call.lounge;
    call.o.shell(|s, _, cx| {
        let mut seats = s.client.voice_in(lounge);
        for seat in seats.iter_mut().filter(|seat| seat.user_id == a) {
            let share = seat.sharing.as_mut().expect("on");
            share.since += time::Duration::MINUTE;
        }
        s.client.pretend_in_voice(lounge, seats);
        cx.notify();
    });
    call.watched(&[], &[]);
    call.o.press("h");
    assert!(!call.watching() && call.says(NOTE));
}

/// Along something large the tiles are small, and what's large stays so.
#[gpui::test]
fn along_something_large_a_press_asks_too(cx: &mut TestAppContext) {
    let mut call = call(cx, false);
    let [a, b] = call.others;
    let (lounge, me) = (call.lounge, call.me);
    call.o.shell(|s, _, cx| {
        let mut seats = s.client.voice_in(lounge);
        let theirs = seats.iter().find(|seat| seat.user_id == a);
        let share = theirs.expect("there").sharing;
        for seat in seats.iter_mut().filter(|seat| seat.user_id == b) {
            seat.sharing = share;
        }
        s.client.pretend_in_voice(lounge, seats);
        s.client.watch_share(b);
        s.enlarge_share(Some(b.into()), cx);
    });
    let now = VoiceCompanyDto {
        shares: vec![WatchedShareDto {
            user_id: b,
            watchers: vec![me, a],
            up_to: None,
        }],
        ..VoiceCompanyDto::none(lounge)
    };
    call.o.shell(|s, _, cx| {
        s.client.pretend_company(now);
        cx.notify();
    });
    call.o.run_jobs();
    let large = |call: &mut Call<'_>| call.o.shell(|s, _, _| s.large_tile());
    assert_eq!(large(&mut call), Some(TileId::Share(b.into())));
    let small = call.shrunk(|tile| tile.width < px(160.0));
    let strip = call.o.cx.debug_bounds("large-strip").expect("a strip");
    let tile = call.o.cx.debug_bounds("share-tile").expect("a tile");
    assert!(strip.contains(&tile.center()), "{small:?}");
    let ada = call.names[0].clone();

    // The large one says who watches it, and the small one, by keys, what a press means.
    let by_large = format!("You and {ada} are watching.");
    assert!(call.hovered("watched-by", &by_large));
    call.keys_on(TileId::Share(a.into()));
    let words = call.o.cx.debug_bounds("words-by-keys").expect("written");
    let window = call.o.cx.update(|window, _| window.viewport_size());
    assert!(words.top() >= px(0.0) && words.left() >= px(0.0));
    assert!(words.right() <= window.width && words.bottom() <= window.height);
    assert!(words.size.height <= px(50.0), "a column: {words:?}");

    let at = tile.center();
    call.o.cx.simulate_click(at, Modifiers::none());
    call.o.cx.run_until_parked();
    assert!(!call.watching() && call.says(NOTE));
    assert_eq!(large(&mut call), Some(TileId::Share(b.into())), "it stays");
    call.o.press("escape");
    assert!(!call.says(NOTE));
    assert_eq!(
        large(&mut call),
        Some(TileId::Share(b.into())),
        "only the menu goes"
    );

    call.keys_on(TileId::Share(a.into()));
    call.o.press("enter");
    call.o.press("down");
    call.o.press("enter");
    assert!(call.watching());
    assert_eq!(large(&mut call), Some(TileId::Share(b.into())));
}

/// The call is one stop for Tab, and the arrows go from tile to tile: the words are those of
/// the tile that has the keys.
#[gpui::test]
fn the_words_go_with_the_keys_from_tile_to_tile(cx: &mut TestAppContext) {
    let mut call = call(cx, false);
    let a = call.others[0];
    let written = |call: &mut Call<'_>| {
        call.o.cx.run_until_parked();
        call.o.cx.debug_bounds("words-by-keys").is_some()
    };
    let seen = |call: &mut Call<'_>| {
        call.o.shell(|s, window, cx| {
            let keys = window.focused(cx)?;
            s.stage_look.tile_with(&keys)
        })
    };
    call.keys_on(TileId::Share(a.into()));
    assert!(written(&mut call));
    let me = call.me;
    call.o.press("home");
    assert_eq!(seen(&mut call), Some(TileId::Person(me)), "the first");
    assert!(!written(&mut call), "there's nothing to say of it");
    let mut there = false;
    for key in ["right", "right", "down", "left", "left"] {
        if !there {
            call.o.press(key);
            there = seen(&mut call) == Some(TileId::Share(a.into()));
        }
    }
    assert!(there && written(&mut call));
}

/// Bigger, it may have the room to say it; and the menu that says it moves the tile too.
#[gpui::test]
fn a_tile_made_bigger_says_it_itself_and_one_press_is_enough(cx: &mut TestAppContext) {
    let mut call = too_small(cx);
    let a = call.others[0];
    call.keys_on(TileId::Share(a.into()));
    call.o.press("enter");
    assert!(call.says(NOTE) && call.says("Bigger") && call.says("Move the tile"));
    call.o.press("escape");
    call.o.press("+");
    call.o.cx.run_until_parked();
    let tile = call.o.cx.debug_bounds("share-tile").expect("a tile").size;
    assert!(
        tile.width >= px(160.0) && tile.height >= px(84.0),
        "{tile:?}"
    );
    assert!(call.o.cx.debug_bounds("your-name-shows").is_some());
    call.o.press("enter");
    assert!(call.watching());
}

/// Whole, and however small the tile is: before you open it that's where it says that your
/// name will show.
#[gpui::test]
fn the_words_by_keys_are_whole_on_the_smallest_tile_too(cx: &mut TestAppContext) {
    let mut call = call(cx, false);
    let [a, b] = call.others;
    call.watched(&[b], &[]);
    call.keys_on(TileId::Share(a.into()));
    let label = |tile: Size<Pixels>| tile.width < px(130.0) && tile.width >= px(96.0);
    let sign = |tile: Size<Pixels>| tile.width < px(90.0);
    let sizes: [&dyn Fn(Size<Pixels>) -> bool; 3] = [&|_| true, &label, &sign];
    for is in sizes {
        let tile = call.shrunk(is);
        call.o.cx.simulate_keystrokes("shift");
        call.o.cx.run_until_parked();
        let words = call.o.cx.debug_bounds("words-by-keys");
        let words = words.unwrap_or_else(|| panic!("nothing on {tile:?}"));
        let window = call.o.cx.update(|window, _| window.viewport_size());
        assert!(
            words.left() >= px(0.0) && words.top() >= px(0.0),
            "{words:?}"
        );
        assert!(words.right() <= window.width && words.bottom() <= window.height);
        assert!(
            words.size.height <= px(50.0),
            "{tile:?}: a column, {words:?}"
        );
    }
    // Pressed or pointed at, the picture is free again.
    call.o
        .cx
        .simulate_mouse_move(point(px(1.0), px(1.0)), None, Modifiers::none());
    call.o.cx.run_until_parked();
    assert!(call.o.cx.debug_bounds("words-by-keys").is_none());
}

/// Once, and not after the share is closed.
#[gpui::test]
fn a_share_made_smaller_for_the_connection_says_so_until_closed(cx: &mut TestAppContext) {
    let mut call = call(cx, false);
    let ada = call.others[0];
    call.o.shell(|s, _, _| s.client.watch_share(ada));
    let smaller = ClientEvent::ShareMadeSmaller { share: ada.into() };
    (call.o).shell(|s, _, cx| s.on_event(Some(smaller.clone()), cx));
    call.o.run_jobs();
    let says = |call: &mut Call<'_>| {
        let tree = tree(call.o.cx);
        let mut labels = tree.nodes.iter().filter_map(|n| n.label.as_deref());
        labels.any(|label| label.contains("screen is less sharp now"))
    };
    assert!(says(&mut call));
    call.o.shell(|s, _, cx| {
        s.client.unwatch_share(ada);
        cx.notify();
    });
    call.o.run_jobs();
    assert!(!says(&mut call));
    // Opened again, it starts afresh, and isn't small until it's said anew.
    call.o.shell(|s, _, cx| {
        s.client.watch_share(ada);
        cx.notify();
    });
    call.o.run_jobs();
    assert!(!says(&mut call), "of the time before");
    (call.o).shell(|s, _, cx| s.on_event(Some(smaller), cx));
    call.o.run_jobs();
    assert!(says(&mut call));
}

/// Whoever shares sends no more than somebody can use, so a small tile says nothing, and the
/// share in the whole window says how much of it is.
#[gpui::test]
fn a_share_shown_large_says_that_more_of_it_can_be_used(cx: &mut TestAppContext) {
    let mut call = call(cx, false);
    let ada = call.others[0];
    call.o.shell(|s, _, _| s.client.watch_share(ada));
    call.o.cx.simulate_resize(gpui::size(px(1100.), px(640.)));
    call.o.run_jobs();
    let used = |call: &mut Call<'_>| call.o.shell(|s, _, _| s.client.their_share_up_to(ada));
    assert_eq!(used(&mut call), None, "on its tile");

    call.o
        .shell(|s, _, cx| s.enlarge_share(Some(ada.into()), cx));
    call.o.run_jobs();
    assert_eq!(used(&mut call), Some(1440), "1280 lines of a Retina screen");
    call.o
        .cx
        .simulate_visibility_change(gpui::WindowVisibility::Hidden);
    call.o.run_jobs();
    assert_eq!(used(&mut call), None, "nobody sees it");
}
