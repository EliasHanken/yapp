//! Asking people to a game, and the card on that message. No game opens and nobody plays: the
//! card, the seats and how it goes with a game are pretended.

use gpui::{Modifiers, MouseButton, TestAppContext, px, size};
use time::OffsetDateTime;
use yapp_client_core::play_cards::testing::a_card;
use yapp_client_core::{GamePlace, NotShown};
use yapp_domain::{ChannelUse, GameTableId, MessageId, Presence, Role};
use yapp_protocol::game_seats::{GameSeatDto, SeatGameDto};
use yapp_protocol::http::{MessageDto, UserDto};
use yapp_protocol::play_cards::{PlayCardDto, body};

use super::shell_tests::game;
use super::*;
use crate::a11y_tree::tree;
use crate::composer::ComposeTarget;
use crate::form::testing::run_jobs_until;
use crate::shell_fixture::{Opened, message, not_for_you, open, person, workspace};

/// Studio's #games, where Ada asked for a game of Chess.
struct Asked<'a> {
    app: Opened<'a>,
    channel: ChannelId,
    chess: GameDto,
    ada: UserDto,
    bo: UserDto,
    message: MessageId,
    card: PlayCardDto,
    table: GameTableId,
}

/// `yours`: you asked, and not Ada.
fn asked(cx: &mut TestAppContext, yours: bool) -> Asked<'_> {
    cx.update(pretend_window);
    let studio = workspace("Studio", Role::Member, &["games", "general", "news"]);
    let channel = studio.channels[0].id;
    let [ada, bo] = ["Ada", "Bo"].map(person);
    let said = vec![
        message(channel, 1, &ada, "hi"),
        message(channel, 2, &bo, "hi"),
    ];
    let mut app = open(cx, vec![studio], said);
    let mut chess = game("Chess");
    chess.places = Some(2);
    let asker = match yours {
        true => app.shell(|s, _, _| s.client.user()),
        false => ada.clone(),
    };
    let card = PlayCardDto {
        game: SeatGameDto {
            id: chess.id,
            name: chess.name.clone(),
            kind: chess.kind,
            places: chess.places,
        },
        ..a_card("Chess", Some(2))
    };
    let asks = MessageDto {
        play: Some(Box::new(card.clone())),
        ..message(channel, 3, &asker, &body(&chess.name, "one before dinner?"))
    };
    let id = asks.id;
    let cache = app.cache.clone();
    (app.rt.block_on(cache.apply_messages(vec![asks]))).unwrap();
    let games = vec![chess.clone(), game("2048")];
    app.shell(move |s, _, cx| {
        s.client.pretend_games(games);
        s.client.pretend_game_seats(vec![]);
        s.client.pretend_play_cards(true);
        s.select_channel(channel, cx);
        s.refresh_list();
    });
    Asked {
        app,
        channel,
        chess,
        ada,
        bo,
        message: id,
        card,
        table: GameTableId::new(),
    }
}

