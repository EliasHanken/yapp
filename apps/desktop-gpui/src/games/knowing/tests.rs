#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use gpui::{MouseButton, TestAppContext, px, size};
use time::macros::datetime;
use yapp_client_core::{GameNow, GameStop, ProgramThere};
use yapp_domain::{AppId, Role};
use yapp_protocol::apps::WorkspaceAppsResponse;
use yapp_protocol::game_program::{GamePlayersResponse, KnownToDto};
use yapp_protocol::http::UserDto;

use super::*;
use crate::a11y_tree::tree;
use crate::form::testing::{Asked, serve};
use crate::games::pretend_window;
use crate::games::shell_tests::game;
use crate::paged::Paged as _;
use crate::settings::SettingsTab;
use crate::shell_fixture::{Opened, open, person, workspace};
use crate::ui::in_view::place_of_focused;
use crate::watch_and_talk::tests::shows;

fn whose(official: bool) -> Whose {
    Whose {
        game: "Small Blocks".into(),
        maker: "Bo".into(),
        official,
        page_is_ours: official,
        added_by: Some("Tove".into()),
        reads: false,
    }
}

#[test]
fn the_question_says_whose_it_is_and_promises_only_what_yapp_keeps() {
    let theirs = whose(false).about();
    assert!(theirs.starts_with(
        "Small Blocks is made by Bo. Tove added its program here, and YAPP doesn't run it."
    ));
    assert!(theirs.contains("could work out who you are"));
    let ours = whose(true).about();
    assert!(ours.contains("comes with YAPP and its program runs on this server"));
    assert!(!ours.contains("work out"));
    // The app names `games.names.v1`, so it has to say this before a yes.
    for about in [&theirs, &ours] {
        assert!(about.contains("panel may show your name"), "{about}");
        // A press on a panel says who pressed, as on every panel.
        assert!(
            about.contains("If you press a button on that panel, the program is told who you are."),
            "{about}"
        );
    }
    assert!(theirs.contains("or read your name on its panel"));
    for official in [true, false] {
        let detail = forget_ask("Small Blocks", None, official).detail;
        assert!(detail.contains("Its panel doesn't show your name any more."));
    }
    // Nobody can say whose it is: then it's a stranger's.
    let me = UserId::new();
    let unknown = Whose::of(&game("Lantern"), None, me);
    assert!(!unknown.official && unknown.reads().is_none());
    assert!(unknown.about().contains("YAPP doesn't run its program."));
    let mut app = app_of(AppId::new());
    let mine = app.added_by.as_mut().unwrap();
    mine.id = me;
    app.scopes.push("messages:read".into());
    let it = Whose::of(&game("Lantern"), Some(&app), me);
    assert!(it.about().contains("You added its program here"));
    assert!(it.reads().is_some());
}

/// Whoever runs the server can approve somebody else's page for the program of ours.
#[test]
fn only_a_page_that_comes_with_the_server_is_called_yapps() {
    let ours = GameDto {
        comes_with_server: true,
        ..game("Chess")
    };
    let mut app = app_of(AppId::new());
    app.official = true;
    let says = |game: &GameDto| {
        let it = Whose::of(game, Some(&app), UserId::new());
        (it.about(), it.guest_is())
    };
    let (about, guest) = says(&ours);
    assert!(about.starts_with("Chess comes with YAPP"), "{about}");
    assert!(guest.ends_with("People at the table still see your name."));

    let (about, guest) = says(&game("Chess"));
    assert!(about.starts_with("Chess is made by Gabriele Cirulli. "));
    assert!(!about.contains("comes with YAPP") && !about.contains("doesn't run"));
    assert!(about.contains("could work out who you are"), "{about}");
    assert!(!guest.contains("your name"), "its page is told of guests");
}

#[test]
fn the_list_promises_no_more_than_a_game_keeps_to() {
    let says = crate::games::dialog::opens_how;
    let own = says(false, false, false);
    assert!(own.starts_with("It opens in its own window, without internet."));
    assert!(own.ends_with("What it saves stays on this computer."));
    for (inside, low) in [(false, false), (false, true), (true, false), (true, true)] {
        let program = says(true, inside, low);
        assert!(program.contains("If it knows you, its program also keeps things for you"));
        assert_eq!(program.starts_with("It opens beside the chat"), inside);
    }
}

