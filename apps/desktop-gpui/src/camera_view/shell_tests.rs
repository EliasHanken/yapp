//! Cameras inside the shell: what a new picture of one costs the rest of the app, and
//! when a preview opens the camera and lets go of it.
//!
//! `YAPP_MEASURE_CAMERAS=1` also times the drawing with nine cameras
//! (docs/benchmarks/camera.md, "Drawing nine cameras").

use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use gpui::{Context, Entity, TestAppContext, VisualTestContext, Window, px, size};
use yapp_client_core::call::{
    AudioDeviceLists, BoxFuture, CallControls, CallEngine, CallError, CallEvents, CameraEffect,
    CameraHold, CameraLook, ChosenCamera, Connected, DeviceSelection, MediaPass, OnlySoundSupport,
    OpenCamera, PersonVolumes, Picture, PretendCall, PreviewRequest, ProgramSound, SelfView,
    ShareFrame, ShareFrames, SharePicking, ShareSource, ShareSupport, ShareTarget, YourCamera,
};
use yapp_domain::{ChannelId, ChannelMedium, Level, Role, Standing, UserId};
use yapp_fixtures::{FixtureSpec, WorkspaceSpec};
use yapp_protocol::http::{MediaEngine, VoiceStateDto};

use crate::camera::CameraAction;
use crate::camera_dialog::{CameraDialog, CameraDialogEvent};
use crate::composer::ComposeTarget;
use crate::form::testing::{offline_client_with, run_jobs_until};
use crate::lifecycle::PutAway;
use crate::paged::Paged as _;
use crate::person_menu::MenuPlace;
use crate::settings::{SettingsPanel, SettingsTab};
use crate::share_video::Fit;
use crate::shell::{CloseTopmost, ModalKind, OpenSettings, Shell};

/// An engine with one camera, which counts how often it's open now and was opened.
#[derive(Debug, Clone, Default)]
pub(crate) struct OneCamera {
    open: Arc<AtomicUsize>,
    opened: Arc<AtomicUsize>,
    /// Where its pictures go now.
    frames: Arc<Mutex<Option<ShareFrames>>>,
    /// Set, it isn't closed when it's let go of, but once these are.
    slow: Arc<Mutex<Option<Vec<CameraHold>>>>,
    /// Whether this computer can share a window or a screen too.
    shares: bool,
    /// The programs whose sound it can share, if it can share any.
    programs: Option<Arc<Mutex<Vec<&'static str>>>>,
}

impl OneCamera {
    /// It shares the sound of `programs`, which play now.
    pub(crate) fn that_shares_the_sound_of(programs: Arc<Mutex<Vec<&'static str>>>) -> Self {
        OneCamera {
            programs: Some(programs),
            ..OneCamera::that_shares()
        }
    }

    pub(crate) fn that_shares() -> Self {
        OneCamera {
            shares: true,
            ..OneCamera::default()
        }
    }

    fn is_open(&self) -> bool {
        self.open.load(Ordering::SeqCst) > 0
    }

    fn opened(&self) -> usize {
        self.opened.load(Ordering::SeqCst)
    }

    /// It sends a picture, if it's open.
    fn sends_a_picture(&self) {
        if let Some(frames) = &*self.frames.lock().unwrap() {
            frames.send(frame((32, 18)));
        }
    }
}

impl CallEngine for OneCamera {
    fn kind(&self) -> MediaEngine {
        MediaEngine::LiveKit
    }

    fn audio_devices(&self) -> BoxFuture<'_, Result<AudioDeviceLists, CallError>> {
        Box::pin(async { Ok(AudioDeviceLists::default()) })
    }

    fn has_camera(&self) -> bool {
        true
    }

    fn share_support(&self) -> ShareSupport {
        let mut support = ShareSupport::unavailable("Not here.");
        if self.shares {
            support.picking = SharePicking::List;
        }
        support
    }

    fn share_sources(&self) -> BoxFuture<'_, Result<Vec<ShareSource>, CallError>> {
        let source = |target, title: &str| ShareSource {
            target,
            title: title.into(),
        };
        let all = vec![
            source(ShareTarget::Screen(1), "Screen 1"),
            source(ShareTarget::Screen(2), "Screen 2"),
            source(ShareTarget::Window(7), "Notes"),
        ];
        let there = if self.shares { all } else { Vec::new() };
        Box::pin(async { Ok(there) })
    }

    fn only_sound_support(&self) -> OnlySoundSupport {
        match self.programs {
            Some(_) => OnlySoundSupport::Here,
            None => OnlySoundSupport::NotHere("Not on this computer.".into()),
        }
    }

    fn program_sounds(&self) -> BoxFuture<'_, Result<Vec<ProgramSound>, CallError>> {
        let programs = self.programs.as_ref().expect("asked only where it can");
        let programs = programs.lock().unwrap().clone().into_iter();
        let sound = |name: &str| {
            let id = name.bytes().map(u64::from).sum();
            ProgramSound::new(id, name)
        };
        let programs = programs.map(sound).collect();
        Box::pin(async move { Ok(programs) })
    }

    fn preview_camera(
        &self,
        request: PreviewRequest,
    ) -> BoxFuture<'static, Result<Box<dyn OpenCamera>, CallError>> {
        self.open.fetch_add(1, Ordering::SeqCst);
        self.opened.fetch_add(1, Ordering::SeqCst);
        *self.frames.lock().unwrap() = Some(request.frames.clone());
        if let Some(slow) = self.slow.lock().unwrap().as_mut() {
            slow.push(request.hold.clone());
        }
        let open = Opened(self.clone(), request);
        Box::pin(async move { Ok(Box::new(open) as Box<dyn OpenCamera>) })
    }

    fn connect(
        &self,
        _: MediaPass,
        _: CallControls,
        _: PersonVolumes,
        _: DeviceSelection,
        _: CallEvents,
    ) -> BoxFuture<'_, Result<Connected, CallError>> {
        Box::pin(async { Err(CallError::Camera("no calls here".into())) })
    }
}