impl Asked<'_> {
    fn place(&self) -> GamePlace {
        GamePlace {
            game: self.chess.id,
            channel: self.channel,
        }
    }

    /// `people` sit at the card's table, and it `began` or not.
    fn sit(&mut self, people: &[&UserDto], began: bool) {
        let seats = (people.iter().zip(1..)).map(|(who, second)| GameSeatDto {
            user_id: who.id,
            channel_id: self.channel,
            game: self.card.game.clone(),
            since: OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(second),
            table: Some(self.table),
            score: None,
        });
        let seats = seats.collect();
        let card = PlayCardDto {
            table: Some(self.table),
            began,
            ..self.card.clone()
        };
        self.stands(card);
        self.app.shell(|s, _, cx| {
            s.client.pretend_game_seats(seats);
            s.game_seats_changed(cx);
        });
    }

    /// The card is `card` now.
    fn stands(&mut self, card: PlayCardDto) {
        let message = self.message;
        self.app.shell(move |s, _, cx| {
            s.client.pretend_play_card(message, card);
            cx.notify();
        });
    }

    /// Nobody is known to play: there's no connection.
    fn away(&mut self) {
        self.app.shell(|s, _, cx| {
            s.client.pretend_nobody_known();
            s.game_seats_changed(cx);
        });
        self.app.cx.run_until_parked();
    }

    /// Another channel, and this one again.
    fn come_anew(&mut self) {
        let general = self.app.shell(|s, _, _| s.workspaces[0].channels[1].id);
        for channel in [general, self.channel] {
            self.app
                .shell(move |s, _, cx| s.select_channel(channel, cx));
            self.app.cx.run_until_parked();
        }
    }

    fn reads(&mut self, card: &str) {
        let tree = tree(self.app.cx);
        assert!(tree.has("Group", card), "{card}: {:#?}", tree.nodes);
    }

    fn has(&mut self, button: &str) -> bool {
        tree(self.app.cx).has("Button", button)
    }

    fn high(&mut self) -> gpui::Pixels {
        let id: &'static str = format!("play-{}", self.message).leak();
        let bounds = self.app.cx.debug_bounds(id).expect("the card");
        bounds.size.height
    }

    fn toast(&mut self) -> Option<String> {
        (self.app).shell(|s, _, _| s.toasts.showing().map(|(said, _)| said.to_string()))
    }
}

#[gpui::test]
fn the_card_says_how_it_stands_and_stays_as_high(cx: &mut TestAppContext) {
    let mut a = asked(cx, false);
    let [ada, bo] = [a.ada.clone(), a.bo.clone()];
    a.sit(&[&ada], false);
    assert!(a.has("Play Chess"));
    let high = a.high();
    a.sit(&[&ada, &bo], true);
    a.reads("Asks to play Chess: Ada and Bo are playing. No place is free.");
    assert!(!a.has("Play Chess"));
    assert_eq!(a.high(), high, "full");
    a.sit(&[&bo], true);
    a.reads("Asks to play Chess: Bo is playing · room for 1 more");
    assert!(a.has("Play Chess"));
    assert_eq!(a.high(), high, "one left");
    a.sit(&[], true);
    a.reads("Asks to play Chess: It's over.");
    assert_eq!(a.high(), high, "over");
    a.stands(PlayCardDto {
        until: OffsetDateTime::now_utc() - time::Duration::minutes(1),
        ..a.card.clone()
    });
    assert!(!a.has("Play Chess"));
    assert_eq!(a.high(), high, "too late");
}

/// It's lower only where nobody saw it become so.
#[gpui::test]
fn a_finished_card_is_one_line_once_the_channel_is_opened_anew(cx: &mut TestAppContext) {
    let mut a = asked(cx, false);
    let ada = a.ada.clone();
    a.sit(&[&ada], false);
    let high = a.high();
    a.sit(&[], true);
    assert_eq!(a.high(), high, "somebody may be reading under it");
    a.come_anew();
    assert!(
        a.high() < high - px(20.0),
        "{:?}, and {high:?} before",
        a.high()
    );
    assert_eq!(tree(a.app.cx).times_said("one before dinner?"), 1);
    a.app.tab_to("Play Chess again");
    a.app.press("enter");
    a.app.cx.run_until_parked();
    let open = tree(a.app.cx);
    assert!(
        open.has("Dialog", "Ask #games to play"),
        "{:#?}",
        open.nodes
    );
    let on = |n: &&crate::a11y_tree::A11yNode| n.toggled.as_deref() == Some("True");
    let chosen = open.with_role("RadioButton").into_iter().find(on);
    let label = chosen.and_then(|n| n.label.as_deref());
    assert_eq!(label, Some("Chess, for two"));
}

/// What the asker says is read, and what the server wrote for older apps isn't said twice.
#[gpui::test]
fn the_askers_words_are_on_the_card_once(cx: &mut TestAppContext) {
    let mut a = asked(cx, false);
    let words: &'static str = format!("play-words-{}", a.message).leak();
    let drawn = a.app.cx.debug_bounds(words).expect("the words");
    assert!(drawn.size.height < px(30.0), "one line: {drawn:?}");
    // The message says it all to a screen reader, by the line older apps show.
    assert_eq!(tree(a.app.cx).times_said("one before dinner?"), 1);
    assert!(a.has("Options for Chess"));
}

