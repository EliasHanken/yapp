//! The dialog, told what a box would say: what it draws, who has the keys, and how it ends.

use gpui::TestAppContext;
use yapp_box_game::link::{Happened, Picture, Tell, VERSION};
use yapp_box_game::picture::{Align, Area, Block, Change, Colour, Ink, Item, Text};
use yapp_client_core::pretend_program::play_box;
use yapp_domain::{ChannelId, Role as InWorkspace};

use super::*;
use crate::a11y_tree::tree;
use crate::form::testing::run_jobs_until;
use crate::shell_fixture::{Opened, open, workspace};

/// The same, opened. What the box would say is put in the dialog's ears by the tests.
fn playing(cx: &mut TestAppContext) -> (Opened<'_>, Entity<PlayDialog>) {
    let mut app = open(
        cx,
        vec![workspace("Studio", InWorkspace::Owner, &["general"])],
        vec![],
    );
    app.bring_to_front();
    app.shell(pretend);
    let dialog = app.shell(|s, _, _| s.modal_view::<PlayDialog>(ModalKind::Play));
    (app, dialog.unwrap())
}

fn hear(app: &mut Opened, dialog: &Entity<PlayDialog>, news: BoxNews) {
    let dialog = dialog.clone();
    app.shell(|_, window, cx| dialog.update(cx, |d, cx| d.hear(news, window, cx)));
}

/// What the game would be told next.
fn told(app: &mut Opened, dialog: &Entity<PlayDialog>) -> Vec<(u8, bool)> {
    let board = app.shell(|_, _, cx| dialog.read(cx).board.clone());
    let happened = app.shell(|_, _, cx| board.update(cx, |b, _| b.happened(MAX_HAPPENED)));
    let controls = happened.into_iter().map(|what| match what {
        Happened::Control { number, down } => (number, down),
    });
    controls.collect()
}

fn picture(words: &str, aloud: Option<&str>) -> BoxNews {
    let at = Area {
        x: 0.0,
        y: 0.0,
        w: 640.0,
        h: 30.0,
    };
    let block = Item::Block(Block {
        at,
        radius: 4.0,
        fill: Colour::Theme(Ink::Paper),
    });
    // Wider than its box, so it's cut as well.
    let text = Item::Text(Text {
        at,
        size: 20.0,
        bold: true,
        align: Align::Middle,
        colour: Colour::Rgba(0xff00_00ff),
        words: words.into(),
    });
    BoxNews::Picture(Picture {
        changes: vec![Change {
            layer: 0,
            add: false,
            items: vec![block, text],
        }],
        aloud: aloud.map(str::to_owned),
        ..Picture::default()
    })
}

#[gpui::test]
fn the_game_has_the_keys_until_esc_takes_them(cx: &mut TestAppContext) {
    let (mut app, dialog) = playing(cx);
    hear(&mut app, &dialog, BoxNews::Opened);
    app.hold("w", 3);
    assert_eq!(told(&mut app, &dialog), [(0, true)], "once, however long");
    // Its other key is the same control: nothing new.
    app.cx.simulate_keystrokes("up");
    app.comes_up("w");
    assert_eq!(told(&mut app, &dialog), [(0, false)]);
    // A shortcut is never the game's, nor a key it didn't ask for.
    app.cx.simulate_keystrokes("alt-w x");
    assert_eq!(told(&mut app, &dialog), []);

    app.cx.simulate_keystrokes("space escape");
    assert_eq!(told(&mut app, &dialog), [(1, true), (1, false)]);
    app.cx.simulate_keystrokes("space");
    assert_eq!(told(&mut app, &dialog), [], "the keys are YAPP's");
    assert!(tree(app.cx).has("Dialog", "Pong"), "it's still there");

    app.cx.simulate_keystrokes("enter space");
    assert_eq!(told(&mut app, &dialog), [(1, true)]);
    app.cx.simulate_keystrokes("escape escape");
    app.cx.run_until_parked();
    assert!(!tree(app.cx).has("Dialog", "Pong"));
}

#[gpui::test]
fn whats_held_is_let_go_when_the_keys_go_elsewhere(cx: &mut TestAppContext) {
    let (mut app, dialog) = playing(cx);
    hear(&mut app, &dialog, BoxNews::Opened);
    app.cx.simulate_keystrokes("w tab");
    app.cx.run_until_parked();
    assert_eq!(told(&mut app, &dialog), [(0, true), (0, false)]);
}