/// The camera, open until it's dropped; what it was asked for keeps its events' way open.
struct Opened(OneCamera, #[allow(dead_code)] PreviewRequest);

impl OpenCamera for Opened {
    fn set_look(&self, _: CameraLook, frames: ShareFrames) {
        *self.0.frames.lock().unwrap() = Some(frames);
    }

    fn show(&self, _: SelfView) {}

    fn camera(&self) -> ChosenCamera {
        self.1.setup.camera.clone().unwrap_or_else(system_default)
    }
}

/// The camera [`OneCamera`] opens when none was picked.
fn system_default() -> ChosenCamera {
    ChosenCamera {
        id: "lid".into(),
        name: "Lid".into(),
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        *self.0.frames.lock().unwrap() = None;
        self.0.open.fetch_sub(1, Ordering::SeqCst);
    }
}

struct InCall<'a> {
    shell: Entity<Shell>,
    /// Everyone with a camera on: you first.
    cameras: Vec<UserId>,
    cx: &'a mut VisualTestContext,
    camera: OneCamera,
    /// Who does in the call what the app asks for its camera.
    heard: PretendCall,
    rt: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

impl InCall<'_> {
    /// A new picture of `user`'s camera arrives and is drawn.
    fn picture(&mut self, user: UserId, picture: ShareFrame) {
        let shell = self.shell.clone();
        self.cx.update(|_, cx| {
            shell.update(cx, |s, cx| {
                s.client.pretend_camera_frame(user, picture);
                s.camera_frame_came(user, cx);
            })
        });
    }
}

/// A picture of `width` × `height` pixels.
fn frame((width, height): (u32, u32)) -> ShareFrame {
    ShareFrame {
        width,
        height,
        picture: Picture::Bgra(Arc::new(vec![128; (width * height * 4) as usize])),
    }
}

/// [`in_call_with`], your own camera on.
fn in_call(cx: &mut TestAppContext, cameras: usize) -> InCall<'_> {
    in_call_with(cx, cameras, YourCamera::On)
}

/// Your call in an open voice room full of messages, with the cameras of `cameras`
/// people on, you among them; yours, on this device, is `yours`.
fn in_call_with(cx: &mut TestAppContext, cameras: usize, yours: YourCamera) -> InCall<'_> {
    let mut spec = FixtureSpec::v1();
    spec.users = 12;
    spec.workspaces = vec![WorkspaceSpec {
        name: "Studio",
        channels: vec![("general", 300), ("art", 20), ("music", 20), ("events", 20)],
    }];
    let mut data = yapp_fixtures::generate(&spec);
    let room = &mut data.workspaces[0].channels[0];
    room.medium = ChannelMedium::Voice;
    let room: ChannelId = room.id;
    let others: Vec<UserId> = data.users.iter().take(cameras - 1).map(|u| u.id).collect();
    let (rt, client, dir) = offline_client_with(move |cache| async move {
        cache
            .import_snapshot(data.workspaces, data.users, data.messages)
            .await
            .expect("imported");
        cache.close().await;
    });
    let cameras: Vec<UserId> = std::iter::once(client.user_id()).chain(others).collect();
    let seat = |user: &UserId| VoiceStateDto {
        user_id: *user,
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
    };
    client.pretend_in_call(room, cameras.iter().map(seat).collect(), yours);
    let camera = OneCamera::default();
    let heard = client.pretend_engine(Arc::new(camera.clone()));
    let handle = crate::job::Jobs::on(rt.handle());
    let (shell, cx) = cx.add_window_view(|window, cx| {
        Shell::new(handle, client, false, None, Rc::default(), window, cx)
    });
    cx.simulate_resize(size(px(1440.0), px(900.0)));
    cx.run_until_parked();
    InCall {
        shell,
        cameras,
        cx,
        camera,
        heard,
        rt,
        _dir: dir,
    }
}

