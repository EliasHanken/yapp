//! YAPP stays when its window is closed, on Windows: it goes on as an icon by the clock,
//! so messages and calls still reach you, and you never forget what's open in a call. This
//! is what the icon says and does; the taskbar itself is behind [`Taskbar`].
//!
//! The window goes only while the icon is there to bring it back, someone is signed in, and
//! they haven't turned it off (Settings › Notifications). Otherwise closing it quits.
#![cfg_attr(not(any(windows, test)), allow(dead_code))] // The icon is only on Windows.

#[cfg(any(windows, test))]
mod picture;
#[cfg(windows)]
mod windows;

use std::rc::Rc;

use gpui::{App, Entity, Global, Subscription, Task, WeakEntity, Window};
use tokio::sync::mpsc;
use yapp_client_core::StayPrefs;
use yapp_client_core::call::YourCamera;

use crate::call_button::{MicrophonePress, press_microphone};
use crate::lifecycle::{self, PutAway};
use crate::notifications::deliver;
use crate::notifications::rules::{Notice, Post, Tag};
use crate::shell::Shell;

/// Whether YAPP does this. Not yet: it comes with 0.0.7.
const ON: bool = false;

/// The taskbar's end of it, or a fake in tests.
pub(crate) trait Taskbar {
    /// Have the icon show this from now on; `None` for no icon.
    fn show(&self, shows: Option<Shows>);
    /// Take the icon away at once: the app ends.
    fn end(&self);
    /// `window` goes from the screen and from the taskbar's buttons, as it is.
    fn hide_window(&self, window: &Window, cx: &mut App);
    /// `window` is back where it was, and in front.
    fn show_window(&self, window: &mut Window, cx: &mut App);
}

/// What the icon tells the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Told {
    /// Whether the icon is by the clock.
    There(bool),
    Pressed(Press),
}

/// What was chosen on the icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Press {
    Open,
    /// Your microphone, to do what its line in the menu said.
    Microphone(MicrophonePress),
    LeaveCall,
    Quit,
}

/// What the icon shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Shows {
    /// Unread messages to you, mentions of you, or a call ringing you.
    pub news: bool,
    pub call: Option<InCall>,
}

/// Your call, and what others get from you in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct InCall {
    pub microphone: Microphone,
    /// What a press on your microphone does now.
    pub press: MicrophonePress,
    pub camera: bool,
    pub screen: bool,
    pub terminal: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Microphone {
    Open,
    /// Only while you hold the key, which takes YAPP's window.
    PushToTalk,
    /// Muted, or nobody hears you for another reason.
    Off,
}

/// A line of the icon's menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Item {
    /// Only says something.
    Says(String),
    Does {
        /// `&` is before the letter that chooses it.
        label: &'static str,
        press: Press,
        works: bool,
    },
    Gap,
}

impl InCall {
    fn says(&self) -> String {
        let microphone = match self.microphone {
            Microphone::Open => "microphone on",
            Microphone::PushToTalk => "push to talk",
            Microphone::Off => "microphone off",
        };
        let also = [
            (self.camera, "camera on"),
            (self.screen, "sharing your screen"),
            (self.terminal, "sharing your terminal"),
        ];
        let mut on = vec![microphone];
        on.extend(also.into_iter().filter(|(on, _)| *on).map(|(_, says)| says));
        format!("In a call · {}", on.join(", "))
    }

    fn microphone_item(&self) -> Item {
        let (label, works) = match self.press {
            MicrophonePress::Mute => ("&Mute", true),
            MicrophonePress::Unmute | MicrophonePress::UnmuteAndHear => ("Un&mute", true),
            MicrophonePress::HearMuted => ("&Hear people again", true),
            MicrophonePress::Nothing => ("Un&mute", false),
        };
        Item::Does {
            label,
            press: Press::Microphone(self.press),
            works,
        }
    }
}

impl Shows {
    pub(crate) fn microphone_is_open(&self) -> bool {
        self.call.is_some_and(|c| c.microphone == Microphone::Open)
    }

    /// What is said when the pointer is over the icon, and read out for it. A line for each
    /// thing; what else must be said while the window is away, like a countdown to leaving a
    /// call, is a line of its own here and nothing louder.
    pub(crate) fn tip(&self) -> String {
        let mut lines = vec!["YAPP".to_owned()];
        lines.extend(self.call.map(|call| call.says()));
        lines.extend(self.news.then(|| "Something new for you".to_owned()));
        lines.join("\n")
    }

