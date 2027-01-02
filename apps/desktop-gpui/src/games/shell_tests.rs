//! "Play a game" in the shell: where it's offered, and what the list says and does by
//! keyboard. No test opens a window: how it goes with a game is pretended.

use gpui::{TestAppContext, px, size};
use yapp_client_core::GamePlace;
use yapp_domain::{ChannelId, ChannelMedium, ChannelUse, GameDigest, GameLabel, Presence, Role};
use yapp_protocol::game_seats::{GameSeatDto, SeatGameDto};
use yapp_protocol::games::GameKind;

use super::*;
use crate::a11y_tree::tree;
use crate::form::testing::run_jobs_until;
use crate::palette::Command;
use crate::shell_fixture::{Opened, not_for_you, open, workspace};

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
        places: None,
        size: 5,
        digest: GameDigest::parse(&"0".repeat(64)).unwrap(),
        program: None,
        only_in: None,
        comes_with_server: false,
    }
}

pub(crate) fn opened(cx: &mut TestAppContext) -> Opened<'_> {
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
        let community = s.channel.and_then(|channel| s.workspace_of(channel));
        let is = offered(&s.client, community, cx);
        assert_eq!(found.contains(&Command::Games), is);
        is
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

/// Chess comes with the server, and is played where its bot was added.
#[gpui::test]
fn a_game_of_some_communities_is_offered_only_there(cx: &mut TestAppContext) {
    let mut app = opened(cx);
    let studio = app.shell(|s, _, _| s.workspaces[0].id);
    let chess = |only_in| {
        let mut chess = game("Chess");
        chess.only_in = Some(only_in);
        chess
    };
    let elsewhere = chess(vec![WorkspaceId::new()]);
    let id = elsewhere.id;
    app.shell(move |s, _, _| s.client.pretend_games(vec![elsewhere]));
    assert!(!offers(&mut app));
    // Still open from there, it can be shown and stopped here.
    app.shell(move |s, _, _| s.client.pretend_game_now(id, GameNow::Open));
    assert!(offers(&mut app));

    let here = [
        chess(vec![WorkspaceId::new()]),
        game("Lantern"),
        chess(vec![studio]),
    ];
    let there = here[2].id;
    app.shell(move |s, window, cx| {
        s.client.pretend_games(here.into());
        s.run_command(Command::Games, window, cx);
    });
    assert_eq!(tree(app.cx).with_role("RadioButton").len(), 2);
    assert_eq!(chosen(&mut app).as_deref(), Some("Lantern"));
    app.cx.simulate_keystrokes("down");
    assert_eq!(chosen(&mut app).as_deref(), Some("Chess"));
    app.shell(move |s, _, _| s.client.pretend_game_now(there, GameNow::Fetching));
    assert!(tree(app.cx).has("Status", "Chess: Getting it…"));
}

/// The dialog's list is open on 2048 and Lantern, over #general of Studio.
fn listed(app: &mut Opened) -> [GameId; 2] {
    let games = [game("2048"), game("Lantern")];
    let ids = [games[0].id, games[1].id];
    app.shell(move |s, window, cx| {
        s.client.pretend_games(games.into());
        s.run_command(Command::Games, window, cx);
    });
    assert!(tree(app.cx).has("Dialog", LABEL));
    ids
}

/// The foot's buttons as a screen reader has them, the main one last.
fn foot(app: &mut Opened) -> Vec<String> {
    let tree = tree(app.cx);
    // Not those of the row under the dialog.
    let mut inside = vec![tree.one("Dialog")];
    let mut at = 0;
    while let Some(node) = inside.get(at).copied() {
        inside.extend(tree.children_of(node));
        at += 1;
    }
    let buttons = inside.into_iter().filter(|n| n.role == "Button");
    let labels = buttons.filter_map(|b| b.label.clone());
    let of_a_game = |label: &String| label.contains("2048") || label.contains("Lantern");
    labels.filter(of_a_game).collect()
}

/// The chosen game, by a screen reader.
fn chosen(app: &mut Opened) -> Option<String> {
    let tree = tree(app.cx);
    let on = |n: &&crate::a11y_tree::A11yNode| n.toggled.as_deref() == Some("True");
    tree.with_role("RadioButton")
        .into_iter()
        .find(on)
        .and_then(|n| n.label.clone())
}