impl InCall<'_> {
    /// How often the rail, sidebar and messages were drawn so far.
    fn drawn(&mut self) -> [usize; 3] {
        let shell = self.shell.clone();
        self.cx.update(|_, cx| {
            let sections = &shell.read(cx).sections;
            [&sections.rail, &sections.sidebar, &sections.messages].map(|s| s.read(cx).drawn)
        })
    }
}

#[gpui::test]
fn a_new_picture_draws_neither_the_channels_nor_the_messages(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 3);
    let users = call.cameras.clone();
    for user in &users {
        call.picture(*user, frame((320, 180)));
    }
    let before = call.drawn();
    assert!(before.iter().all(|n| *n > 0), "drawn at all: {before:?}");
    for user in users.iter().cycle().take(12) {
        call.picture(*user, frame((320, 180)));
    }
    assert_eq!(call.drawn(), before, "only the videos");

    // Anything of the shell's own draws them again.
    let shell = call.shell.clone();
    call.cx
        .update(|_, cx| shell.update(cx, |_, cx| cx.notify()));
    let after = call.drawn();
    assert!(before.iter().zip(after).all(|(b, a)| a > *b), "{after:?}");
}

impl InCall<'_> {
    fn shell<R>(&mut self, f: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>) -> R) -> R {
        let shell = self.shell.clone();
        let done = (self.cx).update(|window, cx| shell.update(cx, |s, cx| f(s, window, cx)));
        self.cx.run_until_parked();
        done
    }

    /// Open `user`'s menu at `place` by keyboard.
    fn open_menu(&mut self, user: UserId, place: MenuPlace) {
        self.shell(|s, window, cx| {
            let person = s.client.known_user(user).expect("in the call");
            s.person_keyed(person, place, window, cx);
        });
        assert_eq!(self.menu(), Some(place));
    }

    /// Where the open person menu hangs from.
    fn menu(&mut self) -> Option<MenuPlace> {
        self.shell(|s, _, _| s.person_menu.target().map(|target| target.place))
    }

    /// Someone else in the call, and the author's place on the newest message.
    fn someone_and_newest(&mut self) -> (UserId, MenuPlace) {
        let newest = self.shell(|s, _, _| {
            let list = s.list.as_mut().expect("messages");
            list.row(list.len() - 1).expect("the newest").local_id
        });
        let author = MenuPlace::Author(ComposeTarget::Channel, newest);
        (self.cameras[1], author)
    }
}

/// A picture draws the window again, but not the sections, nor the menus in them.
#[gpui::test]
fn a_new_picture_leaves_an_open_menu_open(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 3);
    let (user, author) = call.someone_and_newest();
    call.picture(user, frame((320, 180)));
    for place in [MenuPlace::Stage(user), MenuPlace::VoiceList(user), author] {
        call.open_menu(user, place);
        for _ in 0..3 {
            call.picture(user, frame((320, 180)));
            call.cx.run_until_parked();
        }
        assert_eq!(call.menu(), Some(place));
    }
}

/// Nor the messages: an edit among them is still one you see, so Escape in the empty message
/// box closes it. Under a page it isn't, and stays.
#[gpui::test]
fn escape_closes_an_edit_you_see_while_the_pictures_move(cx: &mut TestAppContext) {
    cx.update(crate::keys::bind_keys);
    let mut call = in_call(cx, 3);
    let user = call.cameras[1];
    for under_a_page in [false, true] {
        call.shell(|s, window, cx| {
            let list = s.list.as_mut().expect("messages");
            let newest = list.row(list.len() - 1).expect("the newest");
            s.start_edit(ComposeTarget::Channel, &newest, window, cx);
            let input = s.editing.as_ref().expect("editing").input.clone();
            input.update(cx, |input, cx| input.set_text("Better words", cx));
            s.focus_composer(window, cx);
            if under_a_page {
                s.open_requests(window, cx);
                assert!(s.page_open());
            }
        });
        // The first key after the mouse has all drawn again.
        call.cx.simulate_keystrokes("left");
        for _ in 0..3 {
            call.picture(user, frame((320, 180)));
            call.cx.run_until_parked();
        }
        call.cx.simulate_keystrokes("escape");
        call.cx.run_until_parked();
        let open = call.shell(|s, _, _| s.editing.is_some());
        assert_eq!(open, under_a_page, "under a page: {under_a_page}");
    }
}

