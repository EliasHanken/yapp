//! Who plays what, in the shell: the row over the chat, its list, and the signs elsewhere.
//! Nobody plays: the seats and how it goes with a game are pretended.

use gpui::{TestAppContext, px, size};
use time::OffsetDateTime;
use yapp_client_core::{GamePlace, NotShown};
use yapp_domain::{ChannelMedium, ChannelUse, GameScore, Presence, Role};
use yapp_protocol::game_seats::{GameSeatDto, SeatGameDto};
use yapp_protocol::games::GameKind;
use yapp_protocol::http::UserDto;

use super::shell_tests::game;
use super::*;
use crate::a11y_tree::tree;
use crate::shell_fixture::{Opened, message, not_for_you, open, person, workspace};

/// Studio's #games with Ada, Bo and Mira around, and Lantern and 2048 to play.
struct Evening<'a> {
    app: Opened<'a>,
    games: ChannelId,
    lantern: GameDto,
    twenty: GameDto,
    ada: UserDto,
    bo: UserDto,
    mira: UserDto,
}

fn evening(cx: &mut TestAppContext) -> Evening<'_> {
    cx.update(pretend_window);
    evening_without_a_window(cx)
}

fn evening_without_a_window(cx: &mut TestAppContext) -> Evening<'_> {
    let mut studio = workspace("Studio", Role::Owner, &["games", "general", "Lounge"]);
    studio.channels[2].medium = ChannelMedium::Voice;
    let channel = studio.channels[0].id;
    let [ada, bo, mira] = ["Ada", "Bo", "Mira"].map(person);
    let said = [&ada, &bo, &mira].into_iter().zip(1..);
    let said = said
        .map(|(who, n)| message(channel, n, who, "hi"))
        .collect();
    let mut app = open(cx, vec![studio], said);
    let (lantern, twenty) = (game("Lantern"), game("2048"));
    let games = vec![lantern.clone(), twenty.clone()];
    app.shell(move |s, _, cx| {
        s.client.pretend_games(games);
        s.client.pretend_game_seats(vec![]);
        s.select_channel(channel, cx);
    });
    Evening {
        app,
        games: channel,
        lantern,
        twenty,
        ada,
        bo,
        mira,
    }
}

impl Evening<'_> {
    fn seat(&self, who: &UserDto, game: &GameDto, second: i64) -> GameSeatDto {
        GameSeatDto {
            user_id: who.id,
            channel_id: self.games,
            game: SeatGameDto {
                id: game.id,
                name: game.name.clone(),
                kind: game.kind,
                places: None,
            },
            since: OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(second),
            table: None,
            score: None,
        }
    }

    fn sits(&mut self, seat: GameSeatDto) {
        self.app
            .shell(move |s, _, _| s.client.pretend_game_joined(seat));
    }

    /// Lantern is yours in #games, and it goes so with it.
    fn yours(&mut self, now: GameNow) {
        let (game, channel) = (self.lantern.id, self.games);
        self.app.shell(move |s, _, _| {
            s.client.pretend_game_now(game, now);
            s.client
                .pretend_shown_game(Some(GamePlace { game, channel }));
        });
    }

    /// The row as it's read out, and its buttons.
    fn row(&mut self) -> Option<(String, Vec<String>)> {
        let tree = tree(self.app.cx);
        self.app.cx.debug_bounds("game-row")?;
        let groups = tree.with_role("Group");
        let row = groups.into_iter().find(|n| {
            let label = n.label.as_deref().unwrap_or_default();
            label.contains("Lantern") || label.contains("games here")
        })?;
        let buttons = (row.children.iter())
            .filter_map(|key| tree.nodes.iter().find(|n| n.key == *key))
            .filter(|n| n.role == "Button");
        let buttons = buttons.filter_map(|n| n.label.clone()).collect();
        Some((row.label.clone()?, buttons))
    }

    fn reads(&mut self, words: &str, buttons: &[&str]) {
        let buttons = buttons.iter().map(|b| (*b).to_owned()).collect();
        assert_eq!(self.row(), Some((words.to_owned(), buttons)));
    }
}

