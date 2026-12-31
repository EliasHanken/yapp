//! The menus of your call's buttons: what waits in the bar's More, and the quick settings of
//! the microphone, the headphones, the camera and the share, in the bar, the call box
//! (`call_box.rs`) and the rail. Those open as the pointer rests on their button
//! ([`rest`]), or at once with a right-click, ↓ or ⇧F10; a press on the button does what
//! the panel's first line says. In More the choices open beside their names. They're the ones
//! Settings has, made with the same calls, so both always say the same.
//!
//! A choice is ticked and the menu stays, so a camera, its blur and how strong that is take
//! one visit. What does something closes it.

use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Div, Entity, InteractiveElement as _,
    MouseButton, MouseDownEvent, Stateful, StatefulInteractiveElement as _, Window,
};
use yapp_client_core::NoiseSuppression;
use yapp_client_core::call::{
    AudioDevice, AudioDeviceId, BlurStrength, Camera, CameraEffect, ChatPlace, ChosenCamera,
    DeviceChoice, DeviceKind, OnlySoundSupport, YourCamera,
};

use crate::call_bar::{Button, Waiting};
use crate::call_button::{self, CallButton, Tip};
use crate::camera::camera_shown;
use crate::camera_choice;
use crate::effects_picker::STRENGTH;
use crate::icons::Icon;
use crate::one_sign::Yours;
use crate::only_sound;
use crate::settings::{device_error, device_rows};
use crate::share::{ShareAction, on_the_button, share_action};
use crate::shell::Shell;
use crate::sidebar::Sits;
use crate::ui::menu::{ContextMenu, Edge, Menu, MenuEvent, MenuItem, MenuSlider, ShowMenu};
use crate::ui::toolbar;
use yapp_protocol::share::ShareSlot;

mod loudness;
mod rest;

use loudness::Loudness;

/// Wide enough for a device's name.
const WIDTH: f32 = 270.0;

/// Which of your call's buttons it is: the bar and the call box can both be on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MenuFrom {
    Bar(Button),
    /// The call box, at the foot of the sidebar.
    Box(Button),
    /// The rail, while the sidebar is away.
    Rail(Button),
}

impl MenuFrom {
    fn button(self) -> Button {
        match self {
            MenuFrom::Bar(button) | MenuFrom::Box(button) | MenuFrom::Rail(button) => button,
        }
    }

    /// Where its menu goes. A panel the pointer opens is never over its button.
    fn edge(self) -> Edge {
        match self {
            MenuFrom::Bar(Button::More) => Edge::Right,
            MenuFrom::Bar(_) => Edge::OverMiddle,
            // Of the whole box, none of which it may cover: it's where you leave the call.
            MenuFrom::Box(_) => Edge::OverLeft,
            // Over it are other buttons.
            MenuFrom::Rail(_) => Edge::Beside,
        }
    }
}

/// A row of the menu.
#[derive(Debug, Clone, PartialEq)]
enum Choice {
    /// Opens the choices beside it: chosen itself, it does nothing.
    Choices(Button),
    /// Opens where the chat can go, likewise.
    ChatPlaces,
    /// Ticked, and the menu stays.
    Pick(Pick),
    /// Done, and the menu closes.
    Do(Act),
}

#[derive(Debug, Clone, PartialEq)]
enum Pick {
    /// A microphone or where sound comes out; `None` follows the system.
    Device(DeviceKind, Option<AudioDeviceId>),
    Camera(Option<ChosenCamera>),
    Effect(CameraEffect),
    /// Blur, as strong as you last had it.
    Blur,
    Strength(BlurStrength),
    /// Whether noise around you is taken out.
    Noise(bool),
    /// Whether the sound of what you share goes along.
    ShareSound(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    Share,
    Switch(ShareSlot),
    ShareAnother,
    Deafen,
    Sounds,
    Games,
    ShareTerminal,
    OnlySound,
    Stop(Yours),
    StopEverything,
    Fold,
    Tidy,
    Chat(ChatPlace),
    VoiceSettings,
    CameraWindow,
}

/// The menu's state, kept with the bar's.
pub(crate) struct CallMenu {
    /// Open for the button it opened from.
    menu: ContextMenu<MenuFrom>,
    /// The cameras there were when it last looked; `None` before that.
    cameras: Option<Result<Vec<Camera>, String>>,
    /// How much noise was taken out before it was turned off here, to go back to.
    noise: NoiseSuppression,
    rest: rest::Rest,
    loudness: Entity<Loudness>,
}

impl CallMenu {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        let shell = cx.weak_entity();
        CallMenu {
            menu: ContextMenu::new(cx),
            cameras: None,
            noise: NoiseSuppression::default(),
            rest: rest::Rest::default(),
            loudness: cx.new(|_| Loudness::new(shell)),
        }
    }