/// The app keeps every character a game had drawn, so there is an end to them, and playing
/// again doesn't start them anew.
#[gpui::test]
fn a_game_that_draws_too_many_different_characters_is_ended(cx: &mut TestAppContext) {
    let (mut app, dialog) = playing(cx);
    let large = |letter: u32| {
        let BoxNews::Picture(mut picture) = picture("a", None) else {
            unreachable!()
        };
        if let Item::Text(text) = &mut picture.changes[0].items[1] {
            text.size = 200.0;
            text.words = char::from_u32(0x4e00 + letter).unwrap().into();
        }
        BoxNews::Picture(picture)
    };
    let ended = "Pong ended: it asked for too much";
    hear(&mut app, &dialog, BoxNews::Opened);
    for letter in 0..50 {
        hear(&mut app, &dialog, large(letter));
    }
    assert!(!tree(app.cx).has("Alert", ended));
    hear(&mut app, &dialog, large(50));
    assert!(tree(app.cx).has("Alert", ended));
    assert!(app.shell(|_, _, cx| dialog.read(cx).playing.is_none()));

    app.tab_to("Play again");
    app.press("enter");
    app.cx.run_until_parked();
    hear(&mut app, &dialog, BoxNews::Opened);
    hear(&mut app, &dialog, large(51));
    assert!(tree(app.cx).has("Alert", ended));
}

/// Something else was opened while the game started: what is typed there isn't the game's,
/// and it isn't taken from there when the game ends either.
#[gpui::test]
fn a_game_takes_the_keys_only_from_its_own_dialog(cx: &mut TestAppContext) {
    let (mut app, dialog) = playing(cx);
    app.shell(|s, window, cx| s.ask_to_sign_out(window, cx));
    app.cx.run_until_parked();
    let elsewhere = app.cx.update(|window, cx| window.focused(cx));
    let own = app.shell(|_, window, cx| dialog.read(cx).focus.contains_focused(window, cx));
    assert!(elsewhere.is_some() && !own, "the question has the keys");
    hear(&mut app, &dialog, BoxNews::Opened);
    app.cx.simulate_keystrokes("w");
    assert_eq!(told(&mut app, &dialog), []);
    assert_eq!(app.cx.update(|window, cx| window.focused(cx)), elsewhere);
    hear(&mut app, &dialog, BoxNews::Ended(End::Stuck));
    assert_eq!(app.cx.update(|window, cx| window.focused(cx)), elsewhere);
}

/// Back in the dialog, but not yet on the board: "Enter gives Pong the keys" is true there.
#[gpui::test]
fn enter_gives_the_keys_from_the_dialog_itself(cx: &mut TestAppContext) {
    let (mut app, dialog) = playing(cx);
    hear(&mut app, &dialog, BoxNews::Opened);
    app.cx.simulate_keystrokes("escape");
    app.shell(|_, window, cx| window.focus(&dialog.read(cx).focus.clone(), cx));
    app.cx.simulate_keystrokes("space");
    assert_eq!(told(&mut app, &dialog), []);
    app.cx.simulate_keystrokes("enter space");
    assert_eq!(told(&mut app, &dialog), [(1, true)]);
}

/// Pong plays the first moment it's there: nobody has to click first, nor after Play again.
#[gpui::test]
fn a_game_has_the_keys_at_once_when_you_wait_for_it(cx: &mut TestAppContext) {
    let (mut app, dialog) = playing(cx);
    hear(&mut app, &dialog, BoxNews::Opened);
    app.cx.simulate_keystrokes("space");
    assert_eq!(told(&mut app, &dialog), [(1, true)]);
    hear(&mut app, &dialog, BoxNews::Ended(End::Stuck));
    app.tab_to("Play again");
    app.press("enter");
    app.cx.run_until_parked();
    hear(&mut app, &dialog, BoxNews::Opened);
    app.cx.simulate_keystrokes("space");
    assert_eq!(told(&mut app, &dialog), [(1, true)]);
}

/// What a game has said aloud is the game's, not YAPP's, and it can't be a flood.
#[gpui::test]
fn what_a_game_says_is_said_as_the_games(cx: &mut TestAppContext) {
    let (mut app, dialog) = playing(cx);
    hear(&mut app, &dialog, BoxNews::Opened);
    for n in 1..=5 {
        let said = format!("Goal {n}");
        hear(&mut app, &dialog, picture("2 to 1", Some(&said)));
    }
    let says = |app: &mut Opened, n| tree(app.cx).has("Status", &format!("Pong says: Goal {n}"));
    assert!(says(&mut app, 1), "at once, when nothing was said before");
    app.cx.executor().advance_clock(SAYS_EACH);
    app.cx.run_until_parked();
    assert!(says(&mut app, 5), "then the newest");
    hear(&mut app, &dialog, picture("2 to 1", Some("Goal 6")));
    assert!(says(&mut app, 5));
    app.cx.executor().advance_clock(SAYS_EACH);
    app.cx.run_until_parked();
    assert!(says(&mut app, 6));
}