#[gpui::test]
fn the_row_names_who_plays_and_play_too_is_pressed_by_keyboard(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    assert_eq!(e.row(), None, "nobody plays");
    e.sits(e.seat(&e.ada, &e.lantern, 1));
    e.reads("Ada is playing Lantern", &["Play Lantern too"]);
    e.sits(e.seat(&e.bo, &e.lantern, 2));
    e.reads("Ada and Bo are playing Lantern", &["Play Lantern too"]);
    e.app.tab_to("Play Lantern too");
    e.app.press("enter");
    let (game, channel) = (e.lantern.id, e.games);
    let stopped = move |s: &mut Shell| matches!(s.client.game_now(game), GameNow::Stopped(_));
    assert!(e.app.until(stopped), "there's no server to get it from");
    let shown = e.app.shell(|s, _, _| s.client.shown_game());
    assert_eq!(shown, Some(GamePlace { game, channel }));
    let failed = "Lantern: Couldn't get it from the server";
    e.reads(failed, &["Play Lantern again", "Close Lantern"]);
    e.app
        .shell(|s, _, _| assert!(s.toasts.showing().is_none(), "said once"));
    e.app.tab_to("Close Lantern");
    e.app.press("enter");
    e.reads("Ada and Bo are playing Lantern", &["Play Lantern too"]);
}

#[gpui::test]
fn yours_says_how_it_goes(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    e.sits(e.seat(&e.bo, &e.lantern, 1));
    e.yours(GameNow::Fetching);
    e.reads("Getting Lantern…", &["Stop Lantern"]);
    e.yours(GameNow::Open);
    let buttons = ["Show Lantern", "Leave Lantern"];
    e.reads(
        "You and Bo are playing Lantern. In its own window",
        &buttons,
    );
    e.yours(GameNow::Stopped(GameStop::Crashed));
    e.reads(
        "Lantern stopped by itself",
        &["Play Lantern again", "Close Lantern"],
    );
    // Somewhere else it's still said.
    e.app.shell(|s, _, cx| {
        let general = s.workspaces[0].channels[1].id;
        s.select_channel(general, cx);
    });
    assert_eq!(e.row(), None);
    e.yours(GameNow::Stopped(GameStop::TooBig));
    let said = (e.app).shell(|s, _, _| s.toasts.showing().map(|(said, _)| said.to_string()));
    let words = "Lantern stopped, as it took too much memory";
    assert_eq!(said.as_deref(), Some(words));
}

#[gpui::test]
fn how_it_goes_stands_under_who_plays_and_isnt_called_out(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    let score = |text: &str| Some(GameScore::parse(text).unwrap());
    let ada = e.seat(&e.ada, &e.lantern, 1);
    e.sits(ada.clone());
    let spoken = |e: &mut Evening| -> Vec<_> {
        let tree = tree(e.app.cx);
        let said = tree.with_role("Status").into_iter();
        said.map(|n| n.label.clone()).collect()
    };
    let before = spoken(&mut e);
    for tries in ["4 of 6 tries", "5 of 6 tries"] {
        e.sits(GameSeatDto {
            score: score(tries),
            ..ada.clone()
        });
        let words = format!("Ada is playing Lantern. Lantern says “{tries}”");
        e.reads(&words, &["Play Lantern too"]);
    }
    assert_eq!(spoken(&mut e), before, "only who starts is called out");
    let bo = e.seat(&e.bo, &e.lantern, 2);
    e.sits(GameSeatDto {
        score: score("Solved"),
        ..bo
    });
    let words = "Ada and Bo are playing Lantern. \
                 Lantern says: Ada “5 of 6 tries” · Bo “Solved”";
    e.reads(words, &["Play Lantern too"]);
}

#[gpui::test]
fn on_another_of_your_devices_it_can_come_here(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    let me = e.app.shell(|s, _, _| s.client.user());
    e.sits(e.seat(&me, &e.lantern, 1));
    e.sits(e.seat(&e.bo, &e.lantern, 2));
    let words = "You and Bo are playing Lantern. On another of your devices";
    e.reads(words, &["Play Lantern here"]);
}

#[gpui::test]
fn the_list_has_every_game_and_works_by_keyboard(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    e.sits(e.seat(&e.ada, &e.lantern, 1));
    e.sits(e.seat(&e.mira, &e.twenty, 2));
    e.reads("2 games here. Lantern and 2048", &["Games here"]);
    e.app.tab_to("Games here");
    e.app.press("enter");
    assert!(
        tree(e.app.cx).has("MenuItem", "Play Lantern too"),
        "{:#?}",
        tree(e.app.cx).nodes
    );
    assert!(tree(e.app.cx).has("MenuItem", "Play 2048 too"));
    e.app.cx.simulate_keystrokes("escape");
    assert!(tree(e.app.cx).with_role("MenuItem").is_empty());

    e.yours(GameNow::Open);
    let buttons = ["Show Lantern", "Leave Lantern", "Games here"];
    e.reads(
        "You and Ada are playing Lantern. In its own window",
        &buttons,
    );
    e.app.tab_to("Games here");
    e.app.press("enter");
    for item in ["Show Lantern", "Leave Lantern", "Play 2048 too"] {
        assert!(tree(e.app.cx).has("MenuItem", item), "{item}");
    }
    e.app.cx.simulate_keystrokes("end enter");
    let twenty = e.twenty.id;
    let shown = move |s: &mut Shell| s.client.shown_game().map(|p| p.game) == Some(twenty);
    assert!(e.app.until(shown), "the second one, by the arrows");
    let lantern = e.lantern.id;
    let first = e.app.shell(move |s, _, _| s.client.game_now(lantern));
    assert_eq!(first, GameNow::Open, "the first stays open, unshown");
}

