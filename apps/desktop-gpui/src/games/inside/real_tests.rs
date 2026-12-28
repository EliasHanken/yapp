//! What a game's own program hears of its place, your keys and the pointer, and what is done
//! with its picture. The picture and the program are pretended; the window is a real one.

use std::time::Duration;

use gpui::{EntityInputHandler as _, Modifiers, MouseDownEvent, ScrollEvent, WindowVisibility};
use serde_json::{Value, json};
use yapp_client_core::VoiceInput;
use yapp_client_core::game_inside::PictureId;

use super::*;
use crate::games::inside::real::TO_COME;
use crate::games::inside::real::picture::{CanBe, repeats, strikes};
use crate::lifecycle::PutAway;

/// The key E, as the system numbers it.
const E: u16 = 14;

fn real(cx: &mut TestAppContext) -> Table<'_> {
    let mut t = table(cx);
    t.o.cx.update(|_, cx| crate::games::pretend_real_inside(cx));
    t.o.bring_to_front();
    t
}

fn picture(number: u32) -> Option<PictureId> {
    PictureId::new(number)
}

impl Table<'_> {
    fn has_picture(&mut self, picture: Option<PictureId>) {
        let game = self.game.id;
        self.o
            .shell(move |s, _, _| s.client.pretend_game_picture(game, picture, false));
        self.o.cx.run_until_parked();
    }

    /// You press Play, and its picture comes as it opens.
    fn plays(&mut self) {
        let place = self.place();
        self.o.shell(move |s, _, cx| {
            s.client.pretend_shown_game(Some(place));
            s.client.pretend_game_now(place.game, GameNow::Opening);
            s.game_begins(place, cx);
        });
        self.has_picture(picture(7));
        self.goes(GameNow::Open);
        assert!(self.large());
    }

    fn in_a_call_with_a_picture(&mut self) {
        self.goes(GameNow::Opening);
        self.has_picture(picture(7));
        self.in_a_call();
        self.o.bring_to_front();
        self.o.cx.run_until_parked();
        assert!(self.shown().is_some());
    }

    fn place(&self) -> GamePlace {
        GamePlace {
            game: self.game.id,
            channel: self.chess,
        }
    }

    fn lantern(&mut self) -> GamePlace {
        self.o.shell(|s, _, _| {
            let games = s.client.games();
            let lantern = games.iter().find(|g| g.name.as_str() == "Lantern");
            GamePlace {
                game: lantern.unwrap().id,
                channel: s.channel.unwrap(),
            }
        })
    }

    fn waits(&mut self, time: Duration) {
        self.o.cx.executor().advance_clock(time);
        self.o.cx.run_until_parked();
    }

    /// What its program was asked since the last time.
    fn heard(&mut self) -> Vec<Value> {
        let game = self.game.id;
        let asked = (self.o).shell(move |s, _, _| s.client.pretend_game_was_asked(game));
        let read = |line: &String| match line.split_once(' ') {
            Some((word, said)) => json!({ word: serde_json::from_str::<Value>(said).unwrap() }),
            None => json!(line),
        };
        asked.iter().map(read).collect()
    }

    /// The same, of `what` alone.
    fn heard_of(&mut self, what: &str) -> Vec<Value> {
        let said = |line: Value| find(&line, what).cloned();
        self.heard().into_iter().filter_map(said).collect()
    }

    fn shown(&mut self) -> Option<PictureId> {
        self.o.shell(|s, _, _| s.shown_picture())
    }

    /// `key` goes down.
    fn strikes(&mut self, key: &'static str, code: u16, text: &str) {
        strikes(code, text, key.starts_with("cmd-"));
        self.o.cx.simulate_keystrokes(key);
    }
}

/// What `line` says of `what`, however deep.
fn find<'a>(line: &'a Value, what: &str) -> Option<&'a Value> {
    let map = line.as_object()?;
    map.get(what)
        .or_else(|| map.values().find_map(|inner| find(inner, what)))
}