#[gpui::test]
fn the_arrows_choose_and_the_foot_acts_on_it(cx: &mut TestAppContext) {
    let mut app = opened(cx);
    app.shell(|s, _, _| s.client.pretend_game_seats(vec![]));
    let [first, lantern] = listed(&mut app);
    let about = "2048: By Gabriele Cirulli · 1.0 · MIT · Works by keyboard";
    assert!(tree(app.cx).has("Status", about));
    assert_eq!(chosen(&mut app).as_deref(), Some("2048"));
    assert_eq!(foot(&mut app), ["Just me: 2048", "Play in #general: 2048"]);
    let seen = "People in #general see that you play.";
    assert!(tree(app.cx).has("Status", seen), "said before you press");

    app.cx.simulate_keystrokes("down");
    assert_eq!(chosen(&mut app).as_deref(), Some("Lantern"));
    assert_eq!(
        foot(&mut app),
        ["Just me: Lantern", "Play in #general: Lantern"]
    );

    app.shell(move |s, _, _| s.client.pretend_game_now(lantern, GameNow::Open));
    assert_eq!(foot(&mut app), ["Stop Lantern", "Show Lantern"]);
    assert!(tree(app.cx).has("Status", "Nobody else sees that you play."));
    app.shell(move |s, _, _| {
        let channel = s.channel.unwrap();
        let place = GamePlace {
            game: lantern,
            channel,
        };
        s.client.pretend_shown_game(Some(place));
    });
    let keep = "Keep Lantern to myself";
    assert_eq!(foot(&mut app), [keep, "Stop Lantern", "Show Lantern"]);
    assert!(tree(app.cx).has("Status", seen));
    app.tab_to(keep);
    app.press("enter");
    assert_eq!(foot(&mut app), ["Stop Lantern", "Show Lantern"]);
    let now = app.shell(move |s, _, _| (s.client.shown_game(), s.client.game_now(lantern)));
    assert_eq!(now, (None, GameNow::Open), "it goes on");

    app.cx.simulate_keystrokes("up");
    assert_eq!(
        chosen(&mut app).as_deref(),
        Some("2048"),
        "the keys aren't lost"
    );
    app.shell(move |s, _, _| s.client.pretend_game_now(first, GameNow::Fetching));
    assert!(tree(app.cx).has("Status", "2048: Getting it…"));
    app.cx.simulate_keystrokes("escape");
    assert!(!tree(app.cx).has("Dialog", LABEL));
}

#[gpui::test]
fn show_leaves_it_as_it_is(cx: &mut TestAppContext) {
    let mut app = opened(cx);
    app.shell(|s, _, _| s.client.pretend_game_seats(vec![]));
    let [first, _] = listed(&mut app);
    let place = app.shell(move |s, _, _| {
        let channel = s.channel.unwrap();
        let place = GamePlace {
            game: first,
            channel,
        };
        s.client.pretend_game_now(first, GameNow::Open);
        s.client.pretend_shown_game(Some(place));
        place
    });
    app.tab_to("Show 2048");
    app.press("enter");
    app.run_jobs();
    let shown = app.shell(|s, _, _| s.client.shown_game());
    assert_eq!(shown, Some(place));
}

/// That nobody sees it is said only where that's known.
#[gpui::test]
fn who_sees_an_open_game_is_never_said_wrongly(cx: &mut TestAppContext) {
    let mut app = opened(cx);
    app.shell(|s, _, _| s.client.pretend_game_seats(vec![]));
    let [first, lantern] = listed(&mut app);
    app.shell(move |s, _, _| s.client.pretend_game_now(first, GameNow::Open));
    let nobody = "Nobody else sees that you play.";
    assert!(tree(app.cx).has("Status", nobody));

    // Shown in a channel this dialog knows nothing of.
    let place = GamePlace {
        game: first,
        channel: ChannelId::new(),
    };
    app.shell(move |s, _, _| s.client.pretend_shown_game(Some(place)));
    assert!(!tree(app.cx).has("Status", nobody));
    let elsewhere = "You're seen playing it somewhere else.";
    assert!(tree(app.cx).has("Status", elsewhere));
    let keep = "Keep 2048 to myself";
    assert_eq!(foot(&mut app), [keep, "Stop 2048", "Show 2048"]);
    app.shell(|s, _, _| s.client.pretend_shown_game(None));
    assert!(tree(app.cx).has("Status", nobody));

    // Your phone sits at a game.
    app.shell(move |s, _, _| {
        let seat = GameSeatDto {
            user_id: s.client.user_id(),
            channel_id: s.channel.unwrap(),
            game: SeatGameDto {
                id: lantern,
                name: GameLabel::parse("Lantern").unwrap(),
                kind: GameKind::Web,
                places: None,
            },
            since: time::OffsetDateTime::UNIX_EPOCH,
            table: None,
            score: None,
        };
        s.client.pretend_game_joined(seat);
    });
    assert!(!tree(app.cx).has("Status", nobody));
    let phone = "You're seen playing on another of your devices.";
    assert!(
        tree(app.cx).has("Status", phone),
        "{:#?}",
        tree(app.cx).nodes
    );
}

