//! YAPP stays when its window is closed, on Windows: it goes on as an icon by the clock,
//! so messages and calls still reach you, and you never forget what's open in a call. This
//! is what the icon says and does; the taskbar itself is behind [`Taskbar`].
//!
//! The window goes only while the icon is there to bring it back, someone is signed in, and
//! they haven't turned it off (Settings › Notifications). Otherwise closing it quits. If the
//! icon goes for good while the window is away, the window comes back by itself.
#![cfg_attr(not(any(windows, test)), allow(dead_code))] // The icon is only on Windows.

#[cfg(any(windows, test))]
mod picture;
#[cfg(windows)]
pub(crate) mod windows;
#[cfg(windows)]
pub(crate) use windows::handle;

use std::future::poll_fn;
use std::pin::Pin;
use std::rc::Rc;
use std::task::Poll;
use std::time::Duration;

use gpui::{App, AsyncApp, Entity, Global, Subscription, Task, WeakEntity, Window};
use tokio::sync::{mpsc, oneshot};
use yapp_client_core::{StayPrefs, VoiceInput};
use yapp_domain::ChannelId;

use crate::call_button::{MicrophonePress, press_microphone};
use crate::lifecycle::{self, PutAway};
use crate::notifications::deliver;
use crate::notifications::rules::{Notice, Post, Tag};
use crate::shell::Shell;

/// While the window is away, how often the icon is looked for, and how many times in a row it
/// may be missing before the window comes back: a taskbar that starts again is back sooner.
const LOOK_EVERY: Duration = Duration::from_secs(4);
const MISSING: u32 = 3;
/// A taskbar that takes longer to answer hangs, which is as good as none.
const PATIENCE: Duration = Duration::from_secs(1);

/// The taskbar's end of it, or a fake in tests.
pub(crate) trait Taskbar {
    /// Have the icon show this from now on; `None` for no icon.
    fn show(&self, shows: Option<Shows>);
    /// Ask whether the icon is by the clock right now. No answer is a no.
    fn is_there(&self) -> oneshot::Receiver<bool>;
    /// Take the icon away for good, as the app ends; answered once it's gone.
    fn end(&self) -> oneshot::Receiver<bool>;
    /// `window` goes from the screen and from the taskbar's buttons, as it is.
    fn hide_window(&self, window: &Window, cx: &mut App);
    /// `window` is back where it was; in front with the keys, or without taking them from
    /// what the person is doing.
    fn show_window(&self, window: &mut Window, in_front: bool, cx: &mut App);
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
    /// Your microphone in this call, to do what its line in the menu said.
    Microphone(ChannelId, MicrophonePress),
    LeaveCall(ChannelId),
    Quit,
}

/// What the icon shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Shows {
    /// Nobody is signed in any more, so nothing reaches you.
    pub signed_out: bool,
    /// Messages that wait for you in a conversation, mentions of you, or a call ringing you.
    pub news: bool,
    pub call: Option<InCall>,
}

/// Your call, and what others get from you in it while the window is away: not your camera,
/// which turns off as the window goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct InCall {
    pub channel: ChannelId,
    pub microphone: Microphone,
    /// What a press on your microphone does now.
    pub press: MicrophonePress,
    pub screen: bool,
    pub terminal: bool,
    /// Only that of a program.
    pub sound: bool,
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
            (self.screen, "sharing your screen"),
            (self.terminal, "sharing your terminal"),
            (self.sound, "sharing a sound"),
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
            press: Press::Microphone(self.channel, self.press),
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
        lines.extend(self.says());
        lines.extend(self.news.then(|| "Something new for you".to_owned()));
        lines.join("\n")
    }

    /// What must be known first: the menu's first line, too.
    fn says(&self) -> Option<String> {
        match self.signed_out {
            true => Some("Signed out".to_owned()),
            false => self.call.map(|call| call.says()),
        }
    }

    pub(crate) fn menu(&self) -> Vec<Item> {
        let does = |label, press| Item::Does {
            label,
            press,
            works: true,
        };
        let mut items = Vec::new();
        if let Some(says) = self.says() {
            items.extend([Item::Says(says), Item::Gap]);
        }
        items.push(does("&Open YAPP", Press::Open));
        if let Some(call) = self.call {
            items.push(call.microphone_item());
            items.push(does("&Leave call", Press::LeaveCall(call.channel)));
        }
        items.extend([Item::Gap, does("&Quit YAPP", Press::Quit)]);
        items
    }
}

