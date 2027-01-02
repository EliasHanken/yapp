//! Listening inside the shell: nothing plays until you press Listen, you read before that who
//! will see it, and it works from the tile, the side bar, the menus and the keys alike.

use gpui::{Modifiers, MouseButton, TestAppContext, px, size};
use yapp_client_core::ClientEvent;
use yapp_client_core::call::{CallState, ShareVolume, YourCamera};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::company::{OnlySoundDto, VoiceCompanyDto};
use yapp_protocol::http::VoiceStateDto;

use super::{LISTEN, STOP, YOUR_NAME_SHOWS};
use crate::a11y_tree::{A11yTree, tree};
use crate::call_controls::shell_tests::in_call;
use crate::only_sound::shell_tests::{player_on, sound_is};
use crate::palette::Command;
use crate::shell_fixture::{Opened, person};
use crate::stage::TileId;

struct Call<'a> {
    o: Opened<'a>,
    lounge: ChannelId,
    me: UserId,
    ada: UserId,
    bo: UserId,
}

/// You in "lounge" with Ada and Bo, where nobody shares anything yet.
fn call(cx: &mut TestAppContext) -> Call<'_> {
    let mut o = in_call(cx, YourCamera::Off);
    let people = [person("Ada"), person("Bo")];
    let [ada, bo] = [people[0].id, people[1].id];
    let client = o.shell(|s, _, _| s.client.clone());
    (o.rt.block_on(client.pretend_people(people.to_vec()))).expect("kept");
    let (lounge, me) = o.shell(|s, _, cx| {
        let lounge = s.channel.expect("the lounge");
        let you = s.client.voice_in(lounge)[0];
        let seat = |user_id| VoiceStateDto { user_id, ..you };
        let seats = vec![you, seat(ada), seat(bo)];
        s.client.pretend_call_state(CallState::Connected);
        s.client.pretend_server_says_who_watches(true);
        s.client.pretend_in_voice(lounge, seats);
        cx.notify();
        (lounge, s.client.user_id())
    });
    crate::motion::frames::a_second(o.cx);
    Call {
        o,
        lounge,
        me,
        ada,
        bo,
    }
}