#[gpui::test]
fn it_stands_where_its_picture_is_drawn(cx: &mut TestAppContext) {
    let mut t = real(cx);
    t.plays();
    assert_eq!(t.shown(), picture(7));
    let area = t.at("game-cover");
    let places = t.heard_of("place");
    let place = places.last().expect("it was told");
    assert_eq!(place["width"], json!(f64::from(f32::from(area.size.width))));
    assert_eq!(
        place["height"],
        json!(f64::from(f32::from(area.size.height)))
    );
    // The same again is nothing new.
    t.o.shell(|_, _, cx| cx.notify());
    t.o.cx.run_until_parked();
    assert_eq!(t.heard(), Vec::<Value>::new());
    t.o.cx.simulate_resize(size(px(1000.0), px(700.0)));
    t.o.cx.run_until_parked();
    let after = t.heard_of("place");
    assert_eq!(after.len(), 1, "{after:?}");
    assert_ne!(&after[0], place);
}

/// Only what is seen moves and sounds.
#[gpui::test]
fn it_stands_still_while_nobody_sees_it(cx: &mut TestAppContext) {
    let mut t = real(cx);
    t.plays();
    assert_eq!(t.heard_of("shown").last(), Some(&json!(true)));
    t.goes_to(t.general);
    assert_eq!(t.heard_of("shown"), [json!(false)], "put away");
    t.goes_to(t.chess);
    assert_eq!(t.heard_of("shown"), [json!(true)]);
    let cases = [WindowVisibility::Hidden, WindowVisibility::Visible];
    for (sight, seen) in cases.into_iter().zip([false, true]) {
        t.o.cx.simulate_visibility_change(sight);
        t.o.cx.run_until_parked();
        assert_eq!(t.heard_of("shown"), [json!(seen)]);
    }
    t.o.cx.update(|_, cx| cx.set_global(PutAway::ScreenLocked));
    t.o.cx.run_until_parked();
    assert_eq!(t.heard_of("shown"), [json!(false)], "locked");
}

#[gpui::test]
fn it_has_the_keys_only_while_yapp_is_in_front(cx: &mut TestAppContext) {
    let mut t = real(cx);
    t.plays();
    assert_eq!(t.heard_of("keys"), Vec::<Value>::new(), "never by itself");
    t.clicks_it();
    assert_eq!(t.heard_of("keys"), [json!(true)]);
    t.o.cx.deactivate_window();
    t.o.cx.run_until_parked();
    assert_eq!(t.heard_of("keys"), [json!(false)]);
    t.o.bring_to_front();
    t.o.cx.run_until_parked();
    assert_eq!(t.heard_of("keys"), [json!(true)]);
    t.o.shell(|s, window, cx| s.run_command(Command::Games, window, cx));
    t.o.cx.run_until_parked();
    assert_eq!(t.heard_of("keys"), [json!(false)], "under a dialog");
    t.o.press("escape");
    t.o.cx.run_until_parked();
    assert_eq!(t.heard_of("keys"), Vec::<Value>::new(), "not by itself");
    t.o.press("enter");
    assert_eq!(t.heard_of("keys"), [json!(true)]);
    t.o.press("escape");
    assert_eq!(t.heard_of("keys"), [json!(false)]);
}

#[gpui::test]
fn it_hears_its_keys_and_none_of_yours(cx: &mut TestAppContext) {
    let mut t = real(cx);
    t.plays();
    t.strikes("e", E, "e");
    assert_eq!(t.heard_of("key"), Vec::<Value>::new(), "you write");
    t.o.tab_to(PLACE);
    t.strikes("e", E, "e");
    assert_eq!(t.heard_of("key"), Vec::<Value>::new(), "not given yet");
    t.clicks_it();
    t.heard();
    t.strikes("e", E, "e");
    t.o.comes_up("e");
    let keys = t.heard_of("key");
    let acts: Vec<_> = keys.iter().map(|key| key["press"].clone()).collect();
    assert_eq!(acts, [json!("down"), json!("up")]);
    assert_eq!(keys[0]["code"], json!(E));
    assert_eq!(keys[0]["text"], json!("e"));
    // Escape and what goes with ⌘ are ours.
    t.strikes("cmd-e", E, "e");
    t.strikes("escape", 53, "\u{1b}");
    t.o.comes_up("escape");
    assert_eq!(t.heard_of("key"), Vec::<Value>::new());
    t.strikes("f", 3, "f");
    assert_eq!(t.heard_of("key"), Vec::<Value>::new(), "you write again");
}

