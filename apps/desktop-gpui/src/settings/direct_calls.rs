//! Settings › Privacy › **Who can connect to me directly**: friends and people you talk
//! to, friends only, or never; for your account, on every device. Only where calls can go
//! direct (`calls.direct.v1`, which may be switched off in this app). A live preview under
//! the choices says which way a call goes with whom, and a line under it what the other
//! person learns.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use yapp_domain::DirectConnections;

use super::find::available;
use super::privacy::preview_rows;
use super::{SettingsPanel, SettingsTab, helper_text, section};
use crate::form;
use crate::icons::Icon;
use crate::remote::Remote;
use crate::theme::Theme;
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::problem::problem;

/// What the card is called, on the page and in the search.
pub(crate) const NAME: &str = "Who can connect to me directly";

/// What each choice is called, what it means, its icon, and its element id.
pub(crate) fn direct_text(
    choice: DirectConnections,
) -> (&'static str, &'static str, Icon, &'static str) {
    match choice {
        DirectConnections::Talk => (
            "Friends and people I talk to",
            "Friends, and people you have a conversation with where you've both written.",
            Icon::Message,
            "direct-calls-talk",
        ),
        DirectConnections::Friends => (
            "Friends only",
            "With anyone else, a call goes through the server.",
            Icon::Friends,
            "direct-calls-friends",
        ),
        DirectConnections::Never => (
            "Never",
            "Every call goes through the server. Nobody in it learns your network address.",
            Icon::PrivateChannel,
            "direct-calls-never",
        ),
        // A newer server's choice: none of these is picked, and it isn't sent back.
        DirectConnections::Unknown => (
            "Set by a newer version",
            "Your choice was made in a newer version of YAPP.",
            Icon::Info,
            "direct-calls-unknown",
        ),
    }
}

/// They may, and it's up to the networks between you.
const STRAIGHT: &str = "Straight between your computers, where the network allows it";
const THROUGH: &str = "Through the server";

/// The preview under the choices: which way your voices go, under `choice`, in a call with
/// whom. Nothing for a newer version's choice.
pub(crate) fn direct_preview(choice: DirectConnections) -> Vec<(&'static str, &'static str)> {
    let (friend, talk) = match choice {
        DirectConnections::Talk => (STRAIGHT, STRAIGHT),
        DirectConnections::Friends => (STRAIGHT, THROUGH),
        DirectConnections::Never => (THROUGH, THROUGH),
        DirectConnections::Unknown => return Vec::new(),
    };
    vec![
        ("A friend", friend),
        ("Someone you both write with", talk),
        ("Anyone else, or a group", THROUGH),
    ]
}

