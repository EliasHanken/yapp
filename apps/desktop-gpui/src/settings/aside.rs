//! Settings › Privacy › **Talking aside**: whether people in a call may talk aside to you
//! (docs/plans/2026-12-22-side-talk.md); for your account, on every device. Only on a server
//! that has it. Turned off, whoever talks aside to you is cut off at once, and anyone who
//! chooses you is told you can't be reached, as for every other reason.

use gpui::{
    AnyElement, Context, IntoElement as _, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, px,
};

use super::check::Check;
use super::find::available;
use super::{SettingsPanel, SettingsTab, section};
use crate::remote::Remote;
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::problem::problem;
use crate::ui::waiting::loading;

/// What the card is called, on the page and in the search.
pub(crate) const NAME: &str = "Talking aside";

/// The switch, and what it means.
pub(crate) const LABEL: &str = "People in a call may talk aside to me";
pub(crate) const DETAIL: &str = "In a call, someone can talk to you and a few others without the \
     rest hearing. You're always shown who does, and so is everyone else in the call. Turned \
     off, it ends for you at once, and whoever chooses you is told you can't be reached. For \
     your account, on every device.";

impl SettingsPanel {
    /// Fetch whether people may talk aside to you, where they can.
    pub(super) fn load_aside(&mut self, cx: &mut Context<Self>) {
        if !self.client.server_has_asides() {
            self.privacy.aside = None;
            return;
        }
        self.privacy.aside = Some(Remote::Loading);
        let client = self.client.clone();
        let job = (self.rt).spawn(async move { client.reachable_aside().await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let reachable = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                this.privacy.aside_saved = reachable.loaded().copied();
                this.privacy.aside = Some(reachable);
                cx.notify();
            });
        }));
    }

    /// Turn it on or off: shown at once, saved to the server, and if that fails put back to
    /// what the server last confirmed.
    pub(super) fn set_reachable_aside(&mut self, reachable: bool, cx: &mut Context<Self>) {
        let Some(Remote::Loaded(before)) = self.privacy.aside else {
            return;
        };
        if before == reachable {
            return;
        }
        self.privacy.aside_saved.get_or_insert(before);
        self.privacy.aside = Some(Remote::Loaded(reachable));
        self.privacy.aside_error = None;
        let client = self.client.clone();
        let job = (self.rt).spawn(async move { client.set_reachable_aside(reachable).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                let why = match done {
                    Ok(Ok(())) => {
                        this.privacy.aside_saved = Some(reachable);
                        return;
                    }
                    Ok(Err(e)) => crate::errors::user_message(&e, "the server"),
                    Err(e) => e.to_string(),
                };
                // Unless it was changed again since (that answer settles it), go back.
                if matches!(this.privacy.aside, Some(Remote::Loaded(now)) if now == reachable)
                    && let Some(saved) = this.privacy.aside_saved
                {
                    this.privacy.aside = Some(Remote::Loaded(saved));
                }
                this.privacy.aside_error = Some(format!("Couldn't save that: {why}"));
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The card, on a server where people can talk aside.
    pub(super) fn render_aside_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !available(&self.client, SettingsTab::Privacy, NAME) {
            return None;
        }
        let t = self.theme;
        let card = section(&t, NAME);
        let card = match self.privacy.aside.as_ref()? {
            Remote::Loading => card.child(loading("Loading…", &t)),
            Remote::Failed(why) => card.child(load_failed(
                why.clone(),
                retry_button("aside-retry", &t)
                    .on_click(cx.listener(|this, _, _, cx| this.load_aside(cx))),
                &t,
            )),
            Remote::Loaded(reachable) => card.child(self.check_row(
                Check {
                    id: "aside-reachable",
                    label: LABEL,
                    detail: DETAIL,
                    checked: *reachable,
                    enabled: true,
                },
                |this, on, cx| this.set_reachable_aside(on, cx),
                cx,
            )),
        };
        let failed = self.privacy.aside_error.clone();
        Some(
            card.children(failed.map(|e| problem(e, &t).text_size(px(t.size.small))))
                .into_any_element(),
        )
    }
}
