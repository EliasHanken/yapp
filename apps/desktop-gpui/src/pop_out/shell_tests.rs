//! Popped-out tiles inside the shell: when one opens and goes, where it stands, what its
//! place in the call view says meanwhile, and what is asked of the call for it. The
//! system's part is made up here (`Ports`), so nothing opens on a screen.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyWindowHandle, Bounds, Context, DisplayId, Entity, KeyUpEvent, Keystroke, Modifiers,
    MouseButton, MouseDownEvent, MouseExitEvent, Pixels, PlatformInput, Point, TestAppContext,
    VisualTestContext, Window, WindowKind, WindowVisibility, point, px, size,
};
use yapp_client_core::call::{
    Picture, ShareFrame, ShareId, ShareStarted, ShareTarget, Speaker, TileSize, YourCamera,
};
use yapp_client_core::{ClientEvent, ClientHandle, Corner, PopOutPrefs};
use yapp_domain::{ChannelId, ChannelMedium, UserId};
use yapp_fixtures::{FixtureSpec, WorkspaceSpec};
use yapp_protocol::aside::AsideDto;
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::{ShareDto, ShareKind, ShareSlot};

use super::ports::{self, Display, Floating, Ports};
use super::tile::{LOOK_EVERY, Tile, TileEvent};
use super::{RESTS_AFTER, Target, window_options};
use crate::a11y_tree::tree;
use crate::camera_view::shell_tests::OneCamera;
use crate::form::testing::offline_client_with;
use crate::palette::Command;
use crate::person_menu::PersonAction;
use crate::shell::Shell;
use crate::stage::{StaysIn, TileAction, TileId};

thread_local! {
    /// Where the made-up system was asked to put tiles, in order.
    static PLACED: RefCell<Vec<Bounds<Pixels>>> = const { RefCell::new(Vec::new()) };
    /// Where the tile asked about was dragged to, if it was.
    static DRAGGED_TO: RefCell<Option<Bounds<Pixels>>> = const { RefCell::new(None) };
    /// How often a tile came along with the pointer.
    static DRAGS: Cell<usize> = const { Cell::new(0) };
    /// How often a tile was given the keyboard.
    static GIVEN: Cell<usize> = const { Cell::new(0) };
    /// Where the pointer is on the desktop, whether the button is held, and whether the
    /// pointer is on the tile: on a system that leaves the rest to YAPP.
    static POINTER: Cell<Option<Point<Pixels>>> = const { Cell::new(None) };
    static HELD: Cell<bool> = const { Cell::new(false) };
    static POINTED_AT: Cell<bool> = const { Cell::new(true) };
    /// The displays there are.
    static DISPLAYS: RefCell<Vec<Display>> = const { RefCell::new(Vec::new()) };
}

/// A laptop's own display with a menu bar, and a bigger one to its right.
fn two_displays() -> Vec<Display> {
    let laptop = Bounds::new(point(px(0.0), px(0.0)), size(px(1440.0), px(900.0)));
    let beside = Bounds::new(point(px(1440.0), px(0.0)), size(px(1920.0), px(1080.0)));
    vec![
        Display {
            name: "Built-in".into(),
            all: laptop,
            room: Bounds::new(point(px(0.0), px(25.0)), size(px(1440.0), px(875.0))),
        },
        Display {
            name: "Beside".into(),
            all: beside,
            room: beside,
        },
    ]
}

fn float(_: &Window) -> Option<Floating> {
    Some(Floating {
        place: Rc::new(|at| PLACED.with_borrow_mut(|placed| placed.push(at))),
        carry: Rc::new(|by| {
            let Some(pointer) = POINTER.get() else { return };
            let at = Bounds::new(pointer - by, size(px(320.0), px(180.0)));
            PLACED.with_borrow_mut(|placed| placed.push(at));
            DRAGGED_TO.set(Some(at));
        }),
        at: Rc::new(|| DRAGGED_TO.with_borrow(|at| *at)),
    })
}

/// As the Mac: it moves the window, and says when the pointer leaves it.
fn made_up() -> Ports {
    Ports {
        float,
        displays: || DISPLAYS.with_borrow(Vec::clone),
        pointer: || None,
        drag: Some(|_| DRAGS.set(DRAGS.get() + 1)),
        held: || false,
        pointed_at: None,
        give_keyboard: |window| {
            GIVEN.set(GIVEN.get() + 1);
            window.activate_window()
        },
    }
}

/// As Windows: moving a tile, and noticing that the pointer left it, is up to YAPP.
fn left_to_yapp() -> Ports {
    Ports {
        pointer: || POINTER.get(),
        drag: None,
        held: || HELD.get(),
        pointed_at: Some(|_| POINTED_AT.get()),
        ..made_up()
    }
}

/// Where a tile `wide` stands in the bottom right of the laptop's display, the `nth`
/// from the corner (tiles of one width).
fn bottom_right(wide: f32, nth: usize) -> Bounds<Pixels> {
    let high = (wide * 9.0 / 16.0).round();
    let up = (high + 16.0) * nth as f32;
    Bounds::new(
        point(px(1440.0 - 16.0 - wide), px(900.0 - 16.0 - high - up)),
        size(px(wide), px(high)),
    )
}

struct Call<'a> {
    shell: Entity<Shell>,
    /// The others in your call, all with their camera on.
    others: Vec<UserId>,
    room: ChannelId,
    main: AnyWindowHandle,
    cx: &'a mut VisualTestContext,
    _rt: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

fn seat(user: UserId, room: ChannelId) -> VoiceStateDto {
    VoiceStateDto {
        user_id: user,
        channel_id: room,
        self_mute: false,
        self_deaf: false,
        sharing: None,
        camera: true,
        muted_by_staff: false,
        terminal: None,
        aside: None,
        second_share: None,
        asking: None,
    }
}

/// A picture of `width` × `height` pixels.
pub(super) fn frame((width, height): (u32, u32)) -> ShareFrame {
    ShareFrame {
        width,
        height,
        picture: Picture::Bgra(Arc::new(vec![128; (width * height * 4) as usize])),
    }
}

/// Your call with `others` more people in an open voice room, everyone's camera on, on a
/// system where tiles can float.
fn in_call(cx: &mut TestAppContext, others: usize) -> Call<'_> {
    in_call_on(cx, others, Some(made_up()))
}

/// A client in an open voice room with made-up people, and what has to live as long.
pub(super) struct MadeUp {
    pub client: ClientHandle,
    pub others: Vec<UserId>,
    pub rt: tokio::runtime::Runtime,
    room: ChannelId,
    dir: tempfile::TempDir,
}

pub(super) fn made_up_call(others: usize) -> MadeUp {
    let mut spec = FixtureSpec::v1();
    spec.users = 12;
    spec.workspaces = vec![WorkspaceSpec {
        name: "Studio",
        channels: vec![("general", 20), ("art", 20)],
    }];
    let mut data = yapp_fixtures::generate(&spec);
    let room = &mut data.workspaces[0].channels[0];
    room.medium = ChannelMedium::Voice;
    let room: ChannelId = room.id;
    let others: Vec<UserId> = data.users.iter().take(others).map(|u| u.id).collect();
    let (rt, client, dir) = offline_client_with(move |cache| async move {
        cache
            .import_snapshot(data.workspaces, data.users, data.messages)
            .await
            .expect("imported");
        cache.close().await;
    });
    let everyone = std::iter::once(client.user_id()).chain(others.iter().copied());
    let seats: Vec<VoiceStateDto> = everyone.map(|user| seat(user, room)).collect();
    // Who is in the call is the server's word: only then does anyone count as gone.
    client.pretend_online();
    client.pretend_voice(seats.clone());
    client.pretend_in_call(room, seats, YourCamera::Off);
    let _ = client.pretend_engine(Arc::new(OneCamera::default()));
    MadeUp {
        client,
        others,
        rt,
        room,
        dir,
    }
}

fn in_call_on(cx: &mut TestAppContext, others: usize, system: Option<Ports>) -> Call<'_> {
    PLACED.with_borrow_mut(Vec::clear);
    DRAGGED_TO.set(None);
    POINTER.set(None);
    HELD.set(false);
    POINTED_AT.set(false);
    DISPLAYS.set(two_displays());
    let MadeUp {
        client,
        others,
        rt,
        room,
        dir,
    } = made_up_call(others);
    if let Some(system) = system {
        cx.update(|cx| ports::install(system, cx));
    }
    let handle = crate::job::Jobs::on(rt.handle());
    let (shell, cx) = cx.add_window_view(|window, cx| {
        Shell::new(handle, client, false, None, Rc::default(), window, cx)
    });
    cx.simulate_resize(size(px(1440.0), px(900.0)));
    cx.run_until_parked();
    let main = cx.windows()[0];
    Call {
        shell,
        others,
        room,
        main,
        cx,
        _rt: rt,
        _dir: dir,
    }
}