    /// The button it's open for.
    pub fn open_for(&self) -> Option<MenuFrom> {
        self.menu.target().copied()
    }

    /// The bar has these buttons now: a menu whose button went away closes.
    pub fn fits(&mut self, buttons: &[Button]) {
        if let Some(MenuFrom::Bar(from)) = self.open_for()
            && !buttons.contains(&from)
        {
            self.dismiss();
        }
    }

    /// Close it; [`Shell::settle_call_bar`] gives the keys back.
    pub fn dismiss(&mut self) {
        self.menu.dismiss();
    }
}

impl Shell {
    /// Whether the button `from` is on screen, with quick settings.
    fn has_quick(&self, from: MenuFrom) -> bool {
        let at_the_side = || !self.picture_alone() && self.client.my_voice_channel().is_some();
        let there = match from {
            MenuFrom::Bar(_) => self.call_in_view() && !self.picture_alone(),
            // The box under the settings' list has none: all of them are right there.
            MenuFrom::Box(_) => {
                at_the_side() && self.sidebar_is() != Sits::Away && self.settings_popup().is_none()
            }
            MenuFrom::Rail(button) => {
                at_the_side() && self.sidebar_is() == Sits::Away && self.is_in_rail(button)
            }
        };
        there && self.has_choices(from.button())
    }

    /// Whether `button` has quick settings now.
    fn has_choices(&self, button: Button) -> bool {
        match button {
            // Also with none found: that's when you look, and the way to the settings.
            Button::Microphone | Button::Headphones => true,
            Button::Camera => self.camera_offered() && self.camera_action(camera_shown()).is_some(),
            Button::Screen => share_action(&self.client).is_some(),
            Button::Terminal | Button::More => false,
        }
    }