impl Call<'_> {
    /// These share the sound of a program, each heard by those.
    fn share(&mut self, sounds: &[(UserId, &str, &[UserId])], silent: &[UserId]) {
        let sound = |(user_id, from, listeners): &(UserId, &str, &[UserId])| OnlySoundDto {
            user_id: *user_id,
            from: Some((*from).to_owned()),
            since: time::OffsetDateTime::UNIX_EPOCH,
            listeners: listeners.to_vec(),
            bot: false,
        };
        let now = VoiceCompanyDto {
            sounds: sounds.iter().map(sound).collect(),
            silent: silent.to_vec(),
            ..VoiceCompanyDto::none(self.lounge)
        };
        self.o.shell(|s, _, cx| {
            s.client.pretend_company(now);
            s.on_event(Some(ClientEvent::VoiceChanged), cx);
        });
        self.o.run_jobs();
    }

    /// Music, a bot without a seat, plays `from`; or something, from a server that doesn't say
    /// it's a bot.
    fn plays(&mut self, name: &str, from: Option<&str>, bot: bool) -> UserId {
        let music = yapp_protocol::http::UserDto {
            bot,
            ..person(name)
        };
        let id = music.id;
        let client = self.o.shell(|s, _, _| s.client.clone());
        (self.o.rt.block_on(client.pretend_people(vec![music]))).expect("kept");
        let sound = OnlySoundDto {
            user_id: id,
            from: from.map(str::to_owned),
            since: time::OffsetDateTime::UNIX_EPOCH,
            listeners: Vec::new(),
            bot,
        };
        let now = VoiceCompanyDto {
            sounds: vec![sound],
            ..VoiceCompanyDto::none(self.lounge)
        };
        self.o.shell(|s, _, cx| {
            s.client.pretend_company(now);
            s.on_event(Some(ClientEvent::VoiceChanged), cx);
        });
        self.o.run_jobs();
        id
    }

    /// These bots play, each a name and a username.
    fn bots_play<const N: usize>(&mut self, bots: [(&str, &str); N]) -> [UserId; N] {
        let bots = bots.map(|(name, username)| yapp_protocol::http::UserDto {
            bot: true,
            username: username.to_owned(),
            ..person(name)
        });
        let ids = bots.each_ref().map(|bot| bot.id);
        let client = self.o.shell(|s, _, _| s.client.clone());
        (self.o.rt.block_on(client.pretend_people(bots.to_vec()))).expect("kept");
        let sounds = ids.iter().map(|id| OnlySoundDto {
            user_id: *id,
            from: Some("Night Drive".to_owned()),
            since: time::OffsetDateTime::UNIX_EPOCH,
            listeners: Vec::new(),
            bot: true,
        });
        let now = VoiceCompanyDto {
            sounds: sounds.collect(),
            ..VoiceCompanyDto::none(self.lounge)
        };
        self.o.shell(|s, _, cx| {
            s.client.pretend_company(now);
            s.on_event(Some(ClientEvent::VoiceChanged), cx);
        });
        self.o.run_jobs();
        ids
    }

    /// The rows of the open menu that send a bot out, with what's under each.
    fn rows_out(&mut self) -> Vec<(String, Option<String>)> {
        let tree = self.tree();
        let rows = tree.nodes.iter().filter(|n| n.role.starts_with("MenuItem"));
        let rows = rows.filter_map(|n| Some((n.label.clone()?, n.description.clone())));
        rows.filter(|(label, _)| label.starts_with("Send "))
            .collect()
    }

    /// Something on the screen is described with these words.
    fn describes(&mut self, words: &str) -> bool {
        let tree = self.tree();
        let mut told = tree.nodes.iter().filter_map(|n| n.description.as_deref());
        told.any(|says| says.contains(words))
    }

    /// Whom you hear no longer shares it: the call forgets them, as its driver does.
    fn over(&mut self) {
        self.share(&[], &[]);
        self.o.shell(|s, _, cx| {
            s.client.stop_listening();
            s.on_event(Some(ClientEvent::ShareChanged), cx);
        });
        self.o.run_jobs();
    }

    fn heard(&mut self) -> Option<UserId> {
        self.o.run_jobs();
        self.o.shell(|s, _, _| s.client.listening_to())
    }

    fn tree(&mut self) -> A11yTree {
        self.o.cx.run_until_parked();
        tree(self.o.cx)
    }

    fn says(&mut self, words: &str) -> bool {
        let tree = self.tree();
        let mut labels = tree.nodes.iter().filter_map(|n| n.label.as_deref());
        labels.any(|label| label.contains(words))
    }

    fn rows(&mut self) -> Vec<String> {
        let tree = self.tree();
        let rows = tree.nodes.iter().filter(|n| n.role.starts_with("MenuItem"));
        rows.filter_map(|n| n.label.clone()).collect()
    }

    fn listen_keys(&mut self) {
        let key = match cfg!(target_os = "macos") {
            true => "cmd-shift-l",
            false => "ctrl-shift-l",
        };
        self.o.press(key);
    }

    fn click(&mut self, what: String, button: MouseButton) {
        let what: &'static str = what.leak();
        let at = self.o.cx.debug_bounds(what).expect(what).center();
        let none = Modifiers::none();
        self.o.cx.simulate_mouse_move(at, None, none);
        self.o.cx.simulate_mouse_down(at, button, none);
        self.o.cx.simulate_mouse_up(at, button, none);
        self.o.cx.run_until_parked();
    }

    fn drawn(&mut self, what: String) -> bool {
        self.o.cx.run_until_parked();
        self.o.cx.debug_bounds(what.leak()).is_some()
    }

    fn offered(&mut self, command: Command) -> bool {
        let here = self.o.shell(|s, _, cx| s.here(&[], cx));
        crate::palette::commands(command.label(), &here).contains(&command)
    }
}

#[gpui::test]
fn nothing_plays_until_you_press_listen_and_you_read_who_sees_it(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let (ada, bo) = (c.ada, c.bo);
    c.share(&[(ada, "Player", &[])], &[]);
    assert_eq!(c.heard(), None);
    assert!(c.tree().has("Status", "Ada shares the sound of Player"));
    let tree = c.tree();
    let listen: Vec<_> = (tree.nodes.iter())
        .filter(|n| n.label.as_deref() == Some("Listen to Ada's Player"))
        .collect();
    assert_eq!(listen.len(), 2, "on the tile and in the side bar");
    for button in listen {
        let says = button.description.as_deref();
        assert!(says.is_some_and(|says| says.contains(YOUR_NAME_SHOWS)));
    }

    // Tiles with room to say who sees it.
    c.o.cx.simulate_resize(size(px(1200.0), px(1500.0)));
    for place in ["line", "tile"] {
        c.click(format!("{place}-listen-{ada}"), MouseButton::Left);
        assert_eq!(c.heard(), Some(ada), "{place}");
        assert!(c.says("Stop listening to Ada's Player"));
        c.click(format!("{place}-listen-{ada}"), MouseButton::Left);
        assert_eq!(c.heard(), None, "{place}");
        assert!(!c.says("stopped sharing"), "you stopped it yourself");
    }

    // One at a time in your ears.
    c.share(&[(ada, "Player", &[]), (bo, "Films", &[])], &[]);
    c.click(format!("line-listen-{ada}"), MouseButton::Left);
    c.click(format!("line-listen-{bo}"), MouseButton::Left);
    assert_eq!(c.heard(), Some(bo));
}

