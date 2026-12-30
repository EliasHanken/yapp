//! The menu of your call's bar: what waits in More, and the choices of the microphone, the
//! sound and the camera. A right-click, ↓ or ⇧F10 on one of those buttons opens its own; in
//! More they open beside their names. The camera's opens from the call box too
//! (`call_box.rs`). The choices are the ones Settings has, made with the same calls, so both
//! always say the same.
//!
//! A choice is ticked and the menu stays, so a camera, its blur and how strong that is take
//! one visit. What
//! does something closes it.

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, InteractiveElement as _, IntoElement as _,
    MouseButton, MouseDownEvent, ParentElement as _, Stateful, Styled as _, Window, div,
};
use yapp_client_core::NoiseSuppression;
use yapp_client_core::call::{
    AudioDevice, AudioDeviceId, BlurStrength, Camera, CameraEffect, ChatPlace, ChosenCamera,
    DeviceChoice, DeviceKind, OnlySoundSupport, YourCamera,
};

use crate::call_bar::{Button, Waiting};
use crate::camera_choice;
use crate::effects_picker::STRENGTH;
use crate::icons::Icon;
use crate::only_sound;
use crate::settings::{device_error, device_rows};
use crate::shell::Shell;
use crate::ui::menu::{ContextMenu, Edge, Menu, MenuEvent, MenuItem, MenuSlider, ShowMenu};
use yapp_protocol::share::ShareSlot;

/// Wide enough for a device's name.
const WIDTH: f32 = 270.0;

/// Which of your call's buttons it is: the bar and the call box can both be on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MenuFrom {
    Bar(Button),
    /// The camera in the call box, or in the rail while the sidebar is away.
    BoxCamera,
}

