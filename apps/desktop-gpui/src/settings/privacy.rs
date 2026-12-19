//! Privacy on this device (beta slice 8): whether crash reports are sent, the reports
//! waiting and exactly what they hold, with Send and Delete. The switch is the same
//! setting as the after-crash sheet's "Always send crash reports": on is "always", off
//! is "never" (and the sheet stops asking). Development builds also get "Crash now
//! (dev)" to try it out.

use std::time::SystemTime;

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::crash_reports::Delivery;
use yapp_crash::store::{Consent, Pending, Store};

use super::SettingsPanel;
use super::check::Check;
use crate::crash_sheet::{WHATS_IN_A_REPORT, sent_text};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::section_label::section_label;

/// Whether the switch shows on: only once the person chose "always".
pub(crate) fn switch_on(consent: Consent) -> bool {
    consent == Consent::Always
}

/// What the switch's line says, for the choice made so far: untouched, off still asks.
pub(crate) fn switch_detail(consent: Consent) -> &'static str {
    match consent {
        Consent::Always => "On: sent without asking.",
        Consent::Ask => "Off: you're asked after a crash, and nothing is sent unless you say so.",
        Consent::Never => "Off: none are kept or sent.",
    }
}

/// The choice the switch makes.
pub(crate) fn after_switch(on: bool) -> Consent {
    if on { Consent::Always } else { Consent::Never }
}

/// The page's view of the device's crash reports.
#[derive(Default)]
pub(super) struct PrivacyPage {
    store: Option<Store>,
    consent: Consent,
    waiting: Vec<Pending>,
    showing: bool,
    /// What the last action came to.
    result: Option<String>,
}

impl PrivacyPage {
    pub(super) fn new() -> PrivacyPage {
        let mut page = PrivacyPage {
            store: crate::crash::store(),
            ..PrivacyPage::default()
        };
        page.reload();
        page
    }

    /// Read the choice and the waiting reports again (small files on this device).
    pub(super) fn reload(&mut self) {
        if let Some(store) = &self.store {
            self.consent = store.consent();
            self.waiting = store.pending(SystemTime::now());
        }
        if self.waiting.is_empty() {
            self.showing = false;
        }
    }
}

impl SettingsPanel {
    fn switch_crash_reports(&mut self, on: bool, cx: &mut Context<Self>) {
        let page = &mut self.privacy;
        if let Some(store) = &page.store {
            page.result = store
                .set_consent(after_switch(on))
                .err()
                .map(|e| format!("Couldn't save that: {e}"));
        }
        page.reload();
        cx.notify();
    }

    fn delete_crash_reports(&mut self, cx: &mut Context<Self>) {
        let page = &mut self.privacy;
        if let Some(store) = &page.store {
            for report in &page.waiting {
                store.remove(report);
            }
        }
        page.result = Some("Deleted.".into());
        page.reload();
        cx.notify();
    }

    fn send_crash_reports(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.privacy.store.clone() else {
            return;
        };
        let (client, reports) = (self.client.clone(), self.privacy.waiting.clone());
        let job = self.rt.spawn(async move {
            let mut sent = 0;
            for report in &reports {
                if client.send_crash_report(&store, report).await == Delivery::Sent {
                    sent += 1;
                }
            }
            sent
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let sent = job.await.unwrap_or(0);
            let _ = this.update(cx, |this, cx| {
                this.privacy.result = Some(if sent > 0 {
                    "Sent. Thank you.".into()
                } else {
                    "Couldn't send them now. They'll wait.".into()
                });
                this.privacy.reload();
                cx.notify();
            });
        }));
    }

    pub(super) fn render_privacy(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let page = &self.privacy;
        let takes = self.client.server_takes_crash_reports();
        let switch = self.check_row(
            Check {
                id: "privacy-crash-reports",
                label: "Send crash reports",
                detail: switch_detail(page.consent),
                checked: switch_on(page.consent),
                enabled: page.store.is_some(),
            },
            |this, on, cx| this.switch_crash_reports(on, cx),
            cx,
        );
        let waiting = page.waiting.len();
        let see = if page.showing {
            "Hide what's sent"
        } else {
            "See what's sent"
        };
        let where_to = if takes {
            "Reports go only to the server you're signed in to, never to anyone else."
        } else {
            "This server doesn't take crash reports, so they stay on this device for 30 days."
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .child(section_label("Crash reports", &t))
            .child(switch)
            .child(
                div()
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .child(format!("{WHATS_IN_A_REPORT} {where_to}")),
            )
            .when(waiting > 0, |d| {
                let label = if waiting == 1 {
                    "1 report waiting".to_owned()
                } else {
                    format!("{waiting} reports waiting")
                };
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(Theme::space(2))
                        .child(div().text_size(px(t.size.small)).child(label))
                        .child(button::secondary_button("privacy-see", see, &t).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.privacy.showing = !this.privacy.showing;
                                cx.notify();
                            }),
                        ))
                        .child(
                            button::primary_button("privacy-send", "Send", takes, &t).on_click(
                                cx.listener(|this, _, _, cx| this.send_crash_reports(cx)),
                            ),
                        )
                        .child(
                            button::danger_button("privacy-delete", "Delete", &t).on_click(
                                cx.listener(|this, _, _, cx| this.delete_crash_reports(cx)),
                            ),
                        ),
                )
            })
            .when(page.showing, |d| {
                d.child(
                    div()
                        .id("privacy-sent-text")
                        .role(Role::Document)
                        .aria_label("What's sent")
                        .max_h(px(320.0))
                        .overflow_y_scroll()
                        .p(Theme::space(3))
                        .rounded(px(t.radius.sm))
                        .bg(c.hover)
                        .font_family("monospace")
                        .text_size(px(t.size.caption))
                        .child(sent_text(&page.waiting)),
                )
            })
            .when_some(page.result.clone(), |d, result| {
                d.child(
                    div()
                        .id("privacy-result")
                        .role(Role::Status)
                        .text_size(px(t.size.small))
                        .text_color(c.muted)
                        .child(result),
                )
            })
            .map(|d| dev_crash_now(d, &t))
    }
}

/// "Crash now (dev)": only in development builds, never in a release.
#[cfg(debug_assertions)]
fn dev_crash_now(d: gpui::Div, t: &Theme) -> gpui::Div {
    d.child(section_label("Crash now (dev)", t)).child(
        div()
            .flex()
            .gap(Theme::space(2))
            .child(
                button::danger_button("privacy-dev-panic", "Panic", t)
                    .on_click(|_, _, _| crate::crash::dev::panic_now()),
            )
            .child(
                button::danger_button("privacy-dev-native", "Native fault", t)
                    .on_click(|_, _, _| crate::crash::dev::native_fault_now()),
            ),
    )
}

#[cfg(not(debug_assertions))]
fn dev_crash_now(d: gpui::Div, _t: &Theme) -> gpui::Div {
    d
}
