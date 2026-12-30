//! Waiting crash reports, once online (beta slice 8): with "always", they're sent
//! quietly; while the person hasn't chosen, the after-crash sheet (`crash_sheet`) asks
//! once this run, after the chat is shown, never over a call or another dialog. Nothing
//! goes to a server that doesn't take reports (`crash_reports.v1`).

use std::time::SystemTime;

use gpui::{AppContext as _, Context, Window};
use yapp_client_core::call::CallState;
use yapp_crash::store::{Consent, Pending, Store};

use crate::crash_sheet::{CrashSheet, CrashSheetEvent, consent_after};
use crate::shell::{ModalKind, Shell};

/// What to do with the reports waiting on this device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Offer {
    Nothing,
    /// Show the sheet.
    Ask,
    /// The person chose "always": send without asking.
    Send,
}

/// What `waiting` reports come to, with the person's `consent`, a server that does or
/// doesn't take reports, and whether the sheet `asked` this run already.
pub(crate) fn offer(consent: Consent, waiting: usize, server_takes: bool, asked: bool) -> Offer {
    if waiting == 0 || !server_takes {
        return Offer::Nothing;
    }
    match consent {
        Consent::Always => Offer::Send,
        Consent::Ask if !asked => Offer::Ask,
        Consent::Ask | Consent::Never => Offer::Nothing,
    }
}

/// Whether the sheet may show now: reports wait for it, and nothing else is in the way.
pub(crate) fn show_now(waiting: bool, dialog_open: bool, call: CallState) -> bool {
    waiting && !dialog_open && call == CallState::Idle
}

/// The reports offered and where they're kept, until the person answers.
pub(crate) struct CrashOffer {
    store: Store,
    reports: Vec<Pending>,
}