impl Call<'_> {
    /// Tab in the app's window until the keys are on the button named `label`.
    fn tab_to(&mut self, label: &str) {
        let mut passed = Vec::new();
        for _ in 0..120 {
            self.cx.simulate_keystrokes("tab");
            let drawn = tree(self.cx);
            let mut on = (drawn.nodes.iter()).filter(|n| Some(&n.key) == drawn.focus.as_ref());
            let on = on.next().and_then(|n| n.label.clone());
            if on.as_deref() == Some(label) {
                return;
            }
            passed.extend(on);
        }
        panic!("Tab never reached {label}, only {passed:?}");
    }

    /// Enter, down and up again, on the button that has the keys.
    fn press_enter(&mut self) {
        self.cx.simulate_keystrokes("enter");
        let keystroke = Keystroke::parse("enter").expect("a key");
        self.cx.simulate_event(KeyUpEvent { keystroke });
        self.cx.run_until_parked();
    }

    /// The keys go to the tile `id`, as the arrows take them there.
    fn keys_to_tile(&mut self, id: TileId) {
        let shell = self.shell.clone();
        (self.cx).update(|window, cx| shell.update(cx, |s, cx| s.keys_to_tile(id, window, cx)));
        self.cx.run_until_parked();
    }

    fn shell<R>(&mut self, f: impl FnOnce(&mut Shell, &mut Context<Shell>) -> R) -> R {
        let shell = self.shell.clone();
        let done = (self.cx).update(|_, cx| shell.update(cx, |s, cx| f(s, cx)));
        self.cx.run_until_parked();
        done
    }

    fn pop_out(&mut self, target: Target) {
        self.shell(|s, cx| s.pop_out(target, cx));
    }

    /// Something about the call changed, as the client says after any news.
    fn news(&mut self) {
        self.shell(|s, cx| s.on_event(None, cx));
    }

    fn out(&mut self) -> Vec<Target> {
        self.shell(|s, _| s.pop_outs.targets())
    }

    /// The windows of popped-out tiles.
    fn tile_windows(&mut self) -> Vec<AnyWindowHandle> {
        let main = self.main;
        (self.cx.windows().into_iter())
            .filter(|window| *window != main)
            .collect()
    }

    fn tile(&mut self, target: Target) -> Entity<Tile> {
        self.shell(|s, _| {
            let out = s.pop_outs.find(target).expect("popped out");
            out.tile().expect("its window opened").clone()
        })
    }

    fn tile_window(&mut self, target: Target) -> AnyWindowHandle {
        self.shell(|s, _| {
            let out = s.pop_outs.find(target).expect("popped out");
            out.opened.as_ref().expect("its window opened").window
        })
    }

    /// The tile says this was done to it.
    fn does(&mut self, target: Target, event: TileEvent) {
        let tile = self.tile(target);
        self.cx
            .update(|_, cx| tile.update(cx, |_, cx| cx.emit(event)));
        self.cx.run_until_parked();
    }

    fn placed(&self) -> Vec<Bounds<Pixels>> {
        PLACED.with_borrow(Vec::clone)
    }

    /// What the call would receive of cameras now, in pixels.
    fn asked(&mut self) -> Vec<(UserId, (u32, u32))> {
        let mut asked: Vec<_> = self.shell(|s, _| {
            (s.client.pretend_cameras_asked().into_iter())
                .map(|(user, TileSize { width, height })| (user, (width, height)))
                .collect()
        });
        asked.sort();
        asked
    }

    fn toast(&mut self) -> String {
        let showing = self.shell(|s, _| s.toasts.showing());
        showing
            .map(|(said, _)| said.to_string())
            .unwrap_or_default()
    }

    /// Whether the call view has a "Popped out" place.
    fn says_popped_out(&mut self) -> bool {
        self.cx.debug_bounds("popped-out").is_some()
    }

    /// `user` shares their screen, and you watch it.
    fn watch_share_of(&mut self, user: UserId) {
        self.shares(user, false);
        self.shell(|s, _| s.client.watch_share(user));
        self.news();
    }

    /// `user` shares their screen, and a `second` one.
    fn shares(&mut self, user: UserId, second: bool) {
        let room = self.room;
        let share = ShareDto {
            kind: Some(ShareKind::Screen),
            since: time::OffsetDateTime::UNIX_EPOCH,
            sound: false,
        };
        self.shell(|s, _| {
            s.client.pretend_voice_joined(VoiceStateDto {
                sharing: Some(share),
                second_share: second.then_some(share),
                ..seat(user, room)
            });
        });
        self.news();
    }

    /// The button named `label`, if one is there, and whether it's dimmed.
    fn button(&mut self, label: &str) -> Option<bool> {
        self.cx.run_until_parked();
        let drawn = tree(self.cx);
        let buttons = drawn.with_role("Button").into_iter();
        let mut named = buttons.filter(|b| b.label.as_deref() == Some(label));
        named.next().map(|b| b.disabled)
    }

    /// What the menu of the share `id` has, from the top: its notes, which can't be chosen,
    /// and its rows, and whether each can.
    fn share_menu(&mut self, id: ShareId) -> Vec<(String, bool)> {
        self.keys_to_tile(TileId::Share(id));
        self.cx.dispatch_action(crate::ui::menu::ShowMenu);
        self.cx.run_until_parked();
        let drawn = tree(self.cx);
        let within = drawn.children_of(drawn.one("Menu")).into_iter();
        let said = within.filter(|n| n.role == "Label" || n.role.starts_with("MenuItem"));
        let items = said.filter_map(|n| {
            let can = n.role != "Label" && !n.disabled;
            Some((n.label.clone()?, can))
        });
        let items = items.collect();
        self.cx.simulate_keystrokes("escape");
        self.cx.run_until_parked();
        items
    }
}

#[test]
fn a_tiles_window_opens_without_the_keyboard_and_unshown_until_it_floats() {
    let options = window_options(320.0);
    assert!(
        !options.focus,
        "never the window with the keyboard by opening"
    );
    assert!(!options.show, "shown only once it floats, where it belongs");
    assert_eq!(options.kind, WindowKind::PopUp);
    assert!(options.titlebar.is_none());
}

#[gpui::test]
fn a_tile_pops_out_bottom_right_and_its_place_in_the_call_says_so(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 2);
    let friend = Target::Person(call.others[0]);
    assert!(!call.says_popped_out());

    call.pop_out(friend);
    assert_eq!(call.out(), [friend]);
    assert_eq!(call.tile_windows().len(), 1, "one window, its own");
    assert_eq!(call.placed(), [bottom_right(320.0, 0)]);
    assert!(call.says_popped_out(), "where the tile was");
    let (active, window) = (
        call.cx.update(|_, cx| cx.active_window()),
        call.tile_window(friend),
    );
    assert_ne!(active, Some(window), "it didn't take the keyboard");

    // Asked again, nothing more opens.
    call.pop_out(friend);
    assert_eq!(call.tile_windows().len(), 1);

    call.shell(|s, cx| s.put_tile_back(friend, cx));
    assert!(call.out().is_empty());
    assert!(call.tile_windows().is_empty(), "its window is gone");
    assert!(!call.says_popped_out(), "the tile is back");
}

#[gpui::test]
fn at_most_four_are_out_and_never_you(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 5);
    let me = call.shell(|s, _| s.client.user_id());
    call.pop_out(Target::Person(me));
    assert!(call.out().is_empty(), "your own picture stays in the app");

    for user in call.others.clone() {
        call.pop_out(Target::Person(user));
    }
    assert_eq!(call.out().len(), 4);
    assert_eq!(call.tile_windows().len(), 4);
    assert_eq!(
        call.toast(),
        "Four are popped out already. Put one back first."
    );
    // Each beside the one before, up the edge.
    let expected: Vec<_> = (0..4).map(|nth| bottom_right(320.0, nth)).collect();
    assert_eq!(call.placed(), expected);

    // One back: the ones after it close the gap, and there's room for the fifth.
    let (first, fifth) = (call.others[0], call.others[4]);
    call.shell(|s, cx| s.put_tile_back(Target::Person(first), cx));
    assert_eq!(call.placed()[4..], expected[..3]);
    call.pop_out(Target::Person(fifth));
    assert_eq!(call.out().len(), 4);
}

#[gpui::test]
fn a_tile_goes_when_they_leave_and_every_one_when_you_do(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 3);
    let (a, b) = (call.others[0], call.others[1]);
    call.pop_out(Target::Person(a));
    call.pop_out(Target::Person(b));

    // The server is away for a moment: nobody is taken to have left.
    call.shell(|s, _| s.client.pretend_voice_unknown());
    call.news();
    assert_eq!(call.out().len(), 2);

    // It is back, and says who is there now.
    let room = call.room;
    let me = call.shell(|s, _| s.client.user_id());
    let seats = [me, b].map(|user| seat(user, room)).to_vec();
    call.shell(|s, _| s.client.pretend_voice(seats));
    call.news();
    assert_eq!(call.out(), [Target::Person(b)], "who left is gone");
    assert_eq!(call.tile_windows().len(), 1);

    call.shell(|s, _| s.client.pretend_left_call());
    call.news();
    assert!(call.out().is_empty(), "no tile outlives your call");
    assert!(call.tile_windows().is_empty());
    assert!(call.asked().is_empty());
}

#[gpui::test]
fn a_share_goes_back_when_you_stop_watching_or_it_ends(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 2);
    let (a, b) = (call.others[0], call.others[1]);
    let room = call.room;

    // Not watched, there is nothing to pop out.
    call.pop_out(Target::Share(a.into()));
    assert!(call.out().is_empty());

    call.watch_share_of(a);
    call.watch_share_of(b);
    call.pop_out(Target::Share(a.into()));
    call.pop_out(Target::Share(b.into()));
    assert_eq!(
        call.out(),
        [Target::Share(a.into()), Target::Share(b.into())]
    );
    assert!(call.says_popped_out());

    // Its own Stop watching.
    call.does(Target::Share(a.into()), TileEvent::StopWatching);
    assert_eq!(call.out(), [Target::Share(b.into())]);
    assert!(!call.shell(|s, _| s.client.watched_shares().contains(&a.into())));

    // They stop sharing.
    call.shell(|s, _| s.client.pretend_voice_joined(seat(b, room)));
    call.news();
    assert!(call.out().is_empty());
    assert!(call.tile_windows().is_empty());
}

