//! Quick capture from the press to the note in the corner, on GPUI's test windows and
//! drawn pictures: nothing here can see the screen, ask macOS for anything or reach a
//! server.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, MouseButton, TestAppContext, VisualTestContext,
    point, px,
};
use yapp_client_core::cache::Cache;
use yapp_client_core::call::{ShareStarted, ShareTarget};
use yapp_client_core::{ConnectionState, UndoSend};
use yapp_domain::{ChannelKind, ChannelMedium, Role, Seq, Standing, UserId, WorkspaceId};
use yapp_global_keys::{FakeKeys, RegisterError};
use yapp_media_livekit::capture::still::TestStills;
use yapp_protocol::http::{ChannelDto, DirectDto, WorkspaceDto};

use super::*;
use crate::a11y_tree;

/// What happens on the client's runtime is looked for this often, this many times: half a
/// minute, far longer than a slow machine needs.
const A_MOMENT: Duration = Duration::from_millis(10);
const TRIES: usize = 3000;

/// A signed-in app with quick capture, a workspace and a conversation.
struct App {
    rt: tokio::runtime::Runtime,
    client: ClientHandle,
    stills: TestStills,
    keys: FakeKeys,
    capture: Entity<QuickCapture>,
    dir: tempfile::TempDir,
    design: ChannelId,
    shown: Rc<RefCell<Vec<ChannelId>>>,
}

fn user(id: UserId, name: &str) -> UserDto {
    UserDto {
        id,
        username: name.to_lowercase(),
        display_name: name.into(),
        avatar: None,
        bot: false,
    }
}

fn channel(id: ChannelId, workspace: WorkspaceId, name: &str) -> ChannelDto {
    ChannelDto {
        id,
        workspace_id: workspace,
        name: name.into(),
        kind: ChannelKind::Public,
        medium: ChannelMedium::Text,
        latest_seq: Seq::ZERO,
        last_read_seq: Seq::ZERO,
        topic: String::new(),
        muted: false,
        muted_until: None,
        slow_mode_s: 0,
        room: None,
        access: Default::default(),
        repository: None,
    }
}

/// What the server says you belong to: the workspace, with or without its channels.
fn belongs(
    path: &std::path::Path,
    rt: &tokio::runtime::Runtime,
    channels: &[(ChannelId, &str)],
    directs: Vec<DirectDto>,
) {
    let id = WorkspaceId::new();
    let workspace = WorkspaceDto {
        id,
        name: "Acme".into(),
        role: Role::Member,
        sign_up_allowed: false,
        channels: (channels.iter())
            .map(|(channel_id, name)| channel(*channel_id, id, name))
            .collect(),
        lockdown: None,
        timed_out_until: None,
        rules_pending: false,
        welcome_waits: false,
        everyone_moves: false,
        may_start_rooms: false,
        may_make_events: false,
        everyone_starts_rooms: false,
        everyone_makes_events: false,
        link_cards_off: false,
        youtube_cards_off: false,
        games_off: false,
        kept_out: Vec::new(),
        tone: Default::default(),
        soundboard: false,
        standing: None,
        sections: Vec::new(),
        look: Default::default(),
    };
    let cache = Cache::open(path).unwrap();
    rt.block_on(cache.upsert_directory(vec![workspace], directs))
        .unwrap();
}

impl App {
    fn new(cx: &mut TestAppContext) -> App {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.sqlite3");
        let (you, bob) = (UserId::new(), user(UserId::new(), "Bob"));
        let design = ChannelId::new();
        let direct = DirectDto {
            id: ChannelId::new(),
            members: vec![user(you, "You"), bob],
            latest_seq: Seq::ZERO,
            last_read_seq: Seq::ZERO,
            muted: false,
            muted_until: None,
        };
        belongs(
            &path,
            &rt,
            &[(design, "design"), (ChannelId::new(), "general")],
            vec![direct],
        );
        let client = rt.block_on(ClientHandle::open_offline(&path, you)).unwrap();
        client.pretend_connection(ConnectionState::Online);
        let stills = TestStills::default();
        let keys = FakeKeys::default();
        let ports = Ports {
            stills: Arc::new(stills.clone()),
            keys: Some(Rc::new(keys.clone())),
            float: |window| Some(window.window_handle().window_id().as_u64()),
            cover: |_| None,
        };
        let shown: Rc<RefCell<Vec<ChannelId>>> = Rc::default();
        let capture = cx.update(|cx| {
            crate::keys::bind_keys(cx);
            install(ports, cx);
            let capture = begin(client.clone(), crate::job::Jobs::on(rt.handle()), cx).unwrap();
            let shown = shown.clone();
            cx.subscribe(&capture, move |_, event, _| {
                let QuickCaptureEvent::Show(channel) = *event;
                shown.borrow_mut().push(channel);
            })
            .detach();
            capture
        });
        App {
            rt,
            client,
            stills,
            keys,
            capture,
            dir,
            design,
            shown,
        }
    }

