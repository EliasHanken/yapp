//! Terminals inside the shell: what the question, the bar and the tiles offer, and where
//! the keys go.

use gpui::{Modifiers, MouseButton, TestAppContext, px, size};
use yapp_client_core::call::YourCamera;
use yapp_client_core::call::{TerminalStop, YourTerminal};
use yapp_domain::{ChannelMedium, Role, Standing, TerminalId, UserId};
use yapp_protocol::http::{UserDto, VoiceStateDto};
use yapp_protocol::terminal::TerminalShareDto;
use yapp_terminal::wire::{Row, Run, Update};

use crate::a11y_tree::{A11yTree, tree};
use crate::composer::ComposeTarget;
use crate::escape::Layer;
use crate::lifecycle::PutAway;
use crate::screen_lock::TellsOfLocks;
use crate::shell_fixture::{Opened, message, open, person, workspace};
use crate::stage::TileId;

struct InCall<'a> {
    app: Opened<'a>,
    mira: UserDto,
}

/// You, Mira and Ola in the open voice room "lounge"; Mira shares a terminal.
fn in_call(cx: &mut TestAppContext) -> InCall<'_> {
    in_call_in(cx, "lounge")
}

/// The same in a room called `room`.
fn in_call_in<'a>(cx: &'a mut TestAppContext, room: &str) -> InCall<'a> {
    let mut studio = workspace("Studio", Role::Owner, &[room]);
    studio.channels[0].medium = ChannelMedium::Voice;
    let room = studio.channels[0].id;
    let (mira, ola) = (person("Mira"), person("Ola"));
    // Who wrote something is known by name.
    let said = (1..)
        .zip([&mira, &ola])
        .map(|(n, who)| message(room, n, who, "hi"));
    let mut app = open(cx, vec![studio], said.collect());
    app.cx.simulate_resize(size(px(1440.0), px(900.0)));
    app.cx.update(|_, cx| cx.set_global(TellsOfLocks(true)));
    let mira_shares = mira.id;
    let others = [mira.id, ola.id];
    app.shell(move |s, _, cx| {
        let seat = |user: UserId| VoiceStateDto {
            user_id: user,
            channel_id: room,
            self_mute: false,
            self_deaf: false,
            sharing: None,
            camera: false,
            muted_by_staff: false,
            aside: None,
            terminal: (user == mira_shares).then(|| TerminalShareDto {
                id: TerminalId::new(),
                since: time::OffsetDateTime::UNIX_EPOCH,
            }),
            second_share: None,
            asking: None,
        };
        let me = s.client.user_id();
        let seats = std::iter::once(me).chain(others).map(seat).collect();
        s.client.pretend_in_call(room, seats, YourCamera::Off);
        s.select_channel(room, cx);
        cx.notify();
    });
    crate::motion::frames::a_second(app.cx);
    InCall { app, mira }
}

/// `lines` on a screen as large as they are.
fn screen(n: u64, lines: &[&str]) -> Vec<Vec<u8>> {
    let row = |text: &&str| Row {
        runs: vec![Run {
            text: (*text).to_owned(),
            look: Default::default(),
        }],
        wraps: false,
    };
    Update::Screen {
        epoch: 1,
        n,
        part: [1, 1],
        size: [80, lines.len() as u16],
        cursor: Some([0, 2]),
        // Blank ones are left out, as `yapp-term` does.
        lines: (0..)
            .zip(lines)
            .filter(|(_, text)| !text.is_empty())
            .map(|(i, text)| (i, row(text)))
            .collect(),
        past: Vec::new(),
    }
    .packets()
}

impl InCall<'_> {
    fn tree(&mut self) -> A11yTree {
        self.app.cx.run_until_parked();
        tree(self.app.cx)
    }

    /// You watch Mira's terminal, which shows `lines`.
    fn watch(&mut self, lines: &[&str]) {
        let (mira, packets) = (self.mira.id, screen(1, lines));
        self.app.shell(move |s, _, cx| {
            s.client.pretend_terminal(mira, packets);
            s.terminal_screen_came(mira, cx);
            cx.notify();
        });
    }

    fn yours_is(&mut self, state: YourTerminal) {
        self.app.shell(move |s, _, cx| {
            s.client.pretend_your_terminal(state);
            s.your_terminal_changed();
            cx.notify();
        });
    }
}

