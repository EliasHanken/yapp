//! Who can see and who can change a doc (`docs.access.v1`, docs/plans/2026-12-27-docs.md): a
//! dialog in the look of a channel's, for those who manage the workspace. All of it waits for
//! Save. What's chosen is in [`draft`], how it looks in `view`.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, Global,
    ScrollHandle, Subscription, Task, WeakEntity, Window,
};
use yapp_client_core::{AccountKey, ClientError, ClientHandle};
use yapp_domain::{DocId, MAX_DOC_PEOPLE, UserId};
use yapp_protocol::docs::{DocAccessResponse, DocSummaryDto};
use yapp_protocol::http::MemberDto;
use yapp_protocol::roles::RoleDto;

use super::page::{DocsAsk, DocsPage};
use crate::remote::Remote;
use crate::shell::{ModalKind, Shell, input_colors};
use crate::text_input::{Cancel, Changed, TextInput};
use crate::theme::Theme;

mod draft;
mod view;

use draft::{Draft, What};

const SAVED: &str = "Saved. It counts from now on.";

/// The doc the dialog is about, and what it's in; none at the top of the workspace's.
#[derive(Debug, Clone)]
pub(crate) struct AccessTarget {
    pub(super) doc: DocSummaryDto,
    pub(super) over: Option<String>,
}

enum AccessEvent {
    Close,
}

impl EventEmitter<AccessEvent> for DocAccess {}

/// What's chosen and not saved, and the version it was chosen on.
#[derive(Clone, PartialEq)]
struct Chosen {
    draft: Draft,
    on: i32,
}

/// What was chosen in dialogs that closed before it was saved, by whose account and which doc,
/// for this run of the app.
#[derive(Default)]
struct Unsaved(HashMap<(AccountKey, DocId), Chosen>);

impl Global for Unsaved {}

/// What the server says, fetched together.
struct Here {
    access: DocAccessResponse,
    roles: Vec<RoleDto>,
    /// Everyone in the workspace, but bots: they read no docs.
    people: Vec<MemberDto>,
}

struct DocAccess {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    target: AccessTarget,
    /// It lists the doc, and says so too.
    page: WeakEntity<DocsPage>,
    here: Remote<Rc<Here>>,
    chosen: Option<Chosen>,
    /// To add someone who sees it, and someone who changes it.
    add: [Entity<TextInput>; 2],
    notice: Option<Result<String, String>>,
    saving: bool,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    _task: Option<Task<()>>,
}

