//! A game inside YAPP: where it stands, how it's put away and comes back, and its bar. No
//! game runs: how it goes with one is pretended, and its picture is the stand-in.

use gpui::{Bounds, Modifiers, MouseButton, Pixels, TestAppContext, px, size};
use time::OffsetDateTime;
use yapp_client_core::call::ChatPlace;
use yapp_client_core::{GameNow, GamePlace, GameStop, KnownSounds};
use yapp_domain::{ChannelId, ChannelMedium, GameId, Role, UserId};
use yapp_protocol::game_seats::{GameSeatDto, SeatGameDto};
use yapp_protocol::games::GameDto;
use yapp_protocol::http::UserDto;

#[path = "real_tests.rs"]
mod real;

use crate::a11y_tree::tree;
use crate::games::shell_tests::game;
use crate::palette::Command;
use crate::shell::Shell;
use crate::shell_fixture::{Opened, message, open, person, seq, workspace};
use crate::stage::MenuOf;
use crate::stage::TileId;
use crate::ui::sheet::AROUND;
use crate::watch_and_talk::tests::{press, seat, shows};

/// Northside's #chess, with chess to play and Bo sitting at it, #general and a voice room.
struct Table<'a> {
    o: Opened<'a>,
    chess: ChannelId,
    general: ChannelId,
    lounge: ChannelId,
    game: GameDto,
    bo: UserDto,
}

fn table(cx: &mut TestAppContext) -> Table<'_> {
    cx.update(crate::games::pretend_inside);
    let mut home = workspace("Northside", Role::Member, &["chess", "general", "hangout"]);
    home.channels[0].latest_seq = seq(1);
    home.channels[2].medium = ChannelMedium::Voice;
    let [chess, general, lounge] = [0, 1, 2].map(|n| home.channels[n].id);
    let bo = person("Bo");
    let said = message(chess, 1, &bo, "Your move");
    let mut o = open(cx, vec![home], vec![said]);
    o.cx.simulate_resize(size(px(1200.0), px(800.0)));
    let game = game("Chess");
    let offered = vec![game.clone(), crate::games::shell_tests::game("Lantern")];
    o.shell(move |s, window, cx| {
        s.client.pretend_games(offered);
        s.client.pretend_game_seats(vec![]);
        s.select_channel(chess, cx);
        s.focus_composer(window, cx);
    });
    let mut table = Table {
        o,
        chess,
        general,
        lounge,
        game,
        bo,
    };
    table.sits(table.bo.id, 1);
    table
}

impl Table<'_> {
    fn sits(&mut self, user: UserId, second: i64) {
        let seat = GameSeatDto {
            user_id: user,
            channel_id: self.chess,
            game: SeatGameDto {
                id: self.game.id,
                name: self.game.name.clone(),
                kind: self.game.kind,
                places: None,
            },
            since: OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(second),
            table: None,
            score: None,
        };
        self.o
            .shell(move |s, _, _| s.client.pretend_game_joined(seat));
    }

    fn you_sit(&mut self) {
        let me = self.o.shell(|s, _, _| s.client.user_id());
        self.sits(me, 2);
    }

    fn goes(&mut self, now: GameNow) {
        let game = self.game.id;
        self.o
            .shell(move |s, _, _| s.client.pretend_game_now(game, now));
        self.o.cx.run_until_parked();
    }

    /// You play chess in `channel`, where others see it.
    fn begins_in(&mut self, channel: ChannelId) {
        let place = GamePlace {
            game: self.game.id,
            channel,
        };
        self.o.shell(move |s, _, cx| {
            s.client.pretend_shown_game(Some(place));
            s.client.pretend_game_now(place.game, GameNow::Open);
            s.game_begins(place, cx);
        });
        self.o.cx.run_until_parked();
    }

    fn begins(&mut self) {
        self.begins_in(self.chess);
        assert!(self.large(), "it has come");
    }

    fn goes_to(&mut self, channel: ChannelId) {
        self.o.shell(move |s, _, cx| s.select_channel(channel, cx));
        self.o.cx.run_until_parked();
    }

    fn clicks_it(&mut self) {
        let middle = self.at("game-area").center();
        press(&mut self.o, middle, 1);
        self.o.cx.run_until_parked();
    }

    fn keys_on_its_place(&mut self) -> bool {
        (self.o).shell(|s, window, _| s.game_inside.has_keys(window))
    }

    fn large(&mut self) -> bool {
        shows(&mut self.o, "large-game")
    }

    fn at(&mut self, what: &'static str) -> Bounds<Pixels> {
        self.o
            .cx
            .debug_bounds(what)
            .unwrap_or_else(|| panic!("{what}"))
    }

    fn has(&mut self, role: &str, label: &str) -> bool {
        tree(self.o.cx).has(role, label)
    }

    /// The buttons of our bar over the game.
    fn bar(&mut self) -> Vec<String> {
        tree(self.o.cx).buttons_in("Chess, what you can do")
    }

    fn row(&mut self, words: &str) -> Vec<String> {
        assert!(shows(&mut self.o, "game-row"), "no row");
        tree(self.o.cx).buttons_in(words)
    }

    fn write(&mut self, words: &str) {
        self.o.cx.simulate_input(words);
        self.o.cx.run_until_parked();
    }

    fn written(&mut self) -> String {
        self.o
            .shell(|s, _, cx| s.composer.input.read(cx).text().to_owned())
    }

    /// You're in the voice room's call, where Ada shares a screen that you watch on its tile,
    /// and play there.
    fn in_a_call(&mut self) -> UserId {
        let (lounge, ada) = (self.lounge, UserId::new());
        self.o.shell(move |s, _, cx| {
            let me = s.client.user_id();
            let seats = vec![seat(lounge, ada, true), seat(lounge, me, false)];
            s.client.pretend_in_voice(lounge, seats);
            s.client.watch_share(ada);
            s.select_channel(lounge, cx);
        });
        self.o.cx.run_until_parked();
        self.begins_in(lounge);
        assert!(self.large());
        ada
    }
}