    fn undo_send(&self, choice: UndoSend) {
        self.rt.block_on(self.client.set_undo_send(choice)).unwrap();
    }

    fn press(&self, cx: &mut TestAppContext) {
        self.capture.update(cx, |q, cx| q.press(Duration::ZERO, cx));
        cx.run_until_parked();
    }

    /// The window in front, as a test drives it.
    fn front(&self, cx: &TestAppContext) -> VisualTestContext {
        let window = cx.read(|cx| match &self.capture.read(cx).stage {
            Stage::Notice(window) | Stage::Card { window, .. } => *window,
            Stage::Choosing(shots) => shots[0].window,
            Stage::Idle | Stage::Working => panic!("a window is open"),
        });
        VisualTestContext::from_window(window, cx)
    }

    /// The window in the corner about the capture sent last.
    fn corner(&self, cx: &TestAppContext) -> VisualTestContext {
        let sending = |cx: &gpui::App| self.capture.read(cx).sending.last().unwrap().window;
        VisualTestContext::from_window(cx.read(sending).expect("a note"), cx)
    }

    fn keys(&self, cx: &mut TestAppContext, keys: &str) {
        self.front(cx).simulate_keystrokes(keys);
        cx.run_until_parked();
    }

    /// Up to the card, with the whole first display on it.
    fn card(&self, cx: &mut TestAppContext) {
        self.press(cx);
        self.keys(cx, "enter");
    }

    /// Up to the caption, on its way to # design.
    fn caption(&self, cx: &mut TestAppContext) {
        self.card(cx);
        self.type_in(cx, "design");
        self.keys(cx, "enter");
        self.settle(cx);
    }

    fn type_in(&self, cx: &mut TestAppContext, text: &str) {
        self.front(cx).simulate_input(text);
        cx.run_until_parked();
    }

    /// The Enter that picked the place is let go, and a moment passes: now it means Send.
    fn settle(&self, cx: &mut TestAppContext) {
        self.release(cx, "enter");
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
    }

    fn release(&self, cx: &mut TestAppContext, key: &'static str) {
        let keystroke = Keystroke::parse(key).unwrap();
        self.front(cx).simulate_event(KeyUpEvent { keystroke });
        cx.run_until_parked();
    }

    /// The card, told that where you can write is now `channels` of the workspace.
    fn now_in(&self, cx: &mut TestAppContext, channels: &[(ChannelId, &str)]) {
        let path = self.dir.path().join("c.sqlite3");
        belongs(&path, &self.rt, channels, Vec::new());
        self.capture.update(cx, |q, cx| {
            let Stage::Card { card, .. } = &q.stage else {
                panic!("a card is open");
            };
            card.update(cx, |c, cx| c.refresh(cx));
        });
        cx.run_until_parked();
    }

    /// Let jobs on the client's runtime get on, until `done`.
    fn wait(&self, cx: &mut TestAppContext, done: impl Fn(&QuickCapture, &gpui::App) -> bool) {
        for _ in 0..TRIES {
            cx.run_until_parked();
            if cx.read(|cx| done(self.capture.read(cx), cx)) {
                return;
            }
            self.rt
                .block_on(async { tokio::time::sleep(A_MOMENT).await });
        }
        panic!("it never happened");
    }

    fn sending(&self, cx: &TestAppContext) -> usize {
        cx.read(|cx| self.capture.read(cx).sending.len())
    }

    fn idle(&self, cx: &TestAppContext) -> bool {
        cx.read(|cx| matches!(self.capture.read(cx).stage, Stage::Idle))
    }

    fn state(&self, cx: &TestAppContext) -> State {
        cx.read(|cx| {
            let sending = self.capture.read(cx).sending.last().unwrap();
            sending.status.read(cx).state().clone()
        })
    }
}

/// The number `cx`'s window has here, as `Ports::float` gives it.
fn number(cx: &mut VisualTestContext) -> u64 {
    cx.update(|window, _| window.window_handle().window_id().as_u64())
}

fn windows(cx: &TestAppContext) -> usize {
    cx.windows().len()
}

