//! Running the actions that aren't a page or panel of their own: your status, the theme,
//! sharing, inviting and signing out, from either palette.

use gpui::{App, Context, Window};
use yapp_client_core::Appearance;
use yapp_client_core::call::CallState;
use yapp_client_core::composer::sources::Builtin;
use yapp_domain::{Presence, Standing, WorkspaceId};

use super::Here;
use crate::confirm::{Confirmation, asks};
use crate::shell::Shell;

impl Shell {
    /// Where you are, for the lists of actions; `in_composer` is what the composer offers.
    pub(crate) fn here(&self, in_composer: &[Builtin], cx: &App) -> Here {
        Here {
            watching: self.watching_large(),
            ..Here::now(&self.client, self.workspace_and_standing(), in_composer, cx)
        }
    }

    /// What the composer you're writing in offers, while it's on screen and you may
    /// write there.
    pub(crate) fn composers_actions(&mut self, cx: &mut Context<Self>) -> Vec<Builtin> {
        let covered =
            self.page_open() || self.gone.is_some() || (self.watching_large() && !self.chat_beside);
        let target = self.writing_in();
        if covered || self.timeline_of(target).is_none() || self.composer_note(cx).is_some() {
            return Vec::new();
        }
        self.builtins_here(target)
    }

    /// The workspace on screen, and where you stand there.
    pub(crate) fn workspace_and_standing(&self) -> Option<(WorkspaceId, Standing)> {
        self.workspaces.get(self.ws_ix).map(|w| (w.id, w.standing))
    }

    /// Set your status, saying so if it didn't take: no menu is open to say it.
    pub(crate) fn set_presence(&mut self, presence: Presence, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_presence(presence).await });
        self.say_if_it_fails("Your status didn't change", job, cx);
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
        job: tokio::task::JoinHandle<Result<(), yapp_client_core::ClientError>>,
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

    /// Share your screen or stop, as the call's own button would now.
    pub(crate) fn share_or_stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let button = crate::share::share_button(
            self.client.call_state() == CallState::Connected,
            &self.client.screen_share(),
            &self.client.share_support().picking,
        );
        if let Some((action, _)) = button {
            self.press_share(action, window, cx);
        }
    }

    /// Sign out of this device, once you've said yes.
    pub(crate) fn ask_to_sign_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ask = asks::sign_out(self.voice_messages.is_unsent());
        let confirmation = Confirmation::new(ask, cx, |this: &mut Self, window, cx| {
            this.close_modal(window, cx);
            this.sign_out(cx);
        });
        self.ask(confirmation, window, cx);
    }
}
