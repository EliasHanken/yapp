//! The names under "Only for": the roles and people a page is only for, where this device knows
//! them. The server tells them only to those who may set them, in the dialog that does it, so
//! they're known of a page whose dialog was opened since YAPP started. Of all others the list
//! says "Some".

use std::collections::HashMap;

use gpui::{Context, Task};
use yapp_domain::{DocId, RoleId, WorkspaceId};
use yapp_protocol::docs::DocAccessResponse;
use yapp_protocol::roles::RoleDto;

use super::super::DocsPage;
use crate::docs::here::name_of;
use crate::remote::Remote;

#[derive(Default)]
pub(in crate::docs::page) struct OnlyFor {
    names: HashMap<DocId, Known>,
    roles: HashMap<RoleId, String>,
}

struct Known {
    workspace: WorkspaceId,
    names: String,
    /// Asked again. What's learned meanwhile ends it: its answer would be the older one.
    _ask: Option<Task<()>>,
}

impl OnlyFor {
    /// "Moderators, 4 people", if it's known.
    pub(super) fn of(&self, doc: DocId) -> Option<&str> {
        self.names.get(&doc).map(|known| known.names.as_str())
    }

    fn learn(&mut self, workspace: WorkspaceId, doc: DocId, access: &DocAccessResponse) {
        match names(access, &self.roles) {
            Some(names) => {
                let known = Known {
                    workspace,
                    names,
                    _ask: None,
                };
                self.names.insert(doc, known)
            }
            None => self.names.remove(&doc),
        };
    }
}

/// Who `access` is only for, in words; `None` if that isn't all known, or it's for everyone
/// who sees what the page is in.
fn names(access: &DocAccessResponse, roles: &HashMap<RoleId, String>) -> Option<String> {
    if access.everyone {
        return None;
    }
    let named = access.roles.iter().map(|id| roles.get(id).cloned());
    let mut named: Vec<String> = named.collect::<Option<_>>()?;
    match &access.people[..] {
        [] => {}
        [one] => named.push(name_of(Some(one)).to_string()),
        more => named.push(format!("{} people", more.len())),
    }
    (!named.is_empty()).then(|| named.join(", "))
}

impl DocsPage {
    /// The dialog heard who `doc` is for, and what the `roles` are called if it asked.
    pub(crate) fn heard_access(
        &mut self,
        (workspace, doc): (WorkspaceId, DocId),
        access: &DocAccessResponse,
        roles: &[RoleDto],
        cx: &mut Context<Self>,
    ) {
        let known = &mut self.overview.only_for;
        let roles = roles.iter().map(|role| (role.id, role.name.clone()));
        known.roles.extend(roles);
        known.learn(workspace, doc, access);
        cx.notify();
    }

    /// The list of `workspace` came, and who sees what in it may be new with it: ask again about
    /// the few whose names are shown. Of those you can't ask about any more there are none.
    pub(in crate::docs::page) fn ask_who_its_for(
        &mut self,
        workspace: WorkspaceId,
        cx: &mut Context<Self>,
    ) {
        let known = self.overview.only_for.names.iter();
        let known = known.filter(|(_, known)| known.workspace == workspace);
        for doc in known.map(|(doc, _)| *doc).collect::<Vec<_>>() {
            if !self.find(doc).is_some_and(|d| self.may_set_access(d)) {
                self.overview.only_for.names.remove(&doc);
                continue;
            }
            let client = self.client.clone();
            let job = (self.rt).spawn(async move { client.doc_access(doc).await });
            let ask = cx.spawn(async move |this, cx| {
                let now = Remote::from_result(job.await);
                let _ = this.update(cx, |this, cx| {
                    let known = &mut this.overview.only_for;
                    match now {
                        Remote::Loaded(access) => known.learn(workspace, doc, &access),
                        // Better no names than old ones.
                        _ => drop(known.names.remove(&doc)),
                    }
                    cx.notify();
                });
            });
            if let Some(known) = self.overview.only_for.names.get_mut(&doc) {
                known._ask = Some(ask);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use yapp_domain::DocChangers;

    use super::*;
    use crate::role_look::tests::a_role;
    use crate::shell_fixture::person;

    #[test]
    fn its_said_in_few_words_and_only_when_all_of_it_is_known() {
        let raiders = a_role("Raiders", &[]);
        let known = HashMap::from([(raiders.id, raiders.name.clone())]);
        let says = |everyone: bool, roles: Vec<RoleId>, people: &[&str]| {
            let access = DocAccessResponse {
                version: 1,
                everyone,
                roles,
                people: people.iter().map(|name| person(name)).collect(),
                changers: DocChangers::AsAbove,
                change_roles: Vec::new(),
                change_people: Vec::new(),
                agents: Vec::new(),
            };
            names(&access, &known)
        };
        let raiders = vec![raiders.id];
        assert_eq!(says(true, Vec::new(), &[]), None);
        assert_eq!(says(false, Vec::new(), &[]), None, "nobody but the owners");
        assert_eq!(
            says(false, raiders.clone(), &[]).as_deref(),
            Some("Raiders")
        );
        assert_eq!(
            says(false, raiders, &["Tom"]).as_deref(),
            Some("Raiders, Tom")
        );
        assert_eq!(
            says(false, Vec::new(), &["Tom", "Mo"]).as_deref(),
            Some("2 people")
        );
        assert_eq!(says(false, vec![a_role("New", &[]).id], &["Tom"]), None);
    }
}