fn menu_items(call: &mut InCall<'_>) -> Vec<String> {
    labels(&call.tree(), "MenuItem")
}

fn right_click(call: &mut InCall<'_>, user: UserId) {
    let selector: &'static str = Box::leak(format!("terminal-{user}").into_boxed_str());
    call.app.cx.run_until_parked();
    let tile = call.app.cx.debug_bounds(selector).expect("a tile");
    (call.app.cx).simulate_mouse_down(tile.center(), MouseButton::Right, Modifiers::none());
}

/// What has the keys: its role and its label.
fn has_keys(tree: &A11yTree) -> Option<(String, Option<String>)> {
    let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref())?;
    Some((on.role.clone(), on.label.clone()))
}

fn labels(tree: &A11yTree, role: &str) -> Vec<String> {
    let nodes = tree.with_role(role);
    nodes.iter().filter_map(|n| n.label.clone()).collect()
}

#[gpui::test]
fn only_share_shares_a_terminal_and_not_an_enter_meant_for_a_message(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    let mut answers = call.app.shell(|s, window, cx| {
        s.focus_composer(window, cx);
        s.client.pretend_answers()
    });
    call.yours_is(YourTerminal::Asking);
    let title = "Share this terminal with the 2 others in lounge?";
    assert_eq!(call.tree().one("Alert").label.as_deref(), Some(title));

    // It came up while you were typing.
    call.app.cx.simulate_keystrokes("h i");
    call.app.press("enter");
    call.app.press("space");
    assert_eq!(answers.next_answer(), None);

    call.app.tab_to("Share");
    call.app.press("enter");
    assert_eq!(answers.next_answer(), Some(true));
    call.app.tab_to("Don't share");
    call.app.press("enter");
    assert_eq!(answers.next_answer(), Some(false));
}

/// The strip comes up by itself and moves what was below it: a click on its way to
/// something else can land on Share.
#[gpui::test]
fn a_click_that_was_on_its_way_shares_nothing(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    let mut answers = call.app.shell(|s, _, _| s.client.pretend_answers());
    call.yours_is(YourTerminal::Asking);
    let click = |call: &mut InCall<'_>| {
        call.app.cx.run_until_parked();
        let share = call.app.cx.debug_bounds("terminal-share").expect("Share");
        call.app
            .cx
            .simulate_click(share.center(), Modifiers::none());
    };
    click(&mut call);
    assert_eq!(answers.next_answer(), None);
    let second = std::time::Duration::from_secs(1);
    call.app.cx.executor().advance_clock(second);
    click(&mut call);
    assert_eq!(answers.next_answer(), Some(true), "it was there to be seen");

    // The next time it comes up it's new again.
    call.yours_is(YourTerminal::Off);
    call.app.cx.run_until_parked();
    call.yours_is(YourTerminal::Asking);
    click(&mut call);
    assert_eq!(answers.next_answer(), None);
}

/// You don't see what others see then, nor that anyone does.
#[gpui::test]
fn your_terminal_stops_when_the_screen_locks_and_you_read_why(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    let mut answers = call.app.shell(|s, _, _| s.client.pretend_answers());
    let on = |watchers| YourTerminal::On { watchers };
    let mira = call.mira.id;
    for (away, why) in [
        (PutAway::ScreenLocked, "when the screen locked"),
        (PutAway::Asleep, "went to sleep"),
        (PutAway::SwitchedUser, "when you switched users"),
    ] {
        call.yours_is(on(vec![]));
        call.app.cx.update(|_, cx| cx.set_global(away));
        assert_eq!(answers.next_answer(), Some(false), "{away:?}");
        // Someone came meanwhile.
        call.yours_is(on(vec![mira]));
        call.yours_is(YourTerminal::Stopping);
        call.yours_is(YourTerminal::Stopped(TerminalStop::You));
        let notes = labels(&call.tree(), "Status");
        assert!(notes.iter().any(|n| n.contains(why)), "{away:?}: {notes:?}");
    }
}

