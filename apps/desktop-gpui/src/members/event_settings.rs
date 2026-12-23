//! "Events" in the members panel (docs/plans/2026-12-22-events.md): who may make one in this
//! workspace, for those who manage its settings. A choice is saved when it's pressed.

use gpui::{
    Context, FontWeight, IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _,
    Styled as _, Task, Window, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::ClientHandle;
use yapp_domain::{EventMakers, WorkspaceId};

use super::section;
use crate::remote::Remote;
use crate::segmented::{segment, segmented};
use crate::theme::Theme;
use crate::ui::problem::problem;

/// Who may make one, with the label.
const WHO: [(EventMakers, &str); 2] = [
    (EventMakers::Everyone, "Everyone"),
    (EventMakers::Moderators, "Moderators and up"),
];

pub(super) struct EventSettings {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    workspace: WorkspaceId,
    /// What the server holds.
    kept: Remote<EventMakers>,
    /// The choice being saved, shown meanwhile.
    saving: Option<EventMakers>,
    error: Option<String>,
    _task: Option<Task<()>>,
}

impl EventSettings {
    pub(super) fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        workspace: WorkspaceId,
        cx: &mut Context<Self>,
    ) -> Self {
        let ask = client.clone();
        let job = rt.spawn(async move { ask.event_makers(workspace).await });
        let task = cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.kept = Remote::from_result(result);
                cx.notify();
            });
        });
        EventSettings {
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

    fn save(&mut self, who: EventMakers, cx: &mut Context<Self>) {
        let is_so = self.kept.loaded() == Some(&who);
        if self.saving.is_some() || is_so || self.kept.loaded().is_none() {
            return;
        }
        self.saving = Some(who);
        self.error = None;
        let (client, ws) = (self.client.clone(), self.workspace);
        let job = self
            .rt
            .spawn(async move { client.set_event_makers(ws, who).await });
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.saving = None;
                match Remote::from_result(result) {
                    Remote::Failed(e) => this.error = Some(e),
                    kept => this.kept = kept,
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for EventSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let body = match &self.kept {
            Remote::Loading => div().text_color(c.muted).child("Loading…"),
            Remote::Failed(e) => div().child(problem(e.clone(), &t)),
            Remote::Loaded(kept) => {
                let now = self.saving.unwrap_or(*kept);
                let who = segmented("event-makers", "Who can make events", &t).children(
                    WHO.into_iter().enumerate().map(|(i, (who, label))| {
                        segment(("event-makers", i), label, who == now, &t)
                            .on_click(cx.listener(move |this, _, _, cx| this.save(who, cx)))
                    }),
                );
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(2))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child("Who can make them"),
                    )
                    .child(who)
            }
        };
        section("Events".into(), &t)
            .child(body)
            .child(
                div()
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .child(
                        "Everyone means everyone who may write in the channel. Those already \
                         made stay when you change this.",
                    ),
            )
            .when_some(self.error.clone(), |d, e| d.child(problem(e, &t)))
    }
}