#[gpui::test]
fn enter_plays_it_where_you_are_and_just_me_shows_nobody(cx: &mut TestAppContext) {
    let mut app = opened(cx);
    app.shell(|s, _, _| s.client.pretend_game_seats(vec![]));
    let [first, _] = listed(&mut app);
    let stopped = |s: &mut Shell| matches!(s.client.game_now(first), GameNow::Stopped(_));
    app.cx.simulate_keystrokes("enter");
    assert!(app.until(stopped), "there's no server to get it from");
    let (shown, here) = app.shell(|s, _, _| (s.client.shown_game(), s.channel));
    let shown = shown.map(|p| (p.game, Some(p.channel)));
    assert_eq!(shown, Some((first, here)), "the row says that it stopped");

    app.tab_to("Just me: 2048");
    app.press("enter");
    assert!(app.until(|s| s.client.shown_game().is_none()));
}

/// Games are turned off, as our server would say it.
fn turned_off(app: &mut Opened) {
    let off = Word::read(br#"{"v":1,"made":1,"off":["macos"],"windows":{}}"#).unwrap();
    app.shell(move |_, _, cx| {
        let window = cx.global::<Games>().0.clone();
        heard(System::Macos, &window, Some(&off), cx);
    });
}

/// The list was open before games were turned off: it starts none any more, and says why.
#[gpui::test]
fn a_list_that_was_open_plays_nothing_once_games_are_off(cx: &mut TestAppContext) {
    let mut app = opened(cx);
    app.shell(|s, _, _| s.client.pretend_game_seats(vec![]));
    let [first, _] = listed(&mut app);
    turned_off(&mut app);
    let said = "Games are turned off for now. They come back by themselves.";
    let not_begun = |app: &mut Opened| {
        let heard = run_jobs_until(&app.rt, app.cx, |cx| tree(cx).has("Alert", said));
        assert!(heard, "{:#?}", tree(app.cx).nodes);
        let now = app.shell(move |s, _, _| (s.client.game_now(first), s.client.shown_game()));
        assert_eq!(now, (GameNow::Closed, None));
    };
    app.cx.simulate_keystrokes("enter");
    not_begun(&mut app);
    // Said anew each time.
    app.tab_to("Just me: 2048");
    app.press("enter");
    not_begun(&mut app);
}

/// The row's button, or the question who you are, was there before.
#[gpui::test]
fn a_press_beside_the_list_says_too_that_games_are_off(cx: &mut TestAppContext) {
    let mut app = opened(cx);
    app.shell(|s, _, _| s.client.pretend_game_seats(vec![]));
    let snake = game("2048");
    let id = snake.id;
    app.shell(move |s, _, _| s.client.pretend_games(vec![snake]));
    turned_off(&mut app);
    for seen in [true, false] {
        let said = app.shell(move |s, _, cx| {
            let place = GamePlace {
                game: id,
                channel: s.channel.unwrap(),
            };
            s.toasts = Default::default();
            match seen {
                true => s.start_in_channel(place, cx),
                false => s.play_unseen(place, cx),
            }
            s.toasts.showing().map(|(said, _)| said.to_string())
        });
        let off = "Games are turned off for now. They come back by themselves.";
        assert_eq!(said.as_deref(), Some(off), "{seen}");
    }
}

#[gpui::test]
fn one_that_stopped_says_why_and_what_helps(cx: &mut TestAppContext) {
    let mut app = opened(cx);
    let [first, _] = listed(&mut app);
    let stuck = GameNow::Stopped(GameStop::Stuck);
    app.shell(move |s, _, _| s.client.pretend_game_now(first, stuck));
    let why = "2048: Stopped, as it didn't answer any more";
    assert!(tree(app.cx).has("Status", why));
    assert_eq!(foot(&mut app), ["Just me: 2048"], "an older server");

    let full = GameNow::Stopped(GameStop::TooFull);
    app.shell(move |s, _, _| s.client.pretend_game_now(first, full));
    app.tab_to("Delete what 2048 saved");
    // The window that would delete it isn't there.
    app.press("enter");
    let said = "What the game saved couldn't be deleted, try again in a moment.";
    let heard = run_jobs_until(&app.rt, app.cx, |cx| tree(cx).has("Alert", said));
    assert!(heard, "{:#?}", tree(app.cx).nodes);
    assert!(tree(app.cx).has("Button", "Delete what 2048 saved"));
}

#[gpui::test]
fn where_it_cant_be_shown_the_dialog_says_why(cx: &mut TestAppContext) {
    cx.update(pretend_window);
    let mut studio = workspace("Studio", Role::Owner, &["general", "news", "help"]);
    studio.channels[2].medium = ChannelMedium::Forum;
    let (id, channels) = (studio.id, studio.channels.clone());
    let news = channels[1].id;
    let mut app = open(cx, vec![studio], vec![]);
    app.shell(move |s, _, _| {
        s.client.pretend_games(vec![game("2048")]);
        s.client.pretend_game_seats(vec![]);
        let read_only = not_for_you(ChannelUse::Post);
        s.client.pretend_access(id, news, read_only);
    });
    let mut says = |channel: usize, why: &str| {
        let channel = channels[channel].id;
        app.shell(move |s, window, cx| {
            s.select_channel(channel, cx);
            s.open_games(window, cx);
        });
        assert!(
            tree(app.cx).has("Status", why),
            "{why}: {:#?}",
            tree(app.cx).nodes
        );
        assert_eq!(foot(&mut app), ["Just me: 2048"], "{why}");
        app.cx.simulate_keystrokes("escape");
    };
    says(1, "Only some roles may write in #news.");
    says(2, "A forum has no chat to show a game over.");
    app.shell(move |s, _, _| s.client.pretend_games_off(Some(id)));
    let mut says = |why: &str| {
        let channel = channels[0].id;
        app.shell(move |s, window, cx| {
            s.select_channel(channel, cx);
            s.open_games(window, cx);
        });
        assert!(tree(app.cx).has("Status", why), "{:#?}", tree(app.cx).nodes);
        assert_eq!(foot(&mut app), ["Just me: 2048"]);
    };
    says("Studio doesn't show games in its channels.");
}

/// Its program sits at a table, and by yourself there's none.
#[gpui::test]
fn a_game_that_needs_a_table_is_only_played_in_a_channel(cx: &mut TestAppContext) {
    let mut app = opened(cx);
    let chess = GameDto {
        program: Some(yapp_domain::AppId::new()),
        ..game("2048")
    };
    let (id, name) = (chess.id, chess.name.clone());
    app.shell(move |s, window, cx| {
        s.client.pretend_games(vec![chess]);
        s.client.pretend_game_seats(vec![]);
        s.open_games(window, cx);
    });
    assert_eq!(foot(&mut app), ["Play in #general: 2048"]);
    let seen = "People in #general see that you play.";
    let waits = format!("{seen} You wait there for somebody.");
    assert!(
        tree(app.cx).has("Status", &waits),
        "{:#?}",
        tree(app.cx).nodes
    );
    // Somebody waits there already.
    let here = app.shell(|s, _, _| s.channel.unwrap());
    let seat = GameSeatDto {
        user_id: yapp_domain::UserId::new(),
        channel_id: here,
        game: SeatGameDto {
            id,
            name,
            kind: GameKind::Web,
            places: None,
        },
        since: time::OffsetDateTime::UNIX_EPOCH,
        table: None,
        score: None,
    };
    app.shell(move |s, _, _| s.client.pretend_game_joined(seat));
    assert!(tree(app.cx).has("Status", seen));

    // It would take its table away.
    let place = GamePlace {
        game: id,
        channel: here,
    };
    app.shell(move |s, _, _| {
        s.client.pretend_game_now(id, GameNow::Open);
        s.client.pretend_shown_game(Some(place));
    });
    assert_eq!(foot(&mut app), ["Stop 2048", "Show 2048"]);
    // The server refused the seat, say: the way to one.
    app.shell(|s, _, _| s.client.pretend_shown_game(None));
    let all = ["Stop 2048", "Show 2048", "Play in #general: 2048"];
    assert_eq!(foot(&mut app), all);
}

/// Then there's nothing to press but what deletes, and Enter doesn't.
#[gpui::test]
fn a_game_that_needs_a_table_says_why_there_is_none(cx: &mut TestAppContext) {
    let mut app = opened(cx);
    let chess = GameDto {
        program: Some(yapp_domain::AppId::new()),
        ..game("2048")
    };
    let id = chess.id;
    let studio = app.shell(|s, _, _| s.workspaces[0].id);
    app.shell(move |s, window, cx| {
        s.client.pretend_games(vec![chess]);
        s.client.pretend_game_seats(vec![]);
        s.client.pretend_games_off(Some(studio));
        s.open_games(window, cx);
    });
    let why = "Studio doesn't show games in its channels.";
    assert!(tree(app.cx).has("Status", why));
    assert_eq!(foot(&mut app), [""; 0]);
    let full = GameNow::Stopped(GameStop::TooFull);
    app.shell(move |s, _, _| s.client.pretend_game_now(id, full));
    assert_eq!(foot(&mut app), ["Delete what 2048 saved"]);
    app.cx.simulate_keystrokes("enter");
    app.run_jobs();
    let now = |s: &mut Shell| s.client.game_now(id);
    assert_eq!(app.shell(|s, _, _| now(s)), full, "only on purpose");
    // On purpose it's deleted, which shows there: that would have been seen above.
    app.tab_to("Delete what 2048 saved");
    app.press("enter");
    assert!(app.until(|s| now(s) == GameNow::Closed));
    assert_eq!(foot(&mut app), [""; 0]);

    app.shell(|s, window, cx| {
        s.close_modal(window, cx);
        s.open_games_for(None, window, cx);
    });
    let where_to = "Open a channel to play it there.";
    assert!(
        tree(app.cx).has("Status", where_to),
        "{:#?}",
        tree(app.cx).nodes
    );
}

#[gpui::test]
fn in_a_small_window_the_list_gives_way_and_the_foot_stays(cx: &mut TestAppContext) {
    let mut app = opened(cx);
    app.cx.simulate_resize(size(px(560.0), px(400.0)));
    app.shell(|s, _, _| {
        s.client.pretend_game_seats(vec![]);
        s.client.pretend_my_status(Presence::Invisible, None);
    });
    listed(&mut app);
    app.cx.run_until_parked();
    let foot = app.cx.debug_bounds("games-foot").unwrap();
    assert!(foot.bottom() <= px(400.0), "{foot:?}");
}

/// What's said of one with a program is longer.
#[gpui::test]
fn in_a_small_window_the_foot_stays_for_a_game_with_a_program_too(cx: &mut TestAppContext) {
    let mut app = opened(cx);
    for high in [400.0, 440.0, 480.0, 520.0] {
        app.cx.simulate_resize(size(px(560.0), px(high)));
        app.shell(|s, window, cx| {
            let chess = GameDto {
                program: Some(yapp_domain::AppId::new()),
                ..game("Chess")
            };
            s.client.pretend_games(vec![chess]);
            s.client.pretend_game_seats(vec![]);
            s.client.pretend_my_status(Presence::Invisible, None);
            if !s.has_modal() {
                s.open_games(window, cx);
            }
        });
        app.cx.run_until_parked();
        let foot = app.cx.debug_bounds("games-foot").unwrap();
        assert!(foot.bottom() <= px(high), "{high}: {foot:?}");
    }
}

#[gpui::test]
fn whoever_is_invisible_is_told_that_playing_shows_them(cx: &mut TestAppContext) {
    let mut app = opened(cx);
    app.shell(|s, _, _| {
        s.client.pretend_game_seats(vec![]);
        s.client.pretend_my_status(Presence::Invisible, None);
    });
    listed(&mut app);
    let seen = "People in #general see that you play, even though you're invisible.";
    assert!(tree(app.cx).has("Status", seen));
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
        assert_eq!(said.as_deref(), Some("2048 stopped by itself"));
    });
}