/// The founder's call: two by one person and one by another, none watched yet.
#[gpui::test]
fn shares_you_dont_watch_yet_pop_out_by_one_press_several_at_once(cx: &mut TestAppContext) {
    cx.update(crate::keys::bind_keys);
    let mut call = in_call(cx, 3);
    let (a, b, c) = (call.others[0], call.others[1], call.others[2]);
    call.shares(a, true);
    call.shares(b, false);
    let second = ShareId {
        user: a,
        slot: ShareSlot::Second,
    };
    let all = [ShareId::from(a), second, ShareId::from(b)];
    for share in all {
        // By the keys alone, from its tile to its button.
        call.keys_to_tile(TileId::Share(share));
        call.tab_to("Watch and pop out");
        call.press_enter();
        assert!(call.shell(|s, _| s.client.watched_shares().contains(&share)));
    }
    assert_eq!(call.out(), all.map(Target::Share));
    call.pop_out(Target::Person(c));
    assert_eq!(call.tile_windows().len(), 4, "shares and a camera, mixed");
    let widths = call.shell(|s, _| s.pop_outs.out.iter().map(|o| o.width).collect::<Vec<_>>());
    assert_eq!(widths, [640.0, 640.0, 640.0, 320.0]);

    // The fifth: its choice stays, says why, and nothing opens.
    let fifth = b;
    let menu = call.shell(|s, _| s.pop_out_actions(fifth).to_vec());
    assert_eq!(menu, [PersonAction::PopOut]);
    call.pop_out(Target::Person(fifth));
    assert_eq!(
        call.toast(),
        "Four are popped out already. Put one back first."
    );
    assert_eq!(call.tile_windows().len(), 4);
}

#[gpui::test]
fn a_share_that_cant_pop_out_says_why_and_isnt_opened(cx: &mut TestAppContext) {
    cx.update(crate::keys::bind_keys);
    let mut call = in_call(cx, 5);
    let others = call.others.clone();
    let sharer = others[4];
    for user in &others[..4] {
        call.pop_out(Target::Person(*user));
    }
    call.shares(sharer, false);
    let share = ShareId::from(sharer);
    let full = "Four are popped out already. Put one back first.";
    let why = [full, "Watch and pop out"].map(|words| (words.to_owned(), false));
    let menu = call.share_menu(share);
    assert!(menu.windows(2).any(|two| two == why), "{menu:?}");
    assert_eq!(call.button("Watch and pop out"), Some(true), "dimmed");
    call.keys_to_tile(TileId::Share(share));
    call.tab_to("Watch and pop out");
    call.press_enter();
    assert_eq!(
        call.toast(),
        "Four are popped out already. Put one back first."
    );
    assert!(call.shell(|s, _| s.client.watched_shares().is_empty()));

    call.shell(|s, cx| s.put_tiles_back(cx));
    assert_eq!(call.button("Watch and pop out"), Some(false));
}

/// The tile says already that others see you watch: the hint is what the button does.
#[gpui::test]
fn the_hint_on_a_share_not_watched_yet_is_the_buttons(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 1);
    let user = call.others[0];
    call.shell(|s, _| s.client.pretend_server_says_who_watches(true));
    call.shares(user, false);
    let rests_on = |call: &mut Call<'_>, what: &'static str| {
        let at = call.cx.debug_bounds(what).expect("drawn").center();
        for x in [1.0, 0.0] {
            let to = at + point(px(x), px(0.0));
            call.cx.simulate_mouse_move(to, None, Modifiers::none());
            call.cx.run_until_parked();
        }
        call.cx.executor().advance_clock(Duration::from_millis(600));
        call.cx.run_until_parked();
    };
    rests_on(&mut call, "share-tile");
    assert!(call.cx.debug_bounds("your-name-shows").is_some());
    let twice = "tooltip: Everyone in the call sees that you watch.";
    assert!(call.cx.debug_bounds(twice).is_none());
    let button = TileId::Share(user.into()).part("Pop out").to_string();
    rests_on(&mut call, button.leak());
    let does = "tooltip: Watch it in a window of its own";
    assert!(call.cx.debug_bounds(does).is_some());
}

/// Large, it had only a row in its menu.
#[gpui::test]
fn a_large_share_has_the_button_too(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 1);
    let user = call.others[0];
    call.watch_share_of(user);
    call.shell(|s, cx| s.enlarge_share(Some(user.into()), cx));
    let button = call.cx.debug_bounds("share-pop-out").expect("its button");
    call.cx.simulate_click(button.center(), Modifiers::none());
    call.cx.run_until_parked();
    assert_eq!(call.out(), [Target::Share(user.into())]);
}

#[gpui::test]
fn a_share_gets_as_large_as_its_display_and_is_remembered_apart(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 2);
    let (a, b) = (call.others[0], call.others[1]);
    let share = Target::Share(a.into());
    call.watch_share_of(a);
    call.pop_out(share);
    assert_eq!(call.placed().last(), Some(&bottom_right(640.0, 0)));
    let widest = 1408.0;
    call.does(
        share,
        TileEvent::Sized {
            width: widest,
            done: true,
        },
    );
    assert_eq!(call.placed().last(), Some(&bottom_right(widest, 0)));
    let kept = call.shell(|s, _| s.pop_out_prefs());
    assert_eq!((kept.share_width, kept.width), (1408, 320));
    call.shell(|s, cx| s.put_tile_back(share, cx));
    call.pop_out(Target::Person(b));
    assert_eq!(call.placed().last(), Some(&bottom_right(320.0, 0)));
    call.shell(|s, cx| s.put_tiles_back(cx));
    call.pop_out(share);
    assert_eq!(call.placed().last(), Some(&bottom_right(widest, 0)));
}

/// Whoever shares hears how large it's shown, also in a window of its own, and only of what can
/// be seen.
#[gpui::test]
fn a_share_in_a_window_of_its_own_counts_by_how_large_that_is(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 1);
    let a = call.others[0];
    let share = Target::Share(a.into());
    let used = |call: &mut Call<'_>| call.shell(|s, _| s.client.their_share_up_to(a));
    call.watch_share_of(a);
    call.pop_out(share);
    assert_eq!(used(&mut call), None, "it opens small");

    // A test window has two pixels a point, so that's 1350 lines.
    let (width, done) = (1200.0, true);
    call.does(share, TileEvent::Sized { width, done });
    call.cx.executor().advance_clock(RESTS_AFTER);
    call.cx.run_until_parked();
    assert_eq!(used(&mut call), Some(1440));
    call.cx.simulate_visibility_change(WindowVisibility::Hidden);
    call.cx.run_until_parked();
    assert_eq!(
        used(&mut call),
        Some(1440),
        "the main window counts for nothing"
    );

    let window = call.tile_window(share);
    (call.cx).simulate_window_visibility_change(window, WindowVisibility::Hidden);
    call.cx.run_until_parked();
    assert_eq!(used(&mut call), None, "nobody sees it");
    (call.cx).simulate_window_visibility_change(window, WindowVisibility::Visible);
    call.cx.run_until_parked();
    assert_eq!(used(&mut call), Some(1440));
    call.shell(|s, cx| s.put_tile_back(share, cx));
    call.cx.run_until_parked();
    assert_eq!(used(&mut call), None, "put back");
}

/// You share a whole screen that YAPP's windows can't be left out of.
fn your_share_shows_windows(call: &mut Call<'_>) {
    let shows = ShareStarted {
        may_show_new_windows: true,
        ..ShareStarted::default()
    };
    call.shell(|s, _| s.client.pretend_sharing(ShareTarget::Screen(1), shows));
    call.news();
}

/// While your own share would show it, the choice is there and says so.
#[gpui::test]
fn a_share_says_that_yours_would_show_it(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 1);
    let user = call.others[0];
    call.watch_share_of(user);
    your_share_shows_windows(&mut call);
    let stays = call.shell(|s, _| s.stays_in(Target::Share(user.into())));
    let words = "Not while you share your screen: everyone watching would see it.";
    assert_eq!(stays, Some(StaysIn::for_now(words)));
    call.pop_out(Target::Share(user.into()));
    assert_eq!(call.toast(), words);
    assert!(call.out().is_empty());
}

/// Popping out is for those in your call: nobody else's menu has it, whatever keeps those in
/// it from being popped out.
#[gpui::test]
fn only_someone_in_your_call_has_it_in_their_menu(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 2);
    let (a, blocked) = (call.others[0], call.others[1]);
    let outside = UserId::new();
    call.shell(|s, _| s.client.pretend_blocked(blocked));
    your_share_shows_windows(&mut call);
    let menus = |call: &mut Call<'_>| {
        [a, outside, blocked].map(|user| call.shell(|s, _| s.pop_out_actions(user).to_vec()))
    };
    let sharing = menus(&mut call);
    call.shell(|s, _| s.client.pretend_voice_unknown());
    call.news();
    let sharing_and_away = menus(&mut call);
    let none = [vec![], vec![], vec![]];
    let only_a = [vec![PersonAction::PopOut], vec![], vec![]];
    assert_eq!((sharing, sharing_and_away), (only_a, none));
}

/// While the server is away, who is in your call isn't known.
#[gpui::test]
fn nobody_has_it_in_their_menu_while_the_server_is_away(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 2);
    let (a, blocked) = (call.others[0], call.others[1]);
    call.shell(|s, _| s.client.pretend_blocked(blocked));
    call.shell(|s, _| s.client.pretend_voice_unknown());
    call.news();
    let menus = [a, UserId::new(), blocked];
    let menus = menus.map(|user| call.shell(|s, _| s.pop_out_actions(user).to_vec()));
    assert_eq!(menus, [vec![], vec![], vec![]]);
}

#[gpui::test]
fn someone_you_block_is_not_shown_out_there(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 2);
    let (a, b) = (call.others[0], call.others[1]);
    call.pop_out(Target::Person(a));
    call.shell(|s, _| s.client.pretend_blocked(a));
    call.news();
    assert!(call.out().is_empty());
    assert!(call.tile_windows().is_empty());

    call.shell(|s, _| s.client.pretend_blocked(b));
    call.pop_out(Target::Person(b));
    assert!(call.out().is_empty(), "nor popped out while blocked");
}