#[gpui::test]
fn a_new_picture_leaves_the_menu_beside_an_open_one_open(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 3);
    let (user, author) = call.someone_and_newest();
    call.shell(|s, _, cx| {
        let workspace = s.workspaces[0].id;
        let owner = Standing::before_roles(Role::Owner);
        s.client.pretend_hosting(workspace, owner, false);
        s.member_roles
            .arrived_for_tests(workspace, &[(user, Level::Member)]);
        cx.notify();
    });
    for place in [MenuPlace::Stage(user), MenuPlace::VoiceList(user), author] {
        call.open_menu(user, place);
        let mute = call.cx.debug_bounds("menu: Mute for everyone");
        let mute = mute.expect("a host's").center();
        call.cx.simulate_click(mute, gpui::Modifiers::none());
        call.cx.run_until_parked();
        let beside = |call: &mut InCall<'_>| {
            call.shell(|_, _, cx| cx.notify());
            call.cx.debug_bounds("menu: 15 minutes").is_some()
        };
        assert!(beside(&mut call), "opened from {place:?}");
        for _ in 0..3 {
            call.picture(user, frame((320, 180)));
            call.cx.run_until_parked();
        }
        assert_eq!(call.menu(), Some(place));
        assert!(beside(&mut call), "still open from {place:?}");
    }
}

#[gpui::test]
fn a_menu_stays_open_while_another_section_is_drawn_and_closes_out_of_sight(
    cx: &mut TestAppContext,
) {
    let mut call = in_call(cx, 3);
    let (user, author) = call.someone_and_newest();
    let messages_change = |s: &mut Shell, cx: &mut Context<Shell>| {
        s.sections.messages.update(cx, |_, cx| cx.notify());
    };
    let list_row = MenuPlace::VoiceList(user);
    call.open_menu(user, list_row);
    let before = call.drawn();
    call.shell(|s, _, cx| messages_change(s, cx));
    let after = call.drawn();
    assert_eq!(after[1], before[1], "not the sidebar");
    assert!(after[2] > before[2], "the messages");
    assert_eq!(call.menu(), Some(list_row));

    call.open_menu(user, author);
    call.shell(|s, _, cx| messages_change(s, cx));
    assert_eq!(call.menu(), Some(author), "its row is still there");
    call.shell(|s, _, cx| {
        let list = s.list.as_ref().expect("messages");
        list.state.scroll_to(gpui::ListOffset::default());
        messages_change(s, cx);
    });
    assert_eq!(call.menu(), None, "scrolled away");
}

#[gpui::test]
fn drawing_nine_cameras_is_measured(cx: &mut TestAppContext) {
    if std::env::var_os("YAPP_MEASURE_CAMERAS").is_none() {
        return;
    }
    let mut call = in_call(cx, 9);
    let users = call.cameras.clone();
    let mut spent = Vec::new();
    // The first rounds warm up: text laid out, first pictures in.
    for round in 0..120 {
        for user in &users {
            let picture = frame((480, 270));
            let start = Instant::now();
            call.picture(*user, picture);
            if round >= 20 {
                spent.push(start.elapsed().as_secs_f64() * 1000.0);
            }
        }
    }
    let s = crate::bench::summarize(&spent).expect("samples");
    println!(
        "a picture, taken and drawn, UI thread: n {} median {:.2} ms p95 {:.2} p99 {:.2} max {:.2}",
        s.n, s.p50, s.p95, s.p99, s.max
    );
}

impl InCall<'_> {
    /// Do `act` to the shell in its window.
    fn act(&mut self, act: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>)) {
        let shell = self.shell.clone();
        (self.cx).update(|window, cx| shell.update(cx, |s, cx| act(s, window, cx)));
    }

    /// Whether the camera comes to be open, or closed, as `open` says.
    fn camera_is(&mut self, open: bool) -> bool {
        let camera = self.camera.clone();
        run_jobs_until(&self.rt, self.cx, |_| camera.is_open() == open)
    }

    /// Whether the open dialog comes to let you turn your camera on, or not to, as `can`
    /// says, with the camera sending pictures if it's to.
    fn can_turn_on(&mut self, can: bool) -> bool {
        let dialog = self.dialog().expect("open");
        let camera = self.camera.clone();
        run_jobs_until(&self.rt, self.cx, |cx| {
            if can {
                camera.sends_a_picture();
            }
            cx.update(|_, cx| dialog.read(cx).to_turn_on(cx).is_some()) == can
        })
    }

    /// Turn your camera on from the open dialog, as its button does.
    fn turn_on(&mut self) {
        let dialog = self.dialog().expect("open");
        (self.cx).update(|_, cx| dialog.update(cx, |_, cx| cx.emit(CameraDialogEvent::TurnOn)));
        self.cx.run_until_parked();
    }

    fn dialog(&mut self) -> Option<Entity<CameraDialog>> {
        let shell = self.shell.clone();
        (self.cx).update(|_, cx| shell.read(cx).modal_view(ModalKind::Camera))
    }
}

