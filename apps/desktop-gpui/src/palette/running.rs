//! Running the actions that aren't a page or panel of their own: the theme,
//! sharing, inviting and signing out, from either palette.

use gpui::{Context, Window};
use yapp_client_core::Appearance;
use yapp_client_core::composer::sources::Builtin;
use yapp_domain::{Standing, WorkspaceId};

use crate::confirm::{Confirmation, asks};
use crate::share::{ShareAction, share_action};
use crate::shell::Shell;
use crate::watch_and_talk::Chat;

impl Shell {
    /// What the composer you're writing in offers, while it's on screen and you may
    /// write there.
    pub(crate) fn composers_actions(&mut self, cx: &mut Context<Self>) -> Vec<Builtin> {
        let covered = self.chat_put_away()
            || self.gone.is_some()
            || (self.call_fills() && !matches!(self.chat_is(), Some(Chat::Beside(_))));
        let target = self.writing_in();
        if covered || self.timeline_of(target).is_none() || self.composer_note(cx).is_some() {
            return Vec::new();
        }
        self.builtins_here(target, cx)
    }

    /// The workspace on screen, and where you stand there.
    pub(crate) fn workspace_and_standing(&self) -> Option<(WorkspaceId, Standing)> {
        self.workspaces.get(self.ws_ix).map(|w| (w.id, w.standing))
    }

    /// Change the look now, and keep it for this device.
    pub(crate) fn set_theme_to(&mut self, choice: Appearance, cx: &mut Context<Self>) {
        crate::appearance::choose(choice, cx);
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_appearance(choice).await });
        self.say_if_it_fails("The theme won't be remembered", job, cx);
    }

    fn say_if_it_fails(
        &mut self,
        what: &'static str,
        job: crate::job::Answer<Result<(), yapp_client_core::ClientError>>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => this.show_failure(Some(what), &e, cx),
                    Err(e) => this.show_problem(format!("{what}: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Share your screen, if that's still what the button would do: a list may be a moment
    /// old, and "share" must never stop one.
    pub(crate) fn start_sharing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = share_action(&self.client);
        if let Some(action) = now.filter(|now| *now != ShareAction::Stop) {
            self.press_share(action, window, cx);
        }
    }

    /// Sign out of this device, once you've said yes.
    pub(crate) fn ask_to_sign_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let copies = self.client.doc_copies();
        let ask = asks::sign_out(asks::Unsent {
            // They stay where they were attached from.
            files: false,
            voice: self.voice_messages.is_unsent(),
            doc: self.has_unsaved_doc(cx) || self.client.unsent_docs() > 0,
            copies: copies.is_ok_and(|copies| !copies.is_empty()),
        });
        let confirmation = Confirmation::new(ask, cx, |this: &mut Self, window, cx| {
            this.close_modal(window, cx);
            this.sign_out(cx);
        });
        self.ask(confirmation, window, cx);
    }
}