    /// Before each draw: a menu whose button isn't on screen any more, or has none now, closes.
    pub(crate) fn settle_call_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.call_bar.menu.open_for().is_none_or(|from| {
            let there = match from {
                MenuFrom::Bar(Button::More) => self.call_in_view() && !self.picture_alone(),
                from => self.has_quick(from),
            };
            let rested = self.call_bar.menu.menu.is_rested();
            there && !(rested && self.something_else_is_open(window, cx))
        });
        if !shown {
            self.call_bar.menu.dismiss();
        }
        self.call_bar.menu.menu.settle(window, cx);
    }

    /// How `button` is now, and its shortcut. None for those without quick settings.
    fn quick_button(&self, button: Button) -> Option<(CallButton, &'static str)> {
        let connected = self.call_is_connected();
        Some(match button {
            Button::Microphone => (self.microphone_button(), crate::keys::MUTE.shown()),
            Button::Headphones => (self.headphones_button(), crate::keys::DEAFEN.shown()),
            Button::Camera => (
                call_button::camera(&self.client.camera(), connected),
                crate::keys::CAMERA.shown(),
            ),
            Button::Screen => (
                call_button::screen(&on_the_button(&self.client), connected),
                crate::keys::SHARE.shown(),
            ),
            Button::Terminal | Button::More => return None,
        })
    }

    /// The button `from`, where there is one now, with its quick settings if it has any. What
    /// it's in, `relative`, has to hold [`Self::render_call_menu`]; of the box it's all of that.
    pub(crate) fn render_quick(
        &self,
        from: MenuFrom,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let (voice, camera, share) = match from {
            MenuFrom::Bar(_) => ("stage-voice", "stage-camera", "stage-share"),
            MenuFrom::Box(_) => ("voice-bar", "voice-bar-camera", "voice-bar-share"),
            MenuFrom::Rail(_) => ("rail-call", "rail-call-camera", "rail-call-share"),
        };
        let tip = match self.has_quick(from) {
            true => Tip::InPanel,
            false => Tip::Tooltip,
        };
        let el = match from.button() {
            Button::Microphone => self.render_microphone(voice, tip, cx),
            Button::Headphones => self.render_headphones(voice, tip, cx),
            Button::Camera => self.camera_button_in(camera, tip, cx)?,
            Button::Screen => self.render_share(share, tip, cx)?,
            Button::Terminal | Button::More => return None,
        };
        Some(match tip {
            Tip::Tooltip => el,
            Tip::InPanel => self.opens_at_rest(from, self.opens_choices(from, el, cx), cx),
        })
    }

    /// `el`, the button `from`, opens its choices with a right-click, ↓ or ⇧F10.
    fn opens_choices(
        &self,
        from: MenuFrom,
        el: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let el = match from {
            // Its keys are the bar's, which knows them.
            MenuFrom::Bar(_) => el,
            MenuFrom::Box(_) | MenuFrom::Rail(_) => el.key_context(toolbar::KEY_CONTEXT),
        };
        el.aria_expanded(self.call_bar.menu.open_for() == Some(from))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    // In the same place as by the keys, and not at the pointer.
                    this.open_choices(from, window, cx);
                    // Or the button would take the keys from it.
                    window.prevent_default();
                    cx.stop_propagation();
                }),
            )
            .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
                this.open_choices(from, window, cx)
            }))
    }

    fn open_choices(&mut self, from: MenuFrom, window: &mut Window, cx: &mut Context<Self>) {
        self.look_for_devices(cx);
        self.call_bar.menu.rest.opened(from);
        self.call_bar.menu.menu.keyed(from, window, cx);
    }

    /// More was pressed: it opens, or closes.
    pub(crate) fn press_more(
        &mut self,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.look_for_devices(cx);
        let menu = &mut self.call_bar.menu.menu;
        menu.button_clicked(MenuFrom::Bar(Button::More), click, window, cx);
    }

    /// The menu opens: look again which devices there are. That opens none of them.
    fn look_for_devices(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        // What it finds comes as an event.
        drop(
            self.rt
                .spawn(async move { client.refresh_audio_devices().await }),
        );
        if self.camera_offered() {
            let client = self.client.clone();
            let job = self.rt.spawn(async move { client.cameras().await });
            cx.spawn(async move |this, cx| {
                let listed = match job.await {
                    Ok(listed) => listed.map_err(|e| e.to_string()),
                    Err(e) => Err(e.to_string()),
                };
                let _ = this.update(cx, |this, cx| {
                    this.call_bar.menu.cameras = Some(listed);
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// The menu, if it's open for `from`; `waiting` is what More holds.
    pub(crate) fn render_call_menu(
        &self,
        from: MenuFrom,
        waiting: &[Waiting],
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = &self.call_bar.menu;
        if state.open_for() != Some(from) {
            return None;
        }
        let menu = match from.button() {
            Button::More => self.more_menu(waiting),
            button => self.quick_settings(button)?,
        };
        let menu = state.menu.render_along(
            from.edge(),
            menu,
            |this: &mut Self| &mut this.call_bar.menu.menu,
            Self::call_menu_chose,
            &self.theme,
            cx,
        )?;
        Some(match state.menu.is_rested() {
            true => rest::followed(menu, cx),
            false => menu,
        })
    }

    /// What `button` opens: what a press on it does, then the few things people change in a
    /// call.
    fn quick_settings(&self, button: Button) -> Option<Menu<Choice>> {
        let (says, keys) = self.quick_button(button)?;
        let name = match button {
            // "Mute" and "Deafen" say what a press does.
            Button::Microphone => "Microphone",
            Button::Headphones => "Sound",
            _ => says.name,
        };
        let menu = Menu::new("call-quick", name).title(says.hint, Some(keys));
        let menu = match button {
            Button::Microphone => {
                let menu = self.input_devices(menu);
                let menu = match self.is_heard() {
                    true => (menu.separator())
                        .note("How loud you are", self.theme.colors.muted)
                        .picture(self.call_bar.menu.loudness.clone()),
                    false => menu,
                };
                self.noise_and_settings(menu)
            }
            Button::Headphones => self.speakers(menu),
            Button::Camera => self.cameras(menu),
            Button::Screen => self.shares(menu),
            Button::Terminal | Button::More => return None,
        };
        Some(menu.width(WIDTH))
    }

    /// Whether your voice goes out in the call here.
    fn is_heard(&self) -> bool {
        let choice = self.client.voice_choice();
        self.connected_here()
            && !choice.self_mute
            && !choice.self_deaf
            && self.unheard_because().is_none()
    }

    /// The choices of `button` in More, under its name.
    fn choices(&self, button: Button) -> Option<Menu<Choice>> {
        let muted = self.theme.colors.muted;
        let menu = match button {
            Button::Microphone => {
                let menu = Menu::new("call-microphone", "Microphone").note("Microphone", muted);
                let menu = self.input_devices(menu);
                self.noise_and_settings(match cfg!(target_os = "macos") {
                    true => menu.note(FLAT_SOUND, muted),
                    false => menu,
                })
            }
            Button::Headphones => {
                self.speakers(Menu::new("call-sound", "Sound").note("Sound comes out of", muted))
            }
            Button::Camera => {
                self.cameras(Menu::new("call-camera", "Camera").note("Camera", muted))
            }
            Button::Screen | Button::Terminal | Button::More => return None,
        };
        Some(menu.width(WIDTH))
    }

    fn more_menu(&self, waiting: &[Waiting]) -> Menu<Choice> {
        let devices = self.client.audio_devices();
        let choices = |of, glyph, name: &'static str, now: String| {
            let item = MenuItem::new(Choice::Choices(of), name)
                .icon(glyph)
                .detail(now);
            match self.choices(of) {
                Some(menu) => item.submenu(menu),
                None => item.enabled(false),
            }
        };
        let act = |act, glyph, name: &'static str| MenuItem::new(Choice::Do(act), name).icon(glyph);
        let mut menu = Menu::new("call-more", "More");
        for (i, what) in waiting.iter().enumerate() {
            // What it does, then the choices.
            if i > 0 && what.is_choices() && !waiting[i - 1].is_choices() {
                menu = menu.separator();
            }
            menu = menu.item(match what {
                Waiting::Headphones => act(Act::Deafen, Icon::Listening, "Deafen")
                    .shortcut(crate::keys::DEAFEN.shown()),
                Waiting::Sounds => act(Act::Sounds, Icon::Sounds, "Play a sound…")
                    .shortcut(crate::keys::SOUNDS.shown()),
                Waiting::Games => act(Act::Games, Icon::Play, "Play a game…"),
                Waiting::Terminal => {
                    let name = crate::terminal_start::LABEL;
                    let item = act(Act::ShareTerminal, Icon::Terminal, name);
                    match self.call_is_connected() {
                        true => item,
                        false => (item.enabled(false)).detail("Once the call is connected"),
                    }
                }
                Waiting::OnlySound => self.only_sound_item(),
                Waiting::StopEverything => act(
                    Act::StopEverything,
                    Icon::StopSharing,
                    "Stop everything you're sending",
                )
                .shortcut(crate::keys::STOP_EVERYTHING.shown()),
                Waiting::Fold => act(Act::Fold, Icon::FoldCall, "Fold the call away"),
                Waiting::Tidy => act(Act::Tidy, Icon::Tidy, "Tidy the tiles"),
                Waiting::ChatPlaces => {
                    let rows = |place| Choice::Do(Act::Chat(place));
                    let unread = self.unread_while_away();
                    let item = MenuItem::new(Choice::ChatPlaces, "Chat").icon(Icon::Message);
                    let item = match unread {
                        Some(n) => item.detail(format!("{n} unread")),
                        None => item,
                    };
                    item.submenu(self.chat_places(Menu::new("call-chat", "Chat"), rows))
                }
                Waiting::Microphones => choices(
                    Button::Microphone,
                    Icon::Mic,
                    "Microphone",
                    device_now(&devices.inputs, &devices.input),
                ),
                Waiting::Speakers => choices(
                    Button::Headphones,
                    Icon::Listening,
                    "Sound",
                    device_now(&devices.outputs, &devices.output),
                ),
                Waiting::Cameras => {
                    choices(Button::Camera, Icon::Camera, "Camera", self.camera_picked())
                }
            });
        }
        menu.width(WIDTH)
    }

    /// `menu` with what there is to do about sharing: start, or switch, its sound and stop.
    fn shares(&self, mut menu: Menu<Choice>) -> Menu<Choice> {
        let action = share_action(&self.client);
        let sign = self.your_sign();
        let (switches, ends) = sign.map_or_default(|sign| (sign.switches, sign.ends));
        if action != Some(ShareAction::Stop) {
            let start = MenuItem::new(Choice::Do(Act::Share), "Share your screen…");
            menu = menu.item(
                (start.icon(Icon::Share))
                    .enabled(!matches!(action, None | Some(ShareAction::Wait))),
            );
        }
        let alone = switches.len() == 1;
        for share in switches {
            let row = MenuItem::new(Choice::Do(Act::Switch(share.slot)), share.words);
            let row = row.icon(crate::share::SWITCH_ICON);
            menu = menu.item(match alone {
                true => row.shortcut(crate::keys::SWITCH_SHARE.shown()),
                false => row,
            });
        }
        if let Some(another) = self.another_share() {
            menu = menu.item(another.row(Choice::Do(Act::ShareAnother)));
        }
        if let Some(sound) = self.your_sound_switch() {
            let pick = Choice::Pick(Pick::ShareSound(!sound.on));
            menu = menu.item(
                MenuItem::new(pick, sound.in_menu())
                    .icon(Icon::Voice)
                    .switch(sound.on),
            );
        }
        let here = matches!(self.client.only_sound_support(), OnlySoundSupport::Here);
        if here && only_sound::offered(&self.client) {
            menu = menu.item(self.only_sound_item());
        }
        // The terminal has a button of its own.
        let ends = ends.into_iter().filter(|end| end.of != Yours::Terminal);
        for (i, end) in ends.enumerate() {
            if i == 0 {
                menu = menu.separator();
            }
            let row = MenuItem::new(Choice::Do(Act::Stop(end.of)), end.words);
            menu = menu.item(row.icon(Icon::StopSharing).danger());
        }
        menu
    }

    /// Share only the sound of a program, or of another one. Where none can be shared from
    /// this computer it's there too, and opens why.
    fn only_sound_item(&self) -> MenuItem<Choice> {
        let label = match self.shares_only_sound() {
            true => only_sound::ANOTHER,
            false => only_sound::LABEL,
        };
        let item = MenuItem::new(Choice::Do(Act::OnlySound), label).icon(Icon::Sounds);
        if !self.call_is_connected() {
            return item.enabled(false).detail("Once the call is connected");
        }
        match self.client.only_sound_support() {
            OnlySoundSupport::NotHere(_) => item.detail("Not from this computer"),
            OnlySoundSupport::Here => item,
        }
    }

    fn input_devices(&self, menu: Menu<Choice>) -> Menu<Choice> {
        let devices = self.client.audio_devices();
        let menu = pick_device(menu, DeviceKind::Input, &devices.inputs, &devices.input);
        match devices.input.switch_failed {
            Some(why) => menu.note(why, self.theme.colors.warning),
            None => menu,
        }
    }

    fn noise_and_settings(&self, menu: Menu<Choice>) -> Menu<Choice> {
        let noise = self.client.noise_suppression() != NoiseSuppression::Off;
        let pick = Choice::Pick(Pick::Noise(!noise));
        menu.separator()
            .item(MenuItem::new(pick, "Remove background noise").switch(noise))
            .separator()
            .item(voice_settings())
    }

    fn speakers(&self, menu: Menu<Choice>) -> Menu<Choice> {
        let devices = self.client.audio_devices();
        let menu = pick_device(menu, DeviceKind::Output, &devices.outputs, &devices.output);
        let menu = match devices.output.switch_failed {
            Some(why) => menu.note(why, self.theme.colors.warning),
            None => menu,
        };
        menu.separator().item(voice_settings())
    }

    fn cameras(&self, mut menu: Menu<Choice>) -> Menu<Choice> {
        let c = self.theme.colors;
        let rows = self.camera_rows();
        let note = (self.call_bar.menu.cameras.as_ref())
            .and_then(|listed| camera_choice::note(listed, &rows));
        for row in rows {
            let mut item = MenuItem::new(Choice::Pick(Pick::Camera(row.camera)), row.label)
                .checked(row.selected)
                .enabled(row.connected);
            if !row.connected {
                item = item.detail("Not connected");
            }
            menu = menu.item(item);
        }
        if let Some(note) = note {
            menu = menu.note(note, c.warning);
        }
        if matches!(self.client.camera(), YourCamera::On | YourCamera::Starting) {
            menu = menu.note(NEXT_TIME, c.muted);
        }
        menu = menu.separator();
        let effect = self.client.camera_effect();
        let row = |pick, name, now| MenuItem::new(Choice::Pick(pick), name).checked(now);
        let none = effect == CameraEffect::None;
        menu = menu
            .item(row(Pick::Effect(CameraEffect::None), "No effect", none))
            .item(row(
                Pick::Blur,
                "Blur",
                matches!(effect, CameraEffect::Blur(_)),
            ));
        menu = match effect {
            CameraEffect::None => menu,
            CameraEffect::Blur(strength) => menu.slider(MenuSlider::new(
                "Blur strength",
                Icon::Camera,
                STRENGTH,
                strength.get(),
                |at| Choice::Pick(Pick::Strength(BlurStrength::new(at))),
            )),
            // Another one is chosen where you see them.
            CameraEffect::Background(_) | CameraEffect::YourPicture(_) => {
                menu.item(row(Pick::Effect(effect), "Your background", true))
            }
        };
        menu.separator()
            .item(MenuItem::new(Choice::Do(Act::CameraWindow), CAMERA_WINDOW).icon(Icon::Show))
    }

    /// The cameras to choose between, as Settings lists them.
    fn camera_rows(&self) -> Vec<camera_choice::Row> {
        let present = match &self.call_bar.menu.cameras {
            Some(Ok(present)) => present.as_slice(),
            _ => &[],
        };
        camera_choice::rows(present, self.client.camera_settings().camera.as_ref())
    }

    /// The camera you picked, by name.
    fn camera_picked(&self) -> String {
        let mut rows = self.camera_rows().into_iter();
        rows.find(|row| row.selected)
            .map(|row| row.label)
            .unwrap_or_default()
    }

    /// Something in the menu was chosen, or Escape closed it.
    fn call_menu_chose(
        &mut self,
        event: MenuEvent<Choice>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let act = match event {
            // Those beside it opened, or it was only passed.
            MenuEvent::Chose(Choice::Choices(_) | Choice::ChatPlaces) | MenuEvent::Opened(_) => {
                return;
            }
            MenuEvent::Chose(Choice::Pick(pick)) => return self.picked_in_call(pick, cx),
            MenuEvent::Chose(Choice::Do(act)) => Some(act),
            MenuEvent::Dismissed | MenuEvent::PressedOutside(_) => None,
        };
        self.call_bar.menu.menu.close(window, cx);
        match act {
            Some(Act::Share) => self.share_from_menu(window, cx),
            Some(Act::Switch(slot)) => self.switch_share(slot, window, cx),
            Some(Act::ShareAnother) => self.share_another(window, cx),
            Some(Act::Deafen) => self.toggle_deafen(cx),
            Some(Act::Sounds) => self.open_sounds(window, cx),
            Some(Act::Games) => self.open_games_for(self.client.voice_here(), window, cx),
            Some(Act::ShareTerminal) => self.start_terminal(window, cx),
            Some(Act::OnlySound) => self.open_sound_picker(window, cx),
            Some(Act::Stop(what)) => self.end_yours(what, cx),
            Some(Act::StopEverything) => self.stop_everything(cx),
            Some(Act::Fold) => self.fold_or_show_call(cx),
            Some(Act::Tidy) => self.tidy_tiles(cx),
            Some(Act::Chat(place)) => self.place_chat(place, window, cx),
            Some(Act::VoiceSettings) => self.open_voice_settings(window, cx),
            Some(Act::CameraWindow) => self.open_camera_dialog(window, cx),
            None => {}
        }
    }

    /// Start sharing; what's shared by now goes on.
    fn share_from_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let action = share_action(&self.client);
        let start =
            |a: &ShareAction| matches!(a, ShareAction::SystemPicker | ShareAction::OurPicker);
        if let Some(action) = action.filter(start) {
            self.press_share(action, window, cx);
        }
    }

    fn picked_in_call(&mut self, pick: Pick, cx: &mut Context<Self>) {
        match pick {
            Pick::Device(kind, device) => self.use_device(kind, device, cx),
            Pick::Camera(camera) => {
                (self.client).change_camera_settings(|settings| settings.camera = camera)
            }
            Pick::Effect(effect) => self.client.set_camera_effect(effect),
            Pick::Blur => self.blur_camera(self.client.effect_settings().blur),
            Pick::Strength(strength) => self.blur_camera(strength),
            Pick::Noise(false) => {
                self.call_bar.menu.noise = self.client.noise_suppression();
                self.client.set_noise_suppression(NoiseSuppression::Off);
            }
            Pick::ShareSound(on) => self.turn_share_sound(on, cx),
            Pick::Noise(true) => self.client.set_noise_suppression(self.call_bar.menu.noise),
        }
    }

    /// Blur your camera's background. A drag says how strong many times over.
    fn blur_camera(&self, strength: BlurStrength) {
        let blur = CameraEffect::Blur(strength);
        if self.client.camera_effect() != blur {
            self.client.set_camera_effect(blur);
        }
    }

    /// Use `device` from now on, as picking it in Settings does.
    fn use_device(
        &mut self,
        kind: DeviceKind,
        device: Option<AudioDeviceId>,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            match kind {
                DeviceKind::Input => client.set_input_device(device.as_ref()).await,
                DeviceKind::Output => client.set_output_device(device.as_ref()).await,
            }
        });
        cx.spawn(async move |this, cx| {
            let problem = match job.await {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(device_error(&e)),
                Err(e) => Some(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(problem) = problem {
                    this.show_toast(problem, None, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// The way to the camera's window (`camera_dialog.rs`), with the backgrounds.
const CAMERA_WINDOW: &str = "Camera window…";

/// Under the microphones, on macOS: Settings says more about it.
const FLAT_SOUND: &str = "A Bluetooth headset sounds flat while its microphone is in use.";

/// While your camera is on: another one isn't switched to under you.
const NEXT_TIME: &str = "Another camera is used the next time you turn yours on.";

fn voice_settings() -> MenuItem<Choice> {
    MenuItem::new(Choice::Do(Act::VoiceSettings), "Voice settings…").icon(Icon::Settings)
}

/// `menu` with a row for each device of `kind`: the system's default first.
fn pick_device(
    menu: Menu<Choice>,
    kind: DeviceKind,
    present: &[AudioDevice],
    choice: &DeviceChoice,
) -> Menu<Choice> {
    let rows = device_rows(present, choice).into_iter();
    rows.fold(menu, |menu, row| {
        let pick = Choice::Pick(Pick::Device(kind, row.target));
        let item = MenuItem::new(pick, row.label)
            .checked(row.selected)
            .enabled(row.enabled);
        menu.item(match row.detail {
            Some(detail) => item.detail(detail),
            None => item,
        })
    })
}

/// The device picked, by name.
fn device_now(present: &[AudioDevice], choice: &DeviceChoice) -> String {
    let mut rows = device_rows(present, choice).into_iter();
    rows.find(|row| row.selected)
        .map(|row| row.label)
        .unwrap_or_default()
}

#[cfg(test)]
mod rest_tests;
#[cfg(test)]
pub(crate) mod shell_tests;