#[gpui::test]
fn the_first_press_shows_you_to_yourself_and_escape_closes_the_camera(cx: &mut TestAppContext) {
    let mut call = in_call_with(cx, 1, YourCamera::Off);
    assert_eq!(call.camera.opened(), 0, "being in a call opens nothing");
    call.act(|s, window, cx| s.press_camera(CameraAction::TurnOn, window, cx));
    assert!(call.dialog().is_some());
    assert!(call.camera_is(true));
    let client = call.shell.read_with(call.cx, |s, _| s.client.clone());
    assert_eq!(client.camera(), YourCamera::Off, "not on in the call");
    assert!(client.camera_previews_first(), "not turned on from it yet");

    call.cx.dispatch_action(CloseTopmost);
    assert!(call.dialog().is_none());
    assert!(call.camera_is(false), "closed with it");
}

#[gpui::test]
fn a_locked_screen_closes_the_previews_camera(cx: &mut TestAppContext) {
    let mut call = in_call_with(cx, 1, YourCamera::Off);
    call.act(|s, window, cx| s.open_camera_dialog(window, cx));
    assert!(call.camera_is(true));
    call.cx.update(|_, cx| cx.set_global(PutAway::ScreenLocked));
    assert!(call.camera_is(false));
    assert!(call.dialog().is_some(), "there when you're back, closed");
}

#[gpui::test]
fn turning_the_camera_on_from_the_preview_closes_that_one_first(cx: &mut TestAppContext) {
    let mut call = in_call_with(cx, 1, YourCamera::Off);
    call.act(|s, window, cx| s.press_camera(CameraAction::TurnOn, window, cx));
    assert!(call.can_turn_on(true));
    call.turn_on();
    assert!(call.camera_is(false));
    assert!(call.dialog().is_none());
    let client = call.shell.read_with(call.cx, |s, _| s.client.clone());
    assert!(!client.camera_previews_first(), "one press from now on");
    call.act(|s, window, cx| s.press_camera(CameraAction::TurnOn, window, cx));
    assert!(call.dialog().is_none());
    assert_eq!(call.camera.opened(), 1);
}

/// On camera you see what you choose at once. Chosen while it's off, you see it before others do.
#[gpui::test]
fn another_effect_shows_you_to_yourself_again_unless_you_chose_it_on_camera(
    cx: &mut TestAppContext,
) {
    let mut call = in_call_with(cx, 1, YourCamera::Off);
    let client = call.shell.read_with(call.cx, |s, _| s.client.clone());
    call.ask(Asked::On);
    assert_eq!(client.camera(), YourCamera::On);
    client.set_camera_effect(CameraEffect::None);
    assert!(
        !client.camera_previews_first(),
        "you were on camera with it"
    );

    call.act(|s, window, cx| s.press_camera(CameraAction::TurnOff, window, cx));
    call.heard.catch_up();
    client.set_camera_effect(CameraEffect::default());
    call.act(|s, window, cx| s.press_camera(CameraAction::TurnOn, window, cx));
    assert!(call.dialog().is_some());
}

#[gpui::test]
fn settings_open_no_camera_until_its_window_is_asked_for_and_closing_that_leads_back(
    cx: &mut TestAppContext,
) {
    let mut call = in_call_with(cx, 1, YourCamera::Off);
    call.open_video_settings();
    assert_eq!(call.camera.opened(), 0, "the page alone opens nothing");
    call.open_from_settings();
    assert!(call.dialog().is_some(), "the same window as in the call");
    assert!(call.camera_is(true));
    call.cx.dispatch_action(CloseTopmost);
    assert!(call.dialog().is_none());
    assert!(call.camera_is(false));
    let back = call.shell.read_with(call.cx, |s, _| s.settings_panel());
    assert!(back.is_some(), "where you were");
}

/// With your camera on, its window shows what the call gets, and opens no second camera.
#[gpui::test]
fn in_a_call_with_your_camera_its_window_shows_what_others_see(cx: &mut TestAppContext) {
    let mut call = in_call_with(cx, 1, YourCamera::On);
    let client = call.shell.read_with(call.cx, |s, _| s.client.clone());
    let me = client.user_id();
    call.act(|s, window, cx| s.open_camera_dialog(window, cx));
    let shell = call.shell.clone();
    assert!(run_jobs_until(&call.rt, call.cx, |cx| {
        client.pretend_camera_frame(me, frame((32, 18)));
        shell.update(cx, |s, cx| s.camera_frame_came(me, cx));
        crate::a11y_tree::tree(cx).has("Image", "Your camera preview")
    }));
    let tree = crate::a11y_tree::tree(call.cx);
    let on = "Your camera is on. People in the call see you.";
    assert!(tree.has("Status", on));
    assert!(!tree.has("Button", "Turn on camera"));
    assert_eq!(call.camera.opened(), 0);

    call.cx.dispatch_action(CloseTopmost);
    assert_eq!(client.camera(), YourCamera::On, "the call has it");
}