#[gpui::test]
fn a_closed_window_stops_nothing_but_a_locked_screen_even_the_question(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    let mut answers = call.app.shell(|s, _, _| s.client.pretend_answers());
    call.yours_is(YourTerminal::On { watchers: vec![] });
    call.app
        .cx
        .update(|_, cx| cx.set_global(PutAway::WindowClosed));
    assert_eq!(answers.next_answer(), None, "it is still in front of you");
    call.yours_is(YourTerminal::Asking);
    call.app
        .cx
        .update(|_, cx| cx.set_global(PutAway::ScreenLocked));
    assert_eq!(answers.next_answer(), Some(false), "no share behind it");
    call.yours_is(YourTerminal::Off);
    let notes = labels(&call.tree(), "Status");
    let about = |n: &&String| n.contains("terminal");
    assert_eq!(notes.iter().find(about), None, "nothing was shared");
}

#[gpui::test]
fn the_strip_says_when_a_lock_could_go_unnoticed(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    call.yours_is(YourTerminal::Asking);
    for tells in [true, false] {
        call.app
            .cx
            .update(|_, cx| cx.set_global(TellsOfLocks(tells)));
        call.app.cx.run_until_parked();
        let tree = call.tree();
        let strip = tree.labelled("Share this terminal with the 2 others in lounge?");
        let said = strip.description.clone().unwrap();
        let warns = said.contains("YAPP can't tell when this screen is locked.");
        assert_eq!(warns, !tells, "{said}");
    }
}

/// The buttons stay in sight, and the words have room, however long they are.
#[gpui::test]
fn the_strip_fits_the_smallest_window(cx: &mut TestAppContext) {
    let (wide, high) = (px(crate::NARROWEST_WINDOW), px(400.0));
    let long = "a".repeat(yapp_domain::MAX_CHANNEL_NAME_CHARS);
    for room in ["lounge", &long] {
        let mut call = in_call_in(cx, room);
        let cx = &mut call.app.cx;
        cx.simulate_resize(size(wide, high));
        // Then it says more.
        cx.update(|_, cx| cx.set_global(TellsOfLocks(false)));
        let watchers = vec![call.mira.id; 100];
        for (state, buttons) in [
            (
                YourTerminal::Asking,
                &["terminal-stop", "terminal-share"][..],
            ),
            (YourTerminal::Starting, &["sharing-stop"]),
            (YourTerminal::On { watchers }, &["sharing-stop"]),
            (YourTerminal::Stopping, &[]),
        ] {
            let name = match state {
                YourTerminal::Asking => "your-terminal",
                _ => "sharing-bar",
            };
            call.yours_is(state);
            let cx = &mut call.app.cx;
            cx.run_until_parked();
            let strip = cx.debug_bounds(name).expect("the strip");
            assert!(strip.right() <= wide && strip.bottom() <= high, "{strip:?}");
            for name in buttons {
                let button = cx.debug_bounds(name).expect("a button");
                assert!(button.left() >= strip.left() && button.right() <= strip.right());
                assert!(button.top() >= strip.top() && button.bottom() <= strip.bottom());
            }
        }
    }
}

#[gpui::test]
fn while_you_share_the_bar_stays_and_names_who_watches(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    let mut answers = call.app.shell(|s, _, _| s.client.pretend_answers());
    let bar = "Sharing a terminal in lounge";
    call.yours_is(YourTerminal::On { watchers: vec![] });
    // Away from its tile, which says it in the call.
    crate::one_sign::shell_tests::elsewhere(&mut call.app);
    let tree = call.tree();
    let said = tree.labelled(bar).description.clone();
    assert_eq!(said.as_deref(), Some("Nobody's watching yet."));

    let mira = call.mira.id;
    call.yours_is(YourTerminal::On {
        watchers: vec![mira],
    });
    let tree = call.tree();
    let said = tree.labelled(bar).description.clone();
    assert_eq!(said.as_deref(), Some("Mira is watching."));

    call.app.tab_to("Stop sharing");
    call.app.press("space");
    assert_eq!(answers.next_answer(), Some(false));

    call.yours_is(YourTerminal::Stopped(TerminalStop::ServerLost));
    let tree = call.tree();
    assert!(!labels(&tree, "Region").contains(&bar.to_owned()));
    let notes = labels(&tree, "Status");
    assert!(
        notes.iter().any(|n| n.contains("the connection dropped")),
        "{notes:?}"
    );
}

