//! Notification settings for this device: notifications on or off, whether they show
//! what a message says, and whether calls notify (see `notifications.rs`).

use gpui::{Context, IntoElement, ParentElement as _, Styled as _, div, px};
use yapp_client_core::NotificationPrefs;

use super::SettingsPanel;
use super::check::Check;
use crate::errors;
use crate::theme::Theme;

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

impl SettingsPanel {
    fn save_notifications(&mut self, prefs: NotificationPrefs, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_notification_prefs(prefs).await });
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
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(master)
                    .child(previews)
                    .child(calls),
            )
            .child(
                div()
                    .text_size(px(t.size.small))
                    .text_color(c.ink_muted)
                    .child(system_note()),
            )
            .children(self.notifications_result.clone().map(|e| {
                div()
                    .text_size(px(t.size.small))
                    .text_color(c.danger)
                    .child(e)
            }))
    }
}