const PUT_AWAY: &str = "You and Bo are playing Chess. Put away";

#[gpui::test]
fn it_stands_in_the_channel_with_the_chat_beside_it(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.you_sit();
    t.begins();
    assert_eq!(
        t.bar(),
        ["Pop out", "Only the picture", "More", "Leave Chess"]
    );
    let (game, chat, bar) = (t.at("large-game"), t.at("chat-beside"), t.at("game-bar"));
    let title = t.at("channel-title");
    assert_eq!(game.right(), chat.left(), "side by side");
    assert_eq!(game.top(), chat.top(), "under one header");
    assert!(title.bottom() <= game.top());
    assert_eq!(chat.right(), px(1200.0 - AROUND));
    assert_eq!((bar.top(), bar.size.width), (game.top(), game.size.width));
    assert_eq!(
        (game.bottom(), chat.bottom()),
        (px(800.0 - AROUND), px(800.0 - AROUND))
    );
    assert!(!shows(&mut t.o, "game-row"), "the bar says it");
    assert!(!shows(&mut t.o, "call-strip"), "there's no call");
    assert!(shows(&mut t.o, "game-stand-in"));
}

#[gpui::test]
fn what_you_write_goes_on_as_it_comes_and_goes(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.write("One ");
    t.begins();
    t.write("two ");
    t.o.press("escape");
    assert!(!t.large(), "away");
    t.write("three ");
    t.o.shell(|s, window, cx| s.show_your_game(window, cx));
    t.o.cx.run_until_parked();
    assert!(t.large());
    t.o.press("escape");
    t.write("four");
    assert_eq!(t.written(), "One two three four");
}

#[gpui::test]
fn it_waits_while_youre_elsewhere(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.begins();
    t.goes_to(t.general);
    assert!(!t.large() && !shows(&mut t.o, "chat-beside"));
    let game = t.game.id;
    let now = |t: &mut Table| t.o.shell(move |s, _, _| s.client.game_now(game));
    assert_eq!(now(&mut t), GameNow::Open, "put away, not closed");
    t.goes_to(t.chess);
    assert!(t.large(), "there again");
    t.o.shell(|s, window, cx| {
        s.show_friends(true, crate::friends::no_lists(), cx);
        s.open_friends(window, cx);
    });
    t.o.cx.run_until_parked();
    assert!(!t.large(), "a page is over it");
    t.goes_to(t.chess);
    assert!(t.large());
    assert_eq!(now(&mut t), GameNow::Open);
}

#[gpui::test]
fn escape_puts_it_away_and_show_brings_it_back(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.you_sit();
    t.begins();
    t.o.press("escape");
    assert!(!t.large());
    assert_eq!(t.row(PUT_AWAY), ["Show Chess", "Leave Chess"]);
    t.o.tab_to("Show Chess");
    t.o.press("enter");
    assert!(t.large());
    // The keys are on it, but not yet its own.
    let on = tree(t.o.cx).focus;
    let place = tree(t.o.cx).labelled(PLACE).key.clone();
    assert_eq!(on, Some(place));
    assert!(!shows(&mut t.o, "keys-to-game"));
    t.o.press("escape");
    assert!(!t.large());
}

const PLACE: &str = "Chess. A screen reader finds nothing in it";