/// For a key that types nothing GPUI never says that it's held: only the system does.
#[gpui::test]
fn an_arrow_thats_held_is_repeated(cx: &mut TestAppContext) {
    const LEFT: u16 = 123;
    let mut t = real(cx);
    t.plays();
    t.clicks_it();
    t.heard();
    t.strikes("left", LEFT, "");
    for _ in 0..2 {
        repeats(LEFT);
        t.o.cx.simulate_keystrokes("left");
    }
    t.o.comes_up("left");
    let keys = t.heard_of("key");
    let acts: Vec<_> = keys.iter().map(|key| key["press"].clone()).collect();
    assert_eq!(acts, ["down", "again", "again", "up"]);
}

/// macOS doesn't say that a key came up while ⌘ is down.
#[gpui::test]
fn command_ends_what_the_game_holds(cx: &mut TestAppContext) {
    let mut t = real(cx);
    t.plays();
    t.clicks_it();
    t.strikes("e", E, "e");
    t.heard();
    t.o.cx.simulate_modifiers_change(Modifiers::command());
    t.o.cx.run_until_parked();
    let keys = t.heard_of("key");
    assert_eq!(keys.len(), 1, "{keys:?}");
    assert_eq!(
        (&keys[0]["press"], &keys[0]["code"]),
        (&json!("up"), &json!(E))
    );
}

#[gpui::test]
fn it_hears_the_pointer_over_its_place_alone(cx: &mut TestAppContext) {
    let mut t = real(cx);
    t.plays();
    t.heard();
    let area = t.at("game-cover");
    let none = Modifiers::none();
    let bar = t.at("game-foot").center();
    press(&mut t.o, bar, 1);
    assert_eq!(t.heard_of("mouse"), Vec::<Value>::new(), "ours");

    let within = area.origin + gpui::point(px(20.0), px(30.0));
    t.o.cx.simulate_mouse_down(within, MouseButton::Left, none);
    let pressed = t.heard();
    let order: Vec<_> = pressed
        .iter()
        .filter_map(|line| {
            ["keys", "mouse"]
                .into_iter()
                .find(|w| find(line, w).is_some())
        })
        .collect();
    assert_eq!(order, ["keys", "mouse"], "the keys come first");
    let mouse = find(pressed.last().unwrap(), "mouse").unwrap();
    assert_eq!(mouse["at"], json!({"x": 20.0, "y": 30.0}));
    // Dragged out of it, and let go there.
    t.o.cx.simulate_mouse_move(bar, MouseButton::Left, none);
    t.o.cx.simulate_mouse_up(bar, MouseButton::Left, none);
    let acts: Vec<_> = t
        .heard_of("mouse")
        .iter()
        .map(|m| m["act"].clone())
        .collect();
    assert_eq!(acts, [json!("move"), json!({"up": ["left", 1]})]);
    t.o.cx.simulate_mouse_move(bar, None, none);
    assert_eq!(t.heard_of("mouse"), Vec::<Value>::new());
}

/// GPUI makes a Ctrl-click the right button's press, and says that the left one came up if Ctrl
/// did first.
#[gpui::test]
fn a_button_whose_end_goes_unsaid_ends_with_the_next_move(cx: &mut TestAppContext) {
    let mut t = real(cx);
    t.plays();
    t.clicks_it();
    t.heard();
    let (middle, bar) = (t.at("game-cover").center(), t.at("game-foot").center());
    let none = Modifiers::none();
    t.o.cx.simulate_mouse_down(middle, MouseButton::Right, none);
    t.o.cx.simulate_mouse_up(middle, MouseButton::Left, none);
    t.heard();
    t.o.cx.simulate_mouse_move(bar, None, none);
    let acts: Vec<_> = (t.heard_of("mouse").iter())
        .map(|mouse| mouse["act"].clone())
        .collect();
    assert_eq!(acts, [json!({"up": ["right", 1]}), json!("move")]);
    t.o.cx.simulate_mouse_move(bar, None, none);
    assert_eq!(t.heard_of("mouse"), Vec::<Value>::new());
}