#[test]
fn being_forgotten_says_what_goes_and_what_yapp_cant_check() {
    let ours = forget_ask("Chess", Some("Kitchen"), true);
    assert_eq!(ours.title, "Should Chess forget you in Kitchen?");
    assert!(!ours.detail.contains("can't check"));
    let theirs = forget_ask("Small Blocks", None, false);
    assert_eq!(
        theirs.title,
        "Should Small Blocks forget you in a community you've left?"
    );
    assert!(theirs.detail.contains("YAPP can't check that it does."));
}

fn app_of(id: AppId) -> WorkspaceAppDto {
    WorkspaceAppDto {
        app_id: Some(id),
        bot: UserDto {
            bot: true,
            ..person("Lantern")
        },
        name: "Lantern".into(),
        description: None,
        added_by: Some(person("Tove")),
        added_at: datetime!(2026-12-22 10:00 UTC),
        commands: Vec::new(),
        scopes: vec!["games".into()],
        official: false,
        made_by_you: false,
    }
}

/// What the server has, and was asked to change.
struct Server {
    app: WorkspaceAppDto,
    known_to: Vec<KnownToDto>,
    there: ProgramThere,
    changes: Vec<String>,
    /// It takes no changes.
    stuck: bool,
}

impl Server {
    fn answer(&mut self, asked: &Asked) -> (u16, String) {
        let known = KnownToDto {
            workspace_id: self.there.workspace,
            app_id: self.there.app,
            name: "Lantern".into(),
            since: datetime!(2026-12-24 20:00 UTC),
        };
        if asked.path.ends_with("/player") {
            if self.stuck {
                let said = r#"{"error":{"code":"internal","message":"it broke"}}"#;
                return (500, said.to_owned());
            }
            self.changes.push(asked.method.clone());
            self.known_to.clear();
            if asked.method == "PUT" {
                self.known_to.push(known.clone());
            }
            return (200, serde_json::to_string(&known).unwrap());
        }
        let said = match asked.path.rsplit('/').next().unwrap() {
            "players" => serde_json::to_string(&GamePlayersResponse {
                known_to: self.known_to.clone(),
            }),
            "summary" => serde_json::to_string(&WorkspaceAppsResponse {
                apps: vec![self.app.clone()],
                official_bots: Vec::new(),
            }),
            _ => return (404, "{}".to_owned()),
        };
        (200, said.unwrap())
    }
}

/// Lantern, a game with a program, to be played in Kitchen's #games.
struct Evening<'a> {
    app: Opened<'a>,
    place: GamePlace,
    server: Arc<Mutex<Server>>,
    _dir: tempfile::TempDir,
}

const TITLE: &str = "May Lantern know you again next time?";

fn evening(cx: &mut TestAppContext) -> Evening<'_> {
    cx.update(pretend_window);
    let kitchen = workspace("Kitchen", Role::Member, &["games"]);
    let app_id = AppId::new();
    let there = ProgramThere {
        workspace: kitchen.id,
        app: app_id,
    };
    let server = Arc::new(Mutex::new(Server {
        app: app_of(app_id),
        known_to: Vec::new(),
        there,
        changes: Vec::new(),
        stuck: false,
    }));
    let lantern = GameDto {
        program: Some(app_id),
        ..game("Lantern")
    };
    let place = GamePlace {
        game: lantern.id,
        channel: kitchen.channels[0].id,
    };
    let mut app = open(cx, vec![kitchen.clone()], vec![]);
    let listener = (app.rt).block_on(tokio::net::TcpListener::bind("127.0.0.1:0"));
    let listener = listener.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let answers = server.clone();
    app.rt.spawn(serve(listener, move |asked: Asked| {
        let said = answers.lock().unwrap().answer(&asked);
        async move { said }
    }));
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("c.sqlite3");
    let client = ClientHandle::open_offline_at(&cache, UserId::new(), origin.parse().unwrap());
    let client = client.unwrap();
    let kept = client.cache_for_tests();
    (app.rt)
        .block_on(kept.upsert_directory(vec![kitchen], Vec::new()))
        .unwrap();
    app.shell(move |s, _, _| {
        client.pretend_games(vec![lantern]);
        client.pretend_server_has_game_programs(true);
        client.pretend_game_seats(vec![]);
        s.client = client;
    });
    Evening {
        app,
        place,
        server,
        _dir: dir,
    }
}

