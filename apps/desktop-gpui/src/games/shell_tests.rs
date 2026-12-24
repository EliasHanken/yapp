//! "Play a game" in the shell: where it's offered, and what the list says and does by
//! keyboard. No test opens a window: how it goes with a game is pretended.

use gpui::TestAppContext;
use yapp_domain::{GameDigest, GameLabel, Role};
use yapp_protocol::games::GameKind;

use super::*;
use crate::a11y_tree::tree;
use crate::form::testing::run_jobs_until;
use crate::palette::Command;
use crate::shell_fixture::{Opened, open, workspace};

pub(crate) fn game(name: &str) -> GameDto {
    let label = |text| GameLabel::parse(text).unwrap();
    GameDto {
        id: GameId::new(),
        kind: GameKind::Web,
        name: label(name),
        maker: label("Gabriele Cirulli"),
        version: label("1.0"),
        licence: label("MIT"),
        by_keyboard: true,
        size: 5,
        digest: GameDigest::parse(&"0".repeat(64)).unwrap(),
    }
}

/// This app has a game window, one that's never there to be started.
pub(crate) fn pretend_window(cx: &mut App) {
    cx.set_global(Games(GameWindow {
        program: "/nowhere/yapp-game".into(),
        data_dir: "/nowhere".into(),
    }));
}

fn opened(cx: &mut TestAppContext) -> Opened<'_> {
    cx.update(pretend_window);
    open(
        cx,
        vec![workspace("Studio", Role::Owner, &["general"])],
        vec![],
    )
}

fn offers(app: &mut Opened) -> bool {
    app.shell(|s, _, cx| {
        let here = s.here(&[], cx);
        let found = crate::palette::commands("play", &here);
        assert_eq!(found.contains(&Command::Games), offered(&s.client, cx));
        offered(&s.client, cx)
    })
}

#[gpui::test]
fn its_offered_only_with_a_game_and_a_window(cx: &mut TestAppContext) {
    let mut app = opened(cx);
    assert!(!offers(&mut app), "an older server");
    app.shell(|s, _, _| s.client.pretend_games(vec![]));
    assert!(!offers(&mut app), "a server without a game");
    app.shell(|s, _, _| s.client.pretend_games(vec![game("2048")]));
    assert!(offers(&mut app));
    app.shell(|_, _, cx| {
        cx.remove_global::<Games>();
    });
    assert!(!offers(&mut app), "an app without the window");
}

#[gpui::test]
fn the_list_says_how_it_goes_and_works_by_keyboard(cx: &mut TestAppContext) {
    let mut app = opened(cx);
    let snake = game("2048");
    let id = snake.id;
    app.shell(move |s, window, cx| {
        s.client.pretend_games(vec![snake]);
        s.run_command(Command::Games, window, cx);
    });
    app.cx.run_until_parked();
    assert!(tree(app.cx).has("Dialog", LABEL));
    let about = "2048: By Gabriele Cirulli · 1.0 · MIT · Works by keyboard";
    assert!(tree(app.cx).has("Status", about));
    assert!(tree(app.cx).has("Button", "Play 2048"));
    assert!(!tree(app.cx).has("Button", "Stop 2048"));

    app.shell(move |s, _, _| s.client.pretend_game_now(id, GameNow::Fetching));
    app.cx.run_until_parked();
    assert!(tree(app.cx).has("Status", "2048: Getting it…"));
    app.tab_to("Stop 2048");
    app.tab_to("Show 2048");

    let stopped = GameNow::Stopped(GameStop::Stuck);
    app.shell(move |s, _, _| s.client.pretend_game_now(id, stopped));
    app.cx.run_until_parked();
    let why = "2048: Stopped, as it didn't answer any more";
    assert!(tree(app.cx).has("Status", why));
    app.tab_to("Play again 2048");
    assert!(!tree(app.cx).has("Button", "Delete what 2048 saved"));

    let full = GameNow::Stopped(GameStop::TooFull);
    app.shell(move |s, _, _| s.client.pretend_game_now(id, full));
    app.cx.run_until_parked();
    app.tab_to("Delete what 2048 saved");
    // The window that would delete it isn't there.
    app.press("enter");
    let said = "What the game saved couldn't be deleted, try again in a moment.";
    let heard = run_jobs_until(&app.rt, app.cx, |cx| tree(cx).has("Alert", said));
    assert!(heard, "{:#?}", tree(app.cx).nodes);
    assert!(tree(app.cx).has("Button", "Delete what 2048 saved"));
    app.cx.simulate_keystrokes("escape");
    app.cx.run_until_parked();
    assert!(!tree(app.cx).has("Dialog", LABEL));
}

#[gpui::test]
fn a_game_that_stops_by_itself_is_said(cx: &mut TestAppContext) {
    let mut app = opened(cx);
    let snake = game("2048");
    let id = snake.id;
    app.shell(move |s, _, _| s.client.pretend_games(vec![snake]));
    app.cx.run_until_parked();
    app.shell(move |s, _, cx| {
        s.client.pretend_game_now(id, GameNow::Closed);
        s.game_now_changed(id, cx);
        assert!(s.toasts.showing().is_none(), "somebody closed it");
        s.client
            .pretend_game_now(id, GameNow::Stopped(GameStop::Crashed));
        s.game_now_changed(id, cx);
        let said = s.toasts.showing().map(|(said, _)| said.to_string());
        assert_eq!(said.as_deref(), Some("2048: Stopped by itself"));
    });
}