impl InCall<'_> {
    /// Your camera in the call is `camera` now.
    fn yours_is(&mut self, camera: YourCamera) {
        let client = self.shell.read_with(self.cx, |s, _| s.client.clone());
        let room = client.voice_here().expect("in a call");
        client.pretend_in_call(room, Vec::new(), camera);
        self.act(|_, _, cx| cx.notify());
        self.cx.run_until_parked();
    }

    /// Whether the window shows a picture the call gets of you, and doesn't say it's off.
    fn shows_you_in_the_call(&mut self) -> bool {
        let client = self.shell.read_with(self.cx, |s, _| s.client.clone());
        let me = client.user_id();
        client.pretend_camera_frame(me, frame((32, 18)));
        self.act(|s, _, cx| s.camera_frame_came(me, cx));
        self.cx.run_until_parked();
        let tree = crate::a11y_tree::tree(self.cx);
        tree.has("Image", "Your camera preview") && !tree.has("Button", "Start preview")
    }
}

#[gpui::test]
fn your_camera_off_and_on_again_in_the_call_is_shown_again(cx: &mut TestAppContext) {
    let mut call = in_call_with(cx, 1, YourCamera::On);
    call.act(|s, window, cx| s.open_camera_dialog(window, cx));
    call.settle();
    assert!(call.shows_you_in_the_call());
    call.yours_is(YourCamera::Off);
    let tree = crate::a11y_tree::tree(call.cx);
    assert!(tree.has("Button", "Start preview"));
    assert!(!tree.has("Image", "Your camera preview"));
    call.yours_is(YourCamera::On);
    assert!(call.shows_you_in_the_call());
}

#[gpui::test]
fn your_camera_turned_on_after_a_lock_ended_the_preview_is_shown(cx: &mut TestAppContext) {
    let mut call = in_call_with(cx, 1, YourCamera::Off);
    call.act(|s, window, cx| s.open_camera_dialog(window, cx));
    assert!(call.camera_is(true));
    call.cx.update(|_, cx| cx.set_global(PutAway::ScreenLocked));
    assert!(call.camera_is(false));
    call.settle();
    call.yours_is(YourCamera::On);
    assert!(call.shows_you_in_the_call());
}

/// Out of sight, nobody would think of it being on.
#[gpui::test]
fn a_dialog_over_the_preview_ends_it(cx: &mut TestAppContext) {
    let mut call = in_call_with(cx, 1, YourCamera::Off);
    call.act(|s, window, cx| s.open_camera_dialog(window, cx));
    assert!(call.camera_is(true));
    call.act(|s, window, cx| s.open_from_modal(window, cx, Shell::open_whats_new));
    assert!(call.dialog().is_none(), "under the other");
    assert!(call.camera_is(false));
    call.cx.update(|_, cx| cx.set_global(PutAway::ScreenLocked));
    call.settle();
    call.cx.dispatch_action(CloseTopmost);
    assert!(call.dialog().is_some(), "back, with the camera off");
    call.settle();
    assert!(crate::a11y_tree::tree(call.cx).has("Button", "Start preview"));
    assert!(!call.camera.is_open());
    assert_eq!(call.camera.opened(), 1);
}

/// The preview's promise: nobody else sees you before you've seen what they will.
#[gpui::test]
fn the_camera_turns_on_only_once_you_see_what_others_would(cx: &mut TestAppContext) {
    let mut call = in_call_with(cx, 1, YourCamera::Off);
    let client = call.shell.read_with(call.cx, |s, _| s.client.clone());
    call.act(|s, window, cx| s.press_camera(CameraAction::TurnOn, window, cx));
    assert!(call.camera_is(true));
    call.turn_on();
    assert!(call.dialog().is_some(), "no picture came yet");
    assert!(client.camera_previews_first());

    // Without the effect you'd be seen with now, you haven't seen it either.
    assert!(call.can_turn_on(true));
    client.set_camera_effect(CameraEffect::None);
    assert!(call.can_turn_on(false));
    call.turn_on();
    assert!(call.dialog().is_some(), "that picture was blurred");
    assert!(client.camera_previews_first());

    assert!(call.can_turn_on(true));
    call.turn_on();
    assert!(call.dialog().is_none());
    assert!(!client.camera_previews_first());
}

