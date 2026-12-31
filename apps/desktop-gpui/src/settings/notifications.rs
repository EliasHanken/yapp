//! Notification settings for this device: notifications on or off, whether they show
//! what a message says, and whether calls notify (see `notifications.rs`). A sample on
//! top shows what one would say, worded as the real ones are. And when a screen reader says
//! new messages (`news_said.rs`).

use gpui::{
    Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::{ClientError, ClientHandle, NotificationPrefs, SayMessages, StayPrefs};
use yapp_domain::ChannelId;

use super::check::Check;
use super::find::{ROOM_BELLS, SAY_MESSAGES, STARTS, STAYS};
use super::{SettingsPanel, choice_card, helper_text, preview_frame, section};
use crate::errors;
use crate::form;
use crate::notifications::text;
use crate::segmented::{segment, segmented};
use crate::startup::{self, Starts};
use crate::staying;
use crate::theme::Theme;
use crate::ui::problem::problem;

/// Where the system keeps its own say over YAPP's notifications.
fn system_note() -> &'static str {
    if cfg!(target_os = "macos") {
        "macOS asks once whether YAPP may notify you. If none appear, allow YAPP in System Settings → Notifications."
    } else if cfg!(target_os = "windows") {
        "If none appear, allow YAPP in Windows Settings → System → Notifications."
    } else {
        "Notifications go to your desktop's notification service."
    }
}

/// The sample message notification with `prefs`: its title and body, as a real one
/// would say them; none while notifications are off.
fn sample_alert(prefs: NotificationPrefs) -> Option<(String, String)> {
    if !prefs.on {
        return None;
    }
    let place = text::Where::Channel {
        name: "general".into(),
        workspace: "Friends".into(),
    };
    let said = text::Content {
        text: "Are you around for a quick call?".into(),
        ..text::Content::default()
    };
    Some((
        text::title("Mira", &place),
        text::body(&said, false, prefs.previews),
    ))
}

/// The sample call notification with `prefs`: none while notifications or calls are off.
fn sample_call(prefs: NotificationPrefs) -> Option<(String, String)> {
    (prefs.on && prefs.calls).then(|| text::ring("Mira", None))
}

/// What each choice of when to say new messages is called.
fn say_label(choice: SayMessages) -> &'static str {
    match choice {
        SayMessages::Always => "Always",
        SayMessages::NotInCall => "Not in a call",
        SayMessages::Never => "Never",
    }
}

/// A voice room you have a bell on.
pub(super) struct BelledRoom {
    id: ChannelId,
    name: String,
    workspace: String,
}

/// The rooms you have a bell on and can see, in the order of your lists.
pub(super) fn room_bells(client: &ClientHandle) -> Vec<BelledRoom> {
    let bells = client.room_bells();
    if bells.is_empty() {
        return Vec::new();
    }
    let workspaces = client.workspaces().unwrap_or_default().into_iter();
    let rooms = workspaces.flat_map(|w| {
        let there = (w.channels.into_iter()).filter(|c| bells.contains(&c.id));
        let rooms = there.map(|c| BelledRoom {
            id: c.id,
            name: c.name,
            workspace: w.name.clone(),
        });
        rooms.collect::<Vec<_>>()
    });
    rooms.collect()
}

/// One sample notification, drawn as a small card like the system's.
fn alert((title, body): (String, String), t: &Theme) -> Div {
    let c = t.colors;
    div()
        .flex()
        .items_center()
        .gap(Theme::space(3))
        .p(Theme::space(3))
        .rounded(px(t.radius.lg))
        .border_1()
        .border_color(c.line)
        .bg(c.panel)
        .shadow_sm()
        .child(
            div()
                .flex_none()
                .size(px(28.0))
                .rounded(px(t.radius.md))
                .bg(c.accent_strong)
                .flex()
                .items_center()
                .justify_center()
                .text_color(c.on_strong)
                .font_weight(FontWeight::SEMIBOLD)
                .child("Y"),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(div().truncate().text_color(c.soft).child(body)),
        )
}

impl SettingsPanel {
    fn save_notifications(&mut self, prefs: NotificationPrefs, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.save_for_device(
            async move { client.set_notification_prefs(prefs).await },
            cx,
        );
    }