/// Tab to the button called `label` and press it, as the keyboard does.
fn push(cx: &mut VisualTestContext, label: &str) {
    for _ in 0..20 {
        let tree = a11y_tree::tree(cx);
        if tree.focus.as_ref() == Some(&tree.labelled(label).key) {
            let keystroke = Keystroke::parse("enter").unwrap();
            cx.simulate_event(KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            });
            cx.simulate_event(KeyUpEvent { keystroke });
            cx.run_until_parked();
            return;
        }
        cx.simulate_keystrokes("tab");
    }
    panic!("Tab never reaches {label:?}");
}

#[gpui::test]
fn from_the_press_to_the_note_and_nothing_has_left_yet(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.press(cx);
    assert_eq!((windows(cx), app.stills.taken()), (1, 1));
    app.keys(cx, "enter");
    assert_eq!(windows(cx), 1, "the card, and the overlay is gone");
    let mut card = app.front(cx);
    a11y_tree::tree(&mut card).labelled("Your picture, 3840 by 2160 pixels");

    app.type_in(cx, "design");
    app.keys(cx, "enter");
    let tree = a11y_tree::tree(&mut app.front(cx));
    assert_eq!(tree.labelled("Send to #design in Acme").role, "Button");
    assert_eq!(app.sending(cx), 0, "the first Enter only picks");

    app.type_in(cx, "look here");
    app.settle(cx);
    app.keys_then_idle(cx, "enter");
    assert_eq!(app.state(cx), State::Held);
    let tree = a11y_tree::tree(&mut app.corner(cx));
    tree.labelled("Sending to #design in Acme");
    assert_eq!(tree.labelled("Undo").role, "Button");
}

/// The picture would go nowhere: nothing is captured, and a card says why.
#[gpui::test]
fn while_trying_out_a_role_no_picture_is_taken(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.client.try_out(
        WorkspaceId::new(),
        Standing::built_in(Role::Member),
        Vec::new(),
    );
    app.press(cx);
    assert_eq!(app.stills.taken(), 0);
    let stage = cx.read(|cx| matches!(app.capture.read(cx).stage, Stage::Notice(_)));
    assert!(stage, "it's said");
    app.client.stop_trying_out();
    app.capture.update(cx, |q, cx| q.clear(cx));
    app.press(cx);
    assert_eq!(app.stills.taken(), 1);
}

#[gpui::test]
fn enter_held_down_or_pressed_twice_at_once_never_sends(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.card(cx);
    app.type_in(cx, "design");
    app.keys(cx, "enter enter enter");
    assert_eq!(app.sending(cx), 0);
    a11y_tree::tree(&mut app.front(cx)).labelled("Send to #design in Acme");
    // Still held, a good while later.
    for _ in 0..20 {
        cx.executor().advance_clock(Duration::from_millis(100));
        app.keys(cx, "enter");
    }
    assert_eq!(app.sending(cx), 0, "only a new press sends");
    app.release(cx, "enter");
    app.keys_then_idle(cx, "enter");
    assert_eq!(app.sending(cx), 1);
}

#[gpui::test]
fn a_place_picked_with_the_mouse_waits_for_no_key(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.card(cx);
    app.type_in(cx, "design");
    app.capture.update(cx, |q, cx| {
        let Stage::Card { window, card } = &q.stage else {
            panic!("a card is open");
        };
        let card = card.clone();
        let picked = window.update(cx, |_, window, cx| {
            card.update(cx, |c, cx| c.click_first(window, cx))
        });
        picked.unwrap();
    });
    cx.executor().advance_clock(Duration::from_secs(1));
    app.keys_then_idle(cx, "enter");
    assert_eq!(app.sending(cx), 1);
}

#[gpui::test]
fn the_place_highlighted_stays_the_same_one_when_the_list_changes(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.card(cx);
    app.type_in(cx, "des");
    let desk = ChannelId::new();
    app.now_in(cx, &[(desk, "desk"), (app.design, "design")]);
    app.keys(cx, "enter");
    a11y_tree::tree(&mut app.front(cx)).labelled("Send to #design in Acme");
    app.keys(cx, "escape");
    // Gone: nothing is highlighted in its stead, so Enter picks nothing.
    app.now_in(cx, &[(desk, "desk")]);
    app.keys(cx, "enter");
    a11y_tree::tree(&mut app.front(cx)).labelled("Where to");
}