#[gpui::test]
fn play_by_keyboard_begins_it_in_that_channel_by_that_message(cx: &mut TestAppContext) {
    let mut a = asked(cx, false);
    let ada = a.ada.clone();
    a.sit(&[&ada], false);
    a.app.tab_to("Play Chess");
    a.app.press("enter");
    let (place, message) = (a.place(), a.message);
    let (shown, pressed) =
        (a.app).shell(|s, _, _| (s.client.shown_game(), s.client.play_pressed_on()));
    assert_eq!((shown, pressed), (Some(place), Some(message)));
    // There's no server to get it from: Play is there again.
    let game = place.game;
    let stopped = move |s: &mut Shell| matches!(s.client.game_now(game), GameNow::Stopped(_));
    assert!(a.app.until(stopped));
    assert!(a.has("Play Chess"));
}

#[gpui::test]
fn at_your_own_board_the_card_brings_it_up(cx: &mut TestAppContext) {
    let mut a = asked(cx, true);
    let me = a.app.shell(|s, _, _| s.client.user());
    a.sit(&[&me], false);
    let elsewhere = "You play it on another of your devices.";
    assert!(!a.has("Play Chess") && !a.has("Show Chess"));
    assert_eq!(tree(a.app.cx).times_said(elsewhere), 1);
    let place = a.place();
    a.app.shell(move |s, _, cx| {
        s.client.pretend_game_now(place.game, GameNow::Open);
        s.client.pretend_shown_game(Some(place));
        cx.notify();
    });
    // The line above the chat has one too.
    let id: &'static str = format!("play-go-{}", a.message).leak();
    assert!(a.app.cx.debug_bounds(id).is_some());
    assert!(a.has("Show Chess"));
}

#[gpui::test]
fn who_cant_play_reads_why_and_has_no_button(cx: &mut TestAppContext) {
    let mut a = asked(cx, false);
    let ada = a.ada.clone();
    a.sit(&[&ada], false);
    for (why, words) in [
        (NoGames::System, "Games run on Macs and Windows for now."),
        (NoGames::OldMacos, "or newer."),
        (NoGames::Waits, "They come by themselves."),
        (NoGames::Off, "They come back by themselves."),
    ] {
        a.app.shell(move |_, _, cx| {
            if cx.has_global::<Games>() {
                cx.remove_global::<Games>();
            }
            cx.set_global(why);
            cx.notify();
        });
        assert!(!a.has("Play Chess"), "{why:?}");
        let tree = tree(a.app.cx);
        let mut groups = tree.with_role("Group").into_iter();
        let says = |n: &crate::a11y_tree::A11yNode| {
            let label = n.label.as_deref().unwrap_or_default();
            label.starts_with("Asks to play Chess") && label.ends_with(words)
        };
        assert!(groups.any(says), "{why:?}: {:#?}", tree.nodes);
        let may = a
            .app
            .shell(|s, _, cx| s.may_ask_to_play_in(ComposeTarget::Channel, cx));
        assert!(!may, "nor ask");
    }
}

#[gpui::test]
fn a_right_click_has_the_same_in_words_and_the_asker_takes_it_back(cx: &mut TestAppContext) {
    let mut a = asked(cx, true);
    let id: &'static str = format!("play-{}", a.message).leak();
    let at = a.app.cx.debug_bounds(id).expect("the card").center();
    (a.app.cx).simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    (a.app.cx).simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    a.app.cx.run_until_parked();
    let open = tree(a.app.cx);
    assert!(open.has("MenuItem", "Play Chess"), "{:#?}", open.nodes);
    assert!(open.has("MenuItem", "Take it back"));
    a.app.cx.simulate_keystrokes("end enter");
    a.app.cx.run_until_parked();
    assert!(a.app.shell(|s, _, _| s.confirming.is_some()), "asked first");
}