impl Evening<'_> {
    /// Play, as the row and the list do.
    fn plays(&mut self) {
        let place = self.place;
        (self.app).shell(move |s, window, cx| s.play_in_channel(place, window, cx));
    }

    fn there(&self) -> ProgramThere {
        self.server.lock().unwrap().there
    }

    /// It asks, and has been there long enough to be answered.
    fn is_asked(&mut self) -> bool {
        let asked = self.comes_up();
        self.app.cx.executor().advance_clock(SETTLES);
        asked
    }

    fn comes_up(&mut self) -> bool {
        self.app.until(|s| s.modal_is(ModalKind::KnowMe))
    }

    /// It was started. There's no server to get its package from.
    fn started(&mut self) -> bool {
        let game = self.place.game;
        (self.app).until(move |s| matches!(s.client.game_now(game), GameNow::Stopped(_)))
    }

    fn has(&mut self, role: &str, label: &str) -> bool {
        tree(self.app.cx).has(role, label)
    }

    fn toast(&mut self) -> Option<String> {
        (self.app).shell(|s, _, _| s.toasts.showing().map(|(said, _)| said.to_string()))
    }

    /// Tab to `label`, which has to be seen then in a window as low as they get.
    fn tab_in_sight_to(&mut self, label: &str) {
        self.app.tab_to(label);
        self.app.cx.run_until_parked();
        let at = (self.app.cx).update(|window, cx| place_of_focused(window, cx));
        let at = at.unwrap_or_else(|| panic!("where {label} is isn't known"));
        assert!(
            at.top() >= px(0.0) && at.bottom() <= px(400.0),
            "{label}: {at:?}"
        );
    }

    /// It's open here, in the channel.
    fn is_open(&mut self) {
        let place = self.place;
        self.app.shell(move |s, _, cx| {
            s.client.pretend_game_now(place.game, GameNow::Open);
            s.client.pretend_shown_game(Some(place));
            cx.notify();
        });
    }
}

#[gpui::test]
fn it_asks_once_before_it_starts_and_only_the_buttons_answer(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    e.plays();
    assert!(e.is_asked());
    assert!(e.has("Dialog", TITLE));
    let (game, there) = (e.place.game, e.there());
    let now = |e: &mut Evening| e.app.shell(move |s, _, _| s.client.game_now(game));
    assert_eq!(now(&mut e), GameNow::Closed, "nothing runs yet");

    // Enter answers nothing until a button has the keys.
    e.app.press("enter");
    e.app.press("space");
    assert!(e.has("Dialog", TITLE));
    e.app.cx.simulate_keystrokes("escape");
    assert!(!e.has("Dialog", TITLE));
    e.app.run_jobs();
    assert_eq!(now(&mut e), GameNow::Closed, "not now is not now");
    assert!(e.server.lock().unwrap().changes.is_empty());

    e.plays();
    assert!(e.is_asked());
    e.app.tab_to("Yes, know me");
    e.app.press("enter");
    assert!(e.started());
    assert!(!e.has("Dialog", TITLE));
    assert_eq!(e.server.lock().unwrap().changes, ["PUT"]);
    assert!(e.app.shell(move |s, _, _| s.client.is_known_to(there)));
    e.plays();
    e.app.run_jobs();
    assert!(!e.has("Dialog", TITLE), "asked once");
}

#[gpui::test]
fn a_guest_is_one_until_yapp_quits(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    e.plays();
    assert!(e.is_asked());
    e.app.tab_to("Play as a guest");
    e.app.press("space");
    assert!(e.started());
    let there = e.there();
    assert!(e.app.shell(move |s, _, _| s.client.is_guest_of(there)));
    assert!(e.server.lock().unwrap().changes.is_empty());
    e.plays();
    e.app.run_jobs();
    assert!(!e.has("Dialog", TITLE));
}

#[gpui::test]
fn in_a_low_window_the_question_follows_the_keys(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    e.app.cx.simulate_resize(size(px(560.0), px(400.0)));
    e.plays();
    assert!(e.is_asked());
    e.tab_in_sight_to("Not now");
    e.tab_in_sight_to("Close (Esc)");
}

#[gpui::test]
fn who_said_yes_on_another_device_isnt_asked(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    {
        let mut server = e.server.lock().unwrap();
        let there = server.there;
        server.known_to.push(KnownToDto {
            workspace_id: there.workspace,
            app_id: there.app,
            name: "Lantern".into(),
            since: datetime!(2026-12-24 20:00 UTC),
        });
    }
    e.plays();
    assert!(e.started());
    assert!(!e.has("Dialog", TITLE));
}