#[gpui::test]
fn a_preview_opened_in_a_call_closes_when_that_ends(cx: &mut TestAppContext) {
    let mut call = in_call_with(cx, 1, YourCamera::Off);
    let client = call.shell.read_with(call.cx, |s, _| s.client.clone());
    call.act(|s, window, cx| s.open_camera_dialog(window, cx));
    assert!(call.camera_is(true));
    client.pretend_left_call();
    call.act(|s, _, cx| s.camera_dialog_follows_call(cx));
    call.cx.run_until_parked();
    assert!(call.dialog().is_none());
    assert!(call.camera_is(false));

    // One opened without a call has none to go with.
    call.act(|s, window, cx| s.open_camera_dialog(window, cx));
    assert!(call.camera_is(true));
    call.act(|s, _, cx| s.camera_dialog_follows_call(cx));
    call.cx.run_until_parked();
    assert!(call.dialog().is_some());
}

/// How your camera was asked for, and how far that got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// With the button; the call hasn't got round to it.
    ByButton,
    /// With the button, and it's on.
    On,
    /// With Turn on camera, while the preview's own camera isn't closed.
    FromPreview,
    /// For the preview alone.
    ForPreview,
    /// For the preview alone, from Settings.
    InSettings,
}

/// What puts it off again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Off {
    /// The button; Escape for a preview.
    You,
    Away(PutAway),
    Left,
    JoinedAnother,
    SignedOut,
}

impl InCall<'_> {
    fn ask(&mut self, asked: Asked) {
        let client = self.shell.read_with(self.cx, |s, _| s.client.clone());
        match asked {
            Asked::ByButton | Asked::On => {
                client.pretend_previewed();
                self.act(|s, window, cx| s.press_camera(CameraAction::TurnOn, window, cx));
                if asked == Asked::On {
                    assert!(self.heard.catch_up());
                }
            }
            Asked::FromPreview => {
                *self.camera.slow.lock().unwrap() = Some(Vec::new());
                self.act(|s, window, cx| s.open_camera_dialog(window, cx));
                assert!(self.can_turn_on(true));
                self.turn_on();
            }
            Asked::ForPreview => {
                self.act(|s, window, cx| s.open_camera_dialog(window, cx));
                assert!(self.camera_is(true));
            }
            Asked::InSettings => {
                self.open_video_settings();
                self.open_from_settings();
                assert!(self.camera_is(true));
            }
        }
    }

    fn open_video_settings(&mut self) {
        self.cx.dispatch_action(OpenSettings);
        self.in_settings(|s, cx| s.select_tab(SettingsTab::Video, cx));
    }

    fn open_from_settings(&mut self) {
        self.in_settings(|s, cx| s.open_your_camera(cx));
    }

    fn in_settings(&mut self, act: fn(&mut SettingsPanel, &mut Context<SettingsPanel>)) {
        let settings = self.shell.read_with(self.cx, |s, _| s.settings_panel());
        let settings = settings.expect("open");
        self.cx.update(|_, cx| settings.update(cx, act));
        self.cx.run_until_parked();
    }

    fn put(&mut self, off: Off, asked: Asked) {
        let previewing = matches!(asked, Asked::ForPreview | Asked::InSettings);
        match off {
            Off::You if previewing => self.cx.dispatch_action(CloseTopmost),
            Off::You => self.act(|s, window, cx| s.press_camera(CameraAction::TurnOff, window, cx)),
            Off::Away(away) => self.cx.update(|_, cx| cx.set_global(away)),
            Off::Left => self.act(|s, _, cx| s.leave_call(cx)),
            Off::JoinedAnother => {
                let client = self.shell.read_with(self.cx, |s, _| s.client.clone());
                let seat = VoiceStateDto {
                    user_id: client.user_id(),
                    channel_id: ChannelId::new(),
                    self_mute: false,
                    self_deaf: false,
                    sharing: None,
                    camera: false,
                    muted_by_staff: false,
                    terminal: None,
                    aside: None,
                    second_share: None,
                    asking: None,
                };
                client.pretend_in_call(seat.channel_id, vec![seat], client.camera());
                self.act(|s, _, cx| s.camera_dialog_follows_call(cx));
            }
            Off::SignedOut => self.act(|s, _, cx| s.end_session(None, cx)),
        }
    }

    /// Everything still under way gets where it's going.
    fn settle(&mut self) {
        let mut rounds = 0;
        run_jobs_until(&self.rt, self.cx, |_| {
            rounds += 1;
            rounds > 10
        });
    }
}

/// Off means off, however the camera was asked for, wherever that got to and whatever puts
/// it off.
#[gpui::test]
fn off_means_off_however_the_camera_was_asked_for(cx: &mut TestAppContext) {
    use Asked::*;
    let every = [
        Off::You,
        Off::Away(PutAway::WindowClosed),
        Off::Away(PutAway::ScreenLocked),
        Off::Away(PutAway::Asleep),
        Off::Away(PutAway::SwitchedUser),
        Off::Left,
        Off::JoinedAnother,
        Off::SignedOut,
    ];
    for asked in [ByButton, On, FromPreview, ForPreview, InSettings] {
        for off in every {
            if asked == InSettings && matches!(off, Off::Left | Off::JoinedAnother) {
                // Opened for no call, so it goes with none.
                continue;
            }
            let mut call = in_call_with(cx, 1, YourCamera::Off);
            call.ask(asked);
            call.put(off, asked);
            call.settle();
            // Only now does the preview's camera close, and the call get round to it all.
            call.camera.slow.lock().unwrap().take();
            call.settle();
            assert!(!call.heard.catch_up(), "{asked:?}, then {off:?}");
            assert!(!call.camera.is_open(), "{asked:?}, then {off:?}");
        }
    }
}