#[gpui::test]
fn no_tile_is_out_while_your_share_could_show_it(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 2);
    let (a, b) = (call.others[0], call.others[1]);
    call.pop_out(Target::Person(a));

    // A share that leaves this app's windows out: tiles stay.
    call.shell(|s, _| {
        s.client
            .pretend_sharing(ShareTarget::Screen(1), ShareStarted::default())
    });
    call.news();
    assert_eq!(call.out(), [Target::Person(a)]);

    let shows = ShareStarted {
        may_show_new_windows: true,
        ..ShareStarted::default()
    };
    call.shell(|s, _| s.client.pretend_sharing(ShareTarget::Screen(1), shows));
    call.news();
    assert!(call.out().is_empty(), "put back at once");
    assert!(call.tile_windows().is_empty());
    assert!(call.toast().contains("your share would show them"));

    call.pop_out(Target::Person(b));
    assert!(call.out().is_empty());
    assert!(call.toast().contains("Not while you share your screen"));
    assert_eq!(
        call.shell(|s, _| s.pop_out_actions(b).to_vec()),
        [PersonAction::PopOut],
        "still there, and a press says why"
    );
}

/// The cost: one camera, once, at the size of its small window, also while the main
/// window draws nothing; and nothing for a tile nobody can see.
#[gpui::test]
fn a_popped_out_camera_is_asked_for_once_at_its_windows_size(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 3);
    let (a, b, c) = (call.others[0], call.others[1], call.others[2]);
    let before = call.asked();
    assert_eq!(before.len(), 3, "the stage asks for everyone's");
    let on_stage = before[0].1;
    assert!(before.iter().all(|(_, size)| *size == on_stage));

    // A test window has two pixels a point: 320 × 180 points cover 640 × 360.
    call.pop_out(Target::Person(a));
    let mut expected = vec![(a, (640, 360)), (b, on_stage), (c, on_stage)];
    expected.sort();
    assert_eq!(call.asked(), expected, "hers once, at her window's size");

    // Her window is covered while the stage is in view: her place there draws no picture.
    let window = call.tile_window(Target::Person(a));
    (call.cx).simulate_window_visibility_change(window, WindowVisibility::Hidden);
    call.cx.run_until_parked();
    let mut others = vec![(b, on_stage), (c, on_stage)];
    others.sort();
    assert_eq!(call.asked(), others, "nothing for hers");
    (call.cx).simulate_window_visibility_change(window, WindowVisibility::Visible);
    call.cx.run_until_parked();
    assert_eq!(call.asked(), expected, "and again once it's seen");

    // The main window is minimised, or behind a game: only the tile's is received.
    call.cx.simulate_visibility_change(WindowVisibility::Hidden);
    call.cx.run_until_parked();
    assert_eq!(call.asked(), [(a, (640, 360))]);

    // The tile's own window can't be seen either: nothing is.
    (call.cx).simulate_window_visibility_change(window, WindowVisibility::Hidden);
    call.cx.run_until_parked();
    assert!(call.asked().is_empty());
    (call.cx).simulate_window_visibility_change(window, WindowVisibility::Visible);
    call.cx.run_until_parked();
    assert_eq!(call.asked(), [(a, (640, 360))]);

    // Put back behind a hidden main window: nothing is drawn anywhere.
    call.shell(|s, cx| s.put_tile_back(Target::Person(a), cx));
    assert!(call.asked().is_empty());
}

#[gpui::test]
fn a_new_size_is_asked_for_once_it_has_rested(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 1);
    let a = Target::Person(call.others[0]);
    call.pop_out(a);
    call.cx.simulate_visibility_change(WindowVisibility::Hidden);
    call.cx.run_until_parked();
    assert_eq!(call.asked(), [(a.user(), (640, 360))]);

    // The corner is dragged: the window follows every step, the call doesn't.
    for width in [400.0, 520.0, 640.0] {
        let done = width == 640.0;
        call.does(a, TileEvent::Sized { width, done });
        call.cx.executor().advance_clock(RESTS_AFTER / 2);
        call.cx.run_until_parked();
        assert_eq!(call.asked(), [(a.user(), (640, 360))], "not while it moves");
    }
    let last = *call.placed().last().expect("placed");
    assert_eq!(last, bottom_right(640.0, 0), "its outer corner stays put");

    call.cx.executor().advance_clock(RESTS_AFTER);
    call.cx.run_until_parked();
    assert_eq!(call.asked(), [(a.user(), (1280, 720))]);
    let kept = call.shell(|s, _| s.pop_out_prefs());
    assert_eq!(kept.width, 640, "and the next tile opens this big");
}

#[gpui::test]
fn pictures_go_to_the_tile_also_while_the_main_window_is_hidden(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 2);
    let (a, b) = (call.others[0], call.others[1]);
    call.pop_out(Target::Person(a));
    let tile = call.tile(Target::Person(a));
    assert!(!call.cx.update(|_, cx| tile.read(cx).has_video()));
    call.cx.simulate_visibility_change(WindowVisibility::Hidden);
    call.cx.run_until_parked();

    let picture = |call: &mut Call<'_>, user: UserId, size: (u32, u32)| {
        call.shell(|s, cx| {
            s.client.pretend_camera_frame(user, frame(size));
            s.on_event(Some(ClientEvent::CameraFrame { user_id: user }), cx);
        });
    };
    picture(&mut call, a, (320, 180));
    assert!(call.cx.update(|_, cx| tile.read(cx).has_video()));
    let drawn = |call: &mut Call<'_>, user| call.shell(|s, cx| s.camera_videos.size(user, cx));
    assert_eq!(drawn(&mut call, a), Some((320, 180)));
    // A new picture draws the tile again, and nothing of the main window.
    let draws = |call: &mut Call<'_>| {
        let shell = call.shell.clone();
        call.cx.update(|_, cx| {
            let sections = &shell.read(cx).sections;
            let main = [&sections.rail, &sections.sidebar, &sections.messages];
            (tile.read(cx).drawn, main.map(|s| s.read(cx).drawn))
        })
    };
    let before = draws(&mut call);
    picture(&mut call, a, (640, 360));
    assert_eq!(drawn(&mut call, a), Some((640, 360)), "the newest one");
    let after = draws(&mut call);
    assert_eq!(after.0, before.0 + 1, "the tile, once");
    assert_eq!(after.1, before.1, "not the main window");

    // Someone whose tile is not out: theirs goes the way it always did.
    picture(&mut call, b, (320, 180));
    assert_eq!(drawn(&mut call, b), Some((320, 180)));

    // The tile's own window covered: its pictures wait too.
    let window = call.tile_window(Target::Person(a));
    (call.cx).simulate_window_visibility_change(window, WindowVisibility::Hidden);
    call.cx.run_until_parked();
    picture(&mut call, a, (160, 90));
    assert_eq!(drawn(&mut call, a), Some((640, 360)));
}

#[gpui::test]
fn a_tile_without_a_camera_shows_who_it_is_and_whether_they_speak(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 1);
    let a = call.others[0];
    let room = call.room;
    call.shell(|s, _| {
        s.client.pretend_voice_joined(VoiceStateDto {
            camera: false,
            self_mute: true,
            ..seat(a, room)
        })
    });
    call.news();
    call.pop_out(Target::Person(a));
    let tile = call.tile(Target::Person(a));
    let name = call.shell(|s, _| s.client.known_user(a).expect("known").display_name);
    let said = |call: &mut Call<'_>| call.cx.update(|_, cx| tile.read(cx).said());
    let quiet = said(&mut call);
    assert!(quiet.starts_with(&name), "{quiet}");
    assert!(quiet.contains("muted"), "{quiet}");
    assert!(quiet.ends_with("Popped out of your call. Escape puts it back."));
    assert!(call.asked().is_empty(), "no camera, nothing to receive");

    call.shell(|s, cx| {
        let speaking = Speaker {
            user: a,
            level: 0.8,
        };
        s.client.pretend_speakers(vec![speaking]);
        s.on_event(Some(ClientEvent::SpeakingChanged), cx);
    });
    assert!(said(&mut call).contains("speaking"));
}

/// Behind a game the main window isn't seen: their tile says that they talk aside, and to
/// whom.
#[gpui::test]
fn a_tile_says_whom_they_talk_aside_to(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 2);
    let (a, b, room) = (call.others[0], call.others[1], call.room);
    call.pop_out(Target::Person(a));
    let tile = call.tile(Target::Person(a));
    let name = call.shell(|s, _| s.person_in_call(b).display_name);
    for talking in [true, false] {
        call.shell(|s, _| {
            s.client.pretend_voice_joined(VoiceStateDto {
                aside: Some(AsideDto {
                    to: [b].into_iter().collect(),
                    talking,
                }),
                ..seat(a, room)
            })
        });
        call.news();
        let said = call.cx.update(|_, cx| tile.read(cx).said());
        assert_eq!(
            said.contains(&format!("talking aside to {name}")),
            talking,
            "{said}"
        );
    }
}