/// A dialog lies over it: what is pressed there is no business of the game's.
#[gpui::test]
fn it_hears_nothing_of_what_lies_over_it(cx: &mut TestAppContext) {
    let mut t = real(cx);
    t.plays();
    t.clicks_it();
    let middle = t.at("game-cover").center();
    t.o.shell(|s, window, cx| s.run_command(Command::Games, window, cx));
    t.o.cx.run_until_parked();
    t.heard();
    t.o.cx.simulate_mouse_move(middle, None, Modifiers::none());
    press(&mut t.o, middle, 1);
    t.strikes("e", E, "e");
    let heard = t.heard();
    let of = |what| heard.iter().any(|line| find(line, what).is_some());
    assert!(!of("key") && !of("scroll"), "{heard:?}");
    let pressed = heard.iter().filter_map(|line| find(line, "mouse"));
    assert!(pressed.into_iter().all(|m| m["act"] == "move"), "{heard:?}");
}

/// The click that brings YAPP to the front plays nothing.
#[gpui::test]
fn the_first_click_only_gives_the_keys(cx: &mut TestAppContext) {
    let mut t = real(cx);
    t.plays();
    t.heard();
    let position = t.at("game-cover").center();
    t.o.cx.simulate_event(MouseDownEvent {
        position,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: true,
    });
    t.o.cx.run_until_parked();
    assert!(shows(&mut t.o, "keys-to-game"));
    assert_eq!(t.heard_of("mouse"), Vec::<Value>::new());
}

#[gpui::test]
fn the_right_button_is_the_games_once_it_has_the_keys(cx: &mut TestAppContext) {
    let mut t = real(cx);
    t.plays();
    t.heard();
    let middle = t.at("game-cover").center();
    let right = |t: &mut Table<'_>| {
        let none = Modifiers::none();
        t.o.cx.simulate_mouse_down(middle, MouseButton::Right, none);
        t.o.cx.simulate_mouse_up(middle, MouseButton::Right, none);
        t.o.cx.run_until_parked();
        t.o.shell(|s, _, _| s.tile_menu.target().is_some())
    };
    assert!(right(&mut t), "our menu");
    assert_eq!(t.heard_of("mouse"), Vec::<Value>::new());
    t.o.press("escape");
    t.clicks_it();
    t.heard();
    assert!(!right(&mut t));
    assert_eq!(t.heard_of("mouse").len(), 2);
}

/// Without a picture it has its own window, and that one comes to the front if you still wait.
#[gpui::test]
fn without_a_picture_it_has_its_own_window(cx: &mut TestAppContext) {
    for wrote in [false, true] {
        let mut t = real(cx);
        let place = t.place();
        t.o.shell(move |s, _, cx| {
            s.client.pretend_shown_game(Some(place));
            s.client.pretend_game_now(place.game, GameNow::Opening);
            s.game_begins(place, cx);
        });
        t.o.cx.run_until_parked();
        assert!(t.large());
        assert!(t.has("Status", "Opening Chess…"));
        if wrote {
            t.o.press("a");
        }
        t.heard();
        t.goes(GameNow::Open);
        assert!(!t.large());
        assert_eq!(t.heard().contains(&json!("show")), !wrote);
        let row = t.row("You and Bo are playing Chess. In its own window");
        assert_eq!(row, ["Show Chess", "Put Chess back", "Leave Chess"]);
        // One press, and it's here after all.
        t.o.tab_to("Put Chess back");
        t.o.press("enter");
        assert_eq!(t.heard_of("in").len(), 1, "with its place");
        t.has_picture(picture(7));
        assert!(t.large());
        assert_eq!(t.shown(), picture(7));
    }
}