#[gpui::test]
fn with_little_room_the_words_give_way_and_the_button_stays(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    e.app
        .cx
        .simulate_resize(size(px(crate::shell_fixture::TIGHT), px(400.0)));
    let long = person("Bartholomew Featherstonehaugh-Cholmondeley");
    let said = message(e.games, 4, &long, "hi");
    let cache = e.app.cache.clone();
    e.app
        .rt
        .block_on(async move { cache.apply_messages(vec![said]).await.unwrap() });
    e.sits(e.seat(&e.ada, &e.lantern, 1));
    e.reads("Lantern: Ada", &["Play Lantern too"]);
    e.sits(e.seat(&long, &e.lantern, 2));
    let words = "Lantern: Ada and Bartholomew Featherston…";
    e.reads(words, &["Play Lantern too"]);
    let row = e.app.cx.debug_bounds("game-row").unwrap();
    let button = e.app.cx.debug_bounds("game-row-Play too").unwrap();
    assert!(button.right() <= row.right(), "{button:?} in {row:?}");
    assert!(row.right() <= px(560.0), "{row:?}");
    let high = row.size.height;

    e.yours(GameNow::Open);
    let words = "Lantern: You, Ada and Bartholomew Featherston…";
    e.reads(words, &["What you can do with Lantern"]);
    let row = e.app.cx.debug_bounds("game-row").unwrap();
    assert_eq!(row.size.height, high, "one line");
    e.app.tab_to("What you can do with Lantern");
    e.app.press("enter");
    for item in ["Show Lantern", "Leave Lantern"] {
        assert!(tree(e.app.cx).has("MenuItem", item), "{item}");
    }
}

#[gpui::test]
fn who_cant_play_sees_who_does_and_why_not(cx: &mut TestAppContext) {
    cx.update(pretend_none);
    let mut e = evening_without_a_window(cx);
    e.sits(e.seat(&e.ada, &e.lantern, 1));
    e.reads(
        "Ada is playing Lantern. Games run on Macs and Windows for now",
        &[],
    );
    e.app.shell(|_, _, cx| {
        cx.set_global(NoGames::OldMacos);
        cx.notify();
    });
    e.reads("Ada is playing Lantern. Games need macOS 15 or newer", &[]);
    e.app.shell(|_, _, cx| {
        pretend_window(cx);
        cx.notify();
    });
    let mut pong = e.seat(&e.ada, &e.lantern, 2);
    pong.game.kind = GameKind::Unknown;
    e.sits(pong);
    e.reads("Ada is playing Lantern. Update YAPP to play it", &[]);
}

#[gpui::test]
fn where_only_some_write_the_row_has_no_button(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    let games = e.games;
    e.app.shell(move |s, _, _| {
        let studio = s.workspaces[0].id;
        let read_only = not_for_you(ChannelUse::Post);
        s.client.pretend_access(studio, games, read_only);
    });
    e.sits(e.seat(&e.ada, &e.lantern, 1));
    e.reads("Ada is playing Lantern", &[]);
}

#[gpui::test]
fn a_game_is_spoken_of_as_it_starts_and_not_for_each_person(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    let spoken = |e: &mut Evening| -> Vec<String> {
        let tree = tree(e.app.cx);
        let said = tree.with_role("Status").into_iter();
        said.filter_map(|n| n.label.clone())
            .filter(|label| label.contains("playing"))
            .collect()
    };
    let starts = "Ada is playing Lantern. Play too, button";
    e.sits(e.seat(&e.ada, &e.lantern, 1));
    assert_eq!(spoken(&mut e), [starts]);
    e.sits(e.seat(&e.bo, &e.lantern, 2));
    assert_eq!(
        spoken(&mut e),
        [starts],
        "the same words: nothing new to say"
    );
    e.sits(e.seat(&e.mira, &e.twenty, 3));
    assert_eq!(spoken(&mut e), ["Mira is playing 2048. Play too, button"]);

    let general = e.app.shell(|s, _, _| s.workspaces[0].channels[1].id);
    let games = e.games;
    e.app.shell(move |s, _, cx| s.select_channel(general, cx));
    e.app.shell(move |s, _, cx| s.select_channel(games, cx));
    assert_eq!(spoken(&mut e), [""; 0], "it went on before you came");
}