#[gpui::test]
fn the_next_picture_leaves_out_our_notes_and_nothing_else_of_ours(cx: &mut TestAppContext) {
    let app = App::new(cx);
    let main = number(cx.add_empty_window());
    app.caption(cx);
    app.keys_then_idle(cx, "enter");
    let note = number(&mut app.corner(cx));
    app.press(cx);
    let left_out = app.stills.left_out();
    assert!(left_out.contains(&note), "the note");
    assert!(!left_out.contains(&main), "YAPP itself");
}

#[gpui::test]
fn a_display_without_a_picture_doesnt_stop_the_others(cx: &mut TestAppContext) {
    let app = App::new(cx);
    cx.simulate_display_added(DisplayId::new(2), None);
    app.stills.lose(2);
    app.press(cx);
    assert_eq!(windows(cx), 1);
    let tree = a11y_tree::tree(&mut app.front(cx));
    assert!(tree.one("Dialog").label.as_deref() != Some("No picture was taken"));
    app.keys(cx, "enter");
    a11y_tree::tree(&mut app.front(cx)).labelled("Your picture, 3840 by 2160 pixels");
}

#[gpui::test]
fn without_an_answer_the_note_doesnt_say_sent_or_not_sent(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.caption(cx);
    app.keys_then_idle(cx, "enter");
    app.capture.update(cx, |q, cx| {
        let id = q.sending.last().unwrap().id;
        q.sent(id, Err(ClientError::MaybeSent), cx);
    });
    cx.run_until_parked();
    assert_eq!(app.state(cx), State::Unsure);
    cx.executor().advance_clock(Duration::from_secs(600));
    cx.run_until_parked();
    push(&mut app.corner(cx), "Open the picture again");
    a11y_tree::tree(&mut app.front(cx)).labelled("Send to #design in Acme");
}

#[gpui::test]
fn enter_with_nothing_typed_or_chosen_picks_nothing(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.card(cx);
    app.keys(cx, "enter");
    let tree = a11y_tree::tree(&mut app.front(cx));
    tree.labelled("Where to");
    assert!(
        tree.with_role("ListItem").is_empty(),
        "never wrote anywhere"
    );
}

#[gpui::test]
fn the_last_place_is_offered_but_never_chosen_for_you(cx: &mut TestAppContext) {
    let app = App::new(cx);
    let before = app.client.send_message(app.design, "hello");
    app.rt.block_on(before).unwrap();
    app.card(cx);
    let offered = a11y_tree::tree(&mut app.front(cx));
    assert_eq!(
        offered.one("ListItem").label.as_deref(),
        Some("#design in Acme")
    );
    app.keys(cx, "enter");
    a11y_tree::tree(&mut app.front(cx)).labelled("Where to");
    app.keys(cx, "down enter");
    a11y_tree::tree(&mut app.front(cx)).labelled("Send to #design in Acme");
}

/// Whatever is left out of the shared screen, on Windows and Linux.
#[gpui::test]
fn while_a_screen_is_shared_that_may_show_it_the_card_keeps_places_to_itself(
    cx: &mut TestAppContext,
) {
    let app = App::new(cx);
    let before = app.client.send_message(app.design, "hello");
    app.rt.block_on(before).unwrap();
    let sharing = |may_show_new_windows| {
        let started = ShareStarted {
            shows_this_app: false,
            leaves_app_out: false,
            may_show_new_windows,
            sound: None,
        };
        app.client.pretend_sharing(ShareTarget::Screen(1), started);
    };
    let places = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        a11y_tree::tree(&mut app.front(cx))
            .with_role("ListItem")
            .len()
    };
    app.card(cx);
    assert_eq!(places(cx), 1);
    sharing(true);
    assert_eq!(places(cx), 0, "the share began with the card open");
    sharing(false);
    assert_eq!(places(cx), 1, "a share no window of ours gets into");
    sharing(true);
    app.type_in(cx, "design");
    app.keys(cx, "enter");
    a11y_tree::tree(&mut app.front(cx)).labelled("People watching your screen can see this.");
}

#[gpui::test]
fn undo_brings_the_card_back_as_it_was(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.caption(cx);
    app.type_in(cx, "look here");
    app.keys_then_idle(cx, "enter");
    push(&mut app.corner(cx), "Undo");
    assert_eq!((app.sending(cx), windows(cx)), (0, 1));
    let tree = a11y_tree::tree(&mut app.front(cx));
    tree.labelled("Send to #design in Acme");
    let caption = tree.labelled("Caption (optional)");
    assert_eq!(caption.value.as_deref(), Some("look here"));
}