#[gpui::test]
fn enter_or_a_click_gives_it_the_keys_and_escape_takes_them_back(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.begins();
    assert!(!shows(&mut t.o, "keys-to-game"), "never by itself");
    let foot = t.at("game-foot");
    t.o.tab_to(PLACE);
    t.o.press("enter");
    assert!(shows(&mut t.o, "keys-to-game"));
    assert_eq!(t.at("game-foot"), foot, "nothing moves");
    t.o.cx.simulate_input("e4");
    assert_eq!(t.written(), "", "not to the chat");
    t.o.press("escape");
    assert!(t.large() && !shows(&mut t.o, "keys-to-game"));
    t.write("Hi");
    assert_eq!(t.written(), "Hi");

    let middle = t.at("game-area").center();
    press(&mut t.o, middle, 1);
    assert!(shows(&mut t.o, "keys-to-game"));
    press(&mut t.o, middle, 2);
    assert!(t.large(), "a double-click is the game's");
}

#[gpui::test]
fn after_a_dialog_the_keys_are_on_its_place(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.begins();
    let middle = t.at("game-area").center();
    press(&mut t.o, middle, 1);
    t.o.shell(|s, window, cx| s.run_command(Command::Games, window, cx));
    t.o.cx.run_until_parked();
    assert!(!shows(&mut t.o, "keys-to-game"));
    t.o.press("escape");
    t.o.cx.run_until_parked();
    // It may have closed by itself while you typed: the rest isn't for the game.
    assert!(t.keys_on_its_place() && !shows(&mut t.o, "keys-to-game"));
    t.write("e4");
    assert_eq!(t.written(), "");
    t.o.press("enter");
    assert!(shows(&mut t.o, "keys-to-game"), "you gave them again");
    // Going elsewhere ends it.
    t.goes_to(t.general);
    t.goes_to(t.chess);
    assert!(t.large() && !shows(&mut t.o, "keys-to-game"));
}

#[gpui::test]
fn only_the_picture_keeps_our_bar_over_it(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.begins();
    t.o.tab_to("Only the picture");
    t.o.press("enter");
    let all = Bounds::new(Default::default(), size(px(1200.0), px(800.0)));
    assert_eq!(t.at("large-game"), all);
    assert_eq!(
        t.bar(),
        ["Pop out", "Show everything", "More", "Leave Chess"]
    );
    assert!(
        !shows(&mut t.o, "full-screen-bar"),
        "it would lie on the game"
    );
    let middle = t.at("game-area").center();
    t.o.cx.simulate_mouse_move(middle, None, Modifiers::none());
    t.o.cx.run_until_parked();
    assert!(!shows(&mut t.o, "full-screen-bar"));
    t.o.press("escape");
    assert!(t.large() && shows(&mut t.o, "chat-beside"));
    t.o.press("cmd-shift-f");
    assert!(!shows(&mut t.o, "chat-beside"));
    // The smallest window has all of it.
    t.o.cx.simulate_resize(size(px(560.0), px(400.0)));
    t.o.cx.run_until_parked();
    let (bar, foot) = (t.at("game-bar"), t.at("game-foot"));
    assert_eq!((bar.size.width, foot.bottom()), (px(560.0), px(400.0)));
    let leave = t.at("game-leave");
    assert!(leave.right() <= px(560.0) && leave.left() > px(280.0));
}

#[gpui::test]
fn alone_in_a_call_the_bar_has_your_microphone(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.in_a_call();
    let calm = t.bar();
    assert!(!calm.iter().any(|b| b.contains("ute")), "{calm:?}");
    t.o.press("cmd-shift-f");
    let alone = t.bar();
    assert!(alone.iter().any(|b| b.contains("ute")), "{alone:?}");
}

#[gpui::test]
fn a_narrow_window_has_the_last_message_under_it(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.begins();
    t.o.cx.simulate_resize(size(px(720.0), px(600.0)));
    t.o.cx.run_until_parked();
    let (game, last) = (t.at("large-game"), t.at("last-message"));
    assert_eq!(game.bottom(), last.top());
    assert!(t.at("game-leave").right() <= game.right());
    t.o.tab_to("Last message, Bo: Your move. Back to the chat");
    t.o.press("enter");
    assert!(!t.large());
    t.write("Hm");
    assert_eq!(t.written(), "Hm");
}

#[gpui::test]
fn it_and_a_share_are_large_in_turn(cx: &mut TestAppContext) {
    let mut t = table(cx);
    let ada = t.in_a_call();
    assert!(shows(&mut t.o, "call-strip"), "the call goes on under it");
    let theirs = t.at("share-tile").center();
    press(&mut t.o, theirs, 1);
    assert!(!t.large(), "put away");
    assert_eq!(t.o.shell(|s, _, _| s.enlarged_share), Some(ada.into()));
    let tile = t.at("game-tile").center();
    press(&mut t.o, tile, 1);
    assert!(t.large() && shows(&mut t.o, "share-tile"));
    assert!(!shows(&mut t.o, "enlarged-share"));
    t.o.press("escape");
    assert!(!t.large() && !shows(&mut t.o, "enlarged-share"));
    assert!(shows(&mut t.o, "game-tile") && shows(&mut t.o, "share-tile"));
}

