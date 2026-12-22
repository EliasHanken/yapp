//! Cameras in your call, drawn (camera slice 6): the stage's camera button, a person's
//! tile with their camera in place of their face, a camera enlarged to fill the main
//! area, the camera mark on the voice bar, and why your camera stopped. The decisions
//! are `camera.rs`'s; the frames become pictures as shares' do (`share_video.rs`).

use std::collections::HashSet;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement as _, MouseButton,
    ObjectFit, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::call::{CallState, CameraView, YourCamera};
use yapp_domain::UserId;
use yapp_protocol::http::{UserDto, VoiceStateDto};

use crate::camera::{
    CAMERA_TILE_HEIGHT, CAMERA_TILE_WIDTH, CameraAction, camera_button, camera_name, camera_shown,
    camera_view, draws_camera, put_away_note, start_error,
};
use crate::icons::{Icon, icon};
use crate::lifecycle::PutAway;
use crate::share_video::mirrored;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::icon_button::{IconButton, icon_button};
use crate::voice::mute_mark;
use crate::watching::{Drawn, picture, your_preview};

/// A face on a camera tile while its first picture is on its way.
const WAITING_FACE: f32 = 56.0;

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
    fn call_in_view(&self) -> bool {
        let here = self.client.voice_here();
        here.is_some() && self.channel == here && !self.page_open()
    }

    /// Whether the stage of your call is on screen: in view, not folded away, and
    /// nothing enlarged over it.
    fn call_stage_in_view(&self) -> bool {
        self.call_in_view()
            && self.stage_folded != self.channel
            && self.enlarged_camera.is_none()
            && self.enlarged_share_here().is_none()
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
        self.enlarged_camera = user;
        if user.is_some() {
            self.enlarged_share = None;
        }
        cx.notify();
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
        let stage = self.call_stage_in_view();
        let others = enlarged
            .filter(|user| *user != me)
            .map(|user| (user, area.0, area.1));
        self.client.show_cameras(camera_view(stage, others, scale));
        let yours = match enlarged {
            Some(user) if user == me => Some(Drawn::Enlarged(area.0, area.1)),
            Some(_) => None,
            None => (stage && self.your_camera_on()).then_some(Drawn::Tile),
        };
        self.client
            .show_your_camera(your_preview(yours, false, scale));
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
        for image in self.camera_videos.keep_only(&drawn) {
            cx.drop_image(image, None);
        }
        for user in drawn {
            self.take_camera_frame(user, cx);
        }
    }

    /// Take the waiting picture of `user`'s camera if it's on screen; your own is
    /// mirrored. Returns whether there was one.
    fn take_camera_frame(&mut self, user: UserId, cx: &mut Context<Self>) -> bool {
        let enlarged = self.call_in_view() && self.enlarged_camera == Some(user);
        let on_screen = enlarged || self.call_stage_in_view();
        let Some(frame) = on_screen.then(|| self.client.camera_frame(user)).flatten() else {
            return false;
        };
        let frame = match user == self.client.user_id() {
            true => mirrored(frame),
            false => frame,
        };
        if let Some(replaced) = self.camera_videos.put(user, frame) {
            cx.drop_image(replaced, None);
        }
        true
    }

    /// The camera button was pressed.
    fn press_camera(&mut self, action: CameraAction, cx: &mut Context<Self>) {
        match action {
            CameraAction::TurnOn => self.start_camera(cx),
            CameraAction::TurnOff => self.stop_camera(cx),
        }
    }

    /// Turn your camera on, with your effect. How it goes arrives as
    /// [`yapp_client_core::ClientEvent::CameraChanged`]; only a refusal before it began is
    /// said here.
    fn start_camera(&mut self, cx: &mut Context<Self>) {
        self.your_camera.note = None;
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.start_camera().await });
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
    fn stop_camera(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        // Detached: it's done once the camera is closed, and says so with CameraChanged.
        drop(self.rt.spawn(async move { client.stop_camera().await }));
        cx.notify();
    }

    /// The app went `away` from your sight: turn your camera off, and say so when you're
    /// back.
    pub(crate) fn camera_put_away(&mut self, away: PutAway, cx: &mut Context<Self>) {
        if matches!(self.client.camera(), YourCamera::On | YourCamera::Starting) {
            self.stop_camera(cx);
            self.your_camera.note = Some(put_away_note(away).to_owned());
        }
    }

    /// The stage's camera button, where there is one (see [`camera_button`]).
    pub(crate) fn render_camera_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let button = camera_button(
            camera_shown(),
            self.client.camera_available(),
            self.client.call_state() == CallState::Connected,
            &self.client.camera(),
        )?;
        let action = button.action;
        let element = IconButton::new("stage-camera", button.icon, button.label)
            .toggled(button.pressed)
            .build(&self.theme)
            .on_click(cx.listener(move |this, _, _, cx| this.press_camera(action, cx)));
        Some(element.into_any_element())
    }

    /// On the voice bar while your camera is on or starting, wherever you are in the
    /// app: a camera mark that turns it off.
    pub(crate) fn render_voice_bar_camera(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !matches!(self.client.camera(), YourCamera::On | YourCamera::Starting) {
            return None;
        }
        let element = IconButton::new("voice-bar-camera", Icon::Camera, "Turn off camera")
            .build(&self.theme)
            .on_click(cx.listener(|this, _, _, cx| this.stop_camera(cx)));
        Some(element.into_any_element())
    }

    /// Why your camera stopped or couldn't start, at the top of the main area until you
    /// close it.
    pub(crate) fn render_camera_note(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let note = self.your_camera.note.clone()?;
        Some(self.render_note_bar("camera-note", note, cx, |this| this.your_camera.note = None))
    }

    /// `person`'s tile while their camera is drawn: the video in place of their face,
    /// filling the tile; the speaking ring around it; their name and mute mark over a
    /// corner. Pressing it enlarges it; a right-click opens their menu.
    pub(crate) fn render_camera_tile(
        &mut self,
        person: UserDto,
        state: &VoiceStateDto,
        level: Option<f32>,
        label: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let user = person.id;
        let ring = match level.is_some() {
            true => self.voice_ring(user),
            false => c.line,
        };
        let video = match self.camera_videos.get(user) {
            // All of yours, edges included: you see what the others can.
            Some(shown) if user == self.client.user_id() => picture(shown, ObjectFit::Contain),
            Some(shown) => picture(shown, ObjectFit::Cover),
            None => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(self.render_avatar(&person, WAITING_FACE, cx))
                .into_any_element(),
        };
        let mark = mute_mark(state);
        let menu_for = person.clone();
        div()
            .id(SharedString::from(format!("camera-{user}")))
            .role(Role::Button)
            .aria_label(SharedString::from(format!("{label}, enlarge")))
            .map(reachable)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, press, window, cx| {
                    cx.stop_propagation();
                    this.open_person_menu(menu_for.clone(), press, window, cx)
                }),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.enlarge_camera(Some(user), cx)))
            .relative()
            .w(px(CAMERA_TILE_WIDTH))
            .h(px(CAMERA_TILE_HEIGHT))
            .flex_none()
            .overflow_hidden()
            .rounded(px(t.radius.md))
            .bg(c.rail)
            .border_2()
            .border_color(ring)
            .focus_visible(|s| s.border_color(c.focus_ring))
            .cursor_pointer()
            .child(video)
            .child(
                div()
                    .absolute()
                    .left(Theme::space(1))
                    .bottom(Theme::space(1))
                    .max_w(px(CAMERA_TILE_WIDTH - 16.0))
                    .flex()
                    .items_center()
                    .gap(Theme::space(1))
                    .px(Theme::space(2))
                    .py(px(2.0))
                    .rounded(px(t.radius.sm))
                    .bg(c.bg.opacity(0.85))
                    .text_size(px(t.size.caption))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c.text)
                    .children(mark.map(|m| icon(m, 12.0, c.muted)))
                    .child(div().min_w_0().truncate().child(person.display_name)),
            )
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
        let video = match self.camera_videos.get(user) {
            Some(shown) => picture(shown, ObjectFit::Contain),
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
        // The size it arrives at, so a blurry picture can be told from a small one. Not
        // for your own: it is drawn at the size shown here.
        let size = (self.camera_videos.get(user))
            .filter(|_| !yours)
            .map(|shown| {
                div()
                    .flex_none()
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .child(format!("{} × {}", shown.width, shown.height))
            });
        div()
            .id("enlarged-camera")
            .role(Role::Region)
            .aria_label(SharedString::from(title.clone()))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(c.sidebar)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .px(Theme::space(4))
                    .py(Theme::space(2))
                    .border_b_1()
                    .border_color(c.line)
                    .child(icon(Icon::Camera, 16.0, c.muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(t.size.small))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .children(size)
                    .child(
                        icon_button("camera-shrink", Icon::Shrink, "Back to the call (Esc)", &t)
                            .on_click(cx.listener(|this, _, _, cx| this.enlarge_camera(None, cx))),
                    ),
            )
            .child(
                div().flex_1().min_h_0().p(Theme::space(3)).child(
                    div()
                        .size_full()
                        .rounded(px(t.radius.md))
                        .overflow_hidden()
                        .bg(c.rail)
                        .child(video),
                ),
            )
            .into_any_element()
    }
}