impl Shell {
    /// Online: look at the reports waiting on this device.
    pub(crate) fn crash_reports_online(&mut self, cx: &mut Context<Self>) {
        let Some(store) = crate::crash::store() else {
            return;
        };
        if self.crash_asked || self.crash_offer.is_some() {
            return;
        }
        let read = store.clone();
        // The runtime waits for the thread that reads, and wakes what waits here itself:
        // in a test that's the test's own thread, as GPUI insists.
        let job = self.rt.spawn(async move {
            let read = move || (read.consent(), read.pending(SystemTime::now()));
            tokio::task::spawn_blocking(read).await
        });
        let client = self.client.clone();
        let rt = self.rt.clone();
        cx.spawn(async move |this, cx| {
            let Ok(Ok((consent, reports))) = job.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let takes = client.server_takes_crash_reports();
                match offer(consent, reports.len(), takes, this.crash_asked) {
                    Offer::Nothing => {}
                    Offer::Send => {
                        rt.spawn(async move { client.send_waiting_crash_reports(&store).await });
                    }
                    Offer::Ask => {
                        this.crash_offer = Some(CrashOffer { store, reports });
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Reports read on going online show after this frame, not the next server event:
    /// a quiet workspace would otherwise keep the sheet waiting.
    pub(crate) fn defer_crash_offer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.crash_offer.is_none() || self.crash_asked {
            return;
        }
        let this = cx.entity();
        window.defer(cx, move |window, cx| {
            this.update(cx, |s, cx| s.offer_crash_reports_if_due(window, cx));
        });
    }

    /// Show the sheet if reports wait for it and nothing is in the way: after each
    /// event, so it also comes once a call or a dialog ends.
    pub(crate) fn offer_crash_reports_if_due(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let waiting = self.crash_offer.is_some() && !self.crash_asked;
        let dialog_open = self.has_modal() || self.image_viewer.is_some();
        if !show_now(waiting, dialog_open, self.client.call_state()) {
            return;
        }
        let Some(reports) = self.crash_offer.as_ref().map(|o| o.reports.clone()) else {
            return;
        };
        self.crash_asked = true;
        let theme = self.theme;
        let sheet = cx.new(|cx| CrashSheet::new(theme, reports, cx));
        let sub = cx.subscribe_in(
            &sheet,
            window,
            |this, _, event: &CrashSheetEvent, window, cx| {
                this.crash_answered(*event, cx);
                this.close_modal(window, cx);
            },
        );
        self.open_modal(ModalKind::CrashReport, sheet, sub, window, cx);
    }

    /// The sheet's answer; Escape or a click outside it is Don't send.
    pub(crate) fn crash_answered(&mut self, event: CrashSheetEvent, cx: &mut Context<Self>) {
        let Some(CrashOffer { store, reports }) = self.crash_offer.take() else {
            return;
        };
        if let Some(consent) = consent_after(event) {
            let _ = store.set_consent(consent);
        }
        match event {
            CrashSheetEvent::DontSend => {
                for report in &reports {
                    store.remove(report);
                }
            }
            CrashSheetEvent::Send { .. } => {
                let client = self.client.clone();
                let job = self.rt.spawn(async move {
                    let mut sent = 0;
                    for report in &reports {
                        let delivery = client.send_crash_report(&store, report).await;
                        sent += usize::from(
                            delivery == yapp_client_core::crash_reports::Delivery::Sent,
                        );
                    }
                    sent
                });
                cx.spawn(async move |this, cx| {
                    let sent = job.await.unwrap_or(0);
                    let _ = this.update(cx, |this, cx| {
                        let text = if sent > 0 {
                            "Thanks. The crash report was sent."
                        } else {
                            "The crash report couldn't be sent. It'll wait for next time."
                        };
                        this.show_toast(text, None, cx);
                    });
                })
                .detach();
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use yapp_protocol::crash::{CrashKind, CrashReportRequest};

    use super::*;

    /// A made-up report, in no folder.
    pub(crate) fn a_report() -> Pending {
        let report = CrashReportRequest {
            app_version: "0.0.0".into(),
            os: "test".into(),
            arch: "test".into(),
            kind: CrashKind::Panic,
            fingerprint: "0123456789abcdef".into(),
            summary: "made up".into(),
            location: None,
            thread: None,
            frames: Vec::new(),
        };
        Pending {
            path: "/nowhere/crash.json".into(),
            bytes: b"{}".to_vec(),
            report,
            written: SystemTime::UNIX_EPOCH,
        }
    }

    impl Shell {
        /// A crash was found at the start, and this server takes reports. It's in no
        /// folder: there's nothing to send or take away.
        pub(crate) fn pretend_crash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
            self.crash_offer = Some(CrashOffer {
                store: Store::at("/nowhere"),
                reports: vec![a_report()],
            });
            self.offer_crash_reports_if_due(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crash_sheet::consent_after;

    #[test]
    fn the_crash_sheet_asks_once_and_escape_is_dont_send() {
        assert_eq!(offer(Consent::Ask, 1, true, false), Offer::Ask);
        assert_eq!(
            offer(Consent::Ask, 1, true, true),
            Offer::Nothing,
            "once a run"
        );
        assert_eq!(offer(Consent::Ask, 0, true, false), Offer::Nothing);
        assert_eq!(
            offer(Consent::Ask, 1, false, false),
            Offer::Nothing,
            "not to a server that doesn't take them"
        );
        assert_eq!(offer(Consent::Never, 3, true, false), Offer::Nothing);
        assert_eq!(offer(Consent::Always, 2, true, true), Offer::Send);
        // Never over a call or another dialog; it waits for them to end.
        assert!(show_now(true, false, CallState::Idle));
        assert!(!show_now(true, true, CallState::Idle));
        assert!(!show_now(true, false, CallState::Connected));
        assert!(!show_now(false, false, CallState::Idle));
        // Escape closes the sheet as Don't send: it changes no choice and sends nothing.
        assert_eq!(consent_after(CrashSheetEvent::DontSend), None);
        assert_eq!(consent_after(CrashSheetEvent::Send { always: false }), None);
    }

    #[test]
    fn the_switch_and_the_checkbox_are_one_setting() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let store = Store::at(dir.path());
        // The sheet's "Always send crash reports" turns the switch on.
        let always = consent_after(CrashSheetEvent::Send { always: true });
        assert_eq!(always, Some(Consent::Always));
        store
            .set_consent(always.unwrap_or_default())
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(crate::settings::privacy::switch_on(store.consent()));
        // Turning the switch off stops the sheet asking.
        store
            .set_consent(crate::settings::privacy::after_switch(false))
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(offer(store.consent(), 1, true, false), Offer::Nothing);
        assert!(!crate::settings::privacy::switch_on(store.consent()));
    }

    #[test]
    fn the_switch_says_what_off_means_now() {
        use crate::settings::privacy::switch_detail;
        // Untouched, off still asks after a crash: it never claims nothing is kept.
        assert!(switch_detail(Consent::Ask).contains("asked"));
        assert!(!switch_detail(Consent::Ask).contains("none are kept"));
        assert!(switch_detail(Consent::Never).contains("none are kept"));
        assert!(switch_detail(Consent::Always).contains("without asking"));
    }
}
