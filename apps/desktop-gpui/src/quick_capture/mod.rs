//! Quick capture (docs/plans/2026-12-22-quick-capture.md): from anywhere, send a part of
//! the screen to a channel or a person. ⌘K › "Send part of your screen" starts it, or its
//! shortcut from any app ([`shortcut`]) once that's turned on.
//!
//! [`QuickCapture`] is there while you're signed in ([`begin`], [`end`]) and owns every
//! window of it: an [`overlay`] over each display to choose the part, the [`card`] to
//! choose where it goes, a small [`status`] window with Undo after Send, and the
//! [`notice`]s when there's no picture.
//!
//! The picture stays in this process's memory until the undo time ends: nothing is
//! written to disk or sent before that, and Esc, signing out or quitting drops it.

use std::sync::{Arc, PoisonError};
use std::time::Duration;

use gpui::{
    AnyWindowHandle, App, AppContext as _, Context, DisplayId, Entity, EventEmitter, Global,
    RenderImage, Subscription, Task, Window, WindowHandle,
};
use tokio::sync::broadcast::error::RecvError;
use yapp_client_core::{
    ClientError, ClientEvent, ClientHandle, PictureHold, PictureSent, QuickCapturePrefs,
};
use yapp_domain::ChannelId;
use yapp_media_livekit::capture::CaptureError;
use yapp_media_livekit::capture::still::{Still, StillOf};
use yapp_protocol::http::UserDto;

use crate::appearance;

mod card;
#[cfg(target_os = "macos")]
pub(crate) mod mac;
mod notice;
mod overlay;
mod picture;
mod places;
mod ports;
mod region;
mod shortcut;
mod status;
#[cfg(test)]
mod tests;
#[cfg(windows)]
pub(crate) mod windows;

pub(crate) use card::ICON;
pub(crate) use card::KEY_CONTEXT as CARD_CONTEXT;
use card::{Card, CardEvent, Draft};
use notice::{About, Notice, NoticeEvent};
use overlay::{Number, Overlay, OverlayEvent};
use ports::Floating;
pub(crate) use ports::{Ports, install};
use region::Crop;
use shortcut::Shortcut;
pub(crate) use shortcut::current;
use status::{State, Status, StatusEvent};

/// The time ⌘K has to be off the screen before the picture of it is taken.
const PALETTE_GONE: Duration = Duration::from_millis(200);
/// How long "Sent to …" stays.
const SENT_SHOWN_FOR: Duration = Duration::from_secs(3);
/// How long the shortcut is offered.
const OFFERED_FOR: Duration = Duration::from_secs(20);
/// Where macOS lists the apps that may record the screen.
const SCREEN_RECORDING_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";

/// The one there is while you're signed in.
struct Current(Entity<QuickCapture>);

impl Global for Current {}

/// You signed in with `client`: quick capture is there from now on, if this platform has
/// it.
pub(crate) fn begin(
    client: ClientHandle,
    rt: crate::job::Jobs,
    cx: &mut App,
) -> Option<Entity<QuickCapture>> {
    end(cx);
    let ports = cx.try_global::<Ports>()?.clone();
    let current = cx.new(|cx| QuickCapture::new(client, rt, ports, cx));
    cx.set_global(Current(current.clone()));
    Some(current)
}

/// You're signing out: every window of it closes, the shortcut goes back to other apps,
/// and what isn't sent yet never is.
pub(crate) fn end(cx: &mut App) {
    if cx.has_global::<Current>() {
        let Current(current) = cx.remove_global::<Current>();
        current.update(cx, |q, cx| q.stop(cx));
    }
}

/// Whether there is quick capture now.
pub(crate) fn available(cx: &App) -> bool {
    cx.has_global::<Current>()
}

/// Start a capture from inside the app.
pub(crate) fn start(cx: &mut App) {
    if let Some(Current(current)) = cx.try_global::<Current>() {
        current
            .clone()
            .update(cx, |q, cx| q.press(PALETTE_GONE, cx));
    }
}

/// What it asks of the main window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuickCaptureEvent {
    /// Open this channel or conversation, in front.
    Show(ChannelId),
}