#[gpui::test]
fn someone_s_terminal_has_a_tile_that_asks_to_be_watched(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    let tree = call.tree();
    tree.labelled("Mira's terminal, watch");
    assert!(
        !tree.nodes.iter().any(|n| n.role == "Terminal"),
        "nothing is received before you open it"
    );
    let people = labels(&tree, "ListItem");
    assert!(
        people.contains(&"Mira, sharing a terminal".to_owned()),
        "{people:?}"
    );
}

#[gpui::test]
fn an_opened_terminal_takes_the_keys_and_escape_gives_them_back(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    call.app.shell(|s, window, cx| s.focus_composer(window, cx));
    let composer = has_keys(&call.tree());
    assert!(composer.is_some());
    call.watch(&["$ cargo test", "", "all passed"]);
    let mira = call.mira.id;
    call.app
        .shell(move |s, window, cx| s.open_terminal(mira, window, cx));

    let tree = call.tree();
    let terminal = tree.one("Terminal");
    assert_eq!(terminal.label.as_deref(), Some("Mira's terminal"));
    assert_eq!(tree.focus.as_ref(), Some(&terminal.key), "it has the keys");
    let lines = labels(&tree, "Paragraph");
    assert_eq!(lines, ["$ cargo test", "all passed"]);

    call.app.cx.simulate_keystrokes("escape");
    let tree = call.tree();
    assert!(tree.with_role("Terminal").is_empty());
    tree.labelled("Mira's terminal, open");
    assert_eq!(has_keys(&tree), composer, "back to where you wrote");
    let watched = call.app.shell(|s, _, _| s.client.watched_terminals().len());
    assert_eq!(watched, 1, "Escape goes back; it doesn't stop watching");

    call.app
        .shell(move |s, window, cx| s.open_terminal(mira, window, cx));
    call.app.tab_to("Stop watching");
    call.app.press("enter");
    call.tree().labelled("Mira's terminal, watch");
}

#[gpui::test]
fn the_keys_scroll_a_long_terminal_and_new_lines_dont_pull_you_back(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    let long: Vec<String> = (0..190).map(|n| format!("line {n}")).collect();
    let long: Vec<&str> = long.iter().map(String::as_str).collect();
    call.watch(&long);
    let mira = call.mira.id;
    call.app
        .shell(move |s, window, cx| s.open_terminal(mira, window, cx));
    let shows = |call: &mut InCall<'_>, line: &str| {
        // Its size is known once it was drawn.
        call.tree();
        labels(&call.tree(), "Paragraph").contains(&line.to_owned())
    };
    assert!(shows(&mut call, "line 189"), "it begins at the end");
    assert!(!shows(&mut call, "line 0"));

    call.app.cx.simulate_keystrokes("home");
    assert!(shows(&mut call, "line 0"));
    call.app
        .shell(move |s, _, cx| s.terminal_screen_came(mira, cx));
    assert!(shows(&mut call, "line 0"), "it stays where you scrolled to");
    call.app.cx.simulate_keystrokes("pagedown");
    assert!(!shows(&mut call, "line 0"));
    call.app.cx.simulate_keystrokes("end");
    assert!(shows(&mut call, "line 189"));
}