#[gpui::test]
fn its_tile_opens_by_keyboard_and_has_its_menu(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.in_a_call();
    t.o.press("escape");
    let me = t.o.shell(|s, _, _| s.client.user_id());
    t.o.keys_to_tile(TileId::Game(me));
    t.o.press("shift-f10");
    for row in ["Enlarge", "Pop out", "Leave"] {
        assert!(t.has("MenuItem", row), "{row}");
    }
    t.o.press("escape");
    t.o.press("enter");
    assert!(t.large());
}

/// In a channel with another call than yours, a game changes nothing in yours.
#[gpui::test]
fn a_large_share_in_your_call_stays_so_while_you_play_elsewhere(cx: &mut TestAppContext) {
    let mut t = table(cx);
    let ada = t.in_a_call();
    t.o.shell(move |s, _, cx| s.enlarge_share(Some(ada.into()), cx));
    t.goes_to(t.chess);
    t.begins();
    t.o.press("escape");
    t.goes_to(t.lounge);
    assert!(shows(&mut t.o, "enlarged-share"));
}

#[gpui::test]
fn popped_out_it_has_its_own_window_from_then_on(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.you_sit();
    t.begins();
    t.o.tab_to("Pop out");
    t.o.press("enter");
    assert!(!t.large());
    let out = "You and Bo are playing Chess. In its own window";
    assert_eq!(t.row(out), ["Show Chess", "Put Chess back", "Leave Chess"]);
    assert!(t.o.until(|s| s.client.games_go_out()), "kept");
    t.write("Still here");
    assert_eq!(t.written(), "Still here", "the keys are somewhere");
    t.o.shell(|s, _, cx| {
        let place = s.client.shown_game().unwrap();
        s.game_begins(place, cx);
    });
    t.o.cx.run_until_parked();
    assert!(!t.large(), "as you like it");
    t.o.tab_to("Put Chess back");
    t.o.press("enter");
    assert!(t.large());
    assert!(t.o.until(|s| !s.client.games_go_out()));
}

#[gpui::test]
fn leave_ends_it_and_the_message_box_has_the_keys(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.begins();
    t.o.tab_to("Leave Chess");
    t.o.press("enter");
    assert!(!t.large());
    assert!(shows(&mut t.o, "game-row"), "Bo plays on");
    assert_eq!(t.row("Bo is playing Chess"), ["Play Chess too"]);
    t.write("Good game");
    assert_eq!(t.written(), "Good game");
}

#[gpui::test]
fn that_it_stopped_is_said_in_its_place_with_a_way_on(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.begins();
    t.goes(GameNow::Fetching);
    assert!(t.has("Status", "Getting it…"));
    t.goes(GameNow::Open);
    t.goes(GameNow::Stopped(GameStop::Stuck));
    assert!(t.has("Status", "Stopped, as it didn't answer any more"));
    assert!(!shows(&mut t.o, "game-stand-in"));
    assert_eq!(t.bar(), ["Only the picture", "More", "Close Chess"]);
    assert!(t.o.shell(|s, _, _| s.toasts.showing().is_none()));
    t.o.tab_to("Play Chess again");
    t.o.press("enter");
    let game = t.game.id;
    let tried = |s: &mut Shell| s.client.game_now(game) == GameNow::Stopped(GameStop::NotFetched);
    assert!(t.o.until(tried), "there's no server to get it from");
    t.o.cx.run_until_parked();
    assert!(t.large());
    t.o.tab_to("Close Chess");
    t.o.press("enter");
    assert!(!t.large());
    assert_eq!(t.row("Bo is playing Chess"), ["Play Chess too"]);
}

#[gpui::test]
fn put_away_and_closed_by_itself_it_leaves_nothing_behind(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.begins();
    t.o.press("escape");
    t.goes(GameNow::Closed);
    assert!(!t.large());
    t.goes(GameNow::Open);
    assert!(!t.large(), "one that opens later isn't this one");
}

