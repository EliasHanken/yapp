//! Notification settings for this device: notifications on or off, whether they show
//! what a message says, and whether calls notify (see `notifications.rs`). A sample on
//! top shows what one would say, worded as the real ones are.

use gpui::{
    Context, Div, FontWeight, IntoElement, ParentElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::{ClientError, NotificationPrefs, StayPrefs};

use super::check::Check;
use super::find::STAYS;
use super::{SettingsPanel, choice_card, preview_frame};
use crate::errors;
use crate::notifications::text;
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
                    .child(calls),
            )
            .child(
                div()
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .child(system_note()),
            )
            .children(
                self.stay_check(cx)
                    .map(|check| choice_card(&t).child(check)),
            )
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