#[gpui::test]
fn the_keys_listen_and_stop_and_with_several_you_choose(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let (me, ada, bo) = (c.me, c.ada, c.bo);
    c.listen_keys();
    assert!(c.says("Nobody else shares only a sound"));
    // Yours is nothing to listen to, and the keys never share or stop it.
    sound_is(&mut c.o, player_on());
    c.share(&[(me, "Player", &[])], &[]);
    c.listen_keys();
    assert_eq!(c.heard(), None);
    assert_eq!(c.o.shell(|s, _, _| s.client.only_sound()), player_on());

    c.share(&[(ada, "Player", &[])], &[]);
    c.listen_keys();
    assert_eq!(c.heard(), Some(ada));
    assert!(c.says(YOUR_NAME_SHOWS), "you read it all the same");
    c.listen_keys();
    assert_eq!(c.heard(), None);

    c.share(&[(ada, "Player", &[]), (bo, "Films", &[])], &[]);
    c.listen_keys();
    assert_eq!(c.rows(), ["Ada's Player", "Bo's Films"]);
    c.o.cx.simulate_keystrokes("end enter");
    assert_eq!(c.heard(), Some(bo));
    c.listen_keys();
    assert_eq!(c.rows(), ["Ada's Player", "Bo's Films", STOP]);
    c.o.cx.simulate_keystrokes("end enter");
    assert_eq!(c.heard(), None);

    // It closes with the last of them.
    c.listen_keys();
    assert!(c.tree().has("Menu", "Listen to"));
    c.share(&[], &[]);
    assert!(!c.tree().has("Menu", "Listen to"));
}

#[gpui::test]
fn the_search_offers_what_there_is_to_hear(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let ada = c.ada;
    assert!(!c.offered(Command::Listen) && !c.offered(Command::StopListening));
    c.share(&[(ada, "Player", &[])], &[]);
    assert!(c.offered(Command::Listen) && !c.offered(Command::StopListening));
    c.o.shell(|s, window, cx| s.run_command(Command::Listen, window, cx));
    assert_eq!(c.heard(), Some(ada));
    assert!(!c.offered(Command::Listen) && c.offered(Command::StopListening));
    c.o.shell(|s, window, cx| s.run_command(Command::StopListening, window, cx));
    assert_eq!(c.heard(), None);
}

#[gpui::test]
fn it_ends_with_the_sharing_and_says_so_and_the_next_is_a_new_press(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let ada = c.ada;
    c.share(&[(ada, "Player", &[])], &[]);
    c.click(format!("line-listen-{ada}"), MouseButton::Left);
    c.over();
    assert_eq!(c.heard(), None);
    assert!(c.says("Ada stopped sharing the sound of Player."));
    c.share(&[(ada, "Player", &[])], &[]);
    assert_eq!(c.heard(), None);

    // Leaving says enough.
    c.click(format!("line-listen-{ada}"), MouseButton::Left);
    c.o.shell(|s, _, _| s.toasts = Default::default());
    c.o.shell(|s, _, cx| {
        s.client.pretend_left_call();
        s.client.stop_listening();
        s.on_event(Some(ClientEvent::VoiceChanged), cx);
    });
    assert!(!c.says("stopped sharing"));
}

#[gpui::test]
fn everyone_reads_who_listens_on_the_tile_and_aloud(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let (me, ada, bo) = (c.me, c.ada, c.bo);
    c.share(&[(ada, "Player", &[bo])], &[]);
    assert!(c.says("Ada, sharing the sound of Player, Bo listens"));
    c.click(format!("line-listen-{ada}"), MouseButton::Left);
    c.share(&[(ada, "Player", &[bo, me])], &[]);
    assert!(c.says("sharing the sound of Player, you're listening, Bo listens"));
    c.click(format!("sharer-{ada}"), MouseButton::Right);
    assert!(c.says("You and Bo are listening."), "in their menu");
    c.o.press("escape");

    // Yours, and whose app can't say: they may hear it with your screen, unasked.
    sound_is(&mut c.o, player_on());
    c.share(&[(me, "Player", &[ada])], &[bo]);
    let tree = c.tree();
    let says =
        "At least Ada is listening. Bo's app is too old to say if they listen. They may hear it.";
    let told = tree
        .nodes
        .iter()
        .any(|n| n.description.as_deref() == Some(says));
    assert!(told, "on the sign");
}