#[gpui::test]
fn play_too_and_the_list_open_it_in_its_place(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.o.tab_to("Play Chess too");
    t.o.press("enter");
    let game = t.game.id;
    let tried = move |s: &mut Shell| matches!(s.client.game_now(game), GameNow::Stopped(_));
    assert!(t.o.until(tried));
    t.o.cx.run_until_parked();
    assert!(t.large());
    t.o.tab_to("Close Chess");
    t.o.press("enter");
    t.goes(GameNow::Closed);

    // By yourself: the same place, and nobody else sees it.
    t.o.shell(|s, window, cx| s.run_command(Command::Games, window, cx));
    t.o.cx.run_until_parked();
    t.o.tab_to("Just me: Chess");
    t.o.press("enter");
    assert!(t.o.until(tried));
    t.o.press("escape");
    assert!(t.large());
    assert_eq!(t.o.shell(|s, _, _| s.client.shown_game()), None);
    t.o.tab_to("Play Chess again");
    t.o.press("enter");
    assert!(t.o.until(tried));
    assert_eq!(t.o.shell(|s, _, _| s.client.shown_game()), None, "still");
}

/// Put away, one that only you see is found again in the row and in the list.
#[gpui::test]
fn one_by_yourself_is_found_again(cx: &mut TestAppContext) {
    let mut t = table(cx);
    let place = GamePlace {
        game: t.game.id,
        channel: t.chess,
    };
    t.o.shell(move |s, _, cx| {
        s.client.pretend_game_now(place.game, GameNow::Open);
        s.game_begins(place, cx);
    });
    t.o.cx.run_until_parked();
    t.o.press("escape");
    let row = t.row("You are playing Chess. Put away");
    assert_eq!(row[..2], ["Show Chess", "Leave Chess"]);
    t.goes_to(t.general);
    t.o.shell(|s, window, cx| s.run_command(Command::Games, window, cx));
    t.o.cx.run_until_parked();
    assert!(t.has("Status", "Chess: Open in YAPP"));
    t.o.tab_to("Show Chess");
    t.o.press("enter");
    t.o.cx.run_until_parked();
    assert!(t.large(), "where it is");
    assert!(!t.o.shell(|s, _, _| s.has_modal()));
}

#[gpui::test]
fn the_chat_goes_where_you_want_it_from_its_menu(cx: &mut TestAppContext) {
    let mut t = table(cx);
    // Away is for calls: only they have the button that brings it back.
    t.o.shell(|s, window, cx| s.place_chat(ChatPlace::Away, window, cx));
    t.begins();
    assert!(shows(&mut t.o, "chat-beside"));
    let bar = t.at("game-bar").center();
    t.o.cx
        .simulate_mouse_down(bar, MouseButton::Right, Modifiers::none());
    t.o.cx
        .simulate_mouse_up(bar, MouseButton::Right, Modifiers::none());
    t.o.cx.run_until_parked();
    assert!(!t.has("MenuItemRadio", "Only the call"));
    for row in ["Put away", "Pop out", "Leave"] {
        assert!(t.has("MenuItem", row), "{row}");
    }
    let below = t.at("menu: Chat below").center();
    press(&mut t.o, below, 1);
    assert!(t.large() && !shows(&mut t.o, "chat-beside"));
    let game = t.at("large-game");
    assert!(game.bottom() < px(700.0), "{game:?}");
    t.write("Below");
    assert_eq!(t.written(), "Below");
}

#[gpui::test]
fn a_voice_room_you_arent_in_can_still_be_joined(cx: &mut TestAppContext) {
    let mut t = table(cx);
    let (lounge, ada) = (t.lounge, UserId::new());
    t.o.shell(move |s, _, _| s.client.pretend_voice_joined(seat(lounge, ada, false)));
    t.goes_to(lounge);
    t.begins_in(lounge);
    assert!(t.large());
    assert!(t.has("Button", "Join voice"));
    assert!(
        !shows(&mut t.o, "large-strip"),
        "their tiles are the call's"
    );
}

#[gpui::test]
fn another_game_takes_the_place(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.begins();
    let chess = t.chess;
    t.o.shell(move |s, _, cx| {
        let games = s.client.games();
        let lantern = games.iter().find(|g| g.name.as_str() == "Lantern");
        let place = GamePlace {
            game: lantern.unwrap().id,
            channel: chess,
        };
        s.client.pretend_shown_game(Some(place));
        s.client.pretend_game_now(place.game, GameNow::Open);
        s.game_begins(place, cx);
    });
    t.o.cx.run_until_parked();
    assert!(t.large());
    assert!(t.has("Region", "Lantern, the game") && !t.has("Region", "Chess, the game"));
}

