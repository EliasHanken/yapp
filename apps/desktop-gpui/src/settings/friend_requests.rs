//! Settings › Privacy › **Who can send me friend requests** (Friends slice 4): anyone who
//! knows your username, people in your workspaces, or nobody; for your account, on every
//! device, and only on a server with friends. A live preview under the choices says what
//! happens to someone in your workspaces and to anyone else who types your username:
//! whoever is turned away reads the same words as for a name nobody has.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use yapp_domain::FriendRequestsFrom;

use super::find::available;
use super::privacy::preview_rows;
use super::{SettingsPanel, SettingsTab, helper_text, section};
use crate::form;
use crate::icons::Icon;
use crate::remote::Remote;
use crate::theme::Theme;
use crate::ui::load_failed::{load_failed, retry_button};

/// What each choice is called, what it means, its icon, and its element id.
pub(crate) fn requests_from_text(
    from: FriendRequestsFrom,
) -> (&'static str, &'static str, Icon, &'static str) {
    match from {
        FriendRequestsFrom::Everyone => (
            "Anyone who knows my username",
            "Anyone who types your exact username can send you a request.",
            Icon::AtSign,
            "friend-requests-everyone",
        ),
        FriendRequestsFrom::Workspaces => (
            "People in my workspaces",
            "Only people who share a workspace with you can send you one.",
            Icon::Members,
            "friend-requests-workspaces",
        ),
        FriendRequestsFrom::Nobody => (
            "Nobody",
            "No one can send you a request. You can still send them.",
            Icon::PrivateChannel,
            "friend-requests-nobody",
        ),
        // A newer server's choice: none of these is picked, and it isn't sent back.
        FriendRequestsFrom::Unknown => (
            "Set by a newer version",
            "Your choice was made in a newer version of YAPP.",
            Icon::Info,
            "friend-requests-unknown",
        ),
    }
}

/// What reaching you looks like: their request arrives, unless the server holds it
/// back unseen (a block, or a decline in the last 90 days).
const REACHES: &str = "Their request reaches you, unless you've blocked or declined them";
/// What being turned away looks like: the words for a name nobody has.
const TURNED_AWAY: &str = "Told no request went to that username";

/// The preview under the choices: what happens, under `from`, to someone in your
/// workspaces and to anyone else who types your username. Nothing for a newer
/// version's choice.
pub(crate) fn requests_from_preview(from: FriendRequestsFrom) -> Vec<(&'static str, &'static str)> {
    let (workspaces, anyone) = match from {
        FriendRequestsFrom::Everyone => (REACHES, REACHES),
        FriendRequestsFrom::Workspaces => (REACHES, TURNED_AWAY),
        FriendRequestsFrom::Nobody => (TURNED_AWAY, TURNED_AWAY),
        FriendRequestsFrom::Unknown => return Vec::new(),
    };
    vec![
        ("Someone in your workspaces", workspaces),
        ("Anyone else who knows your username", anyone),
    ]
}