#[gpui::test]
fn undo_by_keyboard_is_the_shortcut_and_command_z(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.caption(cx);
    app.keys_then_idle(cx, "enter");
    app.press(cx);
    assert_eq!(windows(cx), 2, "a new capture may begin meanwhile");
    app.keys(cx, "secondary-z");
    assert_eq!((app.sending(cx), windows(cx)), (0, 1));
    a11y_tree::tree(&mut app.front(cx)).labelled("Send to #design in Acme");
}

#[gpui::test]
fn undo_during_another_capture_waits_for_it(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.caption(cx);
    app.keys_then_idle(cx, "enter");
    app.card(cx);
    push(&mut app.corner(cx), "Undo");
    assert!(matches!(app.state(cx), State::NotSent(_)));
    assert_eq!(windows(cx), 2, "both are there");
    app.keys(cx, "escape");
    push(&mut app.corner(cx), "Open the picture again");
    assert_eq!((app.sending(cx), windows(cx)), (0, 1));
}

#[gpui::test]
fn a_send_that_fails_keeps_the_picture(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.undo_send(UndoSend::Off);
    app.caption(cx);
    app.keys_then_idle(cx, "enter");
    app.wait(cx, |q, cx| {
        matches!(q.sending[0].status.read(cx).state(), State::NotSent(_))
    });
    cx.executor().advance_clock(Duration::from_secs(600));
    cx.run_until_parked();
    assert_eq!(app.sending(cx), 1, "it doesn't go away by itself");
    push(&mut app.corner(cx), "Open the picture again");
    a11y_tree::tree(&mut app.front(cx)).labelled("Send to #design in Acme");
}

#[gpui::test]
fn show_message_opens_it_and_the_note_goes_by_itself(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.caption(cx);
    app.keys_then_idle(cx, "enter");
    let sent = |cx: &mut TestAppContext| {
        app.capture.update(cx, |q, cx| {
            let id = q.sending.last().unwrap().id;
            q.sent(id, Ok(PictureSent::In(app.design)), cx);
        });
        cx.run_until_parked();
    };
    sent(cx);
    push(&mut app.corner(cx), "Show message");
    assert_eq!(*app.shown.borrow(), [app.design]);
    assert_eq!(app.sending(cx), 0);

    app.capture.update(cx, |q, _| q.prefs.offered = true);
    app.caption(cx);
    app.keys_then_idle(cx, "enter");
    sent(cx);
    cx.executor().advance_clock(SENT_SHOWN_FOR);
    cx.run_until_parked();
    assert_eq!((app.sending(cx), windows(cx)), (0, 0));
}

#[gpui::test]
fn escape_goes_one_step_back_each_time_and_never_sends(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.press(cx);
    app.keys(cx, "escape");
    assert!(app.idle(cx));
    assert_eq!(windows(cx), 0);

    app.caption(cx);
    app.keys(cx, "escape");
    a11y_tree::tree(&mut app.front(cx)).labelled("Where to");
    app.keys(cx, "escape");
    assert!(app.idle(cx));
    assert_eq!((windows(cx), app.sending(cx)), (0, 0));
}

#[gpui::test]
fn a_drag_is_taken_when_let_go_and_a_click_isnt(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.press(cx);
    let mut overlay = app.front(cx);
    let (from, to) = (point(px(300.0), px(200.0)), point(px(100.0), px(50.0)));
    overlay.simulate_click(from, Modifiers::none());
    assert_eq!(windows(cx), 1);
    assert!(!app.idle(cx), "a click chooses nothing");
    let left = MouseButton::Left;
    overlay.simulate_mouse_down(from, left, Modifiers::none());
    overlay.simulate_mouse_move(to, left, Modifiers::none());
    let tree = a11y_tree::tree(&mut overlay);
    tree.labelled("400 by 300 pixels, 200 from the left, 100 from the top");
    overlay.simulate_mouse_up(to, left, Modifiers::none());
    cx.run_until_parked();
    a11y_tree::tree(&mut app.front(cx)).labelled("Your picture, 400 by 300 pixels");
}

#[gpui::test]
fn the_keyboard_alone_chooses_a_part(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.press(cx);
    app.keys(cx, "right shift-left shift-down alt-shift-down");
    app.keys(cx, "enter");
    // 480 by 320 points at two pixels a point; 10 narrower, 11 taller.
    a11y_tree::tree(&mut app.front(cx)).labelled("Your picture, 940 by 662 pixels");
}