#[gpui::test]
fn their_menu_has_listen_and_while_you_do_how_loud_it_is(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let ada = c.ada;
    c.share(&[(ada, "Player", &[])], &[]);
    c.o.tab_to("Listen to Ada's Player");
    c.o.press("shift-f10");
    let rows = c.rows();
    assert!(rows.iter().any(|row| row.starts_with(LISTEN)), "{rows:?}");
    assert!(!rows.iter().any(|row| row.contains("Quieter")), "{rows:?}");
    c.o.press("escape");
    c.click(format!("line-listen-{ada}"), MouseButton::Left);
    c.click(format!("tile-{ada}"), MouseButton::Right);
    let rows = c.rows();
    assert!(rows.iter().any(|row| row.starts_with(STOP)), "{rows:?}");
    assert!(rows.iter().any(|row| row.contains("Quieter")), "{rows:?}");
    let tree = c.tree();
    let mut sliders = tree.with_role("Slider").into_iter();
    assert!(sliders.any(|n| n.label.as_deref() == Some("Their share's sound")));
    c.o.press("escape");
    let volume = c.o.shell(|s, _, _| s.client.share_volume(ada));
    assert_eq!(volume, ShareVolume::default());
}

#[gpui::test]
fn your_own_tile_and_menu_stop_yours(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let me = c.me;
    let mut asked = c.o.shell(|s, _, _| s.client.pretend_share_sound());
    sound_is(&mut c.o, player_on());
    c.share(&[(me, "Player", &[])], &[]);
    c.click("tile-stop-sound".into(), MouseButton::Left);
    assert!(asked.only_sound_was_stopped());
    c.click(format!("tile-{me}"), MouseButton::Right);
    let rows = c.rows();
    assert!(
        rows.contains(&crate::only_sound::ANOTHER.to_owned()),
        "{rows:?}"
    );
    let stop = rows.iter().position(|row| row == crate::only_sound::STOP);
    assert!(stop.is_some(), "{rows:?}");
}

#[gpui::test]
fn someone_you_blocked_has_the_sign_and_no_listen(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let ada = c.ada;
    c.share(&[(ada, "Player", &[])], &[]);
    c.o.shell(|s, _, cx| {
        s.client.pretend_blocked(ada);
        cx.notify();
    });
    assert!(!c.says("Listen to"));
    assert!(!c.drawn(format!("sharer-{ada}")));
    assert!(c.drawn(format!("tile-sound-{ada}")));
    c.listen_keys();
    assert_eq!(c.heard(), None);
}

#[gpui::test]
fn once_you_block_whom_you_hear_nothing_more_is_said_of_them(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let ada = c.ada;
    c.share(&[(ada, "Player", &[])], &[]);
    c.click(format!("line-listen-{ada}"), MouseButton::Left);
    c.o.shell(|s, _, _| s.client.pretend_blocked(ada));
    c.over();
    assert!(!c.says("stopped sharing"));
}

/// They share it still, and you no longer hear it: the server said no, as after a block.
#[gpui::test]
fn what_you_cant_hear_any_more_isnt_said_to_have_stopped(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let ada = c.ada;
    let refused = |c: &mut Call<'_>| {
        c.o.shell(|s, _, cx| {
            s.client.stop_listening();
            s.on_event(Some(ClientEvent::ShareChanged), cx);
        });
    };
    c.share(&[(ada, "Player", &[])], &[]);
    c.click(format!("line-listen-{ada}"), MouseButton::Left);
    refused(&mut c);
    assert!(c.says("Ada's Player can't be listened to now."));
    assert!(!c.says("stopped sharing") && !c.says("block"));

    // Nor where it isn't known who shares what.
    c.o.shell(|s, _, _| s.toasts = Default::default());
    c.click(format!("line-listen-{ada}"), MouseButton::Left);
    c.o.shell(|s, _, _| {
        let elsewhere = VoiceCompanyDto::none(ChannelId::new());
        s.client.pretend_company(elsewhere);
    });
    refused(&mut c);
    assert!(c.says("Ada's Player can't be listened to now."));
    assert!(!c.says("stopped sharing"));
}

/// Over a face or a camera's picture: no more than a line, but on a big tile.
#[gpui::test]
fn what_says_it_on_a_tile_leaves_the_face_free(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let ada = c.ada;
    c.share(&[(ada, "Player", &[])], &[]);
    let mut seen = [false; 2];
    for high in [1500.0, 1200.0, 900.0, 800.0, 700.0, 640.0] {
        c.o.cx.simulate_resize(size(px(1100.0), px(high)));
        c.o.cx.run_until_parked();
        let mut at = |what: &str| c.o.cx.debug_bounds(format!("{what}-{ada}").leak());
        let Some(strip) = at("sound-of") else {
            continue;
        };
        let (tile, face) = (at("tile").expect("tile"), at("face").expect("face"));
        assert!(face.top() >= strip.bottom(), "{high}: {strip:?} {face:?}");
        let share = strip.size.height / tile.size.height;
        assert!(share < 0.26, "{high}: {share} of {tile:?}");
        let big = tile.size.height >= px(240.0);
        assert!(big || strip.size.height <= px(30.0), "{high}: {strip:?}");
        seen[usize::from(big)] = true;
    }
    assert_eq!(seen, [true; 2], "both kinds were drawn");
}

