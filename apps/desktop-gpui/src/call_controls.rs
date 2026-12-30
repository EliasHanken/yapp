//! Your call's controls (#169): the bar under the stage, and what its buttons do. What's
//! in it, and what waits in More, is `call_bar.rs`'s; what each button says is
//! `call_button.rs`'s. The same actions serve the voice bar, the ⌘J palette and the keys,
//! so they all do the same thing.
//!
//! By keyboard the bar is one Tab stop, with the arrows between its buttons. Leave is a stop
//! of its own, so no arrow lands on it by mistake, and so is fold.

use gpui::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Pixels, Role, SharedString, Size, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, actions, container_query, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::call::{CallState, SharePicking, YourCamera};
use yapp_domain::{ChannelId, ChannelUse};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::ShareSlot;

use crate::call_bar::{Button, Has, Layout, Room, Terminal, Waiting, layout};
use crate::call_button::{self, CallButton, MicrophonePress, Unheard, press_microphone};
use crate::call_menu::{CallMenu, MenuFrom};
use crate::camera::{CameraAction, camera_shown};
use crate::icons::{Icon, icon};
use crate::only_sound;
use crate::share::{ShareAction, on_the_button, share_action};
use crate::shell::{ModalKind, Shell};
use crate::stage::{StageMode, join_label};
use crate::theme::Theme;
use crate::ui::button::primary_button;
use crate::ui::focus::{reachable, ring_around};
use crate::ui::icon_button::IconButton;
use crate::ui::look::Look;
use crate::ui::toolbar::Toolbar;
use crate::ui::tooltip::Tooltip;
use crate::voice::{mute_mark, no_microphone};

actions!(
    yapp_call,
    [
        /// ⌘⇧M: mute or unmute your microphone in a call.
        ToggleMicrophone,
        /// ⌘⇧D: deafen or undeafen in a call.
        ToggleDeafen,
        /// ⌘⇧E: your camera on or off in a call.
        ToggleCamera,
        /// ⌘⇧S: share your screen in a call, or stop.
        ToggleShare,
        /// ⌘⇧O: show another screen or window in the share that's on.
        SwitchShare,
        /// ⌘.: stop your camera, screen, terminal and shared sound at once.
        StopEverything
    ]
);

/// As high as the buttons with the frame around them.
const BAR_HEIGHT: f32 = 38.0;
/// The room the narrowest bar takes, in the narrowest window.
const NARROWEST_BAR: f32 = 236.0;

/// Where the call's bar is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BarPlace {
    /// Under the stage, over all its width: the buttons in the middle of it.
    Under,
    /// In a strip, at the end of it, beside the faces.
    Beside,
}

/// What the bar keeps between draws: which of its buttons the keys are on, and its More.
pub(crate) struct CallBar {
    pub(crate) keys: Toolbar<Button>,
    pub(crate) menu: CallMenu,
}

impl CallBar {
    pub fn new(cx: &mut App) -> Self {
        CallBar {
            keys: Toolbar::new(),
            menu: CallMenu::new(cx),
        }
    }
}

impl Shell {
    /// Mute or unmute, if you're in voice; deafened, hear and be heard again.
    pub(crate) fn toggle_microphone(&mut self, cx: &mut Context<Self>) {
        let Some(call) = self.client.my_voice_channel() else {
            return;
        };
        let client = self.client.clone();
        let choice = client.voice_choice();
        let press = press_microphone(choice, self.unheard_because().is_some());
        let says = match press {
            MicrophonePress::Nothing => Some(self.why_still_muted(call)),
            MicrophonePress::Unmute | MicrophonePress::UnmuteAndHear => {
                self.unmuted_for_later().map(Into::into)
            }
            MicrophonePress::Mute | MicrophonePress::HearMuted => None,
        };
        if let Some(says) = says {
            self.show_toast(says, None, cx);
        }
        let job = async move {
            match press {
                MicrophonePress::Mute => client.set_self_mute(true).await,
                MicrophonePress::Unmute => client.set_self_mute(false).await,
                // Both back, whatever your mute was: you can't see it while deafened.
                MicrophonePress::UnmuteAndHear => client.unmute_and_undeafen().await,
                MicrophonePress::HearMuted => client.undeafen_muted().await,
                MicrophonePress::Nothing => Ok(()),
            }
        };
        self.voice_job(job, cx)
    }