#[gpui::test]
fn a_right_click_cancels(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.press(cx);
    let at = point(px(10.0), px(10.0));
    let mut overlay = app.front(cx);
    overlay.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
    assert!(app.idle(cx));
    assert_eq!(windows(cx), 0);
}

#[gpui::test]
fn each_display_has_its_overlay_and_its_own_scale(cx: &mut TestAppContext) {
    let app = App::new(cx);
    cx.simulate_display_added(DisplayId::new(2), None);
    app.press(cx);
    assert_eq!(windows(cx), 2);
    let label = |cx: &mut VisualTestContext| {
        let dialog = a11y_tree::tree(cx).one("Dialog").label.clone();
        dialog.unwrap_or_default()
    };
    assert!(label(&mut app.front(cx)).contains("display 1 of 2"));
    let second = cx.read(|cx| match &app.capture.read(cx).stage {
        Stage::Choosing(shots) => shots[1].window,
        _ => panic!("choosing"),
    });
    let mut second = VisualTestContext::from_window(second, cx);
    assert!(label(&mut second).contains("display 2 of 2"));
    second.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(windows(cx), 1, "both overlays are gone");
    // One pixel a point on the second.
    a11y_tree::tree(&mut app.front(cx)).labelled("Your picture, 1920 by 1080 pixels");
}

#[gpui::test]
fn a_display_coming_or_going_cancels_choosing_but_keeps_a_card(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.press(cx);
    cx.simulate_display_added(DisplayId::new(2), None);
    cx.run_until_parked();
    assert!(app.idle(cx));
    assert_eq!(windows(cx), 0);
    app.card(cx);
    cx.simulate_display_removed(DisplayId::new(2));
    cx.run_until_parked();
    assert_eq!(windows(cx), 1);
}

#[gpui::test]
fn a_second_press_keeps_whats_open(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.press(cx);
    app.press(cx);
    assert_eq!((windows(cx), app.stills.taken()), (1, 1));
    app.keys(cx, "enter");
    app.type_in(cx, "des");
    app.press(cx);
    assert_eq!((windows(cx), app.stills.taken()), (1, 1));
    let tree = a11y_tree::tree(&mut app.front(cx));
    assert_eq!(tree.labelled("Where to").value.as_deref(), Some("des"));
}

#[gpui::test]
fn offline_it_stays_until_youre_back(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.caption(cx);
    let offline = ConnectionState::Offline { retry_in_ms: 0 };
    app.client.pretend_connection(offline);
    cx.run_until_parked();
    let says = "You're offline. The picture stays here until you're back.";
    a11y_tree::tree(&mut app.front(cx)).labelled(says);
    app.keys(cx, "enter");
    push(&mut app.front(cx), "Send to #design in Acme");
    assert_eq!(app.sending(cx), 0);
    app.client.pretend_connection(ConnectionState::Online);
    cx.run_until_parked();
    push(&mut app.front(cx), "Send to #design in Acme");
    assert_eq!(app.sending(cx), 1);
}

#[gpui::test]
fn a_place_lost_after_picking_it_is_said_and_picked_again(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.caption(cx);
    let path = app.dir.path().join("c.sqlite3");
    belongs(&path, &app.rt, &[], Vec::new());
    // No event told the card: Send looks for itself.
    app.keys(cx, "enter");
    assert_eq!(app.sending(cx), 0);
    let tree = a11y_tree::tree(&mut app.front(cx));
    let says = "You can't send to #design in Acme any more. Pick another place.";
    assert_eq!(tree.labelled(says).role, "Alert");
    tree.labelled("Where to");
    tree.labelled("Your picture, 3840 by 2160 pixels");
}

#[gpui::test]
fn signing_out_closes_it_all_and_takes_back_whats_held(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.caption(cx);
    app.keys_then_idle(cx, "enter");
    app.press(cx);
    let hold = cx.read(|cx| app.capture.read(cx).sending[0].hold.clone());
    cx.update(end);
    cx.run_until_parked();
    assert_eq!(windows(cx), 0);
    assert!(!hold.take_back(), "taken back already");
    assert!(!cx.read(available), "no command, and no shortcut");
    cx.update(start);
    cx.run_until_parked();
    assert_eq!(windows(cx), 0);
}