#[gpui::test]
fn a_dropped_tile_goes_to_the_nearest_corner_and_the_next_one_opens_there(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 2);
    let (a, b) = (
        Target::Person(call.others[0]),
        Target::Person(call.others[1]),
    );
    call.pop_out(a);

    // Dragged onto the display beside, and let go near its top left.
    let dropped = Bounds::new(point(px(1500.0), px(140.0)), size(px(320.0), px(180.0)));
    DRAGGED_TO.set(Some(dropped));
    call.does(a, TileEvent::LetGo);
    let top_left = Bounds::new(point(px(1456.0), px(16.0)), size(px(320.0), px(180.0)));
    assert_eq!(call.placed().last(), Some(&top_left), "with the same gap");
    let expected = PopOutPrefs {
        corner: Corner::TopLeft,
        width: 320,
        display: Some("Beside".into()),
        ..PopOutPrefs::default()
    };
    assert_eq!(call.shell(|s, _| s.pop_out_prefs()), expected);
    // Written behind, for the next run of the app.
    let on_disk = |call: &mut Call<'_>| call.shell(|s, _| s.client.pop_out_prefs());
    for _ in 0..400 {
        if on_disk(&mut call) == expected {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(on_disk(&mut call), expected);

    call.pop_out(b);
    let under = Bounds::new(point(px(1456.0), px(212.0)), size(px(320.0), px(180.0)));
    assert_eq!(
        call.placed().last(),
        Some(&under),
        "beside the first, down the edge"
    );
    assert_eq!(call.placed().len(), 3, "the first wasn't moved again");
}

/// A full-screen game minimizes as soon as its window loses the keyboard. A drag ends as a
/// click does: the window went along, so the button comes up where it went down.
#[gpui::test]
fn whatever_the_mouse_does_to_a_tile_the_keyboard_stays_where_it_was(cx: &mut TestAppContext) {
    the_mouse_leaves_the_keyboard(cx, made_up(), 1);
}

#[gpui::test]
fn the_keyboard_stays_also_where_yapp_moves_the_tile_itself(cx: &mut TestAppContext) {
    the_mouse_leaves_the_keyboard(cx, left_to_yapp(), 0);
}

/// `moved`: how often the `system` is to move a window dragged once.
fn the_mouse_leaves_the_keyboard(cx: &mut TestAppContext, system: Ports, moved: usize) {
    let mut call = in_call_on(cx, 1, Some(system));
    let friend = Target::Person(call.others[0]);
    call.pop_out(friend);
    let (main, tile) = (call.main, call.tile_window(friend));
    call.cx.update(|window, _| window.activate_window());
    let mut on = VisualTestContext::from_window(tile, &call.cx.cx);
    let (none, middle) = (Modifiers::none(), point(px(160.0), px(90.0)));
    let keys = |on: &mut VisualTestContext, after: &str| {
        on.run_until_parked();
        let active = on.update(|_, cx| cx.active_window());
        assert_eq!(active, Some(main), "after {after}");
        assert_eq!(GIVEN.get(), 0, "nor asked for, after {after}");
    };
    on.simulate_mouse_move(middle, None, none);
    keys(&mut on, "pointing at it");
    on.simulate_click(middle, none);
    keys(&mut on, "a click");
    for (what, from) in [
        ("moving", middle),
        // The corner toward the middle of the display.
        ("sizing", point(px(6.0), px(6.0))),
    ] {
        on.simulate_mouse_down(from, MouseButton::Left, none);
        let along = from + point(px(30.0), px(0.0));
        on.simulate_mouse_move(along, MouseButton::Left, none);
        on.simulate_mouse_up(from, MouseButton::Left, none);
        assert_eq!(DRAGS.get(), moved, "{what}");
        keys(&mut on, what);
    }
    on.simulate_mouse_down(middle, MouseButton::Right, none);
    on.simulate_mouse_up(middle, MouseButton::Right, none);
    keys(&mut on, "its menu");
    // Which works by the mouse all the same.
    let larger = on.debug_bounds("menu: Larger").expect("open").center();
    on.simulate_click(larger, none);
    keys(&mut on, "a choice in it");
    assert_eq!(call.shell(|s, _| s.pop_outs.out[0].width), 368.0);
}

/// Only going to it gives it the keyboard, and in the system's own way: what GPUI does for
/// that on Windows would move the tile.
#[gpui::test]
fn going_to_a_tile_asks_the_system_for_the_keyboard(cx: &mut TestAppContext) {
    let asked_only = Ports {
        give_keyboard: |_| GIVEN.set(GIVEN.get() + 1),
        ..left_to_yapp()
    };
    let mut call = in_call_on(cx, 1, Some(asked_only));
    let friend = Target::Person(call.others[0]);
    let main = call.main;
    call.cx.update(|window, _| window.activate_window());
    call.pop_out(friend);
    assert_eq!(GIVEN.get(), 0, "not by opening");
    call.shell(|s, cx| s.go_to_tile(friend, cx));
    assert_eq!(GIVEN.get(), 1, "Go to its window");
    call.shell(|s, cx| s.go_to_a_tile(cx));
    assert_eq!(GIVEN.get(), 2, "Go to a popped-out tile");
    let active = call.cx.update(|_, cx| cx.active_window());
    assert_eq!(active, Some(main), "and in no other way");
}

/// Take hold of the tile in the window `on` at `at`, with the pointer there `on_desktop`,
/// and pull until it is a drag.
fn takes_hold(on: &mut VisualTestContext, at: Point<Pixels>, on_desktop: Point<Pixels>) {
    let none = Modifiers::none();
    POINTER.set(Some(on_desktop));
    POINTED_AT.set(true);
    HELD.set(true);
    on.simulate_mouse_move(at, None, none);
    on.simulate_mouse_down(at, MouseButton::Left, none);
    on.simulate_mouse_move(at + point(px(5.0), px(0.0)), MouseButton::Left, none);
    looks(on);
}

/// The drag is looked at once more.
fn looks(on: &mut VisualTestContext) {
    on.executor().advance_clock(LOOK_EVERY);
    on.run_until_parked();
}

#[gpui::test]
fn yapp_moves_a_tile_itself_where_the_system_doesnt(cx: &mut TestAppContext) {
    let mut call = in_call_on(cx, 1, Some(left_to_yapp()));
    let friend = Target::Person(call.others[0]);
    call.pop_out(friend);
    let window = call.tile_window(friend);
    let mut on = VisualTestContext::from_window(window, &call.cx.cx);
    let tile_at = |x: f32, y: f32| Bounds::new(point(px(x), px(y)), size(px(320.0), px(180.0)));
    let stood = call.placed();
    assert_eq!(stood, [tile_at(1104.0, 704.0)]);

    // Held 100 in and 60 down, it stays under the pointer there.
    let hold = point(px(100.0), px(60.0));
    takes_hold(&mut on, hold, point(px(1209.0), px(764.0)));
    assert_eq!(call.placed().last(), Some(&tile_at(1109.0, 704.0)));
    let before = call.shell(|s, _| s.pop_out_prefs());
    // Over to the display beside.
    POINTER.set(Some(point(px(1600.0), px(200.0))));
    looks(&mut on);
    assert_eq!(call.placed().last(), Some(&tile_at(1500.0, 140.0)));
    // The system doesn't say where the pointer is for a moment: the tile waits there.
    let steps = call.placed().len();
    POINTER.set(None);
    looks(&mut on);
    assert_eq!(call.placed().len(), steps);
    assert_eq!(
        call.shell(|s, _| s.pop_out_prefs()),
        before,
        "nothing is kept while it moves"
    );

    // Let go: into the corner nearest by, as where the system moved it.
    POINTER.set(Some(point(px(1610.0), px(210.0))));
    HELD.set(false);
    looks(&mut on);
    assert_eq!(call.placed().last(), Some(&tile_at(1456.0, 16.0)));
    let kept = call.shell(|s, _| s.pop_out_prefs());
    assert_eq!(
        (kept.corner, kept.display.as_deref()),
        (Corner::TopLeft, Some("Beside"))
    );
    // The drag is over: the pointer goes on without it.
    let steps = call.placed().len();
    POINTER.set(Some(point(px(300.0), px(300.0))));
    looks(&mut on);
    assert_eq!(call.placed().len(), steps);

    // Let go while the pointer's place isn't known: from where the window is.
    takes_hold(&mut on, hold, point(px(1556.0), px(76.0)));
    DRAGGED_TO.set(Some(tile_at(40.0, 600.0)));
    POINTER.set(None);
    HELD.set(false);
    looks(&mut on);
    assert_eq!(call.placed().last(), Some(&tile_at(16.0, 704.0)));
}

/// A display's scale is changed in the system's settings: the tile would stay where it was in
/// pixels, too large or away from its corner.
#[gpui::test]
fn a_tile_goes_back_to_its_corner_when_its_display_is_rescaled(cx: &mut TestAppContext) {
    let mut call = in_call_on(cx, 1, Some(left_to_yapp()));
    let friend = Target::Person(call.others[0]);
    call.pop_out(friend);
    let window = call.tile_window(friend);
    let corner = bottom_right(320.0, 0);
    assert_eq!(call.placed(), [corner]);
    (call.cx.cx).simulate_window_scale_factor_change(window, 1.5);
    call.cx.run_until_parked();
    assert_eq!(call.placed(), [corner, corner], "put there again");

    // Dragged to a display of another scale, it isn't pulled back.
    let mut on = VisualTestContext::from_window(window, &call.cx.cx);
    let middle = point(px(160.0), px(90.0));
    takes_hold(&mut on, middle, point(px(1600.0), px(200.0)));
    let carried = Bounds::new(point(px(1440.0), px(110.0)), size(px(320.0), px(180.0)));
    assert_eq!(call.placed()[2..], [carried]);
    (call.cx.cx).simulate_window_scale_factor_change(window, 1.0);
    call.cx.run_until_parked();
    assert_eq!(call.placed()[2..], [carried], "still held");
}

/// Its buttons and its menu would stay over the picture, and over the game.
fn the_pointer_leaves(cx: &mut TestAppContext, system: Ports, leave: fn(&mut VisualTestContext)) {
    let mut call = in_call_on(cx, 1, Some(system));
    let friend = Target::Person(call.others[0]);
    call.pop_out(friend);
    let window = call.tile_window(friend);
    let mut on = VisualTestContext::from_window(window, &call.cx.cx);
    let (none, middle) = (Modifiers::none(), point(px(160.0), px(90.0)));
    let has_button = |on: &mut VisualTestContext| {
        on.run_until_parked();
        tree(on).has("Button", "Put back")
    };
    assert!(!has_button(&mut on));
    for _ in 0..2 {
        POINTED_AT.set(true);
        on.simulate_mouse_move(middle, None, none);
        assert!(has_button(&mut on), "pointed at");
        on.simulate_mouse_down(middle, MouseButton::Right, none);
        on.simulate_mouse_up(middle, MouseButton::Right, none);
        on.run_until_parked();
        assert!(on.debug_bounds("menu: Larger").is_some());
        leave(&mut on);
        assert!(!has_button(&mut on), "left");
        assert!(on.debug_bounds("menu: Larger").is_none(), "its menu too");
    }
}

#[gpui::test]
fn a_tile_hears_that_the_pointer_left_it(cx: &mut TestAppContext) {
    the_pointer_leaves(cx, made_up(), |on| {
        on.simulate_event(MouseExitEvent::default());
    });
}

/// As GPUI does on Windows: no event, the window is only drawn again.
fn off_it(on: &mut VisualTestContext) {
    POINTED_AT.set(false);
    on.update(|window, _| window.refresh());
}

#[gpui::test]
fn a_tile_notices_itself_that_the_pointer_left_it(cx: &mut TestAppContext) {
    the_pointer_leaves(cx, left_to_yapp(), off_it);
}

/// The pointer jumps back to the very point where it left, as with a finger, a pen or a
/// remote control. GPUI on Windows keeps that move to itself, and only draws the window again.
#[gpui::test]
fn a_tile_notices_a_pointer_that_jumps_back_to_the_same_point(cx: &mut TestAppContext) {
    let mut call = in_call_on(cx, 1, Some(left_to_yapp()));
    let friend = Target::Person(call.others[0]);
    call.pop_out(friend);
    let window = call.tile_window(friend);
    let mut on = VisualTestContext::from_window(window, &call.cx.cx);
    let (none, middle) = (Modifiers::none(), point(px(160.0), px(90.0)));
    let shows = |on: &mut VisualTestContext| {
        on.run_until_parked();
        let button = tree(on).has("Button", "Put back");
        (button, on.debug_bounds("menu: Larger").is_some())
    };
    POINTED_AT.set(true);
    on.update(|window, _| window.refresh());
    assert_eq!(shows(&mut on), (true, false), "pointed at");
    on.simulate_mouse_down(middle, MouseButton::Right, none);
    on.simulate_mouse_up(middle, MouseButton::Right, none);
    assert_eq!(shows(&mut on), (true, true), "its menu");
    off_it(&mut on);
    assert_eq!(shows(&mut on), (false, false), "left");

    // On it, pressed and off again before anything is drawn.
    POINTED_AT.set(true);
    let press = MouseDownEvent {
        button: MouseButton::Right,
        position: middle,
        click_count: 1,
        ..Default::default()
    };
    on.update(|window, cx| {
        window.dispatch_event(PlatformInput::MouseDown(press), cx);
        POINTED_AT.set(false);
    });
    assert_eq!(shows(&mut on), (false, false), "pressed in passing");
}

/// A press without the system having said that the pointer is there: the menu would be gone
/// before it's seen.
#[gpui::test]
fn a_menu_opened_by_a_press_out_of_nowhere_can_be_used(cx: &mut TestAppContext) {
    let mut call = in_call_on(cx, 1, Some(left_to_yapp()));
    let friend = Target::Person(call.others[0]);
    call.pop_out(friend);
    let window = call.tile_window(friend);
    let mut on = VisualTestContext::from_window(window, &call.cx.cx);
    let (none, middle) = (Modifiers::none(), point(px(160.0), px(90.0)));
    on.simulate_mouse_down(middle, MouseButton::Right, none);
    on.simulate_mouse_up(middle, MouseButton::Right, none);
    off_it(&mut on);
    on.run_until_parked();
    assert!(on.debug_bounds("menu: Larger").is_some());
    POINTED_AT.set(true);
    on.simulate_mouse_move(middle, None, none);
    off_it(&mut on);
    on.run_until_parked();
    assert!(on.debug_bounds("menu: Larger").is_none(), "left");
}

/// A quick hand is ahead of the window for a moment.
#[gpui::test]
fn while_yapp_moves_a_tile_the_pointer_counts_as_on_it(cx: &mut TestAppContext) {
    let mut call = in_call_on(cx, 1, Some(left_to_yapp()));
    let friend = Target::Person(call.others[0]);
    call.pop_out(friend);
    let window = call.tile_window(friend);
    let mut on = VisualTestContext::from_window(window, &call.cx.cx);
    let has_button = |on: &mut VisualTestContext| {
        on.run_until_parked();
        tree(on).has("Button", "Put back")
    };
    let middle = point(px(160.0), px(90.0));
    takes_hold(&mut on, middle, point(px(1264.0), px(794.0)));
    off_it(&mut on);
    assert!(has_button(&mut on), "still held");
    HELD.set(false);
    looks(&mut on);
    assert!(!has_button(&mut on), "let go, and it went to its corner");
}

/// A key it shows is one that works now: without the keyboard they go to the game.
#[gpui::test]
fn a_tile_shows_its_keys_only_while_it_has_the_keyboard(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 1);
    let friend = Target::Person(call.others[0]);
    call.pop_out(friend);
    let window = call.tile_window(friend);
    let shown = |keys: &str| crate::ui::shortcut::label(keys);
    let back: &'static str = format!("keys: {}", shown(crate::keys::TILE_BACK.shown())).leak();
    let rows = [
        crate::keys::TILE_BACK,
        crate::keys::TILE_LARGER,
        crate::keys::TILE_SMALLER,
    ]
    .map(|key| -> &'static str { format!("hint: {}", shown(key.shown())).leak() });
    for has_keys in [false, true] {
        if has_keys {
            call.shell(|s, cx| s.go_to_tile(friend, cx));
        }
        let mut on = VisualTestContext::from_window(window, &call.cx.cx);
        let (none, middle) = (Modifiers::none(), point(px(160.0), px(90.0)));
        // Put back is at the top right, away from the sizing corner.
        for x in [299.0, 300.0] {
            on.simulate_mouse_move(point(px(x), px(18.0)), None, none);
            on.run_until_parked();
        }
        on.executor().advance_clock(Duration::from_millis(600));
        on.run_until_parked();
        assert!(on.debug_bounds("tooltip").is_some(), "on its button");
        assert_eq!(on.debug_bounds(back).is_some(), has_keys);
        on.simulate_mouse_move(middle, None, none);
        on.simulate_mouse_down(middle, MouseButton::Right, none);
        on.simulate_mouse_up(middle, MouseButton::Right, none);
        on.run_until_parked();
        assert!(on.debug_bounds("menu: Larger").is_some());
        for row in rows {
            assert_eq!(on.debug_bounds(row).is_some(), has_keys, "{row}");
        }
        on.simulate_click(point(px(2.0), px(178.0)), none);
        on.run_until_parked();
    }
}

#[gpui::test]
fn escape_puts_a_tile_with_the_keyboard_back(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 1);
    let a = Target::Person(call.others[0]);
    call.pop_out(a);
    let (tile, window) = (call.tile(a), call.tile_window(a));
    // As "Go to a popped-out tile" does.
    window
        .update(&mut call.cx.cx, |_, window, cx| {
            tile.update(cx, |tile, cx| tile.take_keys(window, cx))
        })
        .expect("its window");
    call.cx.cx.simulate_keystrokes(window, "escape");
    call.cx.run_until_parked();
    assert!(call.out().is_empty());
}