/// Escape closes the menu of its bar, and not the game with it.
#[gpui::test]
fn the_menu_of_its_bar_closes_alone(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.begins();
    t.clicks_it();
    let more = t.at("game-more").center();
    press(&mut t.o, more, 1);
    assert!(t.has("MenuItem", "Put away"));
    assert!(!t.has("MenuItem", "Let it know me…"), "it has no program");
    t.o.press("escape");
    assert!(!t.has("MenuItem", "Put away"));
    assert!(t.large() && !t.o.shell(|s, _, _| s.game_inside.hears()));
    // At the bottom of the smallest window all of it is seen.
    t.o.press("cmd-shift-f");
    t.o.cx.simulate_resize(size(px(560.0), px(400.0)));
    t.o.cx.run_until_parked();
    let (more, leave) = (t.at("game-more"), t.at("game-leave"));
    assert!(more.right() <= leave.left() && leave.right() <= px(560.0));
}

/// As on Windows, and on a macOS where nobody has seen one inside.
#[gpui::test]
fn where_none_can_be_inside_a_game_has_its_own_window(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.you_sit();
    t.o.shell(|_, _, cx| crate::games::pretend_not_inside(cx));
    t.begins_in(t.chess);
    assert!(!t.large());
    let own = "You and Bo are playing Chess. In its own window";
    assert_eq!(t.row(own), ["Show Chess", "Leave Chess"]);
}

/// What happens by itself never puts you in a text box: Enter would send what's in it.
#[gpui::test]
fn it_ends_and_your_moves_dont_get_into_the_draft(cx: &mut TestAppContext) {
    for ends in [GameNow::Closed, GameNow::Stopped(GameStop::Crashed)] {
        for narrow in [true, false] {
            let mut t = table(cx);
            t.begins();
            t.write("draft");
            match narrow {
                true => t.o.cx.simulate_resize(size(px(720.0), px(600.0))),
                false => t.o.press("cmd-shift-f"),
            }
            t.o.cx.run_until_parked();
            t.clicks_it();
            assert!(shows(&mut t.o, "keys-to-game"));
            t.goes(ends);
            t.write("e5");
            t.o.press("enter");
            assert_eq!(t.written(), "draft", "{ends:?}, narrow: {narrow}");
            assert!(t.large() && t.keys_on_its_place(), "{ends:?}");
            assert!(t.has("Button", "Play Chess again"));
            // You close it: that's you, so you write again.
            t.o.press("escape");
            if t.large() {
                t.o.press("escape");
            }
            assert!(!t.large());
            t.write("!");
            assert_eq!(t.written(), "draft!");
        }
    }
}

/// Also under a dialog that you close afterwards.
#[gpui::test]
fn a_dialog_over_one_that_ended_gives_the_keys_to_its_place(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.begins();
    t.write("draft");
    t.clicks_it();
    t.o.shell(|s, window, cx| s.run_command(Command::Games, window, cx));
    t.o.cx.run_until_parked();
    t.goes(GameNow::Closed);
    t.o.press("escape");
    t.write("e5");
    assert_eq!(t.written(), "draft");
    assert!(t.keys_on_its_place());
}

#[gpui::test]
fn play_again_leaves_the_keys_on_its_place(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.begins();
    t.write("draft");
    t.goes(GameNow::Closed);
    assert!(t.has("Status", "It closed"));
    t.o.tab_to("Play Chess again");
    t.o.press("enter");
    t.o.press("enter");
    t.write("e5");
    assert_eq!(t.written(), "draft");
    assert!(t.keys_on_its_place());
}

/// One that others saw is seen again.
#[gpui::test]
fn played_again_its_seen_as_before(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.begins();
    t.goes(GameNow::Closed);
    t.o.shell(|s, _, _| s.client.pretend_shown_game(None));
    t.o.tab_to("Play Chess again");
    t.o.press("enter");
    let place = t.o.shell(|s, _, _| s.client.shown_game());
    assert_eq!(place.map(|p| p.game), Some(t.game.id));
}

/// However you put it away.
#[gpui::test]
fn put_away_after_the_call_you_write_again(cx: &mut TestAppContext) {
    for by in ["escape", "Put away", "Leave", "Pop out"] {
        for call_ends in [true, false] {
            let mut t = table(cx);
            t.in_a_call();
            t.o.press("escape");
            let me = t.o.shell(|s, _, _| s.client.user_id());
            t.o.keys_to_tile(TileId::Game(me));
            t.o.press("enter");
            assert!(t.large());
            if call_ends {
                t.o.shell(|s, _, cx| {
                    s.client.pretend_left_call();
                    cx.notify();
                });
                t.o.cx.run_until_parked();
                assert!(t.large());
            }
            match by {
                "escape" => t.o.press("escape"),
                row => {
                    t.o.press("shift-f10");
                    let row = match row {
                        "Put away" => t.at("menu: Put away"),
                        "Leave" => t.at("menu: Leave"),
                        _ => t.at("menu: Pop out"),
                    };
                    press(&mut t.o, row.center(), 1);
                }
            }
            t.o.cx.run_until_parked();
            assert!(!t.large(), "{by}");
            let tile = !call_ends && matches!(by, "escape" | "Put away");
            if tile {
                let on = t.o.shell(|s, window, cx| {
                    let on = window.focused(cx);
                    on.and_then(|keys| s.stage_look.tile_with(&keys))
                });
                assert_eq!(on, Some(TileId::Game(me)), "{by}");
                continue;
            }
            t.write("Hi");
            assert_eq!(t.written(), "Hi", "{by}, the call ended: {call_ends}");
        }
    }
}