/// Its tile had the keys and is gone with it: they are free for Tab and ⌘K, not on nothing.
#[gpui::test]
fn a_large_terminal_that_ends_leaves_the_keys_at_hand(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    let mira = call.mira.id;
    let works = |call: &mut InCall<'_>, whose: &str| {
        call.app.cx.run_until_parked();
        assert!(
            !call.app.shell(|s, _, _| s.watching_large()),
            "{whose} ended"
        );
        call.app.cx.simulate_keystrokes("cmd-k");
        call.app.cx.run_until_parked();
        assert!(call.app.shell(|s, _, _| s.has_modal()), "⌘K, {whose}");
        call.app.cx.simulate_keystrokes("escape");
        call.app.cx.run_until_parked();
        call.app.cx.simulate_keystrokes("tab");
        assert!(has_keys(&call.tree()).is_some(), "Tab, {whose}");
    };

    call.watch(&["$ cargo test"]);
    call.app.tab_to("Mira's terminal, open");
    call.app.press("enter");
    assert!(call.app.shell(|s, _, _| s.watching_large()));
    call.app.shell(move |s, _, cx| {
        let room = s.channel.expect("the lounge");
        let mut seats = s.client.voice_in(room);
        for seat in &mut seats {
            seat.terminal = None;
        }
        s.client.unwatch_terminal(mira);
        s.client.pretend_in_voice(room, seats);
        s.terminal_screen_came(mira, cx);
        cx.notify();
    });
    works(&mut call, "Mira's");

    call.yours_is(YourTerminal::On { watchers: vec![] });
    call.keys_to_your_tile();
    call.app.press("enter");
    assert!(call.app.shell(|s, _, _| s.watching_large()));
    call.yours_is(YourTerminal::Stopped(TerminalStop::ShellEnded));
    works(&mut call, "yours");
}

#[gpui::test]
fn a_terminal_that_ends_leaves_nothing_on_screen(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    call.watch(&["$ secret"]);
    let mira = call.mira.id;
    call.app
        .shell(move |s, window, cx| s.open_terminal(mira, window, cx));
    assert!(!call.tree().with_role("Terminal").is_empty());
    call.app.shell(move |s, _, cx| {
        s.client.unwatch_terminal(mira);
        s.terminal_screen_came(mira, cx);
    });
    assert!(call.tree().with_role("Terminal").is_empty());
    let kept = call
        .app
        .shell(|s, _, _| (s.terminals.screens.len(), s.terminals.opened));
    assert_eq!(kept, (0, None));
}

/// Mira would see that you watch. One you watch already stays open to look at.
#[gpui::test]
fn while_trying_out_a_role_no_other_terminal_is_opened(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    call.app.shell(|s, _, _| {
        let studio = s.workspaces[0].id;
        s.client
            .try_out(studio, Standing::built_in(Role::Member), Vec::new());
    });
    let mira = call.mira.id;
    call.app
        .shell(move |s, window, cx| s.open_terminal(mira, window, cx));
    let says = labels(&call.tree(), "Status");
    let why = |label: &String| label.starts_with("You're trying out a role");
    assert!(says.iter().any(why), "{says:?}");

    call.watch(&["$ make"]);
    call.app
        .shell(move |s, window, cx| s.open_terminal(mira, window, cx));
    let opened = call.app.shell(|s, _, _| s.opened_terminal_here());
    assert_eq!(opened, Some(mira));
}

#[gpui::test]
fn the_tile_opens_with_a_click(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    call.watch(&["$"]);
    let mira = call.mira.id;
    let selector: &'static str = Box::leak(format!("terminal-{mira}").into_boxed_str());
    let tile = call.app.cx.debug_bounds(selector).expect("a tile");
    call.app.cx.simulate_click(tile.center(), Modifiers::none());
    assert!(!call.tree().with_role("Terminal").is_empty());
}

/// A terminal is watched like a screen: with the chat beside it, and the keys still its own.
#[gpui::test]
fn you_can_write_beside_an_opened_terminal(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    let mira = call.mira.id;
    call.watch(&["$ cargo test"]);
    call.app.shell(move |s, window, cx| {
        let list = s.list.as_mut().expect("lounge");
        let said = list.row(0).expect("Mira's");
        s.start_reply(ComposeTarget::Channel, &said, window, cx);
        s.open_terminal(mira, window, cx)
    });
    let tree = call.tree();
    assert!(tree.has("Region", "Chat") && tree.has("Region", "The call"));
    let terminal = Some(("Terminal".to_owned(), Some("Mira's terminal".to_owned())));
    assert_eq!(has_keys(&tree), terminal, "to scroll with");

    call.app.shell(|s, window, cx| s.focus_composer(window, cx));
    call.tree();
    call.app.cx.simulate_input("On it");
    let typed = (call.app).shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
    assert_eq!(typed, "On it");

    call.app
        .shell(move |s, window, cx| s.open_terminal(mira, window, cx));
    call.tree();
    call.app.cx.simulate_keystrokes("escape");
    let tree = call.tree();
    assert!(tree.with_role("Terminal").is_empty(), "the terminal closed");
    let replies = (call.app).shell(|s, _, cx| s.is_open(Layer::Reply, cx));
    assert!(replies, "and the reply being written stayed");
}