/// The keys may be on what holds every tile, as after a dialog closed.
#[gpui::test]
fn only_the_tile_that_has_the_keys_says_who_listens(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let (ada, bo) = (c.ada, c.bo);
    c.share(&[(ada, "Player", &[bo])], &[]);
    c.o.press("tab");
    c.o.keys_to_tile(TileId::Person(ada));
    assert!(c.drawn("words-by-keys".into()));
    c.o.keys_to_tile(TileId::Person(bo));
    assert!(!c.drawn("words-by-keys".into()), "on another");
    c.o.shell(|s, window, cx| window.focus(&s.focus.clone(), cx));
    assert!(!c.drawn("words-by-keys".into()), "around them all");
}

#[gpui::test]
fn what_you_hear_keeps_its_name_in_the_side_bar(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let ada = c.ada;
    c.share(&[(ada, "Player", &[])], &[]);
    c.click(format!("line-listen-{ada}"), MouseButton::Left);
    assert!(c.says("Stop listening to Ada's Player"));
    let button = c.o.cx.debug_bounds(format!("line-listen-{ada}").leak());
    let line = c.o.cx.debug_bounds(format!("sharer-{ada}").leak());
    let (button, line) = (button.expect("Stop"), line.expect("the line"));
    assert!(button.size.width < line.size.width * 0.3, "{button:?}");
}

#[gpui::test]
fn who_sees_it_has_the_whole_width_of_the_side_bar(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let (ada, bo) = (c.ada, c.bo);
    c.share(&[(ada, "Player", &[bo])], &[]);
    let mut at = |what: &str| {
        let bounds = c.o.cx.debug_bounds(format!("{what}-{ada}").leak());
        bounds.expect("drawn")
    };
    let (line, who, listen) = (at("sharer"), at("sharer-who"), at("line-listen"));
    assert_eq!(who.size.width, line.size.width - px(16.0));
    assert!(who.top() >= listen.bottom());
}

/// As with Watch.
#[gpui::test]
fn a_tile_without_room_to_say_who_sees_it_opens_the_menu_that_does(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let ada = c.ada;
    c.share(&[(ada, "Player", &[])], &[]);
    let line = |c: &mut Call<'_>| {
        let tile = c.o.cx.debug_bounds(format!("tile-{ada}").leak());
        tile.expect("their tile").size.height
    };
    let mut high = 900.0;
    while line(&mut c) >= px(240.0) {
        high -= 20.0;
        c.o.cx.simulate_resize(size(px(1000.0), px(high)));
        c.o.cx.run_until_parked();
    }
    assert!(line(&mut c) >= px(118.0), "still with its buttons");
    c.click(format!("tile-listen-{ada}"), MouseButton::Left);
    assert_eq!(c.heard(), None, "not yet");
    let rows = c.rows();
    let listen = rows.iter().position(|row| row.starts_with(LISTEN));
    assert!(listen.is_some(), "{rows:?}");
    c.o.press("escape");

    // While the keys are on the tile it's said beside it, however small that is.
    c.o.keys_to_tile(TileId::Person(ada));
    assert!(c.drawn("words-by-keys".into()));
}

/// Smaller tiles keep the sign, and their menu has Listen.
#[gpui::test]
fn a_small_tile_keeps_the_sign_and_the_line_fits_the_side_bar(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let (ada, bo) = (c.ada, c.bo);
    c.share(
        &[
            (ada, "A program with quite a long name", &[bo]),
            (bo, "Films", &[ada]),
        ],
        &[],
    );
    for wide in [1400.0, 900.0, 560.0] {
        c.o.cx.simulate_resize(size(px(wide), px(700.0)));
        c.o.cx.run_until_parked();
        assert!(c.drawn(format!("tile-sound-{ada}")), "{wide}");
        let Some(line) = c.o.cx.debug_bounds(format!("sharer-{ada}").leak()) else {
            continue;
        };
        let button = c.o.cx.debug_bounds(format!("line-listen-{ada}").leak());
        let button = button.expect("Listen");
        assert!(button.right() <= line.right() && button.left() >= line.left());
    }
    c.o.cx.simulate_resize(size(px(1200.0), px(1500.0)));
    c.o.keys_to_tile(TileId::Person(ada));
    c.o.cx.simulate_keystrokes("tab");
    c.o.press("enter");
    assert_eq!(c.heard(), Some(ada), "from the tile, the next stop");
}