/// What's on screen of a capture not sent yet. One at a time.
enum Stage {
    Idle,
    /// Taking the pictures, or making the file.
    Working,
    Notice(AnyWindowHandle),
    /// An overlay on each display.
    Choosing(Vec<Shot>),
    Card {
        window: AnyWindowHandle,
        card: Entity<Card>,
    },
}

/// A display and the picture on its overlay.
struct Shot {
    window: AnyWindowHandle,
    display: DisplayId,
    image: Arc<RenderImage>,
}

/// A capture after Send, until its window closes.
struct Sending {
    id: u64,
    draft: Draft,
    display: DisplayId,
    hold: PictureHold,
    status: Entity<Status>,
    /// `None` while it opens.
    window: Option<AnyWindowHandle>,
    /// Its place in the corner, counted up.
    slot: usize,
}

pub(crate) struct QuickCapture {
    client: ClientHandle,
    rt: crate::job::Jobs,
    ports: Ports,
    floating: Floating,
    prefs: QuickCapturePrefs,
    stage: Stage,
    /// Counts what `stage` went through, so what was started for an earlier one is
    /// thrown away when it arrives.
    turn: u64,
    sending: Vec<Sending>,
    next_id: u64,
    /// The people you share a workspace with, as last heard.
    people: Vec<UserDto>,
    /// Take the picture once macOS allows it: a capture was asked for, not only the
    /// shortcut.
    take_when_allowed: bool,
    shortcut: Shortcut,
    _displays: Subscription,
    _sleep: Subscription,
    _events: Task<()>,
}

impl EventEmitter<QuickCaptureEvent> for QuickCapture {}

impl QuickCapture {
    fn new(
        client: ClientHandle,
        rt: crate::job::Jobs,
        ports: Ports,
        cx: &mut Context<Self>,
    ) -> Self {
        let this = cx.weak_entity();
        // A display that came, went or changed: the pictures no longer fit them.
        let displays = cx.observe_displays({
            let this = this.clone();
            move |_, cx| {
                let _ = this.update(cx, |q, cx| q.stop_choosing(cx));
            }
        });
        let sleep = cx.on_system_sleep(move |cx| {
            let _ = this.update(cx, |q, cx| q.stop_choosing(cx));
        });
        let mut capture = QuickCapture {
            shortcut: Shortcut::new(cx),
            take_when_allowed: false,
            _events: Self::follow(&client, cx),
            prefs: client.quick_capture_prefs(),
            client,
            rt,
            floating: Floating::new(&ports),
            ports,
            stage: Stage::Idle,
            turn: 0,
            sending: Vec::new(),
            next_id: 0,
            people: Vec::new(),
            _displays: displays,
            _sleep: sleep,
        };
        capture.register_shortcut(cx);
        capture
    }

    /// Keep the card right about the connection, where you can write and who sees it.
    fn follow(client: &ClientHandle, cx: &mut Context<Self>) -> Task<()> {
        let mut events = client.events();
        cx.spawn(async move |this, cx| {
            loop {
                match events.recv().await {
                    Ok(
                        ClientEvent::Connection(_)
                        | ClientEvent::ChannelsChanged
                        | ClientEvent::BlocksChanged
                        | ClientEvent::ShareChanged,
                    )
                    | Err(RecvError::Lagged(_)) => {}
                    Ok(_) => continue,
                    Err(RecvError::Closed) => return,
                }
                let refreshed = this.update(cx, |q, cx| {
                    if let Stage::Card { card, .. } = &q.stage {
                        card.update(cx, |c, cx| c.refresh(cx));
                    }
                });
                if refreshed.is_err() {
                    return;
                }
            }
        })
    }

    /// The shortcut, or its command: start a capture `after` a moment, or bring the one
    /// begun to the front, as it was.
    pub(crate) fn press(&mut self, after: Duration, cx: &mut Context<Self>) {
        let begun = match &self.stage {
            Stage::Idle => {
                return match (self.ports.stills.permitted(), self.prefs.asked) {
                    (true, _) => self.take(after, cx),
                    (false, false) => {
                        self.take_when_allowed = true;
                        self.notice(About::Asking, cx)
                    }
                    (false, true) => self.refused(cx),
                };
            }
            Stage::Working => return,
            Stage::Notice(window) | Stage::Card { window, .. } => *window,
            Stage::Choosing(shots) => match shots.first() {
                Some(shot) => shot.window,
                None => return,
            },
        };
        let floating = self.floating.clone();
        let _ = begun.update(cx, |_, window, _| {
            floating.show(window);
            window.activate_window();
        });
    }