/// One that isn't on the list, or that you may not play while you try out a role.
#[gpui::test]
fn a_game_thats_refused_leaves_yours_where_it_is(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.begins();
    let place = GamePlace {
        game: GameId::new(),
        channel: t.chess,
    };
    for alone in [true, false] {
        t.o.shell(move |s, window, cx| match alone {
            true => s.play_unseen(place, cx),
            false => s.do_with_game(crate::games::words::Act::PlayToo, place, window, cx),
        });
        assert!(t.o.until(|s| s.toasts.showing().is_some()), "it's said");
        t.o.cx.run_until_parked();
        assert!(t.large() && t.has("Region", "Chess, the game"));
    }
    // One that comes to nothing moves nothing either.
    t.o.shell(|s, _, cx| {
        let games = s.client.games();
        let lantern = games.iter().find(|g| g.name.as_str() == "Lantern");
        let place = GamePlace {
            game: lantern.unwrap().id,
            ..place
        };
        s.play_unseen(place, cx);
    });
    let tried = |s: &mut Shell| {
        let games = s.client.games();
        let mut nows = games.iter().map(|g| s.client.game_now(g.id));
        nows.any(|now| matches!(now, GameNow::Stopped(_)))
    };
    assert!(t.o.until(tried));
    t.o.cx.run_until_parked();
    assert!(t.large() && t.has("Region", "Chess, the game"));
}

/// After the sounds, a card, the search or a menu you're where the game is, and it hears
/// nothing until you give it your keys again.
#[gpui::test]
fn what_lay_over_it_leaves_the_keys_on_its_place(cx: &mut TestAppContext) {
    let mut t = table(cx);
    let lounge = t.lounge;
    t.in_a_call();
    t.o.shell(move |s, _, _| {
        s.client.pretend_server_has_soundboard(true);
        let none = KnownSounds::Known(Vec::new().into());
        (s.client).pretend_call_sounds(s.workspaces[0].id, &[lounge], none);
    });
    type Opens = fn(&mut Shell, &mut gpui::Window, &mut gpui::Context<Shell>);
    let over: [(&str, Opens); 4] = [
        ("sounds", |s, window, cx| s.toggle_sounds(window, cx)),
        ("card", |s, window, cx| {
            let me = s.client.user();
            let by = crate::profile_card::Opener::YourPicture;
            s.open_profile_card(me, by, Default::default(), window, cx)
        }),
        ("search", |s, window, cx| s.toggle_search(window, cx)),
        ("menu", |s, window, cx| {
            let me = TileId::Game(s.client.user_id());
            let of = MenuOf::tile(&s.brings(me).unwrap());
            s.tile_menu.keyed(of, window, cx);
            cx.notify();
        }),
    ];
    for (what, open) in over {
        t.clicks_it();
        assert!(shows(&mut t.o, "keys-to-game"), "{what}");
        t.o.shell(open);
        t.o.cx.run_until_parked();
        assert!(!shows(&mut t.o, "keys-to-game"), "{what} has them");
        t.o.press("escape");
        assert!(!shows(&mut t.o, "keys-to-game"), "after the {what}");
        assert!(t.keys_on_its_place(), "after the {what}");
        t.write("e4");
        assert_eq!(t.written(), "", "{what}");
    }
    // You write: they aren't the game's any more, whatever closes then.
    t.o.shell(|s, window, cx| s.focus_composer(window, cx));
    t.o.cx.run_until_parked();
    t.o.shell(|s, window, cx| s.toggle_search(window, cx));
    t.o.press("escape");
    t.write("Hi");
    assert_eq!(t.written(), "Hi");
}