/// An input method writes without a key YAPP hears of, and nothing you scroll is one either.
#[gpui::test]
fn its_own_window_stays_behind_once_you_go_on(cx: &mut TestAppContext) {
    type GoesOn = fn(&mut Table<'_>);
    let ways: [(&str, GoesOn); 2] = [
        ("writing", |t| {
            t.o.shell(|s, window, cx| {
                let input = s.composer.input.clone();
                input.update(cx, |input, cx| {
                    input.replace_and_mark_text_in_range(None, "に", None, window, cx)
                });
            });
        }),
        ("scrolling", |t| {
            let position = t.at("large-game").center();
            t.o.cx.simulate_event(ScrollEvent {
                position,
                ..Default::default()
            });
        }),
    ];
    for (how, goes_on) in ways {
        let mut t = real(cx);
        let place = t.place();
        t.o.shell(move |s, _, cx| {
            s.client.pretend_game_now(place.game, GameNow::Opening);
            s.game_begins(place, cx);
        });
        t.o.cx.run_until_parked();
        goes_on(&mut t);
        t.o.cx.run_until_parked();
        t.heard();
        t.goes(GameNow::Open);
        assert!(!t.large());
        assert!(!t.heard().contains(&json!("show")), "{how}");
    }
}

#[gpui::test]
fn put_back_it_has_a_while_to_come(cx: &mut TestAppContext) {
    for comes in [true, false] {
        let mut t = real(cx);
        t.you_sit();
        t.plays();
        t.o.tab_to("Pop out");
        t.o.press("enter");
        assert!(!t.large());
        assert_eq!(t.shown(), None, "nothing of it is left here");
        assert!(t.heard().contains(&json!("out")));
        t.o.tab_to("Put Chess back");
        t.o.press("enter");
        assert!(t.large());
        assert_eq!(t.heard_of("in").len(), 1, "with its place");
        t.waits(Duration::from_secs(6));
        assert!(
            t.large(),
            "its window may have to leave the full screen first"
        );
        t.waits((TO_COME - Duration::from_millis(100)).saturating_sub(Duration::from_secs(6)));
        assert!(t.large());
        if comes {
            t.has_picture(picture(8));
        }
        t.waits(Duration::from_millis(200));
        assert_eq!(t.large(), comes);
        assert_eq!(t.shown(), picture(8).filter(|_| comes));
        assert_eq!(t.heard().contains(&json!("out")), !comes);
    }
}

/// The first really gets a window, and only once the second is there.
#[gpui::test]
fn the_first_game_goes_out_as_the_second_comes(cx: &mut TestAppContext) {
    for comes in [true, false] {
        let mut t = real(cx);
        t.plays();
        t.heard();
        let place = t.lantern();
        t.o.shell(move |s, _, cx| {
            s.client.pretend_game_now(place.game, GameNow::Opening);
            s.game_begins(place, cx);
        });
        t.o.cx.run_until_parked();
        assert_eq!(t.shown(), picture(7));
        t.o.shell(move |s, _, _| {
            if comes {
                (s.client).pretend_game_picture(place.game, picture(9), false);
            }
            s.client.pretend_game_now(place.game, GameNow::Open);
        });
        t.o.cx.run_until_parked();
        assert_eq!(t.heard().contains(&json!("out")), comes);
        assert_eq!(t.shown(), picture(if comes { 9 } else { 7 }));
    }
}

/// The second has a window already and is asked in: the first stays until it comes.
#[gpui::test]
fn the_second_game_may_come_from_a_window_of_its_own(cx: &mut TestAppContext) {
    for comes in [true, false] {
        let mut t = real(cx);
        t.plays();
        t.heard();
        let place = t.lantern();
        t.o.shell(move |s, _, cx| {
            s.client.pretend_game_now(place.game, GameNow::Open);
            s.game_begins(place, cx);
        });
        t.waits(TO_COME - Duration::from_millis(100));
        assert_eq!(t.shown(), picture(7));
        assert!(!t.heard().contains(&json!("out")));
        if comes {
            t.o.shell(move |s, _, _| {
                (s.client).pretend_game_picture(place.game, picture(9), false);
            });
        }
        t.waits(Duration::from_millis(200));
        assert_eq!(t.heard().contains(&json!("out")), comes);
        assert_eq!(t.shown(), picture(if comes { 9 } else { 7 }));
    }
}

/// The first has the keys until they go elsewhere, and hears that, though the second is on its
/// way.
#[gpui::test]
fn the_first_game_hears_that_it_lost_the_keys(cx: &mut TestAppContext) {
    let mut t = real(cx);
    t.plays();
    t.clicks_it();
    assert_eq!(t.heard_of("keys").last(), Some(&json!(true)));
    let place = t.lantern();
    t.o.shell(move |s, window, cx| {
        s.client.pretend_game_now(place.game, GameNow::Open);
        s.game_begins(place, cx);
        s.focus_composer(window, cx);
    });
    t.o.cx.run_until_parked();
    assert_eq!(t.heard_of("keys"), [json!(false)]);
}

/// It began anew, and nobody drew while it was closed: this program knows nothing yet.
#[gpui::test]
fn a_new_program_is_told_all_of_it_again(cx: &mut TestAppContext) {
    let mut t = real(cx);
    t.plays();
    t.clicks_it();
    t.strikes("e", E, "e");
    t.heard();
    t.has_picture(picture(8));
    assert_eq!(t.heard_of("shown"), [json!(true)]);
    t.o.shell(|_, _, cx| cx.notify());
    assert_eq!(t.heard(), Vec::<Value>::new(), "once");
    t.o.comes_up("e");
    assert_eq!(
        t.heard(),
        Vec::<Value>::new(),
        "the last one had that press"
    );
}

/// A game with a program closes and begins anew where others see it now. It's still the one you
/// popped out.
#[gpui::test]
fn one_that_begins_anew_elsewhere_is_yours_there(cx: &mut TestAppContext) {
    for out in [true, false] {
        let mut t = real(cx);
        t.plays();
        if out {
            t.o.tab_to("Pop out");
            t.o.press("enter");
        }
        let (game, general) = (t.game.id, t.general);
        t.goes_to(general);
        t.o.shell(move |s, _, cx| {
            s.client.pretend_game_has_a_program(game);
            let place = GamePlace {
                game,
                channel: general,
            };
            s.client.pretend_shown_game(None);
            s.game_begins(place, cx);
        });
        t.goes(GameNow::Closed);
        t.waits(TO_COME * 2);
        t.o.shell(move |s, _, _| {
            s.client.pretend_shown_game(Some(GamePlace {
                game,
                channel: general,
            }))
        });
        t.goes(GameNow::Opening);
        if !out {
            t.has_picture(picture(8));
        }
        t.goes(GameNow::Open);
        assert_eq!(t.large(), !out);
        if out {
            let row = t.row("You are playing Chess. In its own window");
            assert_eq!(row, ["Show Chess", "Put Chess back", "Leave Chess"]);
        }
    }
}

/// You leave while the old one closes: what still opens isn't what you wait for.
#[gpui::test]
fn left_while_it_begins_anew_it_takes_no_place(cx: &mut TestAppContext) {
    let mut t = real(cx);
    t.plays();
    let place = GamePlace {
        channel: t.general,
        ..t.place()
    };
    t.goes_to(t.general);
    t.o.shell(move |s, window, cx| {
        s.client.pretend_game_has_a_program(place.game);
        s.client.pretend_shown_game(None);
        s.game_begins(place, cx);
        s.leave_your_game(window, cx);
    });
    t.goes(GameNow::Closed);
    t.goes(GameNow::Opening);
    assert!(!t.large());
}

/// Each has its own time, and only the one you pressed Play for comes to the front.
#[gpui::test]
fn neither_of_two_that_dont_come_is_waited_for_longer(cx: &mut TestAppContext) {
    let mut t = real(cx);
    t.you_sit();
    t.plays();
    t.o.tab_to("Pop out");
    t.o.press("enter");
    t.o.tab_to("Put Chess back");
    t.o.press("enter");
    assert!(t.large());
    t.waits(TO_COME / 2);
    let place = t.lantern();
    t.o.shell(move |s, _, cx| {
        s.client.pretend_game_now(place.game, GameNow::Open);
        s.game_begins(place, cx);
    });
    t.heard();
    t.waits(TO_COME / 2 + Duration::from_millis(100));
    let heard = t.heard();
    assert!(heard.contains(&json!("out")), "{heard:?}");
    assert!(!heard.contains(&json!("show")), "{heard:?}");
    t.waits(TO_COME / 2);
    assert!(!t.large(), "nothing stays on its way");
    let asked =
        t.o.shell(move |s, _, _| s.client.pretend_game_was_asked(place.game));
    assert!(asked.iter().any(|line| line == "show"), "{asked:?}");
}

#[gpui::test]
fn a_page_that_doesnt_answer_is_asked_about_in_our_line(cx: &mut TestAppContext) {
    let mut t = real(cx);
    t.plays();
    let game = t.game.id;
    let busy = |t: &mut Table<'_>, busy| {
        t.o.shell(move |s, _, _| s.client.pretend_game_picture(game, picture(7), busy));
        t.o.cx.run_until_parked();
    };
    let (foot, cover) = (t.at("game-foot"), t.at("game-cover"));
    busy(&mut t, true);
    assert!(t.has("Alert", "Chess doesn't answer."));
    assert_eq!((t.at("game-foot"), t.at("game-cover")), (foot, cover));
    t.o.tab_to("Wait for Chess");
    t.o.press("enter");
    assert!(!t.has("Alert", "Chess doesn't answer."));
    // The next time it's asked again.
    busy(&mut t, false);
    busy(&mut t, true);
    t.heard();
    t.o.tab_to("Close Chess");
    t.o.press("enter");
    assert!(t.heard().contains(&json!("leave")));
}