#[gpui::test]
fn it_ends_the_moment_signing_out_begins(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.turn_shortcut(cx, true);
    app.caption(cx);
    app.keys_then_idle(cx, "enter");
    app.card(cx);
    let hold = cx.read(|cx| app.capture.read(cx).sending[0].hold.clone());
    let (rt, client) = (crate::job::Jobs::on(app.rt.handle()), app.client.clone());
    let (shell, cx) = cx.add_window_view(|window, cx| {
        crate::shell::Shell::new(rt, client, false, None, Rc::default(), window, cx)
    });
    // The server hasn't been told yet, let alone answered.
    cx.update(|_, cx| {
        shell.update(cx, |s, cx| s.end_session(None, cx));
        assert!(!available(cx));
        assert!(
            app.keys.registered().is_empty(),
            "the shortcut is given back"
        );
        assert!(!hold.take_back(), "taken back already");
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1, "only YAPP's own");
}

#[gpui::test]
fn signing_out_while_the_picture_is_taken_opens_nothing(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.capture.update(cx, |q, cx| q.press(Duration::ZERO, cx));
    cx.update(end);
    cx.run_until_parked();
    assert_eq!(windows(cx), 0);
}

#[gpui::test]
fn macos_is_asked_once_after_we_said_why_and_only_if_you_go_on(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.stills.permit(false);
    app.press(cx);
    let tree = a11y_tree::tree(&mut app.front(cx));
    tree.labelled("Continue");
    assert_eq!(app.stills.asked(), 0, "nothing asked yet");
    app.keys(cx, "escape");
    assert_eq!((app.stills.asked(), windows(cx)), (0, 0));

    app.press(cx);
    app.keys(cx, "enter");
    assert_eq!((app.stills.asked(), app.stills.taken()), (1, 0));
    assert!(app.idle(cx), "macOS has the word now");

    app.press(cx);
    let tree = a11y_tree::tree(&mut app.front(cx));
    tree.labelled("YAPP isn't allowed to see your screen");
    tree.labelled("Open System Settings");
    app.keys(cx, "escape");
    assert_eq!(app.stills.asked(), 1, "never twice");

    app.kept(|prefs| prefs.asked);
    app.stills.permit(true);
    app.press(cx);
    assert_eq!(app.stills.taken(), 1);
}

#[gpui::test]
fn permission_taken_away_or_a_failure_never_shows_an_empty_picture(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.stills.fail_with(Some(CaptureError::NotPermitted));
    app.press(cx);
    a11y_tree::tree(&mut app.front(cx)).labelled("YAPP isn't allowed to see your screen");
    app.keys(cx, "escape");
    app.stills
        .fail_with(Some(CaptureError::Failed("the display slept".into())));
    app.press(cx);
    let tree = a11y_tree::tree(&mut app.front(cx));
    tree.labelled("No picture was taken");
    app.keys(cx, "enter");
    assert!(app.idle(cx));
    assert_eq!(windows(cx), 0);
}

#[gpui::test]
fn without_ports_there_is_no_quick_capture(cx: &mut TestAppContext) {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let client = rt
        .block_on(ClientHandle::open_offline(
            &dir.path().join("c.sqlite3"),
            UserId::new(),
        ))
        .unwrap();
    let none = cx.update(|cx| begin(client, crate::job::Jobs::on(rt.handle()), cx).is_none());
    assert!(none);
    assert!(!cx.read(available));
}

#[gpui::test]
fn the_shortcut_is_off_until_turned_on_and_only_yours_while_signed_in(cx: &mut TestAppContext) {
    let app = App::new(cx);
    assert!(app.keys.registered().is_empty());
    app.turn_shortcut(cx, true);
    assert_eq!(app.keys.registered(), [SUGGESTED]);
    assert!(app.keys.press(SUGGESTED));
    cx.run_until_parked();
    assert_eq!(windows(cx), 1, "the overlay");
    app.keys(cx, "escape");
    app.kept(|prefs| prefs.shortcut);
    app.turn_shortcut(cx, false);
    assert!(!app.keys.press(SUGGESTED));
    app.kept(|prefs| !prefs.shortcut);

    app.turn_shortcut(cx, true);
    cx.update(end);
    assert!(app.keys.registered().is_empty(), "signed out");
    app.kept(|prefs| prefs.shortcut);
    let again = cx.update(|cx| {
        begin(
            app.client.clone(),
            crate::job::Jobs::on(app.rt.handle()),
            cx,
        )
    });
    assert!(again.is_some());
    assert_eq!(app.keys.registered(), [SUGGESTED], "kept on this device");
}

#[gpui::test]
fn turning_the_shortcut_on_asks_macos_once_and_takes_no_picture(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.stills.permit(false);
    app.turn_shortcut(cx, true);
    a11y_tree::tree(&mut app.front(cx)).labelled("Continue");
    // Allowed the moment it's asked, as when another copy of YAPP already was.
    app.stills.permit(true);
    app.keys(cx, "enter");
    assert_eq!((app.stills.asked(), app.stills.taken()), (1, 0));
    assert!(app.idle(cx));
}

#[gpui::test]
fn refused_the_shortcut_can_be_turned_off_on_the_spot(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.stills.permit(false);
    app.capture.update(cx, |q, _| q.prefs.asked = true);
    app.turn_shortcut(cx, true);
    a11y_tree::tree(&mut app.front(cx)).labelled("Turn the shortcut off");
    app.keys(cx, "escape");
    app.keys.press(SUGGESTED);
    cx.run_until_parked();
    push(&mut app.front(cx), "Turn the shortcut off");
    assert!(app.keys.registered().is_empty());
    assert_eq!(windows(cx), 0);
}

#[gpui::test]
fn other_keys_take_the_place_of_the_first_and_bad_ones_are_refused(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.turn_shortcut(cx, true);
    let pick = |cx: &mut TestAppContext, keys: &'static str| {
        let pressed = Keystroke::parse(keys).unwrap();
        app.capture.update(cx, |q, cx| q.pick_keys(&pressed, cx))
    };
    assert_eq!(pick(cx, "ctrl-shift-x"), Ok(()));
    assert_eq!(app.keys.registered(), ["ctrl-shift-x"]);
    for keys in ["x", "shift-x", "ctrl-alt-x"] {
        assert!(pick(cx, keys).is_err(), "{keys}");
    }
    assert_eq!(app.keys.registered(), ["ctrl-shift-x"], "as it was");
    app.capture.update(cx, |q, cx| q.use_suggested_keys(cx));
    assert_eq!(app.keys.registered(), [SUGGESTED]);
}