#[gpui::test]
fn someone_elses_can_be_played_but_not_taken_back(cx: &mut TestAppContext) {
    let mut a = asked(cx, false);
    a.app.tab_to("Options for Chess");
    a.app.press("enter");
    let open = tree(a.app.cx);
    assert!(open.has("MenuItem", "Play Chess"));
    assert!(!open.has("MenuItem", "Take it back") && !open.has("MenuItem", "Delete"));
}

#[gpui::test]
fn whoever_is_invisible_is_asked_before_play_shows_them(cx: &mut TestAppContext) {
    let mut a = asked(cx, false);
    a.app
        .shell(|s, _, _| s.client.pretend_my_status(Presence::Invisible, None));
    a.app.tab_to("Play Chess");
    a.app.press("enter");
    let shown = |a: &mut Asked| a.app.shell(|s, _, _| s.client.shown_game());
    assert_eq!(shown(&mut a), None);
    let open = tree(a.app.cx);
    let seen = "People in #games see that you play, even though you're invisible.";
    let question = open.one("AlertDialog");
    assert_eq!(question.description.as_deref(), Some(seen));
    a.app.cx.simulate_keystrokes("enter");
    a.app.cx.run_until_parked();
    assert_eq!(shown(&mut a), Some(a.place()));
}

/// The game opened to sit there, and closes again: it's only played at a table.
#[gpui::test]
fn whoever_was_too_late_is_told_and_its_game_closes(cx: &mut TestAppContext) {
    for has_program in [true, false] {
        let mut a = asked(cx, false);
        let place = a.place();
        let mut chess = a.chess.clone();
        chess.program = has_program.then(yapp_domain::AppId::new);
        let asked = a.app.shell(move |s, _, cx| {
            s.client.pretend_games(vec![chess]);
            s.client.pretend_game_now(place.game, GameNow::Open);
            s.game_not_shown(place, &NotShown::NoPlace, cx);
            s.client.pretend_game_was_asked(place.game)
        });
        assert_eq!(a.toast().as_deref(), Some(NO_PLACE));
        assert_eq!(asked.len(), usize::from(has_program), "{asked:?}");
        assert_eq!(a.app.shell(|s, _, _| s.client.shown_game()), None);
    }
}

const NO_PLACE: &str = "No place is free there: somebody was quicker, or it's over.";

/// The place is asked for first: nothing of the game you're in ends before there is one.
#[gpui::test]
fn play_without_a_place_costs_you_no_game(cx: &mut TestAppContext) {
    // Another game, and the same one, with a program, in another channel.
    for same in [false, true] {
        let mut a = asked(cx, false);
        let ada = a.ada.clone();
        a.sit(&[&ada], false);
        let general = a.app.shell(|s, _, _| s.workspaces[0].channels[1].id);
        let chess = a.chess.id;
        let game = a.app.shell(move |s, _, _| {
            let games = s.client.games();
            let mut ids = games.iter().map(|game| game.id);
            ids.find(|id| (*id == chess) == same).unwrap()
        });
        let there = GamePlace {
            game,
            channel: general,
        };
        a.app.shell(move |s, _, _| {
            s.client.pretend_game_now(game, GameNow::Open);
            s.client.pretend_game_has_a_program(game);
            s.client.pretend_shown_game(Some(there));
        });
        a.app.cx.run_until_parked();
        a.app.tab_to("Play Chess");
        a.app.press("enter");
        // No server answers here.
        let said = "You have no place there: the server didn't answer. Try again.";
        (a.app).until(|s| s.toasts.showing().is_some_and(|(now, _)| now == said));
        assert_eq!(a.toast().as_deref(), Some(said), "{same}");
        let (shown, now, asked) = a.app.shell(move |s, _, _| {
            let asked = s.client.pretend_game_was_asked(game);
            (s.client.shown_game(), s.client.game_now(game), asked)
        });
        assert_eq!((shown, now), (Some(there), GameNow::Open), "{same}");
        assert!(asked.is_empty(), "{asked:?}");
        assert!(a.has("Play Chess"), "to try again");
    }
}