    fn save_for_device(
        &mut self,
        saving: impl Future<Output = Result<(), ClientError>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let job = self.rt.spawn(saving);
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.notifications_result = match done {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some(errors::user_message(&e, "this device")),
                    Err(e) => Some(format!("Couldn't save that: {e}")),
                };
                cx.notify();
            });
        }));
    }

    /// A row that turns one of the notification settings on or off.
    fn notification_check(
        &self,
        check: Check,
        change: impl Fn(&mut NotificationPrefs, bool) + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        self.check_row(
            check,
            move |this, on, cx| {
                let mut prefs = this.client.notification_prefs();
                change(&mut prefs, on);
                this.save_notifications(prefs, cx);
            },
            cx,
        )
    }

    /// When a screen reader says what comes to the open channel.
    fn render_say_messages(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let current = self.client.notification_prefs().say_messages;
        let choices = SayMessages::ALL.map(|choice| {
            let label = say_label(choice);
            let id = SharedString::from(format!("say-messages-{label}"));
            segment(id, label, choice == current, &t)
                .debug_selector(|| format!("say-messages-{label}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let prefs = NotificationPrefs {
                        say_messages: choice,
                        ..this.client.notification_prefs()
                    };
                    this.save_notifications(prefs, cx);
                }))
        });
        let what = "For a screen reader: it says what comes to the channel you have open. Muted \
                    channels and Do Not Disturb stay quiet. That something went wrong, or wasn't \
                    sent, is always said. While you share your computer's sound, others may hear \
                    it too.";
        let strip = segmented("say-messages", SAY_MESSAGES, &t).children(choices);
        section(&t, SAY_MESSAGES)
            .child(div().max_w(px(360.0)).child(strip))
            .child(helper_text(what, &t))
    }

    fn take_bell_off(&mut self, room: ChannelId, window: &mut Window, cx: &mut Context<Self>) {
        let done = self.client.set_room_bell(room, false);
        self.notifications_result = done.err().map(|e| errors::user_message(&e, "this device"));
        window.focus(&self.before_bells, cx);
        cx.notify();
    }

    /// The voice rooms you have a bell on, each with a way to turn it off; nothing while
    /// there are none.
    fn render_room_bells(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let bells = room_bells(&self.client);
        if bells.is_empty() {
            return None;
        }
        let t = self.theme;
        let c = t.colors;
        let rows = bells.into_iter().map(|bell| {
            let (room, name) = (bell.id, bell.name);
            let off = form::link(
                SharedString::from(format!("bell-off-{room}")),
                "Turn off",
                c.accent_text,
                &t,
            )
            .debug_selector(|| format!("bell-off-{name}"))
            .aria_label(format!("Turn off the bell on {name}, {}", bell.workspace))
            .on_click(cx.listener(move |this, _, window, cx| this.take_bell_off(room, window, cx)));
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(Theme::space(3))
                .text_size(px(t.size.small))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .gap(Theme::space(2))
                        .child(div().truncate().font_weight(FontWeight::MEDIUM).child(name))
                        .child(div().truncate().text_color(c.muted).child(bell.workspace)),
                )
                .child(off.flex_none())
        });
        let what = "You're told when someone comes into one of these while it's empty. \
                    That's kept on this computer, and nobody else can see it.";
        Some(
            section(&t, ROOM_BELLS)
                .children(rows)
                .child(helper_text(what, &t)),
        )
    }

    pub(super) fn choose_to_stay(&mut self, on: bool, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let prefs = StayPrefs {
            on,
            ..client.stay_prefs()
        };
        self.save_for_device(async move { client.set_stay_prefs(prefs).await }, cx);
        staying::chosen(on, cx);
    }

    /// Whether YAPP stays when its window is closed; nothing where it can't.
    fn stay_check(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        staying::offered(cx).then(|| {
            let check = Check {
                id: "stay-on",
                label: STAYS,
                detail: "YAPP stays as an icon by the clock, so messages and calls still reach you. \
                         Off: closing the window quits YAPP.",
                checked: self.client.stay_prefs().on,
                enabled: true,
            };
            self.check_row(
                check,
                |this, on, cx| this.choose_to_stay(on, cx),
                cx,
            )
        })
    }

    pub(super) fn choose_to_start(&mut self, on: bool, cx: &mut Context<Self>) {
        let done = startup::choose(on, cx);
        self.notifications_result =
            (done.err()).map(|e| format!("Couldn't change what starts with Windows: {e}"));
        cx.notify();
    }

    /// Whether YAPP starts with Windows; nothing where it can't. What was turned off in
    /// Windows' own settings can only be turned on there.
    fn start_check(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let starts = startup::starts(cx)?;
        let detail = match starts {
            Starts::OffInWindows => {
                "You turned this off in Windows. Turn YAPP on in Windows Settings → Apps → \
                 Startup to have it back."
            }
            Starts::Yes | Starts::No => {
                "It starts as an icon by the clock, without opening its window. If YAPP doesn't \
                 keep running there, its window opens."
            }
        };
        let check = Check {
            id: "start-with-windows",
            label: STARTS,
            detail,
            checked: starts == Starts::Yes,
            enabled: starts != Starts::OffInWindows,
        };
        Some(self.check_row(check, |this, on, cx| this.choose_to_start(on, cx), cx))
    }

    pub(super) fn render_notifications(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let prefs = self.client.notification_prefs();
        let master = self.notification_check(
            Check {
                id: "notifications-on",
                label: "Show notifications",
                detail: "Direct messages, mentions of you and calls, while you aren't looking. Do Not Disturb holds them.",
                checked: prefs.on,
                enabled: true,
            },
            |p, on| p.on = on,
            cx,
        );
        let previews = self.notification_check(
            Check {
                id: "notifications-previews",
                label: "Show message text in notifications",
                detail: "Off: they say only who wrote and where.",
                checked: prefs.previews,
                enabled: prefs.on,
            },
            |p, on| p.previews = on,
            cx,
        );
        let calls = self.notification_check(
            Check {
                id: "notifications-calls",
                label: "Calls",
                detail: "Someone calling you, with Answer and Decline.",
                checked: prefs.calls,
                enabled: prefs.on,
            },
            |p, on| p.calls = on,
            cx,
        );
        let message = sample_alert(prefs);
        let label = match &message {
            Some((title, body)) => format!("Sample notification: {title}, {body}"),
            None => "Sample notification: Notifications are off".to_owned(),
        };
        let off = message.is_none();
        let sample = preview_frame("notifications-preview", label, &t)
            .children(message.map(|m| alert(m, &t)))
            .children(sample_call(prefs).map(|m| alert(m, &t)))
            .when(off, |d| {
                d.child(
                    div()
                        .text_size(px(t.size.small))
                        .text_color(c.muted)
                        .child("Notifications are off: nothing pops up."),
                )
            });
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .child(sample)
            .child(
                choice_card(&t)
                    .gap(px(2.0))
                    .child(master)
                    .child(previews)
                    .child(calls)
                    .child(div().absolute().size_0().track_focus(&self.before_bells)),
            )
            .children(self.render_room_bells(cx))
            .child(
                div()
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .child(system_note()),
            )
            .children({
                let (stay, start) = (self.stay_check(cx), self.start_check(cx));
                let any = stay.is_some() || start.is_some();
                any.then(|| choice_card(&t).gap(px(2.0)).children(stay).children(start))
            })
            .child(self.render_say_messages(cx))
            .children(
                self.notifications_result
                    .clone()
                    .map(|e| problem(e, &t).text_size(px(t.size.small))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prefs(on: bool, previews: bool, calls: bool) -> NotificationPrefs {
        NotificationPrefs {
            on,
            previews,
            calls,
            ..NotificationPrefs::default()
        }
    }

    #[test]
    fn the_sample_alert_follows_the_options() {
        let title = "Mira in #general (Friends)".to_owned();
        assert_eq!(
            sample_alert(prefs(true, true, true)),
            Some((title.clone(), "Are you around for a quick call?".into()))
        );
        assert_eq!(
            sample_alert(prefs(true, false, true)),
            Some((title, "New message".into())),
            "previews off: only who and where"
        );
        assert_eq!(sample_alert(prefs(false, true, true)), None);
    }

    #[test]
    fn the_sample_call_shows_only_while_calls_notify() {
        assert_eq!(
            sample_call(prefs(true, true, true)),
            Some(("Mira is calling you".into(), "Voice call".into()))
        );
        assert_eq!(sample_call(prefs(true, true, false)), None);
        assert_eq!(sample_call(prefs(false, true, true)), None);
    }
}