#[gpui::test]
fn it_is_offered_from_the_persons_menu_and_the_search(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 2);
    let (a, b) = (call.others[0], call.others[1]);
    let me = call.shell(|s, _| s.client.user_id());
    assert_eq!(call.shell(|s, _| s.pop_out_actions(me).to_vec()), []);
    assert_eq!(
        call.shell(|s, _| s.pop_out_actions(a).to_vec()),
        [PersonAction::PopOut]
    );
    // What the search (⌘K) goes by.
    let offered = |call: &mut Call<'_>, command: Command| {
        let here = call.shell(|s, cx| s.here(&[], cx));
        match command {
            Command::PopOut => here.can_pop_out,
            _ => here.popped_out,
        }
    };
    assert!(offered(&mut call, Command::PopOut));
    assert!(!offered(&mut call, Command::PutBack));

    // "Pop out a tile": the first of the stage not out yet, each time.
    call.shell(|s, cx| s.pop_out_next(cx));
    call.shell(|s, cx| s.pop_out_next(cx));
    let mut out = call.out();
    out.sort_by_key(|target| target.user());
    let mut both = vec![Target::Person(a), Target::Person(b)];
    both.sort_by_key(|target| target.user());
    assert_eq!(out, both);
    assert_eq!(
        call.shell(|s, _| s.pop_out_actions(a).to_vec()),
        [PersonAction::PutBack, PersonAction::GoToTile]
    );
    assert!(
        !offered(&mut call, Command::PopOut),
        "nobody is left to pop out"
    );
    assert!(offered(&mut call, Command::PutBack));

    call.shell(|s, cx| s.put_tiles_back(cx));
    assert!(call.out().is_empty());
    assert!(call.tile_windows().is_empty());
}