    pub(crate) fn menu(&self) -> Vec<Item> {
        let does = |label, press| Item::Does {
            label,
            press,
            works: true,
        };
        let mut items = Vec::new();
        if let Some(call) = self.call {
            items.extend([Item::Says(call.says()), Item::Gap]);
        }
        items.push(does("&Open YAPP", Press::Open));
        if let Some(call) = self.call {
            items.push(call.microphone_item());
            items.push(does("&Leave call", Press::LeaveCall));
        }
        items.extend([Item::Gap, does("&Quit YAPP", Press::Quit)]);
        items
    }
}

/// Said the first time the window goes, with your camera or share if one stays on.
fn still_here(call: Option<InCall>) -> Notice {
    let (camera, sharing) = call.map_or((false, false), |c| (c.camera, c.screen || c.terminal));
    let title = match (camera, sharing) {
        (false, false) => "YAPP keeps running",
        (true, false) => "YAPP keeps running, and your camera stays on",
        (false, true) => "YAPP keeps running, and you're still sharing",
        (true, true) => "YAPP keeps running: camera on, still sharing",
    };
    Notice {
        tag: Tag::StillHere,
        title: title.into(),
        body: "It's an icon by the clock, maybe behind the ^ arrow. \
               Settings › Notifications turns this off."
            .into(),
        joins: None,
    }
}

struct Staying {
    taskbar: Rc<dyn Taskbar>,
    /// The icon is by the clock.
    there: bool,
    /// The choice of whoever signed in last.
    on: bool,
    chat: Option<Chat>,
    /// What the icon was last asked to show.
    shown: Option<Shows>,
    _told: Task<()>,
}

struct Chat {
    shell: WeakEntity<Shell>,
    _follows: [Subscription; 2],
}

impl Global for Staying {}

/// From now on YAPP stays, where the system has a place for its icon.
pub(crate) fn start(cx: &mut App) {
    if !ON {
        return;
    }
    let (tell, told) = mpsc::unbounded_channel();
    if let Some(taskbar) = system(tell) {
        begin(taskbar, told, cx);
    }
}

#[cfg(windows)]
fn system(tell: mpsc::UnboundedSender<Told>) -> Option<Rc<dyn Taskbar>> {
    windows::start(move |told| {
        let _ = tell.send(told);
    })
}

#[cfg(not(windows))]
fn system(_: mpsc::UnboundedSender<Told>) -> Option<Rc<dyn Taskbar>> {
    None
}

fn begin(taskbar: Rc<dyn Taskbar>, mut told: mpsc::UnboundedReceiver<Told>, cx: &mut App) {
    let listening = cx.spawn(async move |cx| {
        while let Some(told) = told.recv().await {
            cx.update(|cx| hear(told, cx));
        }
    });
    cx.set_global(Staying {
        taskbar,
        there: false,
        on: false,
        chat: None,
        shown: None,
        _told: listening,
    });
    cx.on_app_quit(|cx| {
        if let Some(staying) = cx.try_global::<Staying>() {
            staying.taskbar.end();
        }
        async {}
    })
    .detach();
}

fn hear(told: Told, cx: &mut App) {
    let press = match told {
        Told::There(there) => {
            cx.global_mut::<Staying>().there = there;
            return;
        }
        Told::Pressed(press) => press,
    };
    match press {
        Press::Open => lifecycle::bring_back(cx),
        Press::Quit => crate::quitting::quit(cx),
        Press::Microphone(said) => {
            on_shell(cx, |shell, cx| {
                // Things may have changed while the menu was open: a press never opens a
                // microphone it said it would mute.
                if shell.your_call().is_some_and(|call| call.press == said) {
                    shell.toggle_microphone(cx);
                }
            });
        }
        Press::LeaveCall => {
            on_shell(cx, |shell, cx| {
                if shell.your_call().is_some() {
                    shell.leave_call(cx);
                }
            });
        }
    }
}

fn on_shell(cx: &mut App, act: impl FnOnce(&mut Shell, &mut gpui::Context<Shell>)) {
    if let Some(shell) = chat(cx) {
        shell.update(cx, act);
    }
}

fn chat(cx: &App) -> Option<Entity<Shell>> {
    cx.try_global::<Staying>()?.chat.as_ref()?.shell.upgrade()
}