#[gpui::test]
fn only_escape_and_command_stay_ours_while_it_has_the_keys(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.begins();
    t.clicks_it();
    let chess = Some(t.chess);
    let ctrl_is_ours = !cfg!(target_os = "macos");
    for keys in [
        "alt-up",
        "alt-down",
        "alt-shift-up",
        "alt-shift-down",
        "shift-escape",
        "tab",
        "shift-tab",
        "shift-f10",
        "ctrl-k",
    ] {
        if keys == "ctrl-k" && ctrl_is_ours {
            continue;
        }
        t.o.press(keys);
        let there = t.o.shell(|s, _, _| (s.channel, s.has_modal()));
        assert_eq!(there, (chess, false), "{keys}");
        assert!(shows(&mut t.o, "keys-to-game"), "{keys}");
        assert!(
            !t.o.shell(|s, _, _| s.tile_menu.target().is_some()),
            "{keys}"
        );
    }
    t.o.press(if ctrl_is_ours { "ctrl-k" } else { "cmd-k" });
    assert!(t.o.shell(|s, _, _| s.has_modal()));
    t.o.press("escape");
    t.clicks_it();
    // With only the picture too.
    let large = if ctrl_is_ours {
        "ctrl-shift-f"
    } else {
        "cmd-shift-f"
    };
    t.o.press(large);
    assert!(shows(&mut t.o, "keys-to-game") && !shows(&mut t.o, "chat-beside"));
    t.o.press("shift-f10");
    assert!(!t.o.shell(|s, _, _| s.tile_menu.target().is_some()));
    t.o.press(large);
    t.o.press("escape");
    assert!(t.large() && !shows(&mut t.o, "keys-to-game"));
    // They're YAPP's again.
    t.o.press("alt-down");
    assert_ne!(t.o.shell(|s, _, _| s.channel), chess);
}

/// The second takes the place once it's open, and doesn't get the keys you gave the first.
#[gpui::test]
fn the_second_game_takes_the_place_once_its_open(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.begins();
    t.write("draft");
    t.clicks_it();
    let place = t.o.shell(|s, _, _| {
        let games = s.client.games();
        let lantern = games.iter().find(|g| g.name.as_str() == "Lantern");
        GamePlace {
            game: lantern.unwrap().id,
            channel: s.channel.unwrap(),
        }
    });
    t.o.shell(move |s, _, cx| {
        s.client.pretend_game_now(place.game, GameNow::Fetching);
        s.game_begins(place, cx);
    });
    t.o.cx.run_until_parked();
    assert!(t.has("Region", "Chess, the game") && shows(&mut t.o, "keys-to-game"));
    t.o.shell(move |s, _, _| s.client.pretend_game_now(place.game, GameNow::Open));
    t.o.cx.run_until_parked();
    assert!(t.has("Region", "Lantern, the game"));
    assert!(t.keys_on_its_place() && !shows(&mut t.o, "keys-to-game"));
    t.write("e5");
    assert_eq!(t.written(), "draft");
}

/// The message box comes back into sight beside it: that isn't where you are any more.
#[gpui::test]
fn a_wider_window_leaves_the_keys_with_the_game(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.begins();
    t.write("draft");
    t.o.cx.simulate_resize(size(px(720.0), px(600.0)));
    t.o.cx.run_until_parked();
    t.clicks_it();
    t.o.cx.simulate_resize(size(px(1200.0), px(800.0)));
    t.o.cx.run_until_parked();
    assert!(shows(&mut t.o, "chat-beside") && shows(&mut t.o, "keys-to-game"));
    t.write("e5");
    assert_eq!(t.written(), "draft");
}

/// Opened from its tile, and then the call and its tiles are gone.
#[gpui::test]
fn the_keys_never_go_to_a_tile_that_isnt_drawn(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.in_a_call();
    t.o.press("escape");
    let me = t.o.shell(|s, _, _| s.client.user_id());
    t.o.keys_to_tile(TileId::Game(me));
    t.o.press("enter");
    t.o.shell(|s, _, cx| {
        s.client.pretend_left_call();
        cx.notify();
    });
    t.o.cx.run_until_parked();
    t.goes_to(t.chess);
    t.goes_to(t.lounge);
    t.goes_to(t.chess);
    let on = t.o.shell(|s, window, cx| {
        let on = window.focused(cx);
        on.and_then(|keys| s.stage_look.tile_with(&keys))
    });
    assert_eq!(on, None);
}

/// You went to its place by Tab, without giving it your keys: you're there all the same.
#[gpui::test]
fn a_wider_window_leaves_the_keys_on_its_place(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.write("draft");
    t.o.cx.simulate_resize(size(px(720.0), px(600.0)));
    t.begins();
    t.o.tab_to(PLACE);
    t.o.cx.simulate_resize(size(px(1200.0), px(800.0)));
    t.o.cx.run_until_parked();
    assert!(shows(&mut t.o, "chat-beside"));
    assert!(t.keys_on_its_place() && !shows(&mut t.o, "keys-to-game"));
    t.write("e5");
    assert_eq!(t.written(), "draft");
    t.o.press("escape");
    assert!(!t.large());
    t.write("!");
    assert_eq!(t.written(), "draft!");
}