/// A game that would stand inside YAPP asks as one with a window of its own does, and only then
/// takes its place; also from the button in that place.
#[gpui::test]
fn inside_yapp_it_asks_before_it_takes_its_place(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    e.app.cx.update(|_, cx| crate::games::pretend_inside(cx));
    let place = e.place;
    e.plays();
    assert!(e.is_asked());
    assert!(!shows(&mut e.app, "large-game"), "nothing runs yet");
    e.app.press("escape");
    assert!(!shows(&mut e.app, "large-game"));

    // One that stood there and stopped: it asks over its place, and stays as it was.
    e.app.shell(move |s, _, cx| {
        s.client.pretend_shown_game(Some(place));
        s.client.pretend_game_now(place.game, GameNow::Open);
        s.game_begins(place, cx);
        let crashed = GameNow::Stopped(GameStop::Crashed);
        s.client.pretend_game_now(place.game, crashed);
    });
    e.app.cx.run_until_parked();
    assert!(shows(&mut e.app, "large-game"));
    e.app.tab_to("Play Lantern again");
    e.app.press("enter");
    assert!(e.is_asked());
    e.app.press("escape");
    assert!(!e.has("Dialog", TITLE));
    let crashed = GameNow::Stopped(GameStop::Crashed);
    let now = e.app.shell(move |s, _, _| s.client.game_now(place.game));
    assert_eq!(now, crashed, "not now is not now");
    e.app.tab_to("Play Lantern again");
    e.app.press("enter");
    assert!(e.is_asked());
    e.app.tab_to("Play as a guest");
    e.app.press("enter");
    // There's no server to get its package from: it's another end than before.
    let tried = move |s: &mut Shell| {
        let now = s.client.game_now(place.game);
        now != crashed && matches!(now, GameNow::Stopped(_))
    };
    assert!(e.app.until(tried));
    assert!(shows(&mut e.app, "large-game"));
}

/// The list hands on where in YAPP it goes, after the question too.
#[gpui::test]
fn from_the_list_it_goes_inside_yapp_after_the_question(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    e.app.cx.update(|_, cx| crate::games::pretend_inside(cx));
    e.app.shell(|s, window, cx| s.open_games(window, cx));
    e.app.tab_to("Play in #games: Lantern");
    e.app.press("enter");
    assert!(e.is_asked());
    assert!(!shows(&mut e.app, "large-game"));
    e.app.tab_to("Play as a guest");
    e.app.press("enter");
    assert!(e.started());
    // The shell listens to the client it was made with, not to the evening's.
    let game = e.place.game;
    e.app.shell(move |s, _, cx| s.game_inside_changed(game, cx));
    e.app.press("escape");
    assert!(shows(&mut e.app, "large-game"));
}

/// From the list of games, which is there again after the question and says how it goes.
#[gpui::test]
fn the_list_of_games_asks_too(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    e.app.shell(|s, window, cx| s.open_games(window, cx));
    e.app.cx.simulate_keystrokes("enter");
    assert!(e.is_asked());
    e.app.cx.simulate_keystrokes("escape");
    assert!(e.has("Dialog", crate::games::LABEL), "back at the list");
    let list = tree(e.app.cx);
    assert!(!list.has("Button", "Just me: Lantern"), "no table there");
    e.app.tab_to("Play in #games: Lantern");
    e.app.press("enter");
    assert!(e.is_asked());
    e.app.tab_to("Play as a guest");
    e.app.press("enter");
    assert!(e.has("Dialog", crate::games::LABEL));
    let place = e.place;
    let shown = move |s: &mut Shell| s.client.shown_game() == Some(place);
    assert!(e.app.until(shown));
}

#[gpui::test]
fn a_yes_that_didnt_arrive_is_said_and_nothing_starts(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    e.server.lock().unwrap().stuck = true;
    e.plays();
    assert!(e.is_asked());
    e.app.tab_to("Yes, know me");
    e.app.press("enter");
    let game = e.place.game;
    let failed = |e: &mut Evening| !tree(e.app.cx).with_role("Alert").is_empty();
    e.app.run_jobs();
    assert!(failed(&mut e), "{:#?}", tree(e.app.cx).nodes);
    assert!(e.has("Dialog", TITLE));
    let now = e.app.shell(move |s, _, _| s.client.game_now(game));
    assert_eq!(now, GameNow::Closed);
}