impl MenuFrom {
    fn button(self) -> Button {
        match self {
            MenuFrom::Bar(button) => button,
            MenuFrom::BoxCamera => Button::Camera,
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    Switch(ShareSlot),
    ShareAnother,
    Deafen,
    Sounds,
    Games,
    ShareTerminal,
    OnlySound,
    StopOnlySound,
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
}

impl CallMenu {
    pub fn new(cx: &mut App) -> Self {
        CallMenu {
            menu: ContextMenu::new(cx),
            cameras: None,
            noise: NoiseSuppression::default(),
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

    /// Close it; [`Self::settle`] gives the keys back.
    pub fn dismiss(&mut self) {
        self.menu.dismiss();
    }

    /// With each draw, before the bar's: closed where what it opened from isn't `shown`, and
    /// a closed one gives the keys back.
    pub fn settle(&mut self, shown: impl Fn(MenuFrom) -> bool, window: &mut Window, cx: &mut App) {
        if self.open_for().is_some_and(|from| !shown(from)) {
            self.dismiss();
        }
        self.menu.settle(window, cx);
    }
}

impl Shell {
    /// Whether `button` has choices of its own now.
    pub(crate) fn has_choices(&self, button: Button) -> bool {
        match button {
            Button::Microphone | Button::Headphones => self.client.has_audio_devices(),
            Button::Camera => self.camera_offered(),
            Button::Screen => only_sound::offered(&self.client),
            Button::Terminal | Button::More => false,
        }
    }

    /// `el`, `button` as the bar draws it, with its choices a right-click, ↓ or ⇧F10 away.
    pub(crate) fn with_choices(
        &self,
        button: Button,
        el: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let from = MenuFrom::Bar(button);
        div()
            .relative()
            .flex_none()
            .child(self.opens_choices(from, el, cx))
            .children(self.render_call_menu(from, &[], cx))
            .into_any_element()
    }

    /// `el`, the button `from`, opens its choices with a right-click, ↓ or ⇧F10. What it's
    /// in, `relative`, has to hold [`Self::render_call_menu`].
    pub(crate) fn opens_choices(
        &self,
        from: MenuFrom,
        el: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        el.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, press: &MouseDownEvent, window, cx| {
                this.look_for_devices(cx);
                let menu = &mut this.call_bar.menu.menu;
                menu.right_clicked(from, press, window, cx);
                cx.stop_propagation();
            }),
        )
        .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
            this.look_for_devices(cx);
            this.call_bar.menu.menu.keyed(from, window, cx);
        }))
    }

    /// More, or the arrow beside the camera, was pressed: its menu opens, or closes.
    pub(crate) fn press_choices(
        &mut self,
        from: MenuFrom,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.look_for_devices(cx);
        let menu = &mut self.call_bar.menu.menu;
        menu.button_clicked(from, click, window, cx);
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
            button => self.choices(button)?,
        };
        // The box is at the foot of the window, and narrower than the menu.
        let edge = match from {
            MenuFrom::Bar(_) => Edge::Right,
            MenuFrom::BoxCamera => Edge::LeftAbove,
        };
        state.menu.render_along(
            edge,
            menu,
            |this: &mut Self| &mut this.call_bar.menu.menu,
            Self::call_menu_chose,
            &self.theme,
            cx,
        )
    }

    /// The choices of `button`, if it has any.
    fn choices(&self, button: Button) -> Option<Menu<Choice>> {
        let menu = match button {
            Button::Microphone => self.microphones(),
            Button::Headphones => self.speakers(),
            Button::Camera => self.cameras(),
            Button::Screen => self.shares()?,
            Button::Terminal | Button::More => return None,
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

    /// What the share button's menu has besides what a press on it does: another screen instead of
    /// the one you share, or beside it, and a sound alone.
    fn shares(&self) -> Option<Menu<Choice>> {
        let another = self.another_share();
        let sound = only_sound::offered(&self.client);
        let switches = self.your_sign().map_or_default(|sign| sign.switches);
        (another.is_some() || sound || !switches.is_empty()).then(|| {
            let mut menu = Menu::new("call-share", "Share");
            for share in switches {
                let row = MenuItem::new(Choice::Do(Act::Switch(share.slot)), share.words);
                menu = menu.item(row.icon(crate::share::SWITCH_ICON));
            }
            if let Some(another) = another {
                menu = menu.item(another.row(Choice::Do(Act::ShareAnother)));
            }
            if !sound {
                return menu;
            }
            let menu = menu.item(self.only_sound_item());
            match self.shares_only_sound() {
                true => menu.separator().item(
                    MenuItem::new(Choice::Do(Act::StopOnlySound), only_sound::STOP)
                        .icon(Icon::StopSharing)
                        .danger(),
                ),
                false => menu,
            }
        })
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

    fn microphones(&self) -> Menu<Choice> {
        let c = self.theme.colors;
        let devices = self.client.audio_devices();
        let mut menu = Menu::new("call-microphone", "Microphone").note("Microphone", c.muted);
        menu = pick_device(menu, DeviceKind::Input, &devices.inputs, &devices.input);
        if let Some(why) = devices.input.switch_failed {
            menu = menu.note(why, c.warning);
        }
        if cfg!(target_os = "macos") {
            menu = menu.note(FLAT_SOUND, c.muted);
        }
        let noise = self.client.noise_suppression() != NoiseSuppression::Off;
        let noise = MenuItem::new(Choice::Pick(Pick::Noise(!noise)), "Remove background noise")
            .checked(noise);
        menu.separator()
            .item(noise)
            .separator()
            .item(voice_settings())
    }

    fn speakers(&self) -> Menu<Choice> {
        let c = self.theme.colors;
        let devices = self.client.audio_devices();
        let mut menu = Menu::new("call-sound", "Sound").note("Sound comes out of", c.muted);
        menu = pick_device(menu, DeviceKind::Output, &devices.outputs, &devices.output);
        if let Some(why) = devices.output.switch_failed {
            menu = menu.note(why, c.warning);
        }
        menu.separator().item(voice_settings())
    }

    fn cameras(&self) -> Menu<Choice> {
        let c = self.theme.colors;
        let mut menu = Menu::new("call-camera", "Camera").note("Camera", c.muted);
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
            Some(Act::Switch(slot)) => self.switch_share(slot, window, cx),
            Some(Act::ShareAnother) => self.share_another(window, cx),
            Some(Act::Deafen) => self.toggle_deafen(cx),
            Some(Act::Sounds) => self.open_sounds(window, cx),
            Some(Act::Games) => self.open_games_for(self.client.voice_here(), window, cx),
            Some(Act::ShareTerminal) => self.start_terminal(window, cx),
            Some(Act::OnlySound) => self.open_sound_picker(window, cx),
            Some(Act::StopOnlySound) => self.stop_only_sound(cx),
            Some(Act::StopEverything) => self.stop_everything(cx),
            Some(Act::Fold) => self.fold_or_show_call(cx),
            Some(Act::Tidy) => self.tidy_tiles(cx),
            Some(Act::Chat(place)) => self.place_chat(place, window, cx),
            Some(Act::VoiceSettings) => self.open_voice_settings(window, cx),
            Some(Act::CameraWindow) => self.open_camera_dialog(window, cx),
            None => {}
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

/// The way to the camera's window (`camera_dialog.rs`), with what's in it.
const CAMERA_WINDOW: &str = "Camera window: blur, backgrounds…";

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
pub(crate) mod shell_tests;