/// A low card is as low without a connection, and once it's back.
#[gpui::test]
fn a_low_card_stays_low_while_the_connection_is_away(cx: &mut TestAppContext) {
    let mut a = asked(cx, false);
    a.sit(&[], true);
    a.come_anew();
    let low = a.high();
    a.reads("Asks to play Chess: It's over.");
    a.away();
    a.reads("Asks to play Chess: Who's there shows once you're connected.");
    assert_eq!(a.high(), low, "away");
    a.sit(&[], true);
    assert_eq!(a.high(), low, "back");
    // Why you couldn't ask again stays under it too.
    a.app.shell(|_, _, cx| {
        cx.remove_global::<Games>();
        cx.set_global(NoGames::System);
        cx.notify();
    });
    let low = a.high();
    a.away();
    assert_eq!(a.high(), low, "away, with the reason");
}

/// So it is at the app's start: the messages are there before the server is.
#[gpui::test]
fn a_card_that_began_is_low_at_first_and_grows_if_somebody_sits_there(cx: &mut TestAppContext) {
    let mut a = asked(cx, false);
    let bo = a.bo.clone();
    a.sit(&[&bo], true);
    let high = a.high();
    a.away();
    assert_eq!(a.high(), high, "it was high before");
    a.come_anew();
    let low = a.high();
    assert!(low < high - px(20.0), "{low:?} and {high:?}");
    a.sit(&[], true);
    assert_eq!(a.high(), low, "over");
    a.sit(&[&bo], true);
    assert_eq!(a.high(), high, "played after all");
}

#[gpui::test]
fn its_offered_where_people_can_be_asked_and_nowhere_else(cx: &mut TestAppContext) {
    let mut a = asked(cx, false);
    let offered = |a: &mut Asked, target| {
        a.app.shell(move |s, _, cx| {
            let may = s.may_ask_to_play_in(target, cx);
            let commands = s.commands_in(target, cx);
            let listed = commands.builtins.iter().any(|b| b.name == "play");
            assert_eq!(listed, may, "/play goes with it");
            may
        })
    };
    assert!(offered(&mut a, ComposeTarget::Channel));
    assert!(!offered(&mut a, ComposeTarget::Thread));
    let news = a.app.shell(|s, _, _| {
        let (studio, news) = (s.workspaces[0].id, s.workspaces[0].channels[2].id);
        let read_only = not_for_you(ChannelUse::Post);
        s.client.pretend_access(studio, news, read_only);
        news
    });
    let games = a.channel;
    a.app.shell(move |s, _, cx| s.select_channel(news, cx));
    assert!(!offered(&mut a, ComposeTarget::Channel), "only some write");
    a.app.shell(move |s, _, cx| s.select_channel(games, cx));
    a.app.shell(|s, _, _| {
        let mut alone = game("Patience");
        alone.places = Some(1);
        s.client.pretend_games(vec![alone]);
    });
    assert!(
        !offered(&mut a, ComposeTarget::Channel),
        "nobody could join"
    );
    a.app.shell(|s, _, _| {
        s.client.pretend_games(vec![game("2048")]);
        s.client.pretend_play_cards(false);
    });
    assert!(!offered(&mut a, ComposeTarget::Channel), "an older server");
    a.app.shell(|s, window, cx| s.ask_to_play("", window, cx));
    assert!(!a.app.shell(|s, _, _| s.has_modal()));
}