    /// Deafen or undeafen, if you're in voice.
    pub(crate) fn toggle_deafen(&mut self, cx: &mut Context<Self>) {
        if self.client.my_voice_channel().is_none() {
            return;
        }
        let client = self.client.clone();
        let deaf = !client.voice_choice().self_deaf;
        self.voice_job(async move { client.set_self_deaf(deaf).await }, cx)
    }

    pub(crate) fn call_is_connected(&self) -> bool {
        self.client.call_state() == CallState::Connected
    }

    /// Your camera on or off, from the keys, as its button does. Nothing without one; while it
    /// can't be used yet, why.
    pub(crate) fn camera_on_or_off(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(action) = self.camera_action(camera_shown()) else {
            return;
        };
        if action == CameraAction::Wait {
            let button = call_button::camera(&self.client.camera(), self.call_is_connected());
            return self.show_toast(button.hint, None, cx);
        }
        let asks = action == CameraAction::TurnOn && self.camera_previews_first();
        if asks && self.busy_with_another(ModalKind::Camera, cx) {
            return;
        }
        self.press_camera(action, window, cx);
    }

    /// Share your screen or stop, from the keys, as its button does.
    pub(crate) fn share_from_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(action) = share_action(&self.client) else {
            return;
        };
        if action == ShareAction::Wait {
            let share = on_the_button(&self.client);
            let button = call_button::screen(&share, self.call_is_connected());
            return self.show_toast(button.hint, None, cx);
        }
        let asks = action == ShareAction::OurPicker;
        if asks && self.busy_with_another(ModalKind::SharePicker, cx) {
            return;
        }
        self.press_share(action, window, cx);
    }

    /// The key for showing something else in your share. With two on, the line asks which.
    pub(crate) fn switch_from_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.shares_to_switch()[..] {
            [] => {
                let shares = ShareSlot::BOTH.map(|slot| self.client.your_share(slot));
                if shares.iter().any(|share| share.target().is_some()) {
                    let why = "Your share can't be switched right now. Try again in a moment.";
                    self.show_toast(why, None, cx);
                }
            }
            [slot] => {
                let ours = !matches!(self.client.share_support().picking, SharePicking::System);
                if ours && self.busy_with_another(ModalKind::SharePicker, cx) {
                    return;
                }
                self.switch_share(slot, window, cx);
            }
            _ if self.has_modal() => {
                self.show_toast("Close what's open first, then try again.", None, cx);
            }
            _ => {
                if self.picture_alone() {
                    // The line is there only with the rest.
                    self.toggle_only_picture(cx);
                }
                self.ask_which_to_switch(window, cx);
            }
        }
    }

    /// Whether another dialog than `wanted` is open, which a key meant for the call must
    /// not take away with what you wrote in it; says so.
    pub(crate) fn busy_with_another(&mut self, wanted: ModalKind, cx: &mut Context<Self>) -> bool {
        let busy = self.has_dialog() && !self.modal_is(wanted);
        if busy {
            self.show_toast("Close what's open first, then try again.", None, cx);
        }
        busy
    }

    /// What people get from you besides your voice: your camera, screen, terminal and a
    /// program's sound, each on or on its way.
    pub(crate) fn sending(&self) -> [bool; 4] {
        let camera = matches!(self.client.camera(), YourCamera::On | YourCamera::Starting);
        let shares = ShareSlot::BOTH.map(|slot| self.client.your_share(slot));
        let screen = shares.iter().any(|share| share.target().is_some());
        let sound = self.shares_only_sound();
        [camera, screen, self.terminal_runs(), sound]
    }

    /// Stop your camera, screen, terminal and shared sound at once. You stay in the call, and heard or
    /// muted as you were.
    pub(crate) fn stop_everything(&mut self, cx: &mut Context<Self>) {
        let [camera, screen, terminal, sound] = self.sending();
        if camera {
            self.stop_camera(cx);
        }
        if screen {
            for slot in ShareSlot::BOTH {
                self.stop_share(slot, cx);
            }
        }
        if terminal {
            self.client.stop_terminal();
        }
        if sound {
            self.stop_only_sound(cx);
        }
        cx.notify();
    }

    /// Leave the call you're in.
    pub(crate) fn leave_call(&mut self, cx: &mut Context<Self>) {
        self.last_call.leaving();
        let client = self.client.clone();
        self.voice_job(async move { client.leave_voice().await }, cx)
    }

    /// What a press on your microphone is told while it can't unmute you in `call`.
    fn why_still_muted(&self, call: ChannelId) -> SharedString {
        let Some(held) = self.client.microphone_held_back() else {
            return self.microphone_button().hint;
        };
        match crate::voice_host::held_back(held) {
            Some((why, how_long)) => format!("{why}. {how_long}").into(),
            None => (self.rules_before_speaking(call))
                .unwrap_or_else(|| "Unmuting won't work for now.".into())
                .into(),
        }
    }

    /// What keeps you unheard in the call on this device besides your own mute and deafen.
    pub(crate) fn unheard_because(&self) -> Option<Unheard> {
        self.client.voice_here()?;
        if let Some(held) = self.client.microphone_held_back() {
            let why = match crate::voice_host::held_back(held) {
                Some((why, how_long)) => format!("{why}. {how_long}"),
                None => "You can't speak here yet.".to_owned(),
            };
            return Some(Unheard {
                why,
                mutes_you: true,
            });
        }
        let why = no_microphone(self.client.call_state(), self.client.microphone_state())?;
        Some(Unheard {
            why: why.to_owned(),
            mutes_you: false,
        })
    }

    /// The mark on someone's tile: deafened or muted. On yours also when nobody hears you for
    /// another reason, as on your microphone's button.
    pub(crate) fn mark_in_call(&self, state: &VoiceStateDto) -> Option<Icon> {
        let yours = state.user_id == self.client.user_id();
        let unheard = || (yours && self.unheard_because().is_some()).then_some(Icon::Muted);
        mute_mark(state).or_else(unheard)
    }

    fn microphone_button(&self) -> CallButton {
        call_button::microphone(self.client.voice_choice(), self.unheard_because().as_ref())
    }

    fn headphones_button(&self) -> CallButton {
        let choice = self.client.voice_choice();
        let heard = !choice.self_mute && self.unheard_because().is_none();
        call_button::headphones(choice.self_deaf, heard)
    }

    /// The mute button, for the call's bar and the voice bar (`place` keeps them apart).
    pub(crate) fn render_microphone(
        &self,
        place: &'static str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.microphone_button()
            .build(
                (place, 0usize),
                Some(crate::keys::MUTE.shown()),
                &self.theme,
            )
            .on_click(cx.listener(|this, _, _, cx| this.toggle_microphone(cx)))
    }

    /// The deafen button, likewise.
    pub(crate) fn render_headphones(
        &self,
        place: &'static str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.headphones_button()
            .build(
                (place, 1usize),
                Some(crate::keys::DEAFEN.shown()),
                &self.theme,
            )
            .on_click(cx.listener(|this, _, _, cx| this.toggle_deafen(cx)))
    }

    /// Share your screen, or stop, where you can.
    pub(crate) fn render_share(
        &self,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let action = share_action(&self.client)?;
        let keys = Some(crate::keys::SHARE.shown());
        let button = call_button::screen(&on_the_button(&self.client), self.call_is_connected())
            .build(id, keys, &self.theme);
        Some(
            button.on_click(
                cx.listener(move |this, _, window, cx| this.press_share(action, window, cx)),
            ),
        )
    }

    /// Under the stage, or `place`d beside faces. In the call: its bar. Not in it: Join (or
    /// Join here, when you're in it on another device), and fold. Nobody there (`empty`): no
    /// fold, since an empty room is always a strip.
    pub(crate) fn render_call_controls(
        &self,
        mode: StageMode,
        place: BarPlace,
        voice_room: bool,
        empty: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(channel) = self.channel else {
            return div().into_any_element();
        };
        let t = self.theme;
        if mode == StageMode::Live {
            // How much is in the bar goes by the room it gets.
            let bar = cx.processor(move |this: &mut Self, room: Size<Pixels>, window, cx| {
                this.render_call_bar(place, room.width, empty, window, cx)
            });
            let row = match place {
                BarPlace::Under => div().w_full(),
                BarPlace::Beside => div().flex_1().min_w(px(NARROWEST_BAR)),
            };
            return row
                .relative()
                .h(px(BAR_HEIGHT))
                .child(container_query(bar).absolute().inset_0())
                .into_any_element();
        }
        let mine = self.client.my_voice_channel();
        let label = join_label(channel, mine, voice_room);
        let may = self.client.may_use(channel, ChannelUse::Join);
        let note = |says: &'static str| {
            div()
                .text_size(px(t.size.small))
                .text_color(t.colors.muted)
                .child(says)
        };
        // In it on another device: say so, so "Join here" makes sense.
        let elsewhere =
            (mine == Some(channel)).then(|| note("You're in this call on another device"));
        let others = (!may).then(|| note(crate::room_row::ONLY_SOME_JOIN));
        div()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .children(elsewhere)
            .children(others)
            .child(primary_button("stage-join", label, may, &t).when(may, |d| {
                d.on_click(cx.listener(move |this, _, _, cx| this.join_voice(channel, cx)))
            }))
            .children((!empty).then(|| self.render_fold(channel, cx)))
            .into_any_element()
    }

    /// Folds the stage to a strip of faces, or shows it again.
    fn render_fold(&self, channel: ChannelId, cx: &mut Context<Self>) -> Stateful<Div> {
        let folded = self.stage_folded == Some(channel);
        let (glyph, label) = match folded {
            true => (Icon::ShowCall, "Show the call"),
            false => (Icon::FoldCall, "Fold the call away"),
        };
        IconButton::new("stage-fold", glyph, label)
            .ring_outside()
            .build(&self.theme)
            .debug_selector(|| "stage-fold".into())
            .on_click(cx.listener(|this, _, _, cx| this.fold_or_show_call(cx)))
    }

    /// Fold the open call away, or show it again.
    pub(crate) fn fold_or_show_call(&mut self, cx: &mut Context<Self>) {
        self.stage_folded = match self.stage_folded == self.channel {
            true => None,
            false => self.channel,
        };
        cx.notify();
    }

    /// The bar of the call you're in, in a row this `wide`: what runs on the left, the
    /// buttons that are always there in the middle, then Leave, and fold at the far right.
    /// The middle stays where it is as something starts and stops.
    fn render_call_bar(
        &mut self,
        place: BarPlace,
        wide: Pixels,
        empty: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let Some(channel) = self.channel else {
            return div().into_any_element();
        };
        let room = Room::of(f32::from(wide));
        let in_call = (self.client.voice_here()).and_then(|call| self.workspace_of(call));
        let has = Has {
            deafened: self.client.voice_choice().self_deaf,
            camera: self.camera_action(camera_shown()).is_some(),
            screen: share_action(&self.client).is_some(),
            terminal: match self.terminal_runs() {
                true => Terminal::Runs,
                false if crate::terminal_start::in_bar(&self.client, cx) => Terminal::AtRest,
                false => Terminal::NotHere,
            },
            several: self.sending().into_iter().filter(|on| *on).count() > 1,
            devices: self.client.has_audio_devices(),
            cameras: self.camera_offered(),
            sounds: self.client.call_sounds().is_some(),
            only_sound: only_sound::offered(&self.client),
            games: crate::games::offered(&self.client, in_call, cx),
            folds: !empty,
            chat: true,
            arranged: self.stage_look.is_arranged(),
        };
        let layout = layout(has, room);
        self.call_bar.menu.fits(&layout.buttons());
        let keys = &mut self.call_bar.keys;
        keys.shows(layout.buttons(), Button::More, window, cx);
        let Gaps {
            parts,
            close,
            frame,
        } = gaps(room);
        let running =
            (layout.running.iter()).map(|b| self.render_bar_button(*b, room, &layout, cx));
        let running: Vec<AnyElement> = running.collect();
        let middle = (layout.middle.iter()).map(|b| self.render_bar_button(*b, room, &layout, cx));
        let middle: Vec<AnyElement> = middle.collect();
        let side = || div().flex().items_center();
        let side = || match place {
            BarPlace::Under => side().flex_1(),
            BarPlace::Beside => side(),
        };
        let row = div()
            .id("call-controls")
            .debug_selector(|| "call-controls".into())
            .role(Role::Toolbar)
            .aria_label("Call controls")
            .size_full()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(parts))
            .child(side().justify_end().gap(px(close)).children(running))
            .child(
                div()
                    .debug_selector(|| "call-dock".into())
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(close))
                    .p(px(frame))
                    .rounded(px(t.radius.md))
                    .border_1()
                    .border_color(c.line)
                    .bg(c.panel)
                    .children(middle),
            )
            .child(
                side()
                    .gap(px(parts))
                    .child(
                        leave_button(room, &t)
                            .on_click(cx.listener(|this, _, _, cx| this.leave_call(cx))),
                    )
                    .child(
                        div()
                            .ml_auto()
                            .flex()
                            .items_center()
                            .gap(px(close))
                            .children(layout.tidy.then(|| {
                                IconButton::new("tidy", Icon::Tidy, "Tidy the tiles")
                                    .ring_outside()
                                    .build(&t)
                                    .debug_selector(|| "tidy".into())
                                    .on_click(cx.listener(|this, _, _, cx| this.tidy_tiles(cx)))
                            }))
                            .children(layout.chat.then(|| self.render_chat_place(cx)))
                            .children(layout.fold.then(|| self.render_fold(channel, cx))),
                    ),
            );
        Toolbar::row(row, |this: &mut Self| &mut this.call_bar.keys, cx).into_any_element()
    }

    fn render_bar_button(
        &self,
        button: Button,
        room: Room,
        layout: &Layout,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let keys = &self.call_bar.keys;
        let drawn = match button {
            Button::Terminal => {
                let words = (room == Room::Words).then_some("Terminal");
                Some(self.render_terminal_button(words, cx))
            }
            Button::Microphone => Some(self.render_microphone("stage-voice", cx)),
            Button::Headphones => Some(self.render_headphones("stage-voice", cx)),
            Button::Camera => self.camera_button_in("stage-camera", cx),
            Button::Screen => self.render_share("stage-share", cx),
            Button::More => return self.render_bar_more(&layout.more, cx),
        };
        let Some(el) = drawn else {
            return div().into_any_element();
        };
        let el = keys.button(button, el);
        match self.has_choices(button) {
            true => self.with_choices(button, el, cx),
            false => el.into_any_element(),
        }
    }

    /// More, which opens what waits in it. The call's sounds, chosen there, open in its place.
    fn render_bar_more(&self, waiting: &[Waiting], cx: &mut Context<Self>) -> AnyElement {
        let holds_chat = waiting.contains(&Waiting::ChatPlaces);
        let unread = self.unread_while_away().filter(|_| holds_chat);
        let words = match unread {
            Some(n) => format!("More, the chat is away, {n} unread").into(),
            None => SharedString::from("More"),
        };
        let button = IconButton::new("stage-more", Icon::More, words)
            .look(Look::open(
                self.call_bar.menu.open_for() == Some(MenuFrom::Bar(Button::More)),
            ))
            .ring_outside()
            .build(&self.theme)
            .debug_selector(|| "stage-more".into())
            .on_click(cx.listener(|this, click, window, cx| {
                this.press_choices(MenuFrom::Bar(Button::More), click, window, cx);
            }));
        div()
            .relative()
            .flex_none()
            .child(self.call_bar.keys.button(Button::More, button))
            .children(unread.and_then(|_| self.render_unread_dot()))
            .children(self.render_call_menu(MenuFrom::Bar(Button::More), waiting, cx))
            .children(self.render_sound_panel(cx))
            .into_any_element()
    }

    /// Before each draw: a closed menu gives the keys back, and so does one whose button has
    /// gone from the screen.
    pub(crate) fn settle_call_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (bar, camera) = (self.call_in_view(), self.camera_beside_the_page());
        let shown = |from| match from {
            MenuFrom::Bar(_) => bar,
            MenuFrom::BoxCamera => camera,
        };
        self.call_bar.menu.settle(shown, window, cx);
    }
}