#[gpui::test]
fn a_screen_reader_gets_the_words_and_what_happens(cx: &mut TestAppContext) {
    let (mut app, dialog) = playing(cx);
    assert!(tree(app.cx).has("Status", "Starting…"));
    hear(&mut app, &dialog, BoxNews::Opened);
    let long = "2 to 1 ".repeat(20);
    hear(
        &mut app,
        &dialog,
        picture(&long, Some("You scored. 2 to 1")),
    );
    let seen = tree(app.cx);
    assert!(seen.has("Application", &format!("Pong: {long}")));
    assert!(seen.has("Status", "Pong says: You scored. 2 to 1"));
    assert!(seen.has("Label", "Up: ↑ or W · Start: Space"));
    assert!(seen.has("Button", "Stop Pong"));
}

#[gpui::test]
fn how_it_ended_is_said_and_it_can_be_played_again(cx: &mut TestAppContext) {
    let (mut app, dialog) = playing(cx);
    for (end, why) in [
        (End::NoWall, "Games can't be played safely on this computer"),
        (End::NotAGame, "Pong isn't a game this YAPP can play"),
        (End::NotReady, "Pong didn't start"),
        (End::Stuck, "Pong stopped answering"),
        (End::TooMuch, "Pong ended: it asked for too much"),
        (End::TooBig, "Pong ran out of memory"),
        (End::Broke, "Pong ended: something in it went wrong"),
        (End::Crashed, "Pong stopped by itself"),
    ] {
        hear(&mut app, &dialog, BoxNews::Opened);
        hear(&mut app, &dialog, BoxNews::Ended(end));
        assert!(tree(app.cx).has("Alert", why), "{why}");
        app.tab_to("Play again");
        app.press("enter");
        app.cx.run_until_parked();
        assert!(!tree(app.cx).has("Alert", why), "{why}");
    }
}

/// Play again in a program of the tests' own, which opens, draws once and then does what
/// `script` says. Until `then` is on the screen. Its folder is given back.
fn plays_for_real(
    app: &mut Opened,
    dialog: &Entity<PlayDialog>,
    script: &str,
    then: (&str, &str),
) -> tempfile::TempDir {
    let BoxNews::Picture(picture) = picture("Ready?", None) else {
        unreachable!()
    };
    let says = [
        Tell::Ready { version: VERSION },
        Tell::Opened,
        Tell::Picture(picture),
    ];
    let (dir, program) = play_box(&says, script);
    app.cx.update(|window, cx| {
        dialog.update(cx, |dialog, cx| {
            dialog.program = program;
            dialog.start(window, cx);
        });
    });
    let shown = run_jobs_until(&app.rt, app.cx, |cx| {
        cx.update(|window, cx| window.simulate_next_frame(cx));
        tree(cx).has(then.0, then.1)
    });
    let seen = tree(app.cx);
    assert!(shown, "no {then:?}, but {:?}", seen.with_role("Alert"));
    dir
}

/// The whole way: a program that opens and draws once, asked as the window is drawn.
#[gpui::test]
fn a_picture_is_asked_for_as_the_window_is_drawn(cx: &mut TestAppContext) {
    let (mut app, dialog) = playing(cx);
    let drawn = ("Application", "Pong: Ready?");
    plays_for_real(&mut app, &dialog, "exec /bin/cat > /dev/null", drawn);
}

/// The program is killed as a crash would do it, while you're in a call.
#[gpui::test]
fn a_call_goes_on_when_the_box_crashes(cx: &mut TestAppContext) {
    let (mut app, dialog) = playing(cx);
    let room = app.shell(|s, _, _| {
        let room = ChannelId::new();
        s.client.pretend_in_voice(room, vec![]);
        room
    });
    // Once it was given the game. A program that never started ends with the same words, so
    // it leaves a mark.
    let crash = "/usr/bin/head -c 1 > /dev/null; : > \"$0.crashed\"; kill -9 $$";
    let ended = ("Alert", "Pong stopped by itself");
    let dir = plays_for_real(&mut app, &dialog, crash, ended);
    assert!(dir.path().join("program.crashed").exists(), "it never ran");
    assert_eq!(app.shell(|s, _, _| s.client.voice_here()), Some(room));
}