impl SettingsPanel {
    /// Fetch who your calls may connect to directly, where they can.
    pub(super) fn load_direct_calls(&mut self, cx: &mut Context<Self>) {
        if !self.client.server_has_direct_calls() {
            self.privacy.direct = None;
            return;
        }
        self.privacy.direct = Some(Remote::Loading);
        let client = self.client.clone();
        let job = (self.rt).spawn(async move { client.direct_connections().await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let choice = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                this.privacy.direct_saved = choice.loaded().copied();
                this.privacy.direct = Some(choice);
                cx.notify();
            });
        }));
    }

    /// Pick `choice`: shown at once, saved to the server, and if that fails put back to
    /// what the server last confirmed (choices made quickly can overlap).
    pub(super) fn choose_direct_calls(
        &mut self,
        choice: DirectConnections,
        cx: &mut Context<Self>,
    ) {
        let Some(Remote::Loaded(before)) = self.privacy.direct else {
            return;
        };
        if before == choice {
            return;
        }
        self.privacy.direct_saved.get_or_insert(before);
        self.privacy.direct = Some(Remote::Loaded(choice));
        self.privacy.direct_error = None;
        let client = self.client.clone();
        let job = (self.rt).spawn(async move { client.set_direct_connections(choice).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                let why = match done {
                    Ok(Ok(())) => {
                        this.privacy.direct_saved = Some(choice);
                        return;
                    }
                    Ok(Err(e)) => crate::errors::user_message(&e, "the server"),
                    Err(e) => e.to_string(),
                };
                // Unless another choice came since (its own answer settles it), go back.
                if matches!(this.privacy.direct, Some(Remote::Loaded(now)) if now == choice)
                    && let Some(saved) = this.privacy.direct_saved
                {
                    this.privacy.direct = Some(Remote::Loaded(saved));
                }
                this.privacy.direct_error = Some(format!("Couldn't save that: {why}"));
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The card, where calls can go direct.
    pub(super) fn render_direct_calls(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !available(&self.client, SettingsTab::Privacy, NAME) {
            return None;
        }
        let t = self.theme;
        let c = t.colors;
        let card = section(&t, NAME);
        let card = match self.privacy.direct.as_ref()? {
            Remote::Loading => card.child(div().text_color(c.muted).child("Loading…")),
            Remote::Failed(why) => card.child(load_failed(
                why.clone(),
                retry_button("direct-calls-retry", &t)
                    .on_click(cx.listener(|this, _, _, cx| this.load_direct_calls(cx))),
                &t,
            )),
            Remote::Loaded(current) => {
                let current = *current;
                let options = DirectConnections::ALL.map(|choice| {
                    let (title, hint, glyph, id) = direct_text(choice);
                    form::choice_card(id, glyph, title, hint.into(), choice == current, &t)
                        .debug_selector(move || id.to_owned())
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.choose_direct_calls(choice, cx)),
                        )
                });
                let preview = direct_preview(current);
                card.child(
                    div()
                        .id("direct-calls")
                        .role(Role::RadioGroup)
                        .aria_label(NAME)
                        .flex()
                        .flex_col()
                        .gap(Theme::space(2))
                        .children(options),
                )
                .when(current == DirectConnections::Unknown, |d| {
                    d.child(helper_text(direct_text(current).1, &t))
                })
                .when(!preview.is_empty(), |d| {
                    d.child(preview_rows(
                        "direct-calls-preview",
                        "Preview: which way your voices go in a call",
                        preview
                            .into_iter()
                            .map(|(who, what)| (who, what.to_owned())),
                        Some(
                            "Straight is quicker. Whoever you're connected to that way can see \
                             your network addresses, also behind a VPN, and from them roughly \
                             where you are.",
                        ),
                        &t,
                    ))
                })
                .child(helper_text(
                    "For your account, on every device. It takes both of you to allow it, and \
                     it begins only once you're both in the call. Cameras and shared screens \
                     always go through the server.",
                    &t,
                ))
            }
        };
        Some(
            card.children(
                self.privacy
                    .direct_error
                    .clone()
                    .map(|e| problem(e, &t).text_size(px(t.size.small))),
            )
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preview_says_which_way_a_call_goes_under_each_choice() {
        let goes = |choice| direct_preview(choice).into_iter().map(|(_, way)| way);
        let ways = |choice| goes(choice).collect::<Vec<_>>();
        assert_eq!(
            ways(DirectConnections::Talk),
            [STRAIGHT, STRAIGHT, THROUGH],
            "a stranger's never does"
        );
        assert_eq!(
            ways(DirectConnections::Friends),
            [STRAIGHT, THROUGH, THROUGH]
        );
        assert_eq!(ways(DirectConnections::Never), [THROUGH; 3]);
        assert!(ways(DirectConnections::Unknown).is_empty());
    }

    #[test]
    fn every_choice_says_what_it_means_in_one_line() {
        for choice in DirectConnections::ALL {
            let (title, hint, _, id) = direct_text(choice);
            assert!(!title.is_empty() && hint.ends_with('.'), "{choice:?}");
            assert!(id.starts_with("direct-calls-"), "{choice:?}");
        }
    }
}