    /// The next stage: whatever was started for the last one counts no more.
    fn turn_to(&mut self, stage: Stage) -> Stage {
        self.turn += 1;
        std::mem::replace(&mut self.stage, stage)
    }

    /// Close the windows of the stage and drop its picture.
    fn clear(&mut self, cx: &mut Context<Self>) {
        match self.turn_to(Stage::Idle) {
            Stage::Idle | Stage::Working => {}
            Stage::Notice(window) | Stage::Card { window, .. } => close(window, cx),
            Stage::Choosing(shots) => close_shots(shots, cx),
        }
    }

    /// Stop while the picture is only being chosen: a card already open stays.
    fn stop_choosing(&mut self, cx: &mut Context<Self>) {
        if matches!(self.stage, Stage::Working | Stage::Choosing(_)) {
            self.clear(cx);
        }
    }

    /// Signing out: nothing more of it, on screen or on its way.
    fn stop(&mut self, cx: &mut Context<Self>) {
        self.clear(cx);
        self.shortcut.give_back();
        for sending in std::mem::take(&mut self.sending) {
            sending.hold.stop();
            if let Some(window) = sending.window {
                close(window, cx);
            }
        }
    }

    /// Open the window of the stage just begun with `build`, on `display`.
    fn open_stage<V: gpui::Render>(
        &mut self,
        display: DisplayId,
        size: gpui::Size<gpui::Pixels>,
        build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
        opened: impl FnOnce(&mut Self, WindowHandle<V>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.turn_to(Stage::Working);
        let turn = self.turn;
        let bounds = gpui::Bounds::centered(Some(display), size, cx);
        let floating = self.floating.clone();
        let window = cx.open_window(
            ports::window_options(display, bounds, true),
            move |window, cx| {
                floating.show(window);
                build(window, cx)
            },
        );
        cx.spawn(async move |this, cx| {
            let window = match window.await {
                Ok(window) => window,
                Err(e) => {
                    log::error!("a quick capture window didn't open: {e:#}");
                    let _ = this.update(cx, |q, cx| {
                        if q.turn == turn {
                            q.clear(cx);
                        }
                    });
                    return;
                }
            };
            cx.update(|cx| ports::at_size(&window, size, cx));
            let kept = this.update(cx, |q, cx| {
                let wanted = q.turn == turn;
                if wanted {
                    opened(q, window, cx);
                }
                wanted
            });
            if !kept.unwrap_or(false) {
                cx.update(|cx| close(window.into(), cx));
            }
        })
        .detach();
    }

    fn refused(&mut self, cx: &mut Context<Self>) {
        let shortcut = self.prefs.shortcut;
        self.notice(About::Refused { shortcut }, cx)
    }

    fn notice(&mut self, about: About, cx: &mut Context<Self>) {
        self.clear(cx);
        let Some(display) = cx.primary_display().map(|d| d.id()) else {
            return;
        };
        self.open_stage(
            display,
            notice::SIZE,
            move |window, cx| {
                let theme = appearance::theme(window, cx);
                cx.new(|cx| Notice::new(about, theme, window, cx))
            },
            |q, window, cx| {
                q.stage = Stage::Notice(window.into());
                if let Ok(notice) = window.entity(cx) {
                    cx.subscribe(&notice, |q, _, event: &NoticeEvent, cx| {
                        q.noticed(event, cx)
                    })
                    .detach();
                }
            },
            cx,
        );
    }

    fn noticed(&mut self, event: &NoticeEvent, cx: &mut Context<Self>) {
        self.clear(cx);
        match event {
            NoticeEvent::Close => {}
            NoticeEvent::TurnShortcutOff => self.turn_shortcut(false, cx),
            NoticeEvent::OpenSystemSettings => cx.open_url(SCREEN_RECORDING_SETTINGS),
            NoticeEvent::Ask => {
                self.prefs.asked = true;
                self.keep_prefs();
                self.ports.stills.ask();
                // Allowed at once when it already was, for another copy of the app.
                if self.ports.stills.permitted() && self.take_when_allowed {
                    self.take(Duration::ZERO, cx);
                }
            }
        }
    }

    fn keep_prefs(&self) {
        let (client, prefs) = (self.client.clone(), self.prefs.clone());
        // Detached on purpose: signing out right after still keeps it.
        drop(self.rt.spawn(async move {
            if let Err(e) = client.set_quick_capture_prefs(&prefs).await {
                log::warn!("couldn't keep the quick capture settings: {e}");
            }
        }));
    }

    /// Take a picture of every display, then cover each with its own.
    fn take(&mut self, after: Duration, cx: &mut Context<Self>) {
        if let Err(e) = self.client.ensure_not_trying_out() {
            let why = crate::errors::sentence(&e.to_string());
            return self.notice(About::Failed(why.into()), cx);
        }
        self.turn_to(Stage::Working);
        let turn = self.turn;
        let displays = cx.displays();
        let wanted: Vec<StillOf> = (displays.iter())
            .map(|d| {
                let size = d.bounds().size;
                StillOf {
                    display: d.id().into(),
                    width: size.width.into(),
                    height: size.height.into(),
                }
            })
            .collect();
        self.ask_for_people(cx);
        let stills = self.ports.stills.clone();
        let ours = self.floating.numbers();
        let background = cx.background_executor().clone();
        let taking = cx.background_executor().spawn(async move {
            if !after.is_zero() {
                background.timer(after).await;
            }
            // As late as possible: a note may have opened meanwhile.
            let ours = (ours.lock().unwrap_or_else(PoisonError::into_inner)).clone();
            let taken = stills.stills(&wanted, &ours)?;
            Ok(taken.into_iter().map(drawable).collect::<Vec<_>>())
        });
        cx.spawn(async move |this, cx| {
            let taken = taking.await;
            let _ = this.update(cx, |q, cx| {
                if q.turn != turn {
                    return;
                }
                match taken {
                    Ok(taken) => q.cover(taken, cx),
                    Err(CaptureError::NotPermitted) => q.refused(cx),
                    Err(e) => {
                        let why = crate::errors::sentence(&e.to_string());
                        q.notice(About::Failed(why.into()), cx)
                    }
                }
            });
        })
        .detach();
    }

    /// An overlay on each display, the main one with the keyboard.
    fn cover(&mut self, taken: Vec<(DisplayId, Drawn)>, cx: &mut Context<Self>) {
        let turn = self.turn;
        let main = cx.primary_display().map(|d| d.id());
        let sizes: Vec<_> = (cx.displays().iter())
            .map(|d| (d.id(), d.bounds().size))
            .collect();
        let of = taken.len();
        let mut opening: Vec<_> = (taken.into_iter().enumerate())
            .filter_map(|(ix, (display, drawn))| {
                let (_, size) = sizes.iter().find(|(id, _)| *id == display)?;
                Some((Number { this: ix + 1, of }, display, drawn, *size))
            })
            .collect();
        // The last one opened gets the keyboard.
        opening.sort_by_key(|(_, display, ..)| Some(*display) == main);
        let cover = self.ports.cover;
        let floating = self.floating.clone();
        cx.spawn(async move |this, cx| {
            let mut shots = Vec::new();
            for (number, display, drawn, size) in opening {
                let Drawn { image, still } = drawn;
                let shown = image.clone();
                let owner = this.clone();
                let bounds = gpui::Bounds::new(gpui::Point::default(), size);
                let floating = floating.clone();
                let window = cx.update(|cx| {
                    cx.open_window(
                        ports::window_options(display, bounds, true),
                        move |window, cx| {
                            floating.show(window);
                            let theme = appearance::theme(window, cx);
                            let overlay =
                                cx.new(|cx| Overlay::new(shown, still, number, theme, window, cx));
                            let _ = owner.update(cx, |_, cx| {
                                cx.subscribe(&overlay, move |q, _, event, cx| {
                                    q.chose(display, *event, cx)
                                })
                                .detach();
                            });
                            overlay
                        },
                    )
                });
                match window.await {
                    Ok(window) => {
                        let spread = window.update(cx, |_, window, _| cover(window));
                        if let Ok(Some(spread)) = spread {
                            spread();
                            // Windows lets us take the keyboard only until the next key goes up
                            // or down, and the keys of the shortcut went up while the picture
                            // was taken. Asked for again, it's given.
                            if Some(display) == main {
                                let _ = window.update(cx, |_, window, _| window.activate_window());
                            }
                        }
                        shots.push(Shot {
                            window: window.into(),
                            display,
                            image,
                        })
                    }
                    Err(e) => log::error!("a quick capture overlay didn't open: {e:#}"),
                }
            }
            // The main display first: a second press goes back to it.
            shots.reverse();
            let mut left = Some(shots);
            let _ = this.update(cx, |q, cx| {
                if q.turn != turn {
                    return;
                }
                match left.take() {
                    Some(shots) if !shots.is_empty() => q.stage = Stage::Choosing(shots),
                    _ => q.clear(cx),
                }
            });
            if let Some(shots) = left {
                cx.update(|cx| close_shots(shots, cx));
            }
        })
        .detach();
    }

    /// Something was decided on the overlay of `display`.
    fn chose(&mut self, display: DisplayId, event: OverlayEvent, cx: &mut Context<Self>) {
        match event {
            OverlayEvent::Cancel => self.stop_choosing(cx),
            OverlayEvent::Take(part) => self.cut(display, part, cx),
            OverlayEvent::NextDisplay => {
                let Stage::Choosing(shots) = &self.stage else {
                    return;
                };
                let here = shots.iter().position(|s| s.display == display);
                let next = here.and_then(|ix| shots.get((ix + 1) % shots.len()));
                if let Some(next) = next {
                    let _ = next
                        .window
                        .update(cx, |_, window, _| window.activate_window());
                }
            }
            OverlayEvent::UndoLast => {
                let last = (self.sending.iter().rev())
                    .find(|s| {
                        matches!(
                            s.status.read(cx).state(),
                            State::Held | State::NotSent(_) | State::Unsure
                        )
                    })
                    .map(|s| s.id);
                if let Some(id) = last {
                    self.stop_choosing(cx);
                    self.undo(id, cx);
                }
            }
        }
    }

    /// Make the file of `part` of a display's picture, then ask where it goes.
    fn cut(&mut self, display: DisplayId, part: Crop, cx: &mut Context<Self>) {
        let Stage::Choosing(shots) = self.turn_to(Stage::Working) else {
            return self.clear(cx);
        };
        let turn = self.turn;
        let image = (shots.iter())
            .find(|s| s.display == display)
            .map(|s| s.image.clone());
        close_shots(shots, cx);
        let Some(image) = image else {
            return self.clear(cx);
        };
        let at = jiff::Zoned::now().datetime();
        let making = cx.background_executor().spawn(async move {
            let width = u32::from(image.size(0).width);
            let pixels = image.as_bytes(0).unwrap_or_default();
            picture::capture(pixels, width, part, &at)
        });
        cx.spawn(async move |this, cx| {
            let made = making.await;
            let _ = this.update(cx, |q, cx| {
                if q.turn != turn {
                    return;
                }
                let (client, people) = (q.client.clone(), q.people.clone());
                match made {
                    Ok(capture) => q.open_card(
                        display,
                        move |theme, window, cx| {
                            Card::new(client, capture, people, theme, window, cx)
                        },
                        cx,
                    ),
                    Err(e) => {
                        let why = crate::errors::sentence(&e.to_string());
                        q.notice(About::Failed(why.into()), cx)
                    }
                }
            });
        })
        .detach();
    }

    fn open_card(
        &mut self,
        display: DisplayId,
        build: impl FnOnce(crate::theme::Theme, &mut Window, &mut Context<Card>) -> Card + 'static,
        cx: &mut Context<Self>,
    ) {
        self.open_stage(
            display,
            card::SIZE,
            move |window, cx| {
                let theme = appearance::theme(window, cx);
                cx.new(|cx| build(theme, window, cx))
            },
            move |q, window, cx| {
                let Ok(card) = window.entity(cx) else {
                    return;
                };
                cx.subscribe(&card, move |q, _, event: &CardEvent, cx| match event {
                    CardEvent::Discard => q.clear(cx),
                    CardEvent::Send(draft) => {
                        q.clear(cx);
                        q.send(draft.clone(), display, cx);
                    }
                })
                .detach();
                // People may have come in while it opened.
                let people = q.people.clone();
                card.update(cx, |c, cx| c.set_people(people, cx));
                q.stage = Stage::Card {
                    window: window.into(),
                    card,
                };
            },
            cx,
        );
    }

    /// Who you could write to, fresh for the card. Without an answer (offline) it offers
    /// those heard of before.
    fn ask_for_people(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let asking = self.rt.spawn(async move { client.people().await });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(mut people)) = asking.await else {
                return;
            };
            let _ = this.update(cx, |q, cx| {
                let you = q.client.user_id();
                people.retain(|p| p.id != you);
                q.people = people;
                if let Stage::Card { card, .. } = &q.stage {
                    let people = q.people.clone();
                    card.update(cx, |c, cx| c.set_people(people, cx));
                }
            });
        })
        .detach();
    }

    /// Hold `draft` for this device's undo time, then send it; the corner of `display`
    /// says how it goes.
    fn send(&mut self, draft: Draft, display: DisplayId, cx: &mut Context<Self>) {
        let undo_for = self.client.undo_send().hold().unwrap_or_default();
        let state = match undo_for.is_zero() {
            true => State::Going,
            false => State::Held,
        };
        let id = self.show_status(draft.clone(), display, state, cx);
        let Some(sending) = self.sending.last() else {
            return;
        };
        let (client, undo) = (self.client.clone(), sending.hold.clone());
        let job = self.rt.spawn(async move {
            let Draft {
                capture,
                place,
                text,
            } = draft;
            client
                .send_picture(place.to, &capture.file, &text, undo_for, &undo)
                .await
        });
        let timer = cx.background_executor().timer(undo_for);
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |q, cx| {
                q.set_status(id, State::Going, |now| *now == State::Held, cx)
            });
            let done = job.await.unwrap_or(Err(ClientError::Closed));
            let _ = this.update(cx, |q, cx| q.sent(id, done, cx));
        })
        .detach();
    }

    /// A window in the corner of `display` about `draft`.
    fn show_status(
        &mut self,
        draft: Draft,
        display: DisplayId,
        state: State,
        cx: &mut Context<Self>,
    ) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        let slot = (0..)
            .find(|slot| self.sending.iter().all(|s| s.slot != *slot))
            .unwrap_or_default();
        let to = draft.place.in_full();
        // Its own theme comes with its window.
        let theme = crate::theme::Theme::load(false);
        let status = cx.new(|cx| Status::new(to, state, theme, cx));
        cx.subscribe(&status, move |q, _, event: &StatusEvent, cx| match event {
            StatusEvent::Undo | StatusEvent::Open => q.undo(id, cx),
            StatusEvent::Discard => q.forget(id, cx),
            StatusEvent::TurnShortcutOn => {
                q.forget(id, cx);
                q.turn_shortcut(true, cx);
            }
            StatusEvent::Show(channel) => {
                cx.emit(QuickCaptureEvent::Show(*channel));
                q.forget(id, cx);
            }
        })
        .detach();
        self.sending.push(Sending {
            id,
            draft,
            display,
            hold: PictureHold::default(),
            status: status.clone(),
            window: None,
            slot,
        });
        let Some(on) = cx.find_display(display).or_else(|| cx.primary_display()) else {
            return id;
        };
        let bounds = ports::corner(&*on, status::SIZE, slot);
        let floating = self.floating.clone();
        let window = cx.open_window(
            // Without the keyboard: you're back in the app you were in.
            ports::window_options(on.id(), bounds, false),
            move |window, cx| {
                floating.show(window);
                let theme = appearance::theme(window, cx);
                status.update(cx, |s, cx| s.set_theme(theme, cx));
                status
            },
        );
        cx.spawn(async move |this, cx| {
            let window = match window.await {
                Ok(window) => window,
                Err(e) => return log::error!("a quick capture note didn't open: {e:#}"),
            };
            cx.update(|cx| ports::at_size(&window, status::SIZE, cx));
            let window = window.into();
            let kept = this.update(cx, |q, _| {
                let sending = q.sending.iter_mut().find(|s| s.id == id);
                sending.map(|s| s.window = Some(window)).is_some()
            });
            if !kept.unwrap_or(false) {
                cx.update(|cx| close(window, cx));
            }
        })
        .detach();
        id
    }

    /// Say `state` about `id`, if what it says now passes `when`.
    fn set_status(
        &mut self,
        id: u64,
        state: State,
        when: impl FnOnce(&State) -> bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(sending) = self.sending.iter().find(|s| s.id == id) {
            sending.status.update(cx, |s, cx| {
                if when(s.state()) {
                    s.set(state, cx);
                }
            });
        }
    }

    /// The end of a send: it's there, or why not. A failure stays until it's opened or
    /// discarded, with the picture; so does not knowing.
    fn sent(&mut self, id: u64, done: Result<PictureSent, ClientError>, cx: &mut Context<Self>) {
        match done {
            // Undo already saw to it.
            Ok(PictureSent::TakenBack) => {}
            Err(ClientError::MaybeSent) => self.set_status(id, State::Unsure, |_| true, cx),
            Ok(PictureSent::In(channel)) => {
                self.set_status(id, State::Sent(channel), |_| true, cx);
                let timer = cx.background_executor().timer(SENT_SHOWN_FOR);
                cx.spawn(async move |this, cx| {
                    timer.await;
                    let offered = this.update(cx, |q, cx| match q.offer() {
                        Some(offer) => {
                            q.set_status(id, offer, |_| true, cx);
                            true
                        }
                        None => {
                            q.forget(id, cx);
                            false
                        }
                    });
                    if matches!(offered, Ok(true)) {
                        cx.background_executor().timer(OFFERED_FOR).await;
                        let _ = this.update(cx, |q, cx| q.forget(id, cx));
                    }
                })
                .detach();
            }
            Err(e) => {
                let why = crate::errors::user_message(&e, &self.client.server_host());
                self.set_status(id, State::NotSent(why.into()), |_| true, cx);
            }
        }
    }

    /// Open the card on `id` again: taken back in time, or it couldn't be sent. Another
    /// capture's card stays in front, and this one waits in its corner.
    fn undo(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(sending) = self.sending.iter().find(|s| s.id == id) else {
            return;
        };
        let failed = matches!(
            sending.status.read(cx).state(),
            State::NotSent(_) | State::Unsure
        );
        if !failed && !sending.hold.take_back() {
            // On its way since the click: the note says so in a moment.
            return;
        }
        if !matches!(self.stage, Stage::Idle) {
            let waits = "You took it back. Open it when you're done with the other one.";
            self.set_status(id, State::NotSent(waits.into()), |_| !failed, cx);
            return self.press(Duration::ZERO, cx);
        }
        let (draft, display) = (sending.draft.clone(), sending.display);
        self.forget(id, cx);
        let (client, people) = (self.client.clone(), self.people.clone());
        self.open_card(
            display,
            move |theme, window, cx| Card::again(client, draft, people, theme, window, cx),
            cx,
        );
    }

    /// Close the note about `id` and drop its picture.
    fn forget(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(ix) = self.sending.iter().position(|s| s.id == id)
            && let Some(window) = self.sending.remove(ix).window
        {
            close(window, cx);
        }
    }
}

/// A still as GPUI draws it, and its size in pixels.
struct Drawn {
    image: Arc<RenderImage>,
    still: (u32, u32),
}

fn drawable(still: Still) -> (DisplayId, Drawn) {
    let size = (still.width, still.height);
    // The pixels become the image as they are, without a copy. A still is always whole;
    // one that isn't would show as nothing rather than crash.
    let buffer = image::RgbaImage::from_raw(still.width, still.height, still.bgra);
    let frame = image::Frame::new(buffer.unwrap_or_default());
    (
        still.display.into(),
        Drawn {
            image: Arc::new(RenderImage::new(vec![frame])),
            still: size,
        },
    )
}

/// Close `window`, if it's still there.
fn close(window: AnyWindowHandle, cx: &mut App) {
    let _ = window.update(cx, |_, window, _| window.remove_window());
}

/// Close the overlays and let go of their pictures, 60 MB each on a 5K display.
fn close_shots(shots: Vec<Shot>, cx: &mut App) {
    for shot in shots {
        close(shot.window, cx);
        cx.drop_image(shot.image, None);
    }
}