#[gpui::test]
fn the_sidebar_and_your_bar_say_it_quietly(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    let channel = |e: &mut Evening| {
        let tree = tree(e.app.cx);
        let mut rows = tree.with_role("ListItem").into_iter();
        rows.find_map(|n| n.label.clone().filter(|l| l.starts_with("Channel games")))
    };
    let quiet = channel(&mut e).unwrap();
    e.sits(e.seat(&e.bo, &e.lantern, 1));
    let said = format!("{quiet}, playing Lantern");
    assert_eq!(channel(&mut e), Some(said), "and nothing else: no count");
    e.sits(e.seat(&e.ada, &e.twenty, 2));
    let said = format!("{quiet}, playing Lantern and 2048");
    assert_eq!(channel(&mut e), Some(said));

    // Bo sits in the voice room too, muted.
    let bo = e.bo.id;
    e.app.shell(move |s, _, _| {
        let room = s.workspaces[0].channels[2].id;
        let mut seat = crate::room_row::tests::seat(room, None);
        (seat.user_id, seat.self_mute) = (bo, true);
        s.client.pretend_voice(vec![seat]);
    });
    let tree_now = tree(e.app.cx);
    assert!(
        tree_now.has("ListItem", "Bo, muted, playing Lantern"),
        "{:#?}",
        tree_now.nodes
    );

    let me = e.app.shell(|s, _, _| s.client.user());
    e.sits(e.seat(&me, &e.lantern, 3));
    let general = e.app.shell(|s, _, cx| {
        let general = s.workspaces[0].channels[1].id;
        s.select_channel(general, cx);
        general
    });
    let bar = "Playing Lantern in #games. Go there";
    e.app.tab_to(bar);
    e.app.press("enter");
    let open = e.app.shell(|s, _, _| s.channel);
    assert_eq!(open, Some(e.games));
    assert_ne!(open, Some(general));
}

#[gpui::test]
fn whoever_you_blocked_is_nowhere_in_it(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    e.sits(e.seat(&e.ada, &e.lantern, 1));
    e.sits(e.seat(&e.bo, &e.lantern, 2));
    let ada = e.ada.id;
    e.app.shell(move |s, _, cx| {
        s.client.pretend_blocked(ada);
        cx.notify();
    });
    e.reads("Bo is playing Lantern", &["Play Lantern too"]);
}

impl Evening<'_> {
    fn invisible(&mut self) {
        self.app.shell(|s, _, _| {
            s.client.pretend_my_status(Presence::Invisible, None);
        });
    }

    /// Nothing was played yet: the dialog is there, on 2048, and says who'd see it.
    fn is_asked_first(&mut self, how: &str) {
        let twenty = self.twenty.id;
        let (shown, now) =
            (self.app).shell(move |s, _, _| (s.client.shown_game(), s.client.game_now(twenty)));
        assert_eq!((shown, now.is_on()), (None, false), "{how}");
        let tree = tree(self.app.cx);
        assert!(tree.has("Dialog", LABEL), "{how}: {:#?}", tree.nodes);
        let seen = "People in #games see that you play, even though you're invisible.";
        assert!(tree.has("Status", seen), "{how}");
        for button in ["Just me: 2048", "Play in #games: 2048"] {
            assert!(tree.has("Button", button), "{how}: {button}");
        }
        self.app.cx.simulate_keystrokes("escape");
    }
}

#[gpui::test]
fn whoever_is_invisible_is_asked_before_a_press_in_the_row_shows_them(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    e.invisible();
    e.sits(e.seat(&e.ada, &e.twenty, 1));
    for how in ["wide", "narrow"] {
        e.app.tab_to("Play 2048 too");
        e.app.press("enter");
        e.is_asked_first(how);
        e.app.cx.simulate_resize(size(px(560.0), px(400.0)));
    }
    // In the list of a small window, the second game.
    e.sits(e.seat(&e.bo, &e.lantern, 0));
    e.app.tab_to("Games here");
    e.app.press("enter");
    e.app.cx.simulate_keystrokes("end enter");
    e.is_asked_first("list");

    let me = e.app.shell(|s, _, _| s.client.user());
    e.app.shell(|s, _, _| s.client.pretend_game_seats(vec![]));
    e.sits(e.seat(&me, &e.twenty, 3));
    e.app.tab_to("Play 2048 here");
    e.app.press("enter");
    e.is_asked_first("from another device");
}