impl SettingsPanel {
    /// Fetch who can send you friend requests, if the server has friends.
    pub(super) fn load_requests_from(&mut self, cx: &mut Context<Self>) {
        if !self.client.server_has_friends() {
            self.privacy.requests_from = None;
            return;
        }
        self.privacy.requests_from = Some(Remote::Loading);
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.friend_requests_from().await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let from = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                this.privacy.requests_from_saved = from.loaded().copied();
                this.privacy.requests_from = Some(from);
                cx.notify();
            });
        }));
    }

    /// Pick `from`: shown at once, saved to the server, and if that fails put back to
    /// what the server last confirmed (choices made quickly can overlap).
    pub(super) fn choose_requests_from(
        &mut self,
        from: FriendRequestsFrom,
        cx: &mut Context<Self>,
    ) {
        let Some(Remote::Loaded(before)) = self.privacy.requests_from else {
            return;
        };
        if before == from {
            return;
        }
        self.privacy.requests_from_saved.get_or_insert(before);
        self.privacy.requests_from = Some(Remote::Loaded(from));
        self.privacy.requests_from_error = None;
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_friend_requests_from(from).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                let why = match done {
                    Ok(Ok(())) => {
                        this.privacy.requests_from_saved = Some(from);
                        return;
                    }
                    // Offline reads as offline, as every friends action does.
                    Ok(Err(e)) => crate::friends::why(&e, &this.client),
                    Err(e) => e.to_string(),
                };
                // Unless another choice came since (its own answer settles it), go back.
                if matches!(this.privacy.requests_from, Some(Remote::Loaded(now)) if now == from)
                    && let Some(saved) = this.privacy.requests_from_saved
                {
                    this.privacy.requests_from = Some(Remote::Loaded(saved));
                }
                this.privacy.requests_from_error = Some(format!("Couldn't save that: {why}"));
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The "Who can send me friend requests" card, on a server with friends.
    pub(super) fn render_requests_from(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        const NAME: &str = "Who can send me friend requests";
        if !available(&self.client, SettingsTab::Privacy, NAME) {
            return None;
        }
        let t = self.theme;
        let c = t.colors;
        let card = section(&t, NAME);
        let card = match self.privacy.requests_from.as_ref()? {
            Remote::Loading => card.child(div().text_color(c.muted).child("Loading…")),
            Remote::Failed(why) => card.child(load_failed(
                why.clone(),
                retry_button("friend-requests-retry", &t)
                    .on_click(cx.listener(|this, _, _, cx| this.load_requests_from(cx))),
                &t,
            )),
            Remote::Loaded(current) => {
                let current = *current;
                let options = FriendRequestsFrom::ALL.map(|from| {
                    let (title, hint, glyph, id) = requests_from_text(from);
                    form::choice_card(id, glyph, title, hint.into(), from == current, &t)
                        .debug_selector(move || id.to_owned())
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.choose_requests_from(from, cx)),
                        )
                });
                let preview = requests_from_preview(current);
                card.child(
                    div()
                        .id("friend-requests-from")
                        .role(Role::RadioGroup)
                        .aria_label("Who can send me friend requests")
                        .flex()
                        .flex_col()
                        .gap(Theme::space(2))
                        .children(options),
                )
                .when(current == FriendRequestsFrom::Unknown, |d| {
                    d.child(helper_text(
                        requests_from_text(FriendRequestsFrom::Unknown).1,
                        &t,
                    ))
                })
                .when(!preview.is_empty(), |d| {
                    d.child(preview_rows(
                        "friend-requests-preview",
                        "Preview: who can send you friend requests",
                        preview
                            .into_iter()
                            .map(|(who, what)| (who, what.to_owned())),
                        Some(
                            "Whoever is turned away reads the same words as for a name nobody \
                             has.",
                        ),
                        &t,
                    ))
                })
                .child(helper_text(
                    "For your account, on every device. Requests already waiting stay, and \
                     you can always send requests yourself.",
                    &t,
                ))
            }
        };
        Some(
            card.children(self.privacy.requests_from_error.clone().map(|e| {
                div()
                    .id("friend-requests-error")
                    .role(Role::Alert)
                    .aria_label(SharedString::from(e.clone()))
                    .text_size(px(t.size.small))
                    .text_color(c.danger)
                    .child(e)
            }))
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preview_says_who_gets_through_under_each_choice() {
        assert_eq!(
            requests_from_preview(FriendRequestsFrom::Everyone),
            [
                ("Someone in your workspaces", REACHES),
                ("Anyone else who knows your username", REACHES)
            ]
        );
        assert_eq!(
            requests_from_preview(FriendRequestsFrom::Workspaces),
            [
                ("Someone in your workspaces", REACHES),
                ("Anyone else who knows your username", TURNED_AWAY)
            ]
        );
        assert_eq!(
            requests_from_preview(FriendRequestsFrom::Nobody)
                .iter()
                .map(|(_, what)| *what)
                .collect::<Vec<_>>(),
            [TURNED_AWAY, TURNED_AWAY]
        );
        assert!(requests_from_preview(FriendRequestsFrom::Unknown).is_empty());
    }

    #[test]
    fn every_choice_says_what_it_means_in_one_line() {
        for from in FriendRequestsFrom::ALL {
            let (title, hint, _, id) = requests_from_text(from);
            assert!(!title.is_empty() && hint.ends_with('.'), "{from:?}");
            assert!(id.starts_with("friend-requests-"), "{from:?}");
        }
    }
}
