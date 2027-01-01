//! The dialog for a name in the tree of docs: a new folder's, or another one for a folder or a
//! page there is. A new page gets its title where it's written.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, Window, div, px,
};
use yapp_client_core::{ClientHandle, DocSaved};
use yapp_domain::DocTitle;
use yapp_protocol::docs::{DocDto, DocSummaryDto};

use super::page::{DocsAsk, DocsPage};
use super::{Spot, kind_in_words};
use crate::errors;
use crate::form;
use crate::icons::Icon;
use crate::remote::Remote;
use crate::shell::{ModalKind, Shell, input_colors};
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::icon_button::icon_button;
use crate::ui::problem::problem;

const MEANWHILE: &str = "Someone saved it at the same moment. Try again.";

/// What gets a name.
#[derive(Debug, Clone)]
pub(crate) enum Naming {
    /// A new folder there.
    Folder(Spot),
    Rename(Box<DocSummaryDto>),
}

enum NamingEvent {
    Dismiss,
    /// It has its name.
    Named(Box<DocDto>),
}

impl EventEmitter<NamingEvent> for NamingDialog {}

struct NamingDialog {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    naming: Naming,
    /// It lists what gets a name.
    page: WeakEntity<DocsPage>,
    name: Entity<TextInput>,
    went_wrong: Option<String>,
    busy: bool,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl NamingDialog {
    fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        naming: Naming,
        page: WeakEntity<DocsPage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let now = match &naming {
            Naming::Folder(_) => String::new(),
            Naming::Rename(doc) => doc.title.clone(),
        };
        let colors = input_colors(&theme);
        let name = cx.new(|cx| TextInput::new("Raids", colors, cx).with_text(now));
        let subs = vec![
            cx.subscribe_in(&name, window, |this, _, _: &Submit, _, cx| this.submit(cx)),
            cx.subscribe(&name, |_, _, _: &Cancel, cx| cx.emit(NamingEvent::Dismiss)),
            cx.subscribe(&name, |this, _, _: &Changed, cx| {
                this.went_wrong = None;
                cx.notify();
            }),
        ];
        NamingDialog {
            theme,
            rt,
            client,
            naming,
            page,
            name,
            went_wrong: None,
            busy: false,
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let name = match DocTitle::parse(self.name.read(cx).text()) {
            Ok(name) => name,
            Err(why) => {
                self.went_wrong = Some(errors::sentence(&why.to_string()));
                return cx.notify();
            }
        };
        let (client, naming) = (self.client.clone(), self.naming.clone());
        let (page, about) = (self.page.clone(), naming.clone());
        let job = self.rt.spawn(async move {
            match naming {
                Naming::Folder(at) => {
                    let made = client.new_doc_folder(at.workspace, at.parent, name.as_str());
                    made.await.map(|doc| DocSaved::Saved(Box::new(doc)))
                }
                Naming::Rename(doc) => client.rename_doc(doc.id, name.as_str()).await,
            }
        });
        (self.busy, self.went_wrong) = (true, None);
        // Left to run: it gets its name though the dialog is closed, and then the list has it.
        cx.spawn(async move |this, cx| {
            let result = Remote::from_result(job.await);
            if this.upgrade().is_none() {
                let _ = page.update(cx, |page, cx| {
                    let (workspace, not) = match &about {
                        Naming::Folder(at) => (at.workspace, "The folder isn’t made".to_owned()),
                        Naming::Rename(doc) => {
                            (doc.workspace_id, format!("{} isn’t renamed", doc.title))
                        }
                    };
                    let why = match result {
                        Remote::Loaded(DocSaved::ChangedMeanwhile) => Some(MEANWHILE.to_owned()),
                        Remote::Failed(why) => Some(why),
                        Remote::Loaded(DocSaved::Saved(_)) | Remote::Loading => None,
                    };
                    if let Some(why) = why {
                        cx.emit(DocsAsk::Say(format!("{not}. {why}").into()));
                    }
                    page.reload(workspace, cx);
                });
                return;
            }
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Remote::Loaded(DocSaved::Saved(doc)) => cx.emit(NamingEvent::Named(doc)),
                    Remote::Loaded(DocSaved::ChangedMeanwhile) => {
                        this.went_wrong = Some(MEANWHILE.to_owned());
                    }
                    Remote::Failed(why) => this.went_wrong = Some(why),
                    Remote::Loading => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Focusable for NamingDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl Render for NamingDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let (title, about, action): (SharedString, &'static str, &'static str) = match &self.naming
        {
            Naming::Folder(at) => (
                format!("New folder in {}", at.name).into(),
                "It holds pages and other folders, and has no text of its own.",
                "Create",
            ),
            Naming::Rename(doc) => (
                format!("Rename the {}", kind_in_words(doc.kind)).into(),
                "Everyone who sees it sees the change.",
                "Save",
            ),
        };
        let action = if self.busy { "Saving…" } else { action };
        form::trap_focus(div().id("name-doc"), &self.focus)
            .role(Role::Dialog)
            .aria_label(title.clone())
            .w(px(400.0))
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(t.size.small))
            .child(form::dialog_header(
                title,
                Some(about.into()),
                icon_button("name-doc-close", Icon::Close, "Close (Esc)", &t)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(NamingEvent::Dismiss))),
                &t,
            ))
            .child(form::field("Name", &self.name, &t, window, cx))
            .children(self.went_wrong.clone().map(|why| problem(why, &t)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(Theme::space(2))
                    .child(
                        button::secondary_button("name-doc-cancel", "Cancel", &t)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(NamingEvent::Dismiss))),
                    )
                    .child(
                        button::primary_button("name-doc-save", action, !self.busy, &t)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            )
    }
}

impl Shell {
    /// Ask for a name, for `page`, which shows what came of it.
    pub(super) fn name_doc(
        &mut self,
        naming: Naming,
        page: WeakEntity<DocsPage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let its = page.clone();
        let dialog = cx.new(|cx| NamingDialog::new(rt, client, theme, naming, its, window, cx));
        let sub = cx.subscribe_in(&dialog, window, move |this, _, event, window, cx| {
            this.close_modal(window, cx);
            if let NamingEvent::Named(doc) = event {
                let _ = page.update(cx, |p, cx| p.named(&doc.summary, cx));
            }
            cx.notify();
        });
        self.open_modal(ModalKind::DocName, dialog, sub, window, cx);
    }
}

/// The dialog for a new folder's name, in no page.
#[cfg(test)]
pub(crate) fn pretend_naming(s: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
    let home = &s.workspaces[0];
    let at = Spot {
        workspace: home.id,
        parent: None,
        name: home.name.clone(),
    };
    s.name_doc(Naming::Folder(at), WeakEntity::new_invalid(), window, cx);
}