#[gpui::test]
fn playing_again_asks_whoever_is_invisible_too(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    e.invisible();
    let stopped = GameNow::Stopped(GameStop::Crashed);
    e.yours(stopped);
    e.app.tab_to("Play Lantern again");
    e.app.press("enter");
    assert!(tree(e.app.cx).has("Dialog", LABEL));
    let lantern = e.lantern.id;
    let now = e.app.shell(move |s, _, _| s.client.game_now(lantern));
    assert_eq!(now, stopped, "it isn't played yet");
}

/// The game went off the server's list: no other one is offered in its place.
#[gpui::test]
fn whoever_is_invisible_isnt_asked_about_another_game(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    e.invisible();
    e.sits(e.seat(&e.ada, &e.twenty, 1));
    let left = vec![e.lantern.clone()];
    e.app.shell(move |s, _, _| s.client.pretend_games(left));
    e.app.tab_to("Play 2048 too");
    e.app.press("enter");
    assert!(!tree(e.app.cx).has("Dialog", LABEL));
    let said = |s: &mut Shell| s.toasts.showing().map(|(said, _)| said.to_string());
    assert!(e.app.until(move |s| said(s).is_some()));
    let said = e.app.shell(|s, _, _| said(s));
    let words = "This server doesn't have the game any more.";
    assert_eq!(said.as_deref(), Some(words));
    let shown = e.app.shell(|s, _, _| s.client.shown_game());
    assert_eq!(shown, None);
}

/// Another channel came on screen, and isn't drawn yet as the key goes down.
#[gpui::test]
fn a_press_plays_in_the_channel_the_row_was_drawn_for(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    e.sits(e.seat(&e.ada, &e.lantern, 1));
    e.app.tab_to("Play Lantern too");
    e.app.cx.simulate_keystrokes("enter");
    e.app
        .shell(|s, _, _| s.channel = Some(s.workspaces[0].channels[1].id));
    e.app.comes_up("enter");
    let (game, channel) = (e.lantern.id, e.games);
    let shown = e.app.shell(|s, _, _| s.client.shown_game());
    assert_eq!(shown, Some(GamePlace { game, channel }));
}

#[gpui::test]
fn whoever_goes_invisible_while_seen_playing_is_told(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    let mut says = |presence: Presence| {
        e.app.shell(move |s, _, cx| {
            s.toasts = Default::default();
            s.set_presence(presence, cx);
            s.toasts.showing().map(|(said, _)| said.to_string())
        })
    };
    assert_eq!(says(Presence::Invisible), None, "you play nothing");
    let me = e.app.shell(|s, _, _| s.client.user());
    e.sits(e.seat(&me, &e.lantern, 1));
    let mut says = |presence: Presence| {
        e.app.shell(move |s, _, cx| {
            s.toasts = Default::default();
            s.set_presence(presence, cx);
            s.toasts.showing().map(|(said, _)| said.to_string())
        })
    };
    let still = "You're still seen playing Lantern in #games.";
    assert_eq!(says(Presence::Invisible).as_deref(), Some(still));
    assert_eq!(says(Presence::Idle), None);
}

#[gpui::test]
fn nobody_seeing_it_is_said_with_the_reason(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    let place = GamePlace {
        game: e.lantern.id,
        channel: e.games,
    };
    let mut says = |why: NotShown| {
        e.app.shell(move |s, _, cx| {
            s.game_not_shown(place, &why, cx);
            s.toasts.showing().map(|(said, _)| said.to_string())
        })
    };
    let said = says(NotShown::OnlySome(ChannelUse::Post)).unwrap();
    let words = "Nobody sees that you play: only some roles may write in #games.";
    assert_eq!(said, words);
    let off = "games are turned off in this community's channels";
    let said = says(NotShown::Other(off.into())).unwrap();
    assert_eq!(said, format!("Nobody sees that you play: {off}."));
    let said = says(NotShown::Paused).unwrap();
    assert_eq!(
        said,
        "Lantern is paused in #games. What you have open is only yours now."
    );
}

#[gpui::test]
fn too_many_games_at_the_server_is_said_in_the_row(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    e.yours(GameNow::Open);
    let game = e.lantern.id;
    let mut waits = |waits: bool| {
        e.app
            .shell(move |s, _, _| s.client.pretend_game_waits_for_room(game, waits));
        e.row().unwrap().0
    };
    let said = "You are playing Lantern. Too many games are going on. YAPP tries again soon";
    assert_eq!(waits(true), said);
    assert_eq!(waits(false), "You are playing Lantern. In its own window");
}
