//! "Voice rooms" in the members panel (docs/plans/2026-12-22-temporary-rooms.md): who may
//! make a temporary voice room in this workspace, and how many may be open at once, for
//! those who manage its settings. A choice is saved when it's pressed.

use gpui::{
    Context, FontWeight, IntoElement, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div,
    prelude::{FluentBuilder as _, InteractiveElement as _},
    px,
};
use yapp_client_core::ClientHandle;
use yapp_domain::{RoomMakers, WorkspaceId};
use yapp_protocol::rooms::RoomSettingsDto;

use super::section;
use crate::errors;
use crate::remote::Remote;
use crate::segmented::{segment, segmented};
use crate::theme::Theme;

/// Who may make one, with the label.
const WHO: [(RoomMakers, &str); 3] = [
    (RoomMakers::Everyone, "Everyone"),
    (RoomMakers::Moderators, "Moderators and up"),
    (RoomMakers::Nobody, "Nobody"),
];

/// How many may be open at once, as offered.
const MOST_OPEN: [u32; 6] = [1, 3, 5, 10, 20, 50];

/// The numbers to offer when it's `current`: [`MOST_OPEN`], with `current` in its place if
/// it isn't among them.
fn most_open_choices(current: u32) -> Vec<u32> {
    let mut choices = MOST_OPEN.to_vec();
    if let Err(at) = choices.binary_search(&current) {
        choices.insert(at, current);
    }
    choices
}

pub(super) struct RoomSettings {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    workspace: WorkspaceId,
    /// What the server holds.
    kept: Remote<RoomSettingsDto>,
    /// The choice being saved, shown meanwhile.
    saving: Option<RoomSettingsDto>,
    error: Option<String>,
    _task: Option<Task<()>>,
}

impl RoomSettings {
    pub(super) fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        workspace: WorkspaceId,
        cx: &mut Context<Self>,
    ) -> Self {
        let (ask, handle) = (client.clone(), rt.clone());
        let job = handle.spawn(async move { ask.room_settings(workspace).await });
        let task = cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.kept = Remote::from_result(result);
                cx.notify();
            });
        });
        RoomSettings {
            theme,
            rt,
            client,
            workspace,
            kept: Remote::Loading,
            saving: None,
            error: None,
            _task: Some(task),
        }
    }

    /// Save what `change` makes of the settings, unless that's what they are.
    fn save(&mut self, change: impl FnOnce(&mut RoomSettingsDto), cx: &mut Context<Self>) {
        let Remote::Loaded(kept) = &self.kept else {
            return;
        };
        let mut new = *kept;
        change(&mut new);
        // One at a time: the next is made from what the server then holds.
        if self.saving.is_some() || new == *kept {
            return;
        }
        self.saving = Some(new);
        self.error = None;
        let (client, ws) = (self.client.clone(), self.workspace);
        let job = self
            .rt
            .spawn(async move { client.set_room_settings(ws, new).await });
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.saving = None;
                match result {
                    Ok(Ok(kept)) => this.kept = Remote::Loaded(kept),
                    Ok(Err(e)) => this.error = Some(errors::user_message(&e, "the server")),
                    Err(e) => this.error = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn render_choices(&self, now: &RoomSettingsDto, cx: &mut Context<Self>) -> gpui::Div {
        let t = self.theme;
        let heading = |text: &'static str| div().font_weight(FontWeight::MEDIUM).child(text);
        let who = segmented("room-makers", "Who can start one", &t).children(
            WHO.into_iter().enumerate().map(|(i, (who, label))| {
                segment(("room-makers", i), label, who == now.who, &t)
                    .on_click(cx.listener(move |this, _, _, cx| this.save(|s| s.who = who, cx)))
            }),
        );
        let most = segmented("rooms-open", "How many can be open at once", &t).children(
            most_open_choices(now.max_open)
                .into_iter()
                .enumerate()
                .map(|(i, n)| {
                    segment(("rooms-open", i), n.to_string(), n == now.max_open, &t).on_click(
                        cx.listener(move |this, _, _, cx| this.save(|s| s.max_open = n, cx)),
                    )
                }),
        );
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(heading("Who can start one"))
            .child(who)
            .child(heading("How many can be open at once"))
            .child(most)
    }
}

impl Render for RoomSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let body = match &self.kept {
            Remote::Loading => div().text_color(c.muted).child("Loading…"),
            Remote::Failed(e) => div().text_color(c.danger).child(e.clone()),
            Remote::Loaded(kept) => {
                let now = self.saving.unwrap_or(*kept);
                self.render_choices(&now, cx)
            }
        };
        section("Voice rooms".into(), &t)
            .child(body)
            .child(
                div()
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .child(
                        "A room someone starts for now, one each. It ends 3 minutes after \
                         everyone has left, with its messages. Those open stay open when you \
                         change this.",
                    ),
            )
            .when_some(self.error.clone(), |d, e| {
                d.child(
                    div()
                        .id("room-settings-error")
                        .role(Role::Alert)
                        .text_color(c.danger)
                        .child(e),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_set_elsewhere_is_offered_in_its_place() {
        assert_eq!(most_open_choices(10), MOST_OPEN);
        assert_eq!(most_open_choices(7), [1, 3, 5, 7, 10, 20, 50]);
    }
}