/// Its press reaches YAPP before the game, and so does its end.
#[gpui::test]
fn the_microphone_closes_with_its_key(cx: &mut TestAppContext) {
    type Between = fn(&mut Table<'_>);
    let between: [(&str, Between); 5] = [
        ("nothing", |_| {}),
        ("the game gets the keys", |t| t.clicks_it()),
        ("Escape", |t| t.o.press("escape")),
        ("a dialog", |t| {
            t.o.shell(|s, window, cx| s.run_command(Command::Games, window, cx));
            t.o.cx.run_until_parked();
        }),
        ("another key is chosen", |t| {
            let client = t.o.shell(|s, _, _| s.client.clone());
            let chosen = client.set_push_to_talk_key(Some("b"));
            t.o.rt.block_on(chosen).unwrap();
        }),
    ];
    for (what, between) in between {
        for given in [true, false] {
            let mut t = real(cx);
            t.in_a_call_with_a_picture();
            let client = t.o.shell(|s, _, _| s.client.clone());
            t.o.rt.block_on(async {
                client.set_push_to_talk_key(Some("v")).await.unwrap();
                (client.set_voice_input(VoiceInput::PushToTalk).await).unwrap();
            });
            if given {
                t.clicks_it();
            }
            t.heard();
            t.strikes("v", 9, "v");
            assert!(client.mic_open(), "{what}");
            between(&mut t);
            t.o.comes_up("v");
            assert!(!client.mic_open(), "{what}, given: {given}");
            assert_eq!(t.heard_of("key"), Vec::<Value>::new(), "{what}");
        }
    }
}

/// The window or the screen goes: its end may never come.
#[gpui::test]
fn the_microphone_closes_as_yapp_leaves_the_front(cx: &mut TestAppContext) {
    let mut t = real(cx);
    t.in_a_call_with_a_picture();
    let client = t.o.shell(|s, _, _| s.client.clone());
    t.o.rt.block_on(async {
        client.set_push_to_talk_key(Some("v")).await.unwrap();
        (client.set_voice_input(VoiceInput::PushToTalk).await).unwrap();
    });
    t.clicks_it();
    t.strikes("v", 9, "v");
    assert!(client.mic_open());
    t.o.cx.deactivate_window();
    t.o.cx.run_until_parked();
    assert!(!client.mic_open());
}

/// Nobody has to turn anything on, and in trouble there's a switch that turns it off.
#[gpui::test]
fn games_come_inside_by_themselves_where_they_can_be(cx: &mut TestAppContext) {
    let mut t = table(cx);
    t.o.cx.update(|_, cx| {
        cx.remove_global::<crate::games::inside::Offered>();
    });
    let asked_in = |t: &mut Table| t.o.shell(|s, _, cx| s.place_for_a_game(cx).is_some());
    assert!(!asked_in(&mut t), "no other program's picture can be here");
    t.o.cx.update(|_, cx| cx.set_global(CanBe));
    assert!(asked_in(&mut t));
    for inside in [false, true] {
        t.o.shell(move |s, _, _| s.client.let_games_inside(inside));
        assert!(t.o.until(move |s| s.client.games_inside() == inside));
        assert_eq!(asked_in(&mut t), inside);
    }
}