#[gpui::test]
fn the_dialog_works_by_keyboard_and_says_who_sees_it(cx: &mut TestAppContext) {
    let mut a = asked(cx, false);
    a.app.shell(|s, window, cx| s.ask_to_play("", window, cx));
    a.app.cx.run_until_parked();
    let open = tree(a.app.cx);
    assert!(
        open.has("Dialog", "Ask #games to play"),
        "{:#?}",
        open.nodes
    );
    let sees = "People in #games see that you play. The game opens for you, and others can join for an hour.";
    assert!(open.has("Status", sees));
    let chosen = |a: &mut Asked| {
        let tree = tree(a.app.cx);
        let on = |n: &&crate::a11y_tree::A11yNode| n.toggled.as_deref() == Some("True");
        let games = tree.with_role("RadioButton");
        games.into_iter().find(on).and_then(|n| n.label.clone())
    };
    assert_eq!(chosen(&mut a).as_deref(), Some("Chess, for two"));
    a.app.cx.simulate_keystrokes("down");
    assert_eq!(chosen(&mut a).as_deref(), Some("2048, a board each"));
    // No server hears it: that's said, and what was chosen stays.
    a.app.cx.simulate_keystrokes("enter");
    // The window under it says so of its own things too.
    let says_so = |cx: &mut gpui::VisualTestContext| {
        let now = tree(cx);
        let mut inside = now.children_of(now.one("Dialog"));
        while let Some(node) = inside.pop() {
            if node.role == "Alert" {
                return true;
            }
            inside.extend(now.children_of(node));
        }
        false
    };
    let said = run_jobs_until(&a.app.rt, a.app.cx, says_so);
    assert!(said, "nothing says so: {:#?}", tree(a.app.cx).nodes);
    assert_eq!(chosen(&mut a).as_deref(), Some("2048, a board each"));
    a.app.cx.simulate_keystrokes("escape");
    a.app.cx.run_until_parked();
    assert!(!a.app.shell(|s, _, _| s.has_modal()));
}

/// Words changed after an answer that got lost are asked anew, and the same ones aren't.
#[gpui::test]
fn asking_the_same_again_asks_once_and_other_words_are_another_message(cx: &mut TestAppContext) {
    let mut a = asked(cx, false);
    let (chess, other) = (a.chess.id, GameId::new());
    a.app.shell(move |s, window, cx| {
        s.ask_to_play("", window, cx);
        let dialog = (s.modal_view::<asking::AskToPlay>(ModalKind::AskToPlay)).unwrap();
        dialog.update(cx, |d, _| {
            let first = d.key(chess, "one more?");
            assert_ne!(d.key(chess, "one more, Bo?"), first);
            assert_ne!(d.key(other, "one more?"), first);
            assert_eq!(d.key(chess, "one more?"), first);
        });
    });
}

#[gpui::test]
fn once_the_chosen_game_is_gone_nothing_is_chosen(cx: &mut TestAppContext) {
    let mut a = asked(cx, false);
    a.app.shell(|s, window, cx| s.ask_to_play("", window, cx));
    a.app.cx.run_until_parked();
    let on = |a: &mut Asked| {
        let tree = tree(a.app.cx);
        let on = |n: &&crate::a11y_tree::A11yNode| n.toggled.as_deref() == Some("True");
        let label = tree.with_role("RadioButton").into_iter().find(on);
        label.and_then(|n| n.label.clone())
    };
    assert_eq!(on(&mut a).as_deref(), Some("Chess, for two"));
    a.app.shell(|s, _, cx| {
        s.client.pretend_games(vec![game("2048"), game("Lantern")]);
        s.redraw_modal(cx);
    });
    a.app.cx.run_until_parked();
    assert_eq!(on(&mut a), None);
    a.app.cx.simulate_keystrokes("enter");
    a.app.run_jobs();
    let open = tree(a.app.cx);
    assert!(open.has("Dialog", "Ask #games to play"));
    let said = open.with_role("Alert").len();
    a.app.cx.simulate_keystrokes("down");
    assert!(on(&mut a).is_some(), "yours to choose");
    a.app.cx.simulate_keystrokes("enter");
    let asked = |cx: &mut gpui::VisualTestContext| tree(cx).with_role("Alert").len() > said;
    assert!(run_jobs_until(&a.app.rt, a.app.cx, asked), "now it asked");
}