/// Said the first time the window goes, with your share if one goes on. Sound shared alone ends
/// with the window ([`PutAway::WindowClosed`]).
fn still_here(call: Option<InCall>) -> Notice {
    let title = match call.is_some_and(|c| c.screen || c.terminal) {
        true => "YAPP keeps running, and you're still sharing",
        false => "YAPP keeps running",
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
    /// The window is away, and this sees to it that it can come back.
    away: Option<Task<()>>,
    /// Nobody has seen the window yet: Windows started YAPP.
    unseen: bool,
    _told: Task<()>,
}

struct Chat {
    shell: WeakEntity<Shell>,
    _follows: Subscription,
}

impl Global for Staying {}

/// From now on YAPP stays, where the system has a place for its icon.
pub(crate) fn start(cx: &mut App) {
    // A test puts no icon by the clock of whoever runs it.
    if !crate::HAS_DEVICES {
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
        // Nobody looks after the icon any more.
        cx.update(|cx| {
            cx.global_mut::<Staying>().there = false;
            come_back(cx);
        });
    });
    cx.set_global(Staying {
        taskbar,
        there: false,
        on: false,
        chat: None,
        shown: None,
        away: None,
        unseen: false,
        _told: listening,
    });
    cx.on_app_quit(|cx| {
        let gone = cx.try_global::<Staying>().map(|s| s.taskbar.end());
        // The app waits a moment for this, and no longer if the taskbar hangs.
        async move {
            if let Some(gone) = gone {
                let _ = gone.await;
            }
        }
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
        // Things may have changed while the menu was open: a press never opens a microphone it
        // said it would mute, nor one in another call than you saw.
        Press::Microphone(channel, said) => {
            on_shell(cx, |shell, cx| {
                let call = shell.your_call();
                if call.is_some_and(|call| (call.channel, call.press) == (channel, said)) {
                    shell.toggle_microphone(cx);
                }
            });
        }
        Press::LeaveCall(channel) => {
            on_shell(cx, |shell, cx| {
                if shell.client.voice_here() == Some(channel) {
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

/// `shell` is the chat from now on, until you sign out: the icon shows what's in it.
pub(crate) fn follow(shell: &Entity<Shell>, cx: &mut App) {
    if !offered(cx) {
        return;
    }
    let follows = cx.observe(shell, |_, cx| refresh(cx));
    let on = shell.read(cx).client.stay_prefs().on;
    let staying = cx.global_mut::<Staying>();
    staying.on = on;
    staying.chat = Some(Chat {
        shell: shell.downgrade(),
        _follows: follows,
    });
    refresh(cx);
}

/// The chat is over. The icon stays and says so: the window may be away.
pub(crate) fn signed_out(cx: &mut App) {
    if offered(cx) {
        cx.global_mut::<Staying>().chat = None;
        refresh(cx);
    }
}

/// Have the icon show how things are, if that changed.
fn refresh(cx: &mut App) {
    let shell = chat(cx);
    let on = cx.global::<Staying>().on;
    let signed_out = || Shows {
        signed_out: true,
        ..Shows::default()
    };
    let shows = on.then(|| shell.map_or_else(signed_out, |s| s.read(cx).by_the_clock()));
    if shows.is_none() && cx.global::<Staying>().away.is_some() {
        // Signed out at the start, or it was chosen that YAPP doesn't stay. Later, as whoever
        // says so may have the window in hand.
        cx.defer(come_back);
    }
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

/// Closing the main `window` was asked for: put it away if YAPP stays. Whether it does; if
/// not, closing it quits. It also quits if the icon turns out to be gone.
pub(crate) fn put_away(window: &Window, cx: &mut App) -> bool {
    let stays = |s: &&Staying| s.on && s.there;
    let staying = cx.try_global::<Staying>().filter(stays);
    let Some(taskbar) = staying.map(|s| s.taskbar.clone()) else {
        return false;
    };
    if chat(cx).is_none() {
        return false;
    }
    let main = Window::window_handle(window);
    cx.spawn(async move |cx| {
        let there = is_there(&*taskbar, cx).await;
        cx.update(|cx| {
            let went = there
                && main
                    .update(cx, |_, window, cx| goes(window, cx))
                    .unwrap_or(false);
            if !went {
                crate::quitting::quit(cx);
            }
        });
    })
    .detach();
    true
}

/// The icon is there, so `window` goes. Not if someone signed out meanwhile.
fn goes(window: &Window, cx: &mut App) -> bool {
    let Some(shell) = chat(cx) else {
        return false;
    };
    let staying = cx.global::<Staying>();
    if staying.away.is_some() {
        return true; // closed twice
    }
    let taskbar = staying.taskbar.clone();
    shell.update(cx, |shell, cx| shell.say_still_here(cx));
    cx.set_global(PutAway::WindowClosed);
    taskbar.hide_window(window, cx);
    let watched = watch(taskbar, cx);
    cx.global_mut::<Staying>().away = Some(watched);
    true
}

/// Windows starts YAPP: its window, which isn't open yet, is away from the start. It comes
/// as soon as it's known that nobody is signed in or that YAPP doesn't stay, and also if the
/// icon doesn't appear in time. Whether it's away: not where there can be no icon.
pub(crate) fn begin_away(cx: &mut App) -> bool {
    let Some(taskbar) = cx.try_global::<Staying>().map(|s| s.taskbar.clone()) else {
        return false;
    };
    let watched = watch(taskbar, cx);
    let staying = cx.global_mut::<Staying>();
    (staying.away, staying.unseen) = (Some(watched), true);
    true
}

/// Have the window come back once the icon is gone for good.
fn watch(taskbar: Rc<dyn Taskbar>, cx: &App) -> Task<()> {
    cx.spawn(async move |cx| {
        let mut missing = 0;
        while missing < MISSING {
            cx.background_executor().timer(LOOK_EVERY).await;
            missing = match is_there(&*taskbar, cx).await {
                true => 0,
                false => missing + 1,
            };
        }
        cx.update(come_back);
    })
}

async fn is_there(taskbar: &dyn Taskbar, cx: &AsyncApp) -> bool {
    let mut answer = taskbar.is_there();
    let mut patience = cx.background_executor().timer(PATIENCE);
    poll_fn(|polled| match Pin::new(&mut answer).poll(polled) {
        Poll::Ready(there) => Poll::Ready(there.unwrap_or(false)),
        Poll::Pending => Pin::new(&mut patience).poll(polled).map(|()| false),
    })
    .await
}

/// The window comes back by itself if it's away: there's no icon to bring it back.
fn come_back(cx: &mut App) {
    let staying = cx.global_mut::<Staying>();
    if staying.away.take().is_none() {
        return;
    }
    log::warn!("no icon by the clock to come back from, so the window is back");
    let taskbar = staying.taskbar.clone();
    // The first time it opens as any app does. GPUI gives it its size only with the keys.
    let in_front = std::mem::take(&mut staying.unseen);
    if let Some(main) = lifecycle::main_window(cx) {
        let _ = main.update(cx, |_, window, cx| {
            taskbar.show_window(window, in_front, cx)
        });
    }
}

/// Show `window`, the main one, where it was and in front.
pub(crate) fn come_forward(window: &mut Window, cx: &mut App) {
    if !offered(cx) {
        return window.activate_window();
    }
    let staying = cx.global_mut::<Staying>();
    (staying.away, staying.unseen) = (None, false);
    let taskbar = staying.taskbar.clone();
    taskbar.show_window(window, true, cx);
}

impl Shell {
    fn by_the_clock(&self) -> Shows {
        let mut channels = self.workspaces.iter().flat_map(|w| &w.channels);
        let mut directs = self.directs.iter();
        Shows {
            signed_out: false,
            news: channels.any(|c| c.mentions > 0)
                || directs.any(|d| self.waits_in(d))
                || !self.client.incoming_calls().is_empty(),
            call: self.your_call(),
        }
    }

    /// The call on this device, if you're in one.
    fn your_call(&self) -> Option<InCall> {
        let channel = self.client.voice_here()?;
        let unheard = self.unheard_because().is_some();
        let press = press_microphone(self.client.voice_choice(), unheard);
        let microphone = match (press, unheard) {
            // Not by the key: it's kept when you go back to an open microphone.
            (MicrophonePress::Mute, false)
                if self.client.voice_input() == VoiceInput::PushToTalk =>
            {
                Microphone::PushToTalk
            }
            (MicrophonePress::Mute, false) => Microphone::Open,
            _ => Microphone::Off,
        };
        let [_, screen, terminal, sound] = self.sending();
        Some(InCall {
            channel,
            microphone,
            press,
            screen,
            terminal,
            sound,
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