/// Where their tile was says who it is, and has the way back at every size: a button, or on
/// a small tile the place itself. The Menu key has their menu there.
#[gpui::test]
fn the_place_of_a_popped_out_tile_is_the_way_back_at_every_size(cx: &mut TestAppContext) {
    cx.update(crate::keys::bind_keys);
    let mut call = in_call(cx, 11);
    let user = call.others[0];
    let friend = Target::Person(user);
    let name = call.shell(|s, _| s.person_in_call(user).display_name);
    for (window, small) in [([1440.0, 900.0], false), ([560.0, 400.0], true)] {
        call.pop_out(friend);
        call.cx.simulate_resize(size(px(window[0]), px(window[1])));
        call.cx.run_until_parked();
        let place = call.cx.debug_bounds("popped-out").expect("its place");
        assert_eq!(place.size.width < px(96.0), small, "{place:?}");
        let on_the_place = format!("{name}, camera on, popped out. Put back");
        let button = match small {
            true => on_the_place.as_str(),
            false => "Put back",
        };
        // In a small one the place is the button.
        let to_the_button = |call: &mut Call<'_>| {
            call.keys_to_tile(TileId::Person(user));
            if !small {
                call.tab_to(button);
            }
        };
        let drawn = tree(call.cx);
        assert!(drawn.has("Button", button), "{button}");
        assert_eq!(drawn.has("Button", &on_the_place), small);
        to_the_button(&mut call);

        call.cx.dispatch_action(crate::ui::menu::ShowMenu);
        call.cx.run_until_parked();
        let menu = tree(call.cx);
        assert!(menu.has("MenuItem", "Put back in the call"), "{window:?}");
        assert!(menu.has("MenuItem", "Go to its window"), "{window:?}");
        call.cx.simulate_keystrokes("escape");
        call.cx.run_until_parked();

        to_the_button(&mut call);
        call.press_enter();
        assert!(call.out().is_empty(), "back, {window:?}");
        assert!(!call.says_popped_out());
    }
}

/// A hand that isn't quite still presses all the same, where the place is the button too.
#[gpui::test]
fn a_press_on_put_back_that_slips_a_little_is_a_press(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 11);
    let friend = Target::Person(call.others[0]);
    for window in [[1440.0, 900.0], [560.0, 400.0]] {
        call.pop_out(friend);
        call.cx.simulate_resize(size(px(window[0]), px(window[1])));
        call.cx.run_until_parked();
        let small = call.cx.debug_bounds("popped-out-back").is_none();
        let button = if small {
            "popped-out"
        } else {
            "popped-out-back"
        };
        let slips = |call: &mut Call<'_>, at: Point<Pixels>| {
            let to = at + point(px(4.0), px(0.0));
            (call.cx).simulate_mouse_move(at, None, Modifiers::none());
            (call.cx).simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
            (call.cx).simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
            call.cx.run_until_parked();
            (call.cx).simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
            call.cx.run_until_parked();
        };
        if !small {
            let place = call.cx.debug_bounds("popped-out").expect("its place");
            slips(&mut call, place.origin + point(px(12.0), px(12.0)));
            assert_eq!(call.out(), [friend], "beside the button");
            assert!(call.shell(|s, _| s.large_tile()).is_none());
        }
        let at = call.cx.debug_bounds(button).expect("a way back").center();
        slips(&mut call, at);
        assert!(call.out().is_empty(), "back, {window:?}");
    }
}

/// H stops watching it, as on its tile, and its window goes; again, it's back on its tile.
#[gpui::test]
fn h_on_the_place_of_a_popped_out_share_stops_watching_it(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 1);
    let user = call.others[0];
    call.watch_share_of(user);
    call.pop_out(Target::Share(user.into()));
    assert_eq!(call.out(), [Target::Share(user.into())]);
    let watched = |call: &mut Call<'_>| {
        call.news();
        call.shell(|s, _| s.client.watched_shares().contains(&user.into()))
    };
    call.keys_to_tile(TileId::Share(user.into()));
    call.cx.simulate_keystrokes("h");
    assert!(!watched(&mut call));
    assert!(call.out().is_empty());
    call.cx.simulate_keystrokes("h");
    assert!(watched(&mut call));
}

/// Where a popped-out share was, a right-click and the Menu key say in words what can be
/// done, as where a person was.
#[gpui::test]
fn the_place_of_a_popped_out_share_has_a_menu_too(cx: &mut TestAppContext) {
    cx.update(crate::keys::bind_keys);
    let mut call = in_call(cx, 1);
    let share = Target::Share(call.others[0].into());
    call.watch_share_of(share.user());
    call.pop_out(share);
    let window = call.tile_window(share);
    let items = |call: &mut Call<'_>| -> Vec<String> {
        call.cx.run_until_parked();
        let tree = tree(call.cx);
        let items = tree.with_role("MenuItem").into_iter();
        items.filter_map(|item| item.label.clone()).collect()
    };
    let right_click = |call: &mut Call<'_>| {
        let at = call.cx.debug_bounds("popped-out").expect("its place");
        (call.cx).simulate_mouse_down(at.center(), MouseButton::Right, Modifiers::none());
    };
    right_click(&mut call);
    assert_eq!(
        items(&mut call),
        [
            "Put back in the call",
            "Go to its window",
            "Bigger",
            "Move the tile"
        ]
    );
    call.cx.simulate_keystrokes("home down enter");
    call.cx.run_until_parked();
    let active = call.cx.update(|_, cx| cx.active_window());
    assert_eq!(active, Some(window), "the keyboard is in its window");
    assert_eq!(call.out(), [share], "and it stays out");

    call.keys_to_tile(TileId::Share(share.user().into()));
    call.tab_to("Put back");
    call.cx.dispatch_action(crate::ui::menu::ShowMenu);
    assert_eq!(items(&mut call).len(), 4, "by the Menu key");
    // Its place is a tile as the others: bigger, and moved, from here too.
    call.cx.simulate_keystrokes("home down down enter");
    call.cx.run_until_parked();
    let id = TileId::Share(share.user().into());
    assert!(call.shell(|s, _| s.arranges(id).contains(&TileAction::Bigger(false))));
    call.cx.dispatch_action(crate::ui::menu::ShowMenu);
    call.cx.run_until_parked();
    call.cx.simulate_keystrokes("end enter");
    assert!(items(&mut call).len() > 4, "where it can go, beside it");
    call.cx.simulate_keystrokes("escape");
    call.cx.simulate_keystrokes("home enter");
    call.cx.run_until_parked();
    assert!(call.out().is_empty(), "back in the call");

    // One that goes takes its menu along.
    call.pop_out(share);
    right_click(&mut call);
    assert_eq!(items(&mut call).len(), 4);
    call.does(share, TileEvent::PutBack);
    assert!(items(&mut call).is_empty());
}

/// On an old Windows none is there: `windows/tests.rs`.
#[test]
fn tiles_pop_out_on_a_mac_and_on_windows() {
    let here = cfg!(any(target_os = "macos", windows));
    assert_eq!(ports::of_this_system().is_some(), here);
}

#[test]
fn where_nothing_pops_out_it_says_what_that_needs() {
    let windows = "Popping out needs a newer Windows: Windows 10 version 2004, or Windows 11.";
    assert_eq!(super::what_it_needs("windows"), windows);
    let elsewhere = "Popping out works on a Mac and on Windows for now.";
    assert_eq!(super::what_it_needs("linux"), elsewhere);
}

#[gpui::test]
fn where_a_window_cant_float_nothing_offers_it(cx: &mut TestAppContext) {
    cx.update(crate::keys::bind_keys);
    let mut call = in_call_on(cx, 2, None);
    let a = call.others[0];
    assert_eq!(call.shell(|s, _| s.pop_out_actions(a).to_vec()), []);
    assert!(!call.shell(|s, cx| s.here(&[], cx).can_pop_out));
    call.pop_out(Target::Person(a));
    assert!(call.out().is_empty());
    assert_eq!(call.cx.windows().len(), 1);
    // A share's menu says what it needs.
    call.shares(a, false);
    let menu = call.share_menu(a.into());
    let needs = super::what_it_needs(std::env::consts::OS);
    let why = [needs, "Watch and pop out"].map(|words| (words.to_owned(), false));
    assert!(menu.ends_with(&why), "once, and last: {menu:?}");
    assert_eq!(menu.iter().filter(|(words, _)| words == needs).count(), 1);
    assert_eq!(call.button("Watch and pop out"), None);
}

#[gpui::test]
fn the_point_a_drag_starts_from_is_the_pointers_on_the_desktop(_: &mut TestAppContext) {
    // Sizing reads the pointer from the system, as the window moves under it.
    let from: Point<Pixels> = point(px(1100.0), px(700.0));
    let to = point(px(1000.0), px(700.0));
    let width = super::placing::dragged_width(Corner::BottomRight, 320.0, from, to);
    assert_eq!(width, 420.0, "pulled a hundred points toward the middle");
}

/// Signing out waits for the server: meanwhile nobody's face or screen stays over the
/// other apps, and no new one comes.
#[gpui::test]
fn signing_out_takes_every_tile_away_before_the_server_answers(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 3);
    let (a, b, c) = (call.others[0], call.others[1], call.others[2]);
    call.watch_share_of(a);
    call.pop_out(Target::Share(a.into()));
    call.pop_out(Target::Person(b));
    let left = call.shell(|s, cx| {
        s.end_session(None, cx);
        s.pop_outs.targets()
    });
    assert!(left.is_empty(), "at once: {left:?}");
    assert!(call.tile_windows().is_empty());

    call.pop_out(Target::Person(c));
    assert!(call.out().is_empty(), "nor is a new one popped out");
}

/// Whose shares you watch and whom you blocked is known here, whatever the server says.
#[gpui::test]
fn what_you_stopped_yourself_goes_also_while_the_server_is_away(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 3);
    let (a, b, c) = (call.others[0], call.others[1], call.others[2]);
    call.watch_share_of(a);
    call.pop_out(Target::Share(a.into()));
    call.pop_out(Target::Person(b));
    call.pop_out(Target::Person(c));
    call.shell(|s, _| s.client.pretend_voice_unknown());
    call.news();
    assert_eq!(call.out().len(), 3, "the call goes on");

    call.does(Target::Share(a.into()), TileEvent::StopWatching);
    assert_eq!(call.out(), [Target::Person(b), Target::Person(c)]);
    assert_eq!(call.tile_windows().len(), 2);

    call.shell(|s, _| s.client.pretend_blocked(b));
    call.news();
    assert_eq!(call.out(), [Target::Person(c)]);
}