impl DocAccess {
    fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        target: AccessTarget,
        page: WeakEntity<DocsPage>,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = |label: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut input = TextInput::new("Add someone…", input_colors(&theme), cx);
                input.set_label(label, cx);
                input
            })
        };
        let add = [
            field("Add someone who sees it, by name", cx),
            field("Add someone who changes it, by name", cx),
        ];
        let whose = (client.account_key(), target.doc.id);
        let mut subs = vec![cx.on_release(move |this: &mut Self, cx| {
            if let Some(chosen) = this.chosen.take() {
                cx.default_global::<Unsaved>().0.insert(whose, chosen);
            }
        })];
        for input in &add {
            subs.push(cx.subscribe(input, |_, _, _: &Changed, cx| cx.notify()));
            // Escape drops what's typed first, then closes the dialog.
            subs.push(cx.subscribe(input, |_, input, _: &Cancel, cx| {
                match input.read(cx).text().is_empty() {
                    true => cx.emit(AccessEvent::Close),
                    false => input.update(cx, |field, cx| field.set_text("", cx)),
                }
            }));
        }
        let chosen = cx.default_global::<Unsaved>().0.remove(&whose);
        let mut dialog = DocAccess {
            theme,
            rt,
            client,
            target,
            page,
            here: Remote::Loading,
            chosen,
            add,
            notice: None,
            saving: false,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            _subs: subs,
            _task: None,
        };
        dialog.load(cx);
        dialog
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let (client, doc) = (self.client.clone(), self.target.doc.clone());
        let job = self.rt.spawn(async move {
            Ok::<_, ClientError>(Here {
                access: client.doc_access(doc.id).await?,
                roles: client.roles(doc.workspace_id).await?,
                people: client.members(doc.workspace_id).await?,
            })
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let here = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                match here {
                    Remote::Loaded(here) => {
                        let about = (this.target.doc.workspace_id, this.target.doc.id);
                        let _ = this.page.update(cx, |page, cx| {
                            page.heard_access(about, &here.access, &here.roles, cx)
                        });
                        this.arrived(here)
                    }
                    // What's shown stays.
                    Remote::Failed(why) if this.here.loaded().is_some() => {
                        this.notice.get_or_insert(Err(why));
                    }
                    Remote::Failed(why) => this.here = Remote::Failed(why),
                    Remote::Loading => {}
                }
                cx.notify();
            });
        }));
    }

    fn arrived(&mut self, mut here: Here) {
        here.people.retain(|m| !m.user.bot);
        // Yours was chosen on what no longer holds. Unless that was yours, saved as the dialog
        // closed or without an answer.
        let is_old = |yours: &mut Chosen| yours.on != here.access.version;
        if let Some(old) = self.chosen.take_if(is_old) {
            self.notice = Some(match old.draft.is_saved_in(&here.access) {
                true => Ok(SAVED.to_owned()),
                false => {
                    Err("Someone else changed this meanwhile. Here’s how it is now.".to_owned())
                }
            });
        }
        self.here = Remote::Loaded(Rc::new(here));
    }

    /// What's chosen, saved or not.
    fn draft(&self, here: &Here) -> Draft {
        match &self.chosen {
            Some(chosen) => chosen.draft.clone(),
            None => Draft::of(&here.access),
        }
    }

    fn change(&mut self, change: impl FnOnce(&mut Draft), cx: &mut Context<Self>) {
        let Some(here) = self.here.loaded().filter(|_| !self.saving).cloned() else {
            return;
        };
        let mut draft = self.draft(&here);
        change(&mut draft);
        let draft = draft.in_order();
        self.chosen = (draft != Draft::of(&here.access)).then_some(Chosen {
            draft,
            on: here.access.version,
        });
        self.notice = None;
        cx.notify();
    }

    fn add(&mut self, what: What, person: UserId, cx: &mut Context<Self>) {
        self.add[what as usize].update(cx, |field, cx| field.set_text("", cx));
        self.change(
            |draft| {
                let people = draft.people_mut(what);
                if people.len() < MAX_DOC_PEOPLE && !people.contains(&person) {
                    people.push(person);
                }
            },
            cx,
        );
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        if !self.saving {
            (self.chosen, self.notice) = (None, None);
            cx.notify();
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(chosen) = self.chosen.clone().filter(|_| !self.saving) else {
            return;
        };
        let (client, doc) = (self.client.clone(), self.target.doc.id);
        let request = chosen.draft.request(chosen.on);
        let job = (self.rt).spawn(async move { client.set_doc_access(doc, &request).await });
        (self.saving, self.notice) = (true, None);
        // What's asked already would come with how it was before.
        self._task = None;
        let (page, about) = (self.page.clone(), self.target.doc.clone());
        let whose = (self.client.account_key(), doc);
        // Left to run: it's saved though the dialog is closed, and then the page says so.
        cx.spawn(async move |this, cx| {
            let now = Remote::from_result(job.await);
            let _ = page.update(cx, |page, cx| {
                if let Remote::Loaded(access) = &now {
                    page.heard_access((about.workspace_id, about.id), access, &[], cx);
                }
                page.access_changed(about.workspace_id, cx)
            });
            if this.upgrade().is_none() {
                match now {
                    Remote::Failed(why) => {
                        let title = &about.title;
                        let says = format!("Who can see and change {title} isn’t saved. {why}");
                        let _ = page.update(cx, |_, cx| cx.emit(DocsAsk::Say(says.into())));
                    }
                    _ => cx.update(|cx| {
                        let all = &mut cx.default_global::<Unsaved>().0;
                        if all.get(&whose).is_some_and(|kept| *kept == chosen) {
                            all.remove(&whose);
                        }
                    }),
                }
                return;
            }
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match now {
                    Remote::Loaded(access) => {
                        this.chosen = None;
                        this.notice = Some(Ok(SAVED.to_owned()));
                        if let Remote::Loaded(here) = &this.here {
                            this.here = Remote::Loaded(Rc::new(Here {
                                access,
                                roles: here.roles.clone(),
                                people: here.people.clone(),
                            }));
                        }
                    }
                    Remote::Failed(why) => {
                        this.notice = Some(Err(why));
                        // Perhaps because of what someone else did.
                        this.load(cx);
                    }
                    Remote::Loading => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Focusable for DocAccess {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Shell {
    /// Show who sees and who changes a doc, for `page`, whose list says so too.
    pub(super) fn open_doc_access(
        &mut self,
        target: AccessTarget,
        page: WeakEntity<DocsPage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let dialog = cx.new(|cx| DocAccess::new(rt, client, theme, target, page, cx));
        let sub = cx.subscribe_in(&dialog, window, |this, _, event, window, cx| {
            match event {
                AccessEvent::Close => this.close_modal(window, cx),
            }
            cx.notify();
        });
        self.open_modal(ModalKind::DocAccess, dialog, sub, window, cx);
    }
}

/// The dialog, as it is for a doc only some see and change.
#[cfg(test)]
pub(crate) fn pretend_access(s: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
    use yapp_domain::{DocChangers, Role};

    use crate::role_look::tests::{a_member, built_ins};
    use crate::shell_fixture::person;

    let target = AccessTarget {
        doc: super::tree::tests::doc(1, None),
        over: Some("Raids".into()),
    };
    s.open_doc_access(target, WeakEntity::new_invalid(), window, cx);
    let dialog = s.modal_view::<DocAccess>(ModalKind::DocAccess);
    let here = Here {
        access: DocAccessResponse {
            version: 1,
            everyone: false,
            roles: Vec::new(),
            people: vec![person("Mira")],
            changers: DocChangers::Some,
            change_roles: Vec::new(),
            change_people: vec![person("Ola")],
            agents: Vec::new(),
        },
        roles: built_ins(),
        people: vec![a_member("Tom", Role::Member, &[])],
    };
    if let Some(dialog) = dialog {
        dialog.update(cx, |dialog, _| {
            dialog._task = None;
            dialog.arrived(here)
        });
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use yapp_domain::{DocKind, WorkspaceId};

    use super::*;
    use crate::equal_ids_tests::others_with_the_same_ids;
    use crate::form::testing::offline_client;

    #[gpui::test]
    fn whats_chosen_and_not_saved_is_only_its_own_accounts(cx: &mut TestAppContext) {
        let (rt, client, _dir) = offline_client();
        let cx = cx.add_empty_window();
        let doc = DocSummaryDto {
            id: DocId::new(),
            workspace_id: WorkspaceId::new(),
            kind: DocKind::Page,
            parent: None,
            closed: false,
            may_change: None,
            may_delete: None,
            title: "Plans".into(),
            version: 1,
            changed_by: None,
            changed_at: time::OffsetDateTime::UNIX_EPOCH,
            authors: Vec::new(),
            more_authors: 0,
        };
        let open = |client: &ClientHandle, cx: &mut VisualTestContext| -> Entity<DocAccess> {
            let target = AccessTarget {
                doc: doc.clone(),
                over: None,
            };
            let (rt, client) = (crate::job::Jobs::on(rt.handle()), client.clone());
            let (theme, page) = (Theme::load(false), WeakEntity::new_invalid());
            cx.new(|cx| DocAccess::new(rt, client, theme, target, page, cx))
        };
        let chosen = |of: &Entity<DocAccess>, cx: &VisualTestContext| {
            of.read_with(cx, |d, _| d.chosen.is_some())
        };
        let saved = DocAccessResponse {
            version: 1,
            everyone: false,
            roles: Vec::new(),
            people: Vec::new(),
            changers: yapp_domain::DocChangers::AsAbove,
            change_roles: Vec::new(),
            change_people: Vec::new(),
            agents: Vec::new(),
        };
        let dialog = open(&client, cx);
        dialog.update(cx, |d, _| {
            d.chosen = Some(Chosen {
                draft: Draft::of(&saved),
                on: 1,
            });
        });
        drop(dialog);
        // What's dropped goes at the end of an update.
        cx.update(|_, _| {});
        for (other, _dir) in others_with_the_same_ids(&client) {
            let theirs = open(&other, cx);
            assert!(!chosen(&theirs, cx), "the same ids, not theirs");
        }
        let again = open(&client, cx);
        assert!(chosen(&again, cx));
    }
}