#[gpui::test]
fn a_right_click_has_the_answers_in_words(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    e.app.cx.simulate_resize(size(px(560.0), px(400.0)));
    e.plays();
    assert!(e.is_asked());
    let card = e.app.cx.debug_bounds("know-me").unwrap();
    assert!(card.right() <= px(560.0), "{card:?}");
    let at = card.origin + gpui::point(px(30.0), px(80.0));
    (e.app.cx).simulate_mouse_down(at, MouseButton::Right, Default::default());
    (e.app.cx).simulate_mouse_up(at, MouseButton::Right, Default::default());
    for said in ["Yes, know me", "Play as a guest", "Not now"] {
        assert!(e.has("MenuItem", said), "{said}");
    }
    e.app.cx.simulate_keystrokes("down down enter");
    assert!(e.started(), "as a guest");
}

/// In the game's list of what there is to do.
#[gpui::test]
fn a_guest_can_change_their_mind_and_take_it_back(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    e.is_open();
    let more = "What you can do with Lantern";
    e.app.tab_to(more);
    e.app.press("enter");
    assert!(e.has("MenuItem", "Let Lantern know me…"));
    assert!(!e.has("MenuItem", FORGET));
    e.app.cx.simulate_keystrokes("end enter");
    assert!(e.is_asked());
    assert!(!e.has("Button", "Play as a guest"), "she's one already");
    e.app.tab_to("Yes, know me");
    e.app.press("enter");
    let there = e.there();
    let known = move |s: &mut Shell| s.client.is_known_to(there);
    assert!(e.app.until(known));
    e.app.run_jobs();
    let said = "Lantern knows you here from the next time you open it.";
    assert_eq!(e.toast().as_deref(), Some(said));

    e.app.tab_to(more);
    e.app.press("enter");
    assert!(!e.has("MenuItem", "Let Lantern know me…"));
    e.app.cx.simulate_keystrokes("end enter");
    assert!(e.app.until(|s| s.confirming.is_some()));
    assert!(e.has("AlertDialog", "Should Lantern forget you in Kitchen?"));
    e.app.cx.simulate_keystrokes("escape");
    assert_eq!(e.server.lock().unwrap().changes, ["PUT"], "asked first");
    e.app.tab_to(more);
    e.app.press("enter");
    e.app.cx.simulate_keystrokes("end enter");
    assert!(e.app.until(|s| s.confirming.is_some()));
    e.app.tab_to(FORGET);
    e.app.press("enter");
    assert!(e.app.until(move |s| !s.client.is_known_to(there)));
    e.app.run_jobs();
    assert_eq!(e.server.lock().unwrap().changes, ["PUT", "DELETE"]);
    let said = "Lantern was asked to forget you.";
    assert_eq!(e.toast().as_deref(), Some(said));
}

/// It comes up after a wait, and may do so under a click or a key that was meant for the game.
#[gpui::test]
fn what_you_press_as_it_comes_up_answers_nothing(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    e.plays();
    assert!(e.comes_up());
    e.app.tab_to("Yes, know me");
    e.app.cx.run_until_parked();
    let yes = e.app.cx.debug_bounds("know-me: Yes, know me");
    let yes = yes.unwrap().center();
    e.app.cx.simulate_click(yes, Default::default());
    e.app.press("enter");
    e.app.run_jobs();
    assert!(e.has("Dialog", TITLE), "it's still asked");
    assert!(e.server.lock().unwrap().changes.is_empty());
    e.app.cx.executor().advance_clock(SETTLES);
    e.app.cx.simulate_click(yes, Default::default());
    assert!(e.started());
    assert_eq!(e.server.lock().unwrap().changes, ["PUT"]);
}