#[gpui::test]
fn a_camera_goes_on_in_its_tile_while_the_server_is_away(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 1);
    let (a, room) = (call.others[0], call.room);
    call.pop_out(Target::Person(a));
    let tile = call.tile(Target::Person(a));
    let picture = |call: &mut Call<'_>, size: (u32, u32)| {
        call.shell(|s, cx| {
            s.client.pretend_camera_frame(a, frame(size));
            s.on_event(Some(ClientEvent::CameraFrame { user_id: a }), cx);
            s.camera_videos.size(a, cx)
        })
    };
    let video = |call: &mut Call<'_>| call.cx.update(|_, cx| tile.read(cx).has_video());
    let drawn = |call: &mut Call<'_>| call.cx.update(|_, cx| tile.read(cx).drawn);
    picture(&mut call, (320, 180));
    assert!(video(&mut call));

    call.shell(|s, _| s.client.pretend_voice_unknown());
    call.news();
    assert!(video(&mut call), "not their face instead");
    let before = drawn(&mut call);
    assert_eq!(picture(&mut call, (640, 360)), Some((640, 360)));
    assert!(video(&mut call));
    assert_eq!(drawn(&mut call), before + 1, "a new picture draws it once");

    // The server is back, and their camera went off meanwhile.
    call.shell(|s, _| {
        let me = seat(s.client.user_id(), room);
        let off = VoiceStateDto {
            camera: false,
            ..seat(a, room)
        };
        s.client.pretend_voice(vec![me, off]);
    });
    call.news();
    assert!(!video(&mut call), "their face again");
    assert_eq!(call.out(), [Target::Person(a)]);
}

#[gpui::test]
fn a_tile_on_a_display_that_is_unplugged_goes_to_its_corner_of_the_main_one(
    cx: &mut TestAppContext,
) {
    let mut call = in_call(cx, 2);
    let (a, b) = (
        Target::Person(call.others[0]),
        Target::Person(call.others[1]),
    );
    let beside = DisplayId::new(77);
    call.cx.cx.simulate_display_added(beside, None);
    call.pop_out(a);
    call.pop_out(b);
    let dropped = Bounds::new(point(px(1500.0), px(140.0)), size(px(320.0), px(180.0)));
    DRAGGED_TO.set(Some(dropped));
    call.does(b, TileEvent::LetGo);
    let remembered = call.shell(|s, _| s.pop_out_prefs());
    let moved = call.placed().len();

    DISPLAYS.with_borrow_mut(|displays| displays.truncate(1));
    call.cx.cx.simulate_display_removed(beside);
    call.cx.run_until_parked();
    // Both: the system may have moved any window meanwhile.
    let top_left = Bounds::new(point(px(16.0), px(41.0)), size(px(320.0), px(180.0)));
    assert_eq!(call.placed()[moved..], [bottom_right(320.0, 0), top_left]);
    assert_eq!(call.out(), [a, b]);
    assert_eq!(
        call.shell(|s, _| s.pop_out_prefs()),
        remembered,
        "the next one opens on it again once it's back"
    );

    // No display at all for a moment (a closed lid): they wait for the next one.
    let main = DISPLAYS.take();
    call.cx.cx.simulate_display_added(beside, None);
    call.cx.run_until_parked();
    let moved = call.placed().len();
    DISPLAYS.set(main);
    call.cx.cx.simulate_display_removed(beside);
    call.cx.run_until_parked();
    assert_eq!(call.placed()[moved..], [bottom_right(320.0, 0), top_left]);
}

/// From the search to a tile, through all of its menu, and back: no pointer anywhere.
#[gpui::test]
fn everything_about_a_tile_works_by_keyboard_alone(cx: &mut TestAppContext) {
    cx.update(crate::keys::bind_keys);
    let mut call = in_call(cx, 2);
    let (a, b) = (
        Target::Person(call.others[0]),
        Target::Person(call.others[1]),
    );
    let go = (Command::ALL.into_iter())
        .find(|command| command.label() == "Go to a popped-out tile")
        .expect("in the search");
    let offered = |call: &mut Call<'_>| {
        let here = call.shell(|s, cx| s.here(&[], cx));
        crate::palette::commands("popped-out tile", &here).contains(&go)
    };
    assert!(!offered(&mut call), "none is out");
    call.pop_out(a);
    call.pop_out(b);
    assert!(offered(&mut call));

    let to_a_tile = |call: &mut Call<'_>| {
        let shell = call.shell.clone();
        (call.cx).update(|window, cx| shell.update(cx, |s, cx| s.run_command(go, window, cx)));
        call.cx.run_until_parked();
        call.cx.update(|_, cx| cx.active_window())
    };
    let (window_a, window_b) = (call.tile_window(a), call.tile_window(b));
    assert_eq!(to_a_tile(&mut call), Some(window_a));
    assert_eq!(to_a_tile(&mut call), Some(window_b), "the next one");
    assert_eq!(to_a_tile(&mut call), Some(window_a), "and round again");

    // Its menu, by the keys: the row `label`, `down` from the top.
    let choose = |call: &mut Call<'_>, label: &'static str, down: usize| {
        call.cx.cx.simulate_keystrokes(window_a, "shift-f10");
        call.cx.run_until_parked();
        let mut there = VisualTestContext::from_window(window_a, &call.cx.cx);
        assert!(there.debug_bounds(label).is_some(), "{label}");
        let keys = format!("{}enter", "down ".repeat(down));
        call.cx.cx.simulate_keystrokes(window_a, &keys);
        call.cx.run_until_parked();
        assert_eq!(call.out(), [a, b], "{label}");
        *call.placed().last().expect("placed")
    };
    let one = |x: f32, y: f32, wide: f32, high: f32| {
        Bounds::new(point(px(x), px(y)), size(px(wide), px(high)))
    };
    // Each makes the one above it move too: the last one placed is b, over a.
    choose(&mut call, "menu: Larger", 2);
    let widths = |call: &mut Call<'_>| {
        call.shell(|s, _| {
            s.pop_outs
                .out
                .iter()
                .map(|out| out.width)
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(widths(&mut call), [368.0, 320.0]);
    choose(&mut call, "menu: Smaller", 3);
    assert_eq!(widths(&mut call), [320.0, 320.0]);

    // Round the corners of one display, then on to the next display.
    choose(&mut call, "menu: Next corner", 4);
    let corner = |call: &mut Call<'_>| {
        call.shell(|s, _| {
            let out = &s.pop_outs.out[0];
            (out.display.clone(), out.corner)
        })
    };
    let mut went = vec![corner(&mut call)];
    for _ in 0..3 {
        choose(&mut call, "menu: Next corner", 4);
        went.push(corner(&mut call));
    }
    let on = |display: &str, corner| (display.to_owned(), corner);
    let expected = [
        on("Built-in", Corner::BottomLeft),
        on("Built-in", Corner::TopLeft),
        on("Built-in", Corner::TopRight),
        on("Beside", Corner::BottomRight),
    ];
    assert_eq!(went, expected);
    let there = one(3360.0 - 336.0, 1080.0 - 196.0, 320.0, 180.0);
    assert_eq!(call.placed().last(), Some(&there));
    let kept = call.shell(|s, _| s.pop_out_prefs());
    assert_eq!(
        (kept.display.as_deref(), kept.corner),
        (Some("Beside"), Corner::BottomRight),
        "and the next tile opens there"
    );

    // The keys back to the app, and the tile stays out.
    let main = call.main;
    main.update(&mut call.cx.cx, |_, window, cx| {
        crate::lifecycle::manage(window, cx)
    })
    .expect("the main window");
    choose(&mut call, "menu: Go to YAPP", 5);
    assert_eq!(call.cx.update(|_, cx| cx.active_window()), Some(main));

    // And Escape puts a tile back.
    assert_eq!(to_a_tile(&mut call), Some(window_b));
    call.cx.cx.simulate_keystrokes(window_b, "escape");
    call.cx.run_until_parked();
    assert_eq!(call.out(), [a]);
}

/// `YAPP_MEASURE_POP_OUT=1` times what a new picture costs the UI thread when it is
/// drawn in a popped-out tile, beside the same picture drawn on the stage
/// (docs/benchmarks/camera.md, "A popped-out tile"). No screen, no call, no decoding.
#[gpui::test]
fn drawing_a_popped_out_camera_is_measured(cx: &mut TestAppContext) {
    if std::env::var_os("YAPP_MEASURE_POP_OUT").is_none() {
        return;
    }
    let mut call = in_call(cx, 1);
    let a = call.others[0];
    let measure = |call: &mut Call<'_>, what: &str| {
        let draws = |call: &mut Call<'_>| {
            let out = call.out();
            let tile = out.first().map(|target| call.tile(*target));
            call.cx
                .update(|_, cx| tile.map_or(0, |tile| tile.read(cx).drawn))
        };
        let drawn_before = draws(call);
        let mut spent = Vec::new();
        // The first rounds warm up: text laid out, the first picture in.
        for round in 0..1020 {
            let picture = frame((640, 360));
            let start = std::time::Instant::now();
            call.shell(|s, cx| {
                s.client.pretend_camera_frame(a, picture);
                s.on_event(Some(ClientEvent::CameraFrame { user_id: a }), cx);
            });
            if round >= 20 {
                spent.push(start.elapsed().as_secs_f64() * 1000.0);
            }
        }
        let s = crate::bench::summarize(&spent).expect("samples");
        let tile_draws = draws(call) - drawn_before;
        println!(
            "{what}: n {} median {:.3} ms p95 {:.3} p99 {:.3} max {:.3}; the tile was drawn {tile_draws} times",
            s.n, s.p50, s.p95, s.p99, s.max
        );
    };
    measure(&mut call, "a picture on the stage, main window in front");
    call.pop_out(Target::Person(a));
    measure(&mut call, "a picture in the tile, main window in front");
    call.cx.simulate_visibility_change(WindowVisibility::Hidden);
    call.cx.run_until_parked();
    measure(&mut call, "a picture in the tile, main window hidden");
}