#[gpui::test]
fn a_named_game_is_chosen_and_the_rest_is_what_you_say(cx: &mut TestAppContext) {
    let mut a = asked(cx, false);
    a.app
        .shell(|s, window, cx| s.ask_to_play("20 who's in?", window, cx));
    a.app.cx.run_until_parked();
    let tree = tree(a.app.cx);
    let on = |n: &&crate::a11y_tree::A11yNode| n.toggled.as_deref() == Some("True");
    let chosen = tree.with_role("RadioButton").into_iter().find(on);
    let label = chosen.and_then(|n| n.label.as_deref());
    assert_eq!(label, Some("2048, a board each"));
    let field = tree.labelled("Add a message (optional)");
    assert_eq!(field.value.as_deref(), Some("who's in?"));
    assert_eq!(tree.focus.as_ref(), Some(&field.key), "to go on writing");
}

#[gpui::test]
fn whoever_asked_sits_down_unless_they_play_something_else(cx: &mut TestAppContext) {
    let mut a = asked(cx, true);
    let (place, message) = (a.place(), a.message);
    let waits = move |s: &mut Shell, window: &mut Window, cx: &mut Context<Shell>| {
        s.wait_at_the_board(place, message, window, cx);
        (s.client.shown_game(), s.client.play_pressed_on())
    };
    let other = GamePlace {
        game: GameId::new(),
        channel: a.channel,
    };
    let sits = a.app.shell(move |s, window, cx| {
        s.client.pretend_game_now(other.game, GameNow::Open);
        s.client.pretend_shown_game(Some(other));
        waits(s, window, cx)
    });
    assert_eq!(sits, (Some(other), None), "not taken from it");
    let said = "They're asked. Press Play on your message once you're ready.";
    assert_eq!(a.toast().as_deref(), Some(said));
    let sits = a.app.shell(move |s, window, cx| {
        s.client.pretend_game_now(other.game, GameNow::Closed);
        s.client.pretend_shown_game(None);
        waits(s, window, cx)
    });
    assert_eq!(sits, (Some(place), Some(message)));
}

#[gpui::test]
fn the_list_of_games_asks_too(cx: &mut TestAppContext) {
    let mut a = asked(cx, false);
    a.app.shell(|s, window, cx| s.open_games(window, cx));
    a.app.cx.run_until_parked();
    a.app.tab_to("Ask #games…: Chess");
    a.app.press("enter");
    a.app.cx.run_until_parked();
    let open = tree(a.app.cx);
    assert!(
        open.has("Dialog", "Ask #games to play"),
        "{:#?}",
        open.nodes
    );
}

/// In a narrow window everything on the card is still there.
#[gpui::test]
fn in_a_narrow_window_the_card_keeps_its_button(cx: &mut TestAppContext) {
    let a = asked(cx, false);
    a.app.cx.simulate_resize(size(px(420.0), px(500.0)));
    a.app.cx.run_until_parked();
    let go: &'static str = format!("play-go-{}", a.message).leak();
    let card: &'static str = format!("play-{}", a.message).leak();
    let button = a.app.cx.debug_bounds(go).expect("the button");
    let card = a.app.cx.debug_bounds(card).expect("the card");
    assert!(card.contains(&button.origin) && card.contains(&button.bottom_right()));
    assert!(card.right() <= px(420.0), "{card:?}");
}

#[gpui::test]
fn in_a_narrow_window_the_reason_stays_on_the_card(cx: &mut TestAppContext) {
    let mut a = asked(cx, true);
    let me = a.app.shell(|s, _, _| s.client.user());
    a.sit(&[&me], false);
    a.app.cx.simulate_resize(size(px(380.0), px(500.0)));
    a.app.cx.run_until_parked();
    let why: &'static str = format!("play-why-{}", a.message).leak();
    let card: &'static str = format!("play-{}", a.message).leak();
    let why = a.app.cx.debug_bounds(why).expect("the reason");
    let card = a.app.cx.debug_bounds(card).expect("the card");
    assert!(why.right() < card.right(), "{why:?} on {card:?}");
}