/// `shell` is the chat from now on, until it's gone: the icon shows what's in it.
pub(crate) fn follow(shell: &Entity<Shell>, cx: &mut App) {
    if !offered(cx) {
        return;
    }
    let follows = [
        cx.observe(shell, |_, cx| refresh(cx)),
        // Signed out. The icon stays: the window may be away.
        cx.observe_release(shell, |_, cx| refresh(cx)),
    ];
    let on = shell.read(cx).client.stay_prefs().on;
    let staying = cx.global_mut::<Staying>();
    staying.on = on;
    staying.chat = Some(Chat {
        shell: shell.downgrade(),
        _follows: follows,
    });
    refresh(cx);
}

/// Have the icon show how things are, if that changed.
fn refresh(cx: &mut App) {
    let shell = chat(cx);
    let on = cx.global::<Staying>().on;
    let shows = on.then(|| shell.map_or_else(Shows::default, |s| s.read(cx).by_the_clock()));
    if cx.global::<Staying>().shown == shows {
        return;
    }
    let staying = cx.global_mut::<Staying>();
    staying.shown.clone_from(&shows);
    staying.taskbar.show(shows);
}

/// Whether YAPP can stay on this computer, so there is something to choose.
pub(crate) fn offered(cx: &App) -> bool {
    cx.has_global::<Staying>()
}

/// The choice in Settings changed.
pub(crate) fn chosen(on: bool, cx: &mut App) {
    if offered(cx) {
        cx.global_mut::<Staying>().on = on;
        refresh(cx);
    }
}

/// Closing the main `window` was asked for: put it away if YAPP stays. Whether it did; if
/// not, closing it quits.
pub(crate) fn put_away(window: &Window, cx: &mut App) -> bool {
    let staying = cx.try_global::<Staying>().filter(|s| s.on && s.there);
    let Some((taskbar, shell)) = staying.map(|s| s.taskbar.clone()).zip(chat(cx)) else {
        return false;
    };
    shell.update(cx, |shell, cx| shell.say_still_here(cx));
    cx.set_global(PutAway::ByTheClock);
    taskbar.hide_window(window, cx);
    true
}

/// Show `window`, the main one, where it was and in front.
pub(crate) fn come_forward(window: &mut Window, cx: &mut App) {
    match cx.try_global::<Staying>().map(|s| s.taskbar.clone()) {
        Some(taskbar) => taskbar.show_window(window, cx),
        None => window.activate_window(),
    }
}

impl Shell {
    fn by_the_clock(&self) -> Shows {
        let mut channels = self.workspaces.iter().flat_map(|w| &w.channels);
        let mut directs = self.directs.iter();
        Shows {
            news: channels.any(|c| c.mentions > 0)
                || directs.any(|d| d.unread > 0 && !d.muted)
                || !self.client.incoming_calls().is_empty(),
            call: self.your_call(),
        }
    }

    /// The call on this device, if you're in one.
    fn your_call(&self) -> Option<InCall> {
        self.client.voice_here()?;
        let unheard = self.unheard_because().is_some();
        let press = press_microphone(self.client.voice_choice(), unheard);
        let microphone = match (press, unheard) {
            (MicrophonePress::Mute, false) if self.client.push_to_talk_key().is_some() => {
                Microphone::PushToTalk
            }
            (MicrophonePress::Mute, false) => Microphone::Open,
            _ => Microphone::Off,
        };
        let [camera, screen, terminal] = self.sending();
        Some(InCall {
            microphone,
            press,
            // One that's closing may still be on.
            camera: camera || self.client.camera() == YourCamera::Stopping,
            screen,
            terminal,
        })
    }

    /// The window is going: the first time, say that YAPP isn't.
    fn say_still_here(&mut self, cx: &mut gpui::Context<Self>) {
        let prefs = self.client.stay_prefs();
        if prefs.said {
            return;
        }
        deliver(vec![Post::Show(still_here(self.your_call()))], &mut **cx);
        let client = self.client.clone();
        self.rt.spawn(async move {
            let said = StayPrefs {
                said: true,
                ..prefs
            };
            if let Err(e) = client.set_stay_prefs(said).await {
                log::warn!("couldn't keep that staying was explained: {e}");
            }
        });
    }
}

#[cfg(test)]
pub(crate) mod tests;