#[gpui::test]
fn keys_another_app_has_are_said_to_be(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.keys.refuse_with(Some(RegisterError::Taken));
    app.turn_shortcut(cx, true);
    let trouble = cx.read(|cx| {
        let capture = app.capture.read(cx);
        capture.shortcut_trouble().map(str::to_owned)
    });
    let says = "Another app uses these keys. Pick others.";
    assert_eq!(trouble.as_deref(), Some(says));
}

#[gpui::test]
fn the_shortcut_is_offered_once_after_the_first_capture_sent(cx: &mut TestAppContext) {
    let app = App::new(cx);
    let send = |cx: &mut TestAppContext| {
        app.caption(cx);
        app.keys_then_idle(cx, "enter");
        app.capture.update(cx, |q, cx| {
            let id = q.sending.last().unwrap().id;
            q.sent(id, Ok(PictureSent::In(app.design)), cx);
        });
        cx.executor().advance_clock(SENT_SHOWN_FOR);
        cx.run_until_parked();
    };
    send(cx);
    assert!(matches!(app.state(cx), State::Offer(_)));
    push(&mut app.corner(cx), "Turn the shortcut on");
    assert_eq!(app.keys.registered(), [SUGGESTED]);
    assert_eq!(app.sending(cx), 0);
    app.turn_shortcut(cx, false);
    send(cx);
    assert_eq!(app.sending(cx), 0, "never again");
    app.capture.update(cx, |q, _| q.prefs.offered = false);
    send(cx);
    assert_eq!(app.sending(cx), 1);
    cx.executor().advance_clock(OFFERED_FOR);
    cx.run_until_parked();
    assert_eq!(app.sending(cx), 0, "unanswered, it goes by itself");
}

/// The suggested keys here.
const SUGGESTED: &str = if cfg!(target_os = "macos") {
    "cmd-shift-2"
} else {
    "ctrl-shift-2"
};

impl App {
    fn turn_shortcut(&self, cx: &mut TestAppContext, on: bool) {
        self.capture.update(cx, |q, cx| q.turn_shortcut(on, cx));
        cx.run_until_parked();
    }

    /// Wait until this device keeps settings for next time that are `right`.
    fn kept(&self, right: impl Fn(&QuickCapturePrefs) -> bool) {
        for _ in 0..TRIES {
            if right(&self.client.quick_capture_prefs()) {
                return;
            }
            self.rt
                .block_on(async { tokio::time::sleep(A_MOMENT).await });
        }
        panic!("the settings were never kept");
    }

    /// Keys that end the card.
    fn keys_then_idle(&self, cx: &mut TestAppContext, keys: &str) {
        self.keys(cx, keys);
        assert!(self.idle(cx), "the card is gone");
    }
}
