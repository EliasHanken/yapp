//! Cameras in your call, drawn (camera slice 6): the stage's camera button, a person's
//! tile with their camera in place of their face, a camera enlarged to fill the main
//! area, the voice bar's camera button, and why your camera stopped. The decisions
//! are `camera.rs`'s; the frames become pictures as shares' do (`share_video.rs`).

use std::collections::HashSet;

use gpui::{
    AnyElement, AppContext as _, Context, Div, InteractiveElement as _, IntoElement as _,
    MouseButton, ParentElement as _, Role, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::call::{CameraError, CameraView, TileSizes, YourCamera};
use yapp_domain::{ChannelUse, UserId};
use yapp_protocol::http::UserDto;

use crate::call_button::{self, Tip};
use crate::camera::{
    CameraAction, camera_button, camera_name, camera_shown, camera_view, draws_camera,
    previews_first, start_error,
};
use crate::camera_dialog::{CameraDialog, CameraDialogEvent};
use crate::camera_pane::{PANE_HEIGHT, PANE_WIDTH};
use crate::ended_unseen::Shown;
use crate::lifecycle::PutAway;
use crate::live_call::rounded_off;
use crate::person_menu::MenuPlace;
use crate::share_video::Fit;
use crate::shell::{Modal, ModalKind, Shell};
use crate::stage::{TileAction, TileId, TileSize, under_the_bar};
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::menu::ShowMenu;
use crate::watch_and_talk::over_picture::{LARGE, OnLarge};
use crate::watching::{Drawn, your_camera_preview};

#[cfg(test)]
pub(crate) mod shell_tests;

/// A face on a camera tile while its first picture is on its way.
const WAITING_FACE: f32 = 56.0;
/// How wide the line around a tile is, where the speaking ring shows.
const RIM: f32 = 2.0;

impl Shell {
    /// Whether your camera is on on this device: your tile then draws what you send.
    fn your_camera_on(&self) -> bool {
        self.client.camera() == YourCamera::On
    }

    /// Whose cameras the tiles of your call on this device draw now.
    pub(crate) fn drawn_cameras(&self) -> HashSet<UserId> {
        let Some(here) = self.client.voice_here() else {
            return HashSet::new();
        };
        let me = self.client.user_id();
        let yours_on = self.your_camera_on();
        let received = self.client.received_cameras();
        self.client
            .voice_in(here)
            .iter()
            .filter(|seat| draws_camera(seat, me, yours_on, &received))
            .map(|seat| seat.user_id)
            .collect()
    }

    /// Whether the main area shows your call: its channel is open, with no page (friends,
    /// message requests) over it.
    pub(crate) fn call_in_view(&self) -> bool {
        let here = self.client.voice_here();
        here.is_some() && self.channel == here && !self.page_open()
    }

    /// Whether the stage of your call is on screen: in view, not folded away, and
    /// nothing enlarged over it.
    pub(crate) fn call_stage_in_view(&self) -> bool {
        self.call_in_view()
            && self.stage_folded != self.channel
            && self.enlarged_camera.is_none()
            && self.enlarged_share_here().is_none()
            && self.opened_terminal_here().is_none()
            && self.large_game_here().is_none()
    }

    /// Whether the tiles of your call are on screen: on its stage, or along what's large.
    pub(crate) fn call_tiles_in_view(&self) -> bool {
        let along = self.stage_look.has_strip() && self.call_in_view() && !self.picture_alone();
        self.call_stage_in_view() || along
    }

    /// The camera filling the main area: one you enlarged in your call, open here,
    /// while its tile still draws it.
    pub(crate) fn enlarged_camera_here(&self) -> Option<UserId> {
        let user = self.enlarged_camera?;
        (self.call_in_view() && self.drawn_cameras().contains(&user)).then_some(user)
    }

    /// Fill the main area with `user`'s camera (`None`: back to the stage). One thing
    /// fills it at a time.
    pub(crate) fn enlarge_camera(&mut self, user: Option<UserId>, cx: &mut Context<Self>) {
        if user.is_some() {
            self.makes_room_in_the_call();
        }
        self.enlarged_camera = user;
        self.large_press = Default::default();
        cx.notify();
    }

    /// `tiles`, of which those along something large may be scrolled out of sight.
    fn those_in_sight(&self, tiles: TileSizes) -> TileSizes {
        match self.stage_look.seen_along() {
            Some(seen) => tiles.seeing(seen.iter().copied()),
            None => tiles,
        }
    }

    /// Tell client-core how big others' cameras are drawn now, so the media server sends
    /// the layer that fits (none while they're off screen), and how big your own is.
    /// Nothing is on screen while the window isn't: behind others, minimised or closed.
    pub(crate) fn follow_cameras(&self, window: &Window) {
        if !window.visibility().is_visible() {
            self.client.show_cameras(CameraView::Hidden);
            self.client.show_your_camera(None);
            return;
        }
        let scale = window.scale_factor();
        let size = window.viewport_size();
        let area = (f32::from(size.width), f32::from(size.height));
        let me = self.client.user_id();
        let enlarged = self.enlarged_camera_here();
        // The size its tiles said, once they've been drawn.
        let tile = (self.stage_look.shown.told()).filter(|_| self.call_tiles_in_view());
        let larger = self.stage_look.shown.larger();
        let others = enlarged
            .filter(|user| *user != me)
            .map(|user| (user, area.0, area.1));
        let view = match camera_view(tile, &larger, others, scale) {
            CameraView::EnlargedBeside(user, size, tiles) => {
                CameraView::EnlargedBeside(user, size, self.those_in_sight(tiles))
            }
            CameraView::Tiles(tiles) => CameraView::Tiles(self.those_in_sight(tiles)),
            view => view,
        };
        self.client.show_cameras(view);
        let yours = your_camera_preview(self.your_camera_drawn(area), scale);
        self.client.show_your_camera(yours);
    }

    /// How big your own camera is drawn in a window of `area`: not at all while your tile
    /// is scrolled out of sight along what's large.
    pub(crate) fn your_camera_drawn(&self, area: (f32, f32)) -> Option<Drawn> {
        let me = self.client.user_id();
        if self.enlarged_camera_here() == Some(me) {
            return Some(Drawn::Enlarged(area.0, area.1));
        }
        if !self.your_camera_on() {
            return None;
        }
        // Its window lies over whatever else shows you.
        if self.modal_is(ModalKind::Camera) {
            return Some(Drawn::Enlarged(PANE_WIDTH, PANE_HEIGHT));
        }
        let seen = self.stage_look.seen_along();
        if seen.is_some_and(|seen| !seen.contains(&me)) {
            return None;
        }
        let shown = &self.stage_look.shown;
        let usual = shown.told().filter(|_| self.call_tiles_in_view())?;
        let (width, height) = shown.of(TileId::Person(me)).unwrap_or(usual);
        Some(Drawn::Tile(width, height))
    }

    /// A new picture of `user`'s camera is waiting. Taken and drawn only while it is on
    /// screen, so the app isn't redrawn for cameras nobody looks at.
    pub(crate) fn camera_frame_came(&mut self, user: UserId, cx: &mut Context<Self>) {
        if self.take_camera_frame(user, cx) {
            cx.notify();
        }
    }

    /// Let go of the pictures of cameras no longer drawn, and take those waiting for
    /// the ones that are.
    pub(crate) fn catch_up_camera_videos(&mut self, cx: &mut Context<Self>) {
        let drawn = self.drawn_cameras();
        if self
            .enlarged_camera
            .is_some_and(|user| !drawn.contains(&user))
        {
            self.enlarged_camera = None;
        }
        let mut kept = drawn.clone();
        kept.extend(self.popped_out_cameras());
        kept.extend(self.cameras_in_corner());
        self.camera_videos.keep_only(&kept, cx);
        for user in drawn {
            self.take_camera_frame(user, cx);
        }
    }

    /// Take the waiting picture of `user`'s camera if it's on screen. Its video draws it;
    /// returns whether the shell must draw too, as it's the camera's first.
    fn take_camera_frame(&mut self, user: UserId, cx: &mut Context<Self>) -> bool {
        let enlarged = self.call_in_view() && self.enlarged_camera == Some(user);
        let on_screen = enlarged || self.call_tiles_in_view();
        let dialog = match user == self.client.user_id() {
            true => self.modal_view::<CameraDialog>(ModalKind::Camera),
            false => None,
        };
        if !on_screen && dialog.is_none() {
            let frame = self.camera_picture_for_corner(user, cx);
            return frame.is_some_and(|frame| self.camera_videos.put(user, frame, cx));
        }
        let Some(frame) = self.client.camera_frame(user) else {
            return false;
        };
        if let Some(dialog) = dialog {
            dialog.update(cx, |dialog, cx| dialog.call_got(frame.clone(), cx));
        }
        on_screen && self.camera_videos.put(user, frame, cx)
    }

    /// The camera button was pressed.
    pub(crate) fn press_camera(
        &mut self,
        action: CameraAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            CameraAction::TurnOn if self.camera_previews_first() => {
                self.open_camera_dialog(window, cx)
            }
            CameraAction::TurnOn => self.camera_asked(self.client.start_camera(), cx),
            CameraAction::TurnOff => self.stop_camera(cx),
            CameraAction::Wait => {}
        }
    }

    /// Do `wanted`, if that's still what the button would do: a list may be a moment old,
    /// and "turn off" must never turn it on.
    pub(crate) fn turn_camera(
        &mut self,
        wanted: CameraAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.camera_action(camera_shown()) == Some(wanted) {
            self.press_camera(wanted, window, cx);
        }
    }

    /// Whether turning it on opens the preview first.
    pub(crate) fn camera_previews_first(&self) -> bool {
        previews_first(&self.client.camera_settings())
    }

    /// Whether this app offers a camera of yours, in a call or not.
    pub(crate) fn camera_offered(&self) -> bool {
        camera_shown() && self.client.has_camera()
    }

    /// "Your camera": the preview, the camera and the effect, and turning it on in your
    /// call. Asked for again, it closes.
    pub(crate) fn open_camera_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_is(ModalKind::Camera) {
            return self.close_modal(window, cx);
        }
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let dialog = cx.new(|cx| CameraDialog::new(rt, client, theme, cx));
        let sub = cx.subscribe_in(
            &dialog,
            window,
            |this, dialog, event: &CameraDialogEvent, window, cx| {
                let turn_on = matches!(event, CameraDialogEvent::TurnOn);
                let seen = turn_on.then(|| dialog.read(cx).to_turn_on(cx)).flatten();
                if turn_on && seen.is_none() {
                    // You haven't seen yourself as you'd be seen.
                    return;
                }
                dialog.update(cx, |dialog, cx| dialog.close_preview(cx));
                this.close_modal(window, cx);
                if let Some(seen) = seen {
                    (this.client).change_camera_settings(|settings| settings.previewed = true);
                    this.camera_asked(this.client.start_camera_as_shown(&seen), cx);
                }
            },
        );
        self.open_modal(ModalKind::Camera, dialog, sub, window, cx);
    }

    /// Your call may have ended or changed: a preview opened in it closes with it.
    pub(crate) fn camera_dialog_follows_call(&mut self, cx: &mut Context<Self>) {
        if let Some(dialog) = self.modal_view::<CameraDialog>(ModalKind::Camera) {
            dialog.update(cx, |dialog, cx| dialog.follow_call(cx));
        }
    }

    /// Your camera was asked for just now, with your effect: whatever puts it off next
    /// takes that back. A preview's camera still closing is waited for where cameras are
    /// opened. How it goes arrives as [`yapp_client_core::ClientEvent::CameraChanged`]; only
    /// a refusal before it began, in `answer`, is said here.
    fn camera_asked(
        &mut self,
        answer: impl Future<Output = Result<(), CameraError>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.your_camera.note = None;
        let job = self.rt.spawn(answer);
        cx.spawn(async move |this, cx| {
            let refused = match job.await {
                Ok(Err(e)) => start_error(&e),
                Ok(Ok(())) | Err(_) => None,
            };
            let _ = this.update(cx, |this, cx| {
                if refused.is_some() {
                    this.your_camera.note = refused;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Turn your camera off, or call off one that is starting.
    pub(crate) fn stop_camera(&mut self, cx: &mut Context<Self>) {
        // Detached: it's done once the camera is closed, and says so with CameraChanged.
        drop(self.rt.spawn(self.client.stop_camera()));
        cx.notify();
    }

    /// Your camera got further, or stopped.
    pub(crate) fn your_camera_changed(&mut self) {
        let now = self.client.camera();
        self.your_camera.changed(now, &mut self.ended_unseen);
    }

    /// Let go of a preview's camera, under another dialog too. Its dialog stays.
    pub(crate) fn end_camera_previews(&self, cx: &mut Context<Self>) {
        for dialog in self.open_dialogs().filter_map(Modal::shows::<CameraDialog>) {
            dialog.update(cx, |dialog, cx| dialog.close_preview(cx));
        }
    }

    /// The app went `away` from your sight: turn your camera off, and say so when you're
    /// back. A preview closes too; it says so itself.
    pub(crate) fn camera_put_away(&mut self, away: PutAway, cx: &mut Context<Self>) {
        self.end_camera_previews(cx);
        if matches!(self.client.camera(), YourCamera::On | YourCamera::Starting) {
            // The news of it may not have been here yet.
            self.your_camera_changed();
            self.ended_unseen.ending(Shown::Camera, away);
        }
        // Whatever shows: this also takes back what is on its way.
        self.stop_camera(cx);
    }

    /// What pressing the camera button does now, where there is one (see
    /// [`camera_button`]): `shown` is whether this app offers a camera at all.
    pub(crate) fn camera_action(&self, shown: bool) -> Option<CameraAction> {
        camera_button(
            shown,
            self.client.camera_available()
                && self.client.voice_here().is_some()
                && self.client.may_here(ChannelUse::Camera),
            self.call_is_connected(),
            &self.client.camera(),
        )
    }

    /// The camera button for `id`'s place, where there is one.
    pub(crate) fn camera_button_in(
        &self,
        id: &'static str,
        tip: Tip,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let action = self.camera_action(camera_shown())?;
        let button = call_button::camera(&self.client.camera(), self.call_is_connected())
            .tip(tip)
            .build(id, Some(crate::keys::CAMERA.shown()), &self.theme);
        Some(button.on_click(
            cx.listener(move |this, _, window, cx| this.press_camera(action, window, cx)),
        ))
    }

    /// Why your camera stopped or couldn't start, at the top of the main area until you
    /// close it.
    pub(crate) fn render_camera_note(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let note = self.your_camera.note.clone()?;
        Some(self.render_note_bar("camera-note", note, cx, |this| this.your_camera.note = None))
    }

    /// Why others see only your effect and not you, at the top of the main area until it
    /// works again or you close it.
    pub(crate) fn render_camera_effect_note(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let note = self.your_camera.effect_note?.to_owned();
        Some(
            self.render_note_bar("camera-effect-note", note, cx, |this| {
                this.your_camera.effect_note = None
            }),
        )
    }

    /// `person`'s tile while their camera is drawn: the video in place of their face,
    /// filling the tile; the speaking ring around it; its label (`on_it`) over a corner. Pressing it enlarges it; a right-click opens their menu.
    pub(crate) fn render_camera_tile(
        &mut self,
        person: UserDto,
        level: Option<f32>,
        label: String,
        on_it: Option<Div>,
        size: TileSize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let (width, height) = (size.width, size.height);
        let user = person.id;
        let ring = match level.is_some() {
            true => self.voice_ring(user),
            false => c.line,
        };
        // All of yours, edges included: you see what the others can.
        let fit = match user == self.client.user_id() {
            true => Fit::Whole,
            false => Fit::Filled,
        };
        let sound = self.render_sound_on_tile(user, size, cx);
        let video = match self.camera_videos.draw(user, fit, cx) {
            Some(video) => video.into_any_element(),
            None => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .when(size.roomy() && !sound.is_empty(), |d| {
                    d.pt(px(crate::listen_together::strip_room(size)))
                })
                .child(self.render_avatar(&person, WAITING_FACE.min(height * 0.5), cx))
                .into_any_element(),
        };
        let over = self.over_picture(TileId::Person(user), fit, cx);
        let [menu_for, for_keys] = [person.clone(), person.clone()];
        let tile = div()
            .id(SharedString::from(format!("camera-{user}")))
            .map(|tile| (self.stage_look).with_keys(tile, TileId::Person(user)))
            .role(Role::Button)
            .aria_label(SharedString::from(format!("{label}, enlarge")))
            .map(reachable)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, press, window, cx| {
                    cx.stop_propagation();
                    let place = MenuPlace::Stage(menu_for.id);
                    this.person_right_clicked(menu_for.clone(), place, press, window, cx)
                }),
            )
            .on_click(cx.listener(move |this, click, _, cx| {
                if !this.made_large_already(click) {
                    this.enlarge_camera(Some(user), cx);
                }
            }))
            .relative()
            .debug_selector(move || format!("tile-{user}"))
            .w(px(width))
            .h(px(height))
            .overflow_hidden()
            .rounded(px(t.radius.md))
            .bg(c.rail)
            .border(px(RIM))
            .border_color(ring)
            .focus_visible(|s| s.border_color(c.focus_ring))
            .cursor_pointer()
            .child(video)
            .children(rounded_off(t.radius.md - RIM, c.bg, &t))
            .child(over)
            .children(on_it)
            .children(sound);
        self.face_with_menu_key(tile, &for_keys, MenuPlace::Stage(user), cx)
            .into_any_element()
    }

    /// A camera filling the main area: its video, whose it is, and Shrink (or Escape).
    pub(crate) fn render_enlarged_camera(
        &mut self,
        user: UserId,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let yours = user == self.client.user_id();
        let name = crate::calls::person_name(self.client.known_user(user).as_ref());
        let title = camera_name(&name, yours);
        let video = match self.camera_videos.draw(user, Fit::Whole, cx) {
            Some(video) => video.into_any_element(),
            None => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .child(format!("Connecting to {title}…"))
                .into_any_element(),
        };
        let alone = self.picture_alone();
        let on_it = (!alone).then(|| {
            let id = TileId::Person(user);
            self.render_on_large(OnLarge {
                name: title.clone(),
                // Not of your own: it is drawn at the size shown here.
                size: (self.camera_videos.size(user, cx)).filter(|_| !yours),
                watched_by: None,
                buttons: vec![
                    self.render_large_button("only-picture", id, TileAction::OnlyThis, cx),
                    self.render_large_button("camera-shrink", id, TileAction::Back, cx),
                ],
                ends: Vec::new(),
            })
        });
        let place = MenuPlace::Stage(user);
        let menu = self.render_person_menu(place, cx);
        div()
            .id("enlarged-camera")
            .debug_selector(|| "enlarged-camera".into())
            .relative()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, press, window, cx| {
                    cx.stop_propagation();
                    let person = this.person_in_call(user);
                    this.person_right_clicked(person, place, press, window, cx)
                }),
            )
            .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
                this.person_keyed(this.person_in_call(user), place, window, cx)
            }))
            .children(menu.map(under_the_bar))
            .role(Role::Region)
            .aria_label(SharedString::from(title.clone()))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(c.bg)
            .child(
                div()
                    .id("large-picture")
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::large_pressed))
                    .debug_selector(|| "large-picture".into())
                    .flex_1()
                    .min_h_0()
                    .when(!alone, |d| d.p(Theme::space(3)))
                    .child(
                        div()
                            .relative()
                            .group(LARGE)
                            .size_full()
                            .when(!alone, |d| d.rounded(px(t.radius.md)))
                            .overflow_hidden()
                            .bg(c.rail)
                            .child(video)
                            .when(!alone, |d| d.children(rounded_off(t.radius.md, c.bg, &t)))
                            .child(self.over_picture(TileId::Person(user), Fit::Whole, cx))
                            .children(on_it.into_iter().flatten()),
                    ),
            )
            .into_any_element()
    }
}