/// The room in the bar, in pixels: between its parts, between the buttons in one, and from
/// the frame to those.
struct Gaps {
    parts: f32,
    close: f32,
    frame: f32,
}

/// Never less than the keyboard's ring takes, which would lie over the next button.
fn gaps(room: Room) -> Gaps {
    let (parts, close, frame) = match room {
        Room::Words => (12.0, 6.0, 4.0),
        Room::Icons => (8.0, 6.0, 4.0),
        Room::Narrow => (4.0, 4.0, 2.0),
    };
    Gaps {
        parts,
        close,
        frame,
    }
}

/// Leave, as high as the bar beside it. The only strong red in it.
fn leave_button(room: Room, t: &Theme) -> Stateful<Div> {
    let c = t.colors;
    let narrow = room == Room::Narrow;
    div()
        .id("stage-leave")
        .debug_selector(|| "stage-leave".into())
        .role(Role::Button)
        .aria_label("Leave")
        .map(reachable)
        .flex_none()
        .h(px(BAR_HEIGHT))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(t.radius.md))
        .bg(c.danger_strong)
        .text_size(px(t.size.small))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c.on_strong)
        .cursor_pointer()
        .hover(|s| s.opacity(0.9))
        .focus_visible(|s| s.shadow(ring_around(&c)))
        .map(|d| match narrow {
            true => (d.w(px(BAR_HEIGHT)))
                .tooltip(Tooltip::builder("Leave", *t))
                .child(icon(Icon::LeaveVoice, t.layout.icon, c.on_strong)),
            false => d.px(px(13.0)).child("Leave"),
        })
}

#[cfg(test)]
pub(crate) mod shell_tests;