#[gpui::test]
fn a_terminal_can_be_alone_in_the_window(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    let mira = call.mira.id;
    call.watch(&["$ cargo test"]);
    call.app
        .shell(move |s, window, cx| s.open_terminal(mira, window, cx));
    let button = "Only the terminal";
    call.app.tab_to(button);
    call.app.press("enter");
    let tree = call.tree();
    assert!(!tree.has("Region", "The call") && !tree.has("List", "Channels"));
    assert!(!tree.has("Button", "Stop watching"), "nor its own buttons");
    assert!(tree.has("Button", "Show everything"));
    assert_eq!(
        has_keys(&tree).map(|(role, _)| role).as_deref(),
        Some("Terminal")
    );

    call.app.cx.simulate_keystrokes("escape");
    let tree = call.tree();
    assert!(tree.has("List", "Channels") && tree.has("Button", "Stop watching"));
    assert_eq!(tree.with_role("Terminal").len(), 1, "still open");
    call.app.cx.simulate_keystrokes("escape");
    assert!(call.tree().with_role("Terminal").is_empty());
}

impl InCall<'_> {
    /// The keys go to your terminal's tile.
    fn keys_to_your_tile(&mut self) {
        let me = self.app.shell(|s, _, _| s.client.user_id());
        self.app.keys_to_tile(TileId::Terminal(me));
    }

    /// You share a terminal that Mira watches; others see `lines` of it.
    fn share(&mut self, lines: &[&str]) -> UserId {
        self.yours_is(YourTerminal::On {
            watchers: vec![self.mira.id],
        });
        let packets = screen(1, lines);
        self.app.shell(move |s, _, cx| {
            let me = s.client.user_id();
            s.client.pretend_your_screen(packets);
            s.terminal_screen_came(me, cx);
            cx.notify();
            me
        })
    }
}

/// You always see that you share it, what others see of it, and who.
#[gpui::test]
fn your_own_terminal_is_a_tile_that_says_who_watches(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    call.yours_is(YourTerminal::Starting);
    assert!(!call.tree().has("Button", "Your terminal, open"), "not yet");
    call.share(&["$ cargo test", "all passed"]);
    let tree = call.tree();
    let tile = tree.labelled("Your terminal, open");
    assert_eq!(tile.description.as_deref(), Some("Mira is watching."));
    assert!(call.app.cx.debug_bounds("watched-by").is_some());

    call.keys_to_your_tile();
    call.app.press("enter");
    let tree = call.tree();
    let terminal = tree.one("Terminal");
    assert_eq!(terminal.label.as_deref(), Some("Your terminal"));
    let lines = labels(&tree, "Paragraph");
    assert_eq!(lines, ["$ cargo test", "all passed"], "as they see it");
    let watched = call.app.cx.debug_bounds("watched-by");
    assert!(watched.is_some(), "large, it says how many watch");
    assert!(!tree.has("Button", "Stop watching"));

    for over in [
        YourTerminal::Stopping,
        YourTerminal::Stopped(TerminalStop::You),
    ] {
        call.yours_is(over);
        let tree = call.tree();
        assert!(tree.with_role("Terminal").is_empty(), "it's over");
        assert!(!tree.has("Button", "Your terminal, open"));
    }
}

#[gpui::test]
fn your_terminal_put_away_stays_grey_and_says_it_is_still_seen(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    let mut answers = call.app.shell(|s, _, _| s.client.pretend_answers());
    let me = call.share(&["$ make"]);
    right_click(&mut call, me);
    let offered = [
        "Enlarge",
        "Bigger",
        "Move the tile",
        "Hide for me",
        "Stop sharing",
        "Pop out",
    ];
    assert_eq!(menu_items(&mut call), offered);
    call.app.cx.simulate_keystrokes("home down down down enter");
    let grey = "Your terminal. Hidden for you. Others still see it.";
    assert_eq!(call.tree().buttons_in(grey), ["Show", "Stop sharing"]);
    assert_eq!(answers.next_answer(), None, "it's shared as before");

    // The keys alone: what's in its menu ends it, or shows it again.
    call.keys_to_your_tile();
    call.app.tab_to("Show");
    call.app.cx.simulate_keystrokes("shift-f10");
    assert_eq!(
        menu_items(&mut call),
        ["Show", "Bigger", "Move the tile", "Stop sharing"]
    );
    call.app.cx.simulate_keystrokes("end enter");
    call.tree();
    assert_eq!(answers.next_answer(), Some(false));
    call.keys_to_your_tile();
    call.app.tab_to("Show");
    call.app.press("enter");
    assert!(call.tree().has("Button", "Your terminal, open"));
}