/// Their box and the sidebar's, which they lie over, both have the line; the menu is the one's
/// that's in use.
#[gpui::test]
fn in_settings_how_loud_it_is_opens_one_menu(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let ada = c.ada;
    c.share(&[(ada, "Player", &[])], &[]);
    c.o.press("cmd-,");
    c.o.tab_to("Listen to Ada's Player");
    c.o.press("enter");
    assert_eq!(c.heard(), Some(ada));
    c.o.tab_to("How loud it is for you");
    c.o.press("enter");
    assert_eq!(c.tree().with_role("Menu").len(), 1);
    c.o.press("escape");
    assert!(c.rows().is_empty());
    assert!(c.o.shell(|s, _, _| s.settings_popup().is_some()));
}

#[gpui::test]
fn in_the_smallest_settings_the_pages_have_the_room(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let (ada, bo) = (c.ada, c.bo);
    c.share(&[(ada, "Player", &[]), (bo, "Music", &[])], &[]);
    let smallest = size(px(crate::NARROWEST_WINDOW), px(400.0));
    c.o.cx.simulate_resize(smallest);
    c.o.press("cmd-,");
    let list = c.o.cx.debug_bounds("settings-tabs").expect("the list");
    assert!(list.size.height > px(110.0), "{list:?}");
}

#[gpui::test]
fn a_bots_sound_is_marked_as_a_bots_wherever_its_named(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let music = c.plays("Music", Some("Night Drive"), true);
    assert!(c.drawn(format!("sharer-bot-{music}")), "the badge");
    let tree = c.tree();
    assert!(tree.has("Status", "The bot Music plays Night Drive"));
    assert!(tree.has("Group", "The bot Music plays Night Drive"));
    assert!(tree.has("Button", "Listen to Night Drive from the bot Music"));

    // The keys: what the toasts say.
    c.listen_keys();
    assert_eq!(c.heard(), Some(music));
    assert!(c.says("Listening to Night Drive from the bot Music. "));
    assert!(c.drawn(format!("sharer-bot-{music}")), "while you hear it");
    c.listen_keys();
    assert!(c.says("You stopped listening to Night Drive from the bot Music."));
    c.listen_keys();
    c.over();
    assert!(c.says("The bot Music stopped playing Night Drive."));
}

#[gpui::test]
fn in_the_list_a_bot_says_that_it_is_one(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let ada = c.ada;
    let sound = |user_id, from: &str, bot| OnlySoundDto {
        user_id,
        from: Some(from.to_owned()),
        since: time::OffsetDateTime::UNIX_EPOCH,
        listeners: Vec::new(),
        bot,
    };
    let music = c.plays("Music", None, true);
    let now = VoiceCompanyDto {
        sounds: vec![
            sound(ada, "Player", false),
            sound(music, "Night Drive", true),
        ],
        ..VoiceCompanyDto::none(c.lounge)
    };
    c.o.shell(|s, _, cx| {
        s.client.pretend_company(now);
        cx.notify();
    });
    c.listen_keys();
    let tree = c.tree();
    let rows = tree.nodes.iter().filter(|n| n.role.starts_with("MenuItem"));
    let rows: Vec<_> = (rows.map(|n| (n.label.as_deref(), n.description.as_deref()))).collect();
    let says = [
        (Some("Ada's Player"), None),
        (Some("Music's Night Drive"), Some("Bot")),
    ];
    assert_eq!(rows, says);
}

/// A person's name and program are their own words, and a server that doesn't know of bots says
/// nothing: neither makes a badge.
#[gpui::test]
fn only_the_server_makes_it_a_bots(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let posing = c.plays("The bot Music", Some("Bot"), false);
    assert!(c.drawn(format!("sharer-{posing}")));
    assert!(!c.drawn(format!("sharer-bot-{posing}")));
    assert!(
        c.tree()
            .has("Status", "The bot Music shares the sound of Bot")
    );
    // Nor does a bot's name hide it.
    let ada = c.plays("Ada", None, true);
    assert!(c.drawn(format!("sharer-bot-{ada}")));
    assert!(c.tree().has("Status", "The bot Ada plays something"));
}

#[gpui::test]
fn a_long_name_gives_way_to_the_badge(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let name = "The house band of the long corridor";
    let bot = c.plays(name, Some("A piece with quite a long name"), true);
    for wide in [1400.0, 900.0, 560.0] {
        c.o.cx.simulate_resize(size(px(wide), px(700.0)));
        for _ in ["to listen to", "heard"] {
            let mut at = |what: &str| c.o.cx.debug_bounds(format!("{what}-{bot}").leak());
            let Some(line) = at("sharer") else {
                continue;
            };
            let badge = at("sharer-bot").expect("the badge");
            let button = at("line-listen").expect("the button");
            assert!(badge.size.width > px(20.0), "{wide}: whole: {badge:?}");
            assert!(
                badge.right() <= button.left(),
                "{wide}: {badge:?} {button:?}"
            );
            assert!(button.right() <= line.right(), "{wide}: {button:?}");
            let plays = at("sharer-plays").expect("what it plays");
            assert!(plays.top() >= badge.bottom() && plays.right() <= line.right());
            assert!(
                plays.size.width > line.size.width * 0.8,
                "{wide}: {plays:?}"
            );
            let says = at("sharer-says").expect("its name");
            assert!(says.size.width > px(20.0), "{wide}: {says:?}");
            c.o.shell(|s, _, cx| s.hear_sound_of(bot, true, cx));
            c.o.cx.run_until_parked();
        }
        c.o.shell(|s, _, cx| s.stop_hearing(cx));
        c.o.cx.run_until_parked();
    }
}