#[gpui::test]
fn turning_the_camera_on_doesnt_wait_for_the_previews_to_close(cx: &mut TestAppContext) {
    let mut call = in_call_with(cx, 1, YourCamera::Off);
    call.ask(Asked::FromPreview);
    assert!(call.heard.catch_up());
}

/// The system's default may be another one when it's opened.
#[gpui::test]
fn turning_the_camera_on_opens_the_very_one_you_saw(cx: &mut TestAppContext) {
    let mut call = in_call_with(cx, 1, YourCamera::Off);
    call.ask(Asked::FromPreview);
    call.heard.catch_up();
    let camera = call.heard.camera().and_then(|setup| setup.camera.clone());
    assert_eq!(camera, Some(system_default()));
}

/// Before the app has even heard that the camera is on its way.
#[gpui::test]
fn a_camera_taken_back_by_a_lock_is_said_to_be_off_for_that(cx: &mut TestAppContext) {
    let mut call = in_call_with(cx, 1, YourCamera::Off);
    let client = call.shell.read_with(call.cx, |s, _| s.client.clone());
    client.pretend_previewed();
    call.act(|s, window, cx| {
        s.press_camera(CameraAction::TurnOn, window, cx);
        s.camera_put_away(PutAway::ScreenLocked, cx);
    });
    assert!(!call.heard.catch_up());
    call.settle();
    let note = call.shell.read_with(call.cx, |s, _| s.ended_unseen.note());
    assert!(note.is_some_and(|n| n.contains("lock")));
}

/// Your last picture goes with it, however long the server takes to answer.
#[gpui::test]
fn the_cameras_dialog_closes_as_you_sign_out(cx: &mut TestAppContext) {
    let mut call = in_call_with(cx, 1, YourCamera::Off);
    call.ask(Asked::ForPreview);
    assert!(call.can_turn_on(true), "you see yourself");
    call.act(|s, _, cx| s.end_session(None, cx));
    assert!(call.dialog().is_none(), "before the server answers");
}

/// With whatever its page has open: the microphone, for its meter.
#[gpui::test]
fn settings_closes_as_you_sign_out(cx: &mut TestAppContext) {
    let mut call = in_call_with(cx, 1, YourCamera::Off);
    call.open_video_settings();
    let open = |call: &mut InCall| {
        call.shell
            .read_with(call.cx, |s, _| s.settings_panel())
            .is_some()
    };
    assert!(open(&mut call));
    call.act(|s, _, cx| {
        s.end_session(None, cx);
        assert!(s.settings_panel().is_none(), "before the server answers");
    });
}

#[gpui::test]
fn the_dialogs_buttons_stay_in_a_low_window(cx: &mut TestAppContext) {
    let mut call = in_call_with(cx, 1, YourCamera::Off);
    call.act(|s, window, cx| s.press_camera(CameraAction::TurnOn, window, cx));
    for (width, height) in [(1000.0, 832.0), (1000.0, 560.0), (560.0, 400.0)] {
        call.cx.simulate_resize(size(px(width), px(height)));
        call.cx.run_until_parked();
        let buttons = call.cx.debug_bounds("camera-dialog-buttons").expect("open");
        assert!(buttons.bottom() < px(height), "in a window {height} high");
    }
}

/// The call's tiles cut a camera's edges off to fill theirs. Enlarged, all of it shows.
#[gpui::test]
fn an_enlarged_camera_shows_all_of_the_picture(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 2);
    let other = call.cameras[1];
    call.picture(other, frame((320, 180)));
    call.cx.run_until_parked();
    let fit = |call: &mut InCall<'_>| {
        let shell = call.shell.clone();
        call.cx
            .update(|_, cx| shell.read(cx).camera_videos.fit(other, cx))
    };
    assert_eq!(fit(&mut call), Some(Fit::Filled), "in its tile");

    call.act(|s, _, cx| s.enlarge_camera(Some(other), cx));
    call.cx.run_until_parked();
    assert_eq!(fit(&mut call), Some(Fit::Whole), "enlarged");

    call.act(|s, _, cx| s.enlarge_camera(None, cx));
    call.cx.run_until_parked();
    assert_eq!(fit(&mut call), Some(Fit::Filled), "back in its tile");
}