#[gpui::test]
fn someone_s_terminal_answers_a_right_click_and_the_keys_alike(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    let mira = call.mira.id;
    right_click(&mut call, mira);
    assert_eq!(
        menu_items(&mut call),
        [
            "Watch",
            "Bigger",
            "Move the tile",
            "Message",
            "View profile",
            "Pop out",
        ]
    );
    call.app.cx.simulate_keystrokes("escape");

    call.watch(&["$ make"]);
    let offered = [
        "Enlarge",
        "Bigger",
        "Move the tile",
        "Message",
        "View profile",
        "Stop watching",
        "Pop out",
    ];
    call.app.keys_to_tile(TileId::Terminal(mira));
    call.app.cx.simulate_keystrokes("shift-f10");
    assert_eq!(menu_items(&mut call), offered);
    call.app.cx.simulate_keystrokes("home enter");
    assert!(!call.tree().with_role("Terminal").is_empty(), "it's large");

    call.app.cx.simulate_keystrokes("shift-f10");
    let items = menu_items(&mut call);
    let large = ["Back to the call", "Only the terminal", "Message"];
    assert_eq!(items[..3], large);
    call.app.cx.simulate_keystrokes("home enter");
    assert!(call.tree().has("Button", "Mira's terminal, open"));

    // What it was open for goes, and so does the menu.
    right_click(&mut call, mira);
    assert_eq!(menu_items(&mut call), offered);
    call.app.shell(move |s, _, cx| {
        s.client.unwatch_terminal(mira);
        s.terminal_screen_came(mira, cx);
    });
    assert!(menu_items(&mut call).is_empty());
}

/// Again, and it's back where it was: on its tile, which has the keys all along.
#[gpui::test]
fn h_puts_someone_s_terminal_away_and_back_on_its_tile(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    let mira = call.mira.id;
    call.app.shell(|s, _, _| {
        s.client.pretend_online();
        s.client.pretend_terminals_can_be_watched();
    });
    call.watch(&["$ make"]);
    call.app.keys_to_tile(TileId::Terminal(mira));
    let watched =
        |call: &mut InCall<'_>| (call.app).shell(move |s, _, _| s.has_open_terminal(mira));
    call.app.press("h");
    assert!(!watched(&mut call));
    call.app.press("h");
    assert!(watched(&mut call));
    assert!(call.app.shell(|s, _, _| s.large_tile()).is_none());
    let on = call.app.shell(|s, window, cx| {
        let keys = window.focused(cx)?;
        s.stage_look.tile_with(&keys)
    });
    assert_eq!(on, Some(TileId::Terminal(mira)));
}

/// As on a picture, and as Escape does.
#[gpui::test]
fn a_double_click_on_an_opened_terminal_goes_back(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    call.watch(&["$ cargo test"]);
    let mira = call.mira.id;
    (call.app).shell(move |s, window, cx| s.open_terminal(mira, window, cx));
    call.app.cx.run_until_parked();
    let window = call.app.cx.update(|window, _| window.viewport_size());
    let at = gpui::point(window.width / 3.0, window.height / 2.0);
    let opened = |call: &mut InCall<'_>| call.app.shell(|s, _, _| s.terminals.opened);
    for click_count in [1, 2] {
        assert_eq!(opened(&mut call), Some(mira));
        call.app.cx.simulate_event(gpui::MouseDownEvent {
            position: at,
            modifiers: Modifiers::none(),
            button: gpui::MouseButton::Left,
            click_count,
            first_mouse: false,
        });
        call.app.cx.run_until_parked();
    }
    assert_eq!(opened(&mut call), None);
}