/// You're a `role` where the call is, and it's known how high `bots` stand there.
fn as_role(c: &mut Call<'_>, role: yapp_domain::Role, bots: &[UserId]) {
    c.o.shell(|s, _, cx| {
        let home = s.workspaces[0].id;
        let me = yapp_domain::Standing::before_roles(role);
        s.workspaces[0].standing = me;
        s.client.pretend_hosting(home, me, false);
        let bots: Vec<_> = (bots.iter().map(|bot| (*bot, yapp_domain::Level::Member))).collect();
        s.member_roles.arrived_for_tests(home, &bots);
        cx.notify();
    });
}

const SEND_OUT: &str = "Send Music out of the call…";

#[gpui::test]
fn who_may_disconnect_people_sends_a_bot_out_by_keyboard_too(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let music = c.plays("Music", Some("Night Drive"), true);
    as_role(&mut c, yapp_domain::Role::Moderator, &[music]);
    c.o.tab_to("Listen to Night Drive from the bot Music");
    c.o.press("shift-f10");
    let rows = c.rows();
    assert!(rows.contains(&SEND_OUT.to_owned()), "{rows:?}");
    for row in ["Move to", "Mute for everyone", "Disconnect…"] {
        assert!(!rows.iter().any(|r| r == row), "{row} is for people");
    }
    let at = rows.iter().position(|row| row == SEND_OUT).expect("there");
    c.o.cx.simulate_keystrokes("home");
    for _ in 0..at {
        c.o.cx.simulate_keystrokes("down");
    }
    c.o.cx.simulate_keystrokes("enter");
    assert!(c.says("Send Music out of lounge?"));
    let tree = c.tree();
    let mut told = tree.nodes.iter().filter_map(|n| n.description.as_deref());
    assert!(told.any(|says| says.contains("can't come back to this room for 10 minutes")));
    c.o.press("enter");
    assert!(c.o.shell(|s, _, _| s.confirming.is_none()), "asked once");
    // Nobody answers this app: that's said.
    let mut refused = false;
    for _ in 0..50 {
        c.o.run_jobs();
        refused = c.says("Music wasn't sent out. ");
        if refused {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(refused);
}

#[gpui::test]
fn the_list_sends_a_bot_out_too_and_no_person(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let ada = c.ada;
    let music = c.plays("Music", None, true);
    as_role(&mut c, yapp_domain::Role::Moderator, &[music]);
    c.o.shell(|s, window, cx| s.open_sharers(window, cx));
    assert_eq!(c.rows(), ["Music's sound", SEND_OUT]);
    c.o.cx.simulate_keystrokes("end enter");
    assert!(c.says("Send Music out of lounge?"));
    assert_eq!(c.heard(), None);
    c.o.press("escape");

    c.share(&[(ada, "Player", &[])], &[]);
    c.o.shell(|s, window, cx| s.open_sharers(window, cx));
    assert_eq!(c.rows(), ["Ada's Player"]);
}

#[gpui::test]
fn who_may_not_disconnect_people_isnt_offered_it(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let music = c.plays("Music", None, true);
    as_role(&mut c, yapp_domain::Role::Member, &[music]);
    c.click(format!("sharer-{music}"), MouseButton::Right);
    let rows = c.rows();
    assert!(
        !rows.is_empty() && !rows.contains(&SEND_OUT.to_owned()),
        "{rows:?}"
    );
    c.o.press("escape");
    c.o.shell(|s, window, cx| s.open_sharers(window, cx));
    assert_eq!(c.rows(), ["Music's sound"]);
}

#[gpui::test]
fn a_bot_you_blocked_can_still_be_sent_out(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let [music] = c.bots_play([("Music", "music-bot")]);
    as_role(&mut c, yapp_domain::Role::Moderator, &[music]);
    c.o.shell(|s, _, cx| {
        s.client.pretend_blocked(music);
        cx.notify();
    });
    assert!(!c.drawn(format!("sharer-{music}")), "its sound is hidden");
    c.listen_keys();
    assert_eq!(c.rows(), [SEND_OUT], "nothing of it to listen to");
    assert!(!c.says(YOUR_NAME_SHOWS), "there's nothing to listen to");
    let told = Some("You blocked it".to_owned());
    assert_eq!(c.rows_out(), [(SEND_OUT.to_owned(), told)]);
    c.o.cx.simulate_keystrokes("end enter");
    assert!(c.says("Send Music out of lounge?"));
    assert_eq!(c.heard(), None);
    c.o.press("escape");

    // Beside one who shares, the keys open the list too: it's where the bot is.
    let ada = c.ada;
    let sound = |user_id, bot| OnlySoundDto {
        user_id,
        from: Some("Player".to_owned()),
        since: time::OffsetDateTime::UNIX_EPOCH,
        listeners: Vec::new(),
        bot,
    };
    let now = VoiceCompanyDto {
        sounds: vec![sound(ada, false), sound(music, true)],
        ..VoiceCompanyDto::none(c.lounge)
    };
    c.o.shell(|s, _, cx| {
        s.client.pretend_company(now);
        cx.notify();
    });
    c.listen_keys();
    assert_eq!(c.rows(), ["Ada's Player", SEND_OUT]);
    assert_eq!(c.heard(), None);
    c.o.press("escape");

    // Who may not send it out has nothing of it, and the keys listen as before.
    as_role(&mut c, yapp_domain::Role::Member, &[music]);
    c.listen_keys();
    assert!(c.rows().is_empty());
    assert_eq!(c.heard(), Some(ada));
}

#[gpui::test]
fn of_two_bots_with_one_name_the_username_says_which(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let bots = c.bots_play([
        ("Music", "music-one"),
        ("music", "music-two"),
        ("Radio", "radio"),
    ]);
    as_role(&mut c, yapp_domain::Role::Moderator, &bots);
    c.o.shell(|s, window, cx| s.open_sharers(window, cx));
    let row = |name: &str, under: Option<&str>| {
        let label = format!("Send {name} out of the call…");
        (label, under.map(str::to_owned))
    };
    let rows = [
        row("Music", Some("@music-one")),
        row("music", Some("@music-two")),
        row("Radio", None),
    ];
    assert_eq!(c.rows_out(), rows);
    assert!(c.describes("Bot · @music-one"), "to listen to, too");
    c.o.cx.simulate_keystrokes("end up enter");
    assert!(c.describes("@music-two stops playing for everyone"));
    c.o.press("escape");

    c.o.shell(|s, window, cx| s.open_sharers(window, cx));
    c.o.cx.simulate_keystrokes("end enter");
    assert!(
        c.describes("It stops playing for everyone"),
        "the only Radio"
    );
    c.o.press("escape");

    // Names that only differ where the row cuts them look the same there.
    let long = [
        ("The house band of the lounge", "band-one"),
        ("The house band of the studio", "band-two"),
    ];
    let bots = c.bots_play(long);
    as_role(&mut c, yapp_domain::Role::Moderator, &bots);
    c.o.shell(|s, window, cx| s.open_sharers(window, cx));
    let under: Vec<_> = c
        .rows_out()
        .into_iter()
        .filter_map(|(_, under)| under)
        .collect();
    assert_eq!(under, ["@band-one", "@band-two"]);
}

#[gpui::test]
fn a_right_lost_while_the_list_is_open_is_said(cx: &mut TestAppContext) {
    let mut c = call(cx);
    let [music] = c.bots_play([("Music", "music-bot")]);
    as_role(&mut c, yapp_domain::Role::Moderator, &[music]);
    c.o.shell(|s, window, cx| s.open_sharers(window, cx));
    c.o.cx.simulate_keystrokes("end");
    // The list is drawn as it was: nothing told it yet.
    c.o.shell(|s, _, _| {
        let me = yapp_domain::Standing::before_roles(yapp_domain::Role::Member);
        let home = s.workspaces[0].id;
        s.workspaces[0].standing = me;
        s.client.pretend_hosting(home, me, false);
    });
    c.o.cx.simulate_keystrokes("enter");
    assert!(c.says("You can't send Music out of the call any more"));
    assert!(c.o.shell(|s, _, _| s.confirming.is_none()));

    // It left by itself meanwhile: the list closes, and a press that was on its way says so.
    as_role(&mut c, yapp_domain::Role::Moderator, &[music]);
    c.o.shell(|s, window, cx| s.open_sharers(window, cx));
    assert_eq!(c.rows().last().map(String::as_str), Some(SEND_OUT));
    c.share(&[], &[]);
    assert!(c.rows().is_empty());
    c.o.shell(|s, window, cx| {
        let bot = s.person_in_call(music);
        s.chose_to_send_out(&bot, window, cx);
    });
    assert!(c.says("Music had already left lounge"));
}