/// While it's large inside YAPP the row isn't there: the menu of its bar has both.
#[gpui::test]
fn inside_yapp_its_bar_has_the_answers_too(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    e.app.cx.update(|_, cx| crate::games::pretend_inside(cx));
    e.is_open();
    let place = e.place;
    e.app.shell(move |s, _, cx| s.game_begins(place, cx));
    assert!(shows(&mut e.app, "large-game") && !shows(&mut e.app, "game-row"));
    let bar = "Lantern, what you can do";
    let has_more = tree(e.app.cx).buttons_in(bar).contains(&"More".to_owned());
    assert!(has_more, "{:?}", tree(e.app.cx).buttons_in(bar));
    e.app.tab_to("More");
    e.app.press("enter");
    assert!(e.has("MenuItem", "Let it know me…"));
    assert!(!e.has("MenuItem", FORGET));
    // Leave is the last.
    e.app.cx.simulate_keystrokes("end up enter");
    assert!(e.is_asked());
    e.app.tab_to("Yes, know me");
    e.app.press("enter");
    let there = e.there();
    assert!(e.app.until(move |s| s.client.is_known_to(there)));
    e.app.run_jobs();
    assert!(shows(&mut e.app, "large-game"), "it stays where it is");

    e.app.tab_to("More");
    e.app.press("enter");
    assert!(!e.has("MenuItem", "Let it know me…"));
    assert!(e.has("MenuItem", FORGET));
    e.app.cx.simulate_keystrokes("end up enter");
    assert!(e.app.until(|s| s.confirming.is_some()));
    // It comes up after a wait, over a game that may have had you press Enter again and again.
    e.app.cx.simulate_keystrokes("enter");
    assert!(!e.app.shell(|s, _, _| s.confirming.is_some()));
    e.app.run_jobs();
    assert_eq!(e.server.lock().unwrap().changes, ["PUT"], "Enter says no");
    // It closed: nothing knows you there now.
    e.app.shell(move |s, _, cx| {
        let stuck = GameNow::Stopped(GameStop::Stuck);
        s.client.pretend_game_now(place.game, stuck);
        s.game_inside_changed(place.game, cx);
    });
    e.app.tab_to("More");
    e.app.press("enter");
    assert!(e.has("MenuItem", "Close") && !e.has("MenuItem", FORGET));
}

#[gpui::test]
fn the_rows_own_button_asks_too(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    let place = e.place;
    e.app.shell(move |s, _, cx| {
        let stopped = GameNow::Stopped(GameStop::Crashed);
        s.client.pretend_game_now(place.game, stopped);
        s.client.pretend_shown_game(Some(place));
        cx.notify();
    });
    e.app.tab_to("Play Lantern again");
    e.app.press("enter");
    assert!(e.is_asked());
}

/// A right-click anywhere on the row has it too.
#[gpui::test]
fn the_rows_right_click_has_all_there_is_to_do(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    e.is_open();
    let row = e.app.cx.debug_bounds("game-row").unwrap();
    (e.app.cx).simulate_mouse_down(row.center(), MouseButton::Right, Default::default());
    (e.app.cx).simulate_mouse_up(row.center(), MouseButton::Right, Default::default());
    for said in ["Show Lantern", "Leave Lantern", "Let Lantern know me…"] {
        assert!(
            e.has("MenuItem", said),
            "{said}: {:#?}",
            tree(e.app.cx).nodes
        );
    }
}

#[gpui::test]
fn settings_list_who_knows_you_also_where_youve_left(cx: &mut TestAppContext) {
    let mut e = evening(cx);
    {
        let mut server = e.server.lock().unwrap();
        let there = server.there;
        let known = |workspace_id, name: &str| KnownToDto {
            workspace_id,
            app_id: there.app,
            name: name.into(),
            since: datetime!(2026-12-24 12:00 UTC),
        };
        server.known_to = vec![
            known(there.workspace, "Lantern"),
            known(yapp_domain::WorkspaceId::new(), "Chess"),
        ];
    }
    e.app.shell(|s, window, cx| {
        s.toggle_settings(window, cx);
        let settings = s.settings_panel().unwrap();
        settings.update(cx, |p, cx| p.select_tab(SettingsTab::Privacy, cx));
    });
    let forget = "Forget me here: Lantern in Kitchen";
    let there = |e: &mut Evening| {
        e.app.run_jobs();
        e.has("Button", forget)
    };
    assert!(there(&mut e), "{:#?}", tree(e.app.cx).nodes);
    let left = "Forget me here: Chess in a community you've left";
    assert!(e.has("Button", left));
    e.app.cx.simulate_resize(size(px(560.0), px(400.0)));
    e.tab_in_sight_to(forget);
    e.app.press("enter");
    assert!(e.has("AlertDialog", "Should Lantern forget you in Kitchen?"));
    e.app.cx.simulate_keystrokes("enter");
    assert!(!there(&mut e));
    assert!(e.has("Status", "Lantern was asked to forget you."));
    assert_eq!(e.server.lock().unwrap().changes, ["DELETE"]);
}
