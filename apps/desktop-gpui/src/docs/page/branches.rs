//! The tree in the Docs page: showing and hiding what's inside something, the way to a doc, and
//! what can be done with one from its menu.

use gpui::{Context, Window};
use yapp_domain::{DocId, WorkspaceId};
use yapp_protocol::docs::DocSummaryDto;

use super::super::access::AccessTarget;
use super::super::editor::Subject;
use super::super::moving::{self, Target};
use super::super::naming::Naming;
use super::super::tree::{self, Line};
use super::super::{Spot, is_folder};
use super::{DocsAsk, DocsPage, Place, Shows};
use crate::icons::Icon;
use crate::keys;
use crate::ui::menu::{Menu, MenuEvent, MenuItem};

/// Something to do with a doc, chosen from its menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DocAction {
    Open,
    NewPage,
    NewFolder,
    Rename,
    /// Asks where to.
    Move,
    /// Who sees and changes it.
    Access,
    /// With what's in it (asks first).
    Delete,
    /// The text of the open page, and its versions.
    Copy,
    History,
}

impl DocsPage {
    /// The rows of the list, of every workspace.
    pub(super) fn lines(&self) -> impl Iterator<Item = Line<'_>> {
        (self.places.iter()).flat_map(|p| tree::lines(p.docs(), &self.opened))
    }

    fn place(&self, workspace: WorkspaceId) -> Option<&Place> {
        self.places.iter().find(|p| p.id == workspace)
    }

    pub(super) fn find(&self, doc: DocId) -> Option<&DocSummaryDto> {
        let mut all = self.places.iter().flat_map(Place::docs);
        all.find(|d| d.id == doc)
    }

    /// What `doc` stands in, from the top down.
    pub(super) fn way_to(&self, doc: &DocSummaryDto) -> Vec<&DocSummaryDto> {
        let place = self.place(doc.workspace_id);
        place.map_or(Vec::new(), |p| tree::way_to(p.docs(), doc.id))
    }

    fn inside_of(&self, doc: &DocSummaryDto) -> Vec<&DocSummaryDto> {
        let place = self.place(doc.workspace_id);
        place.map_or(Vec::new(), |p| tree::inside(p.docs(), doc.id))
    }

    /// The keys are on a doc that's shown: on what the one they were on is in, if that was
    /// closed.
    pub(super) fn keep_cursor(&mut self) {
        let shown = self.walked_docs();
        let mut way: Vec<DocId> = Vec::new();
        if let Some(doc) = self.cursor.and_then(|at| self.find(at)) {
            way.extend(self.way_to(doc).iter().map(|d| d.id));
            way.push(doc.id);
        }
        let nearest = way.into_iter().rev().find(|id| shown.contains(id));
        self.cursor = nearest.or(shown.first().copied());
    }

    /// The keys are on `doc`, and it's shown.
    pub(super) fn reveal(&mut self, doc: DocId) {
        let over = self.find(doc).map(|d| self.way_to(d));
        let over: Vec<DocId> = over.into_iter().flatten().map(|d| d.id).collect();
        self.opened.extend(over);
        self.cursor = Some(doc);
    }

    /// `doc`'s row was pressed: a page is read, a folder shows what's in it.
    pub(super) fn press(&mut self, doc: DocSummaryDto, cx: &mut Context<Self>) {
        match is_folder(&doc) && self.shows() == Shows::Folders {
            true => self.toggle(doc.id, cx),
            false => self.go_to(Some(doc), cx),
        }
    }

    /// Show what's in `doc`, or hide it.
    pub(super) fn toggle(&mut self, doc: DocId, cx: &mut Context<Self>) {
        if !self.opened.remove(&doc) {
            self.opened.insert(doc);
        }
        self.cursor = Some(doc);
        cx.notify();
    }

    /// →: show what's inside, or go to the first of it if that's shown.
    pub(super) fn go_in(&mut self, cx: &mut Context<Self>) {
        let at = self.lines().find(|line| Some(line.doc.id) == self.cursor);
        let Some((id, holds, open)) = at.map(|line| (line.doc.id, line.holds, line.open)) else {
            return;
        };
        match (holds, open) {
            (0, _) => {}
            (_, false) => self.toggle(id, cx),
            (_, true) => self.step(|at, _| at + 1, cx),
        }
    }

    /// ←: hide what's inside, or go out to what this is in.
    pub(super) fn go_out(&mut self, cx: &mut Context<Self>) {
        let at = self.lines().find(|line| Some(line.doc.id) == self.cursor);
        let Some((id, open)) = at.map(|line| (line.doc.id, line.open)) else {
            return;
        };
        if open {
            return self.toggle(id, cx);
        }
        let over = self
            .find(id)
            .and_then(|doc| Some(self.way_to(doc).last()?.id));
        if let Some(over) = over {
            self.cursor = Some(over);
            cx.notify();
        }
    }

    /// Go to something on the way to what's open: a page is read, a folder, or `None` for the
    /// workspace, is shown in the list.
    pub(super) fn go_to(&mut self, doc: Option<DocSummaryDto>, cx: &mut Context<Self>) {
        match doc {
            Some(doc) if !is_folder(&doc) => return self.open(doc, cx),
            Some(folder) => {
                self.show_folders(cx);
                self.reveal(folder.id);
                self.opened.insert(folder.id);
            }
            None => {}
        }
        self.inside = None;
        self.turned(cx);
    }

    /// You may change `doc`: its text, its name and what's right in it.
    pub(super) fn may_change(&self, doc: &DocSummaryDto) -> bool {
        // A server without a setting on each doc says it for all of them.
        (doc.may_change).unwrap_or_else(|| self.may_write_in(doc.workspace_id))
    }

    /// You may take `doc` out of where it is, with all that's in it.
    pub(super) fn may_take_out(&self, doc: &DocSummaryDto) -> bool {
        let over = match self.way_to(doc).last() {
            Some(over) => self.may_change(over),
            None => self.may_write_in(doc.workspace_id),
        };
        over && self.may_change(doc) && (self.inside_of(doc).iter()).all(|d| self.may_change(d))
    }

    /// You may delete `doc`, with what's in it: also taking it out isn't enough, where everyone
    /// writes. Whoever made it does, or manages the workspace.
    pub(super) fn may_delete(&self, doc: &DocSummaryDto) -> bool {
        // An older server doesn't tell it apart.
        let may = |doc: &DocSummaryDto| doc.may_delete.unwrap_or(true);
        self.may_take_out(doc) && may(doc) && self.inside_of(doc).into_iter().all(may)
    }

    /// What you can do with `doc`, over its page; `None` if that's nothing.
    pub(super) fn menu_for(&self, doc: &DocSummaryDto) -> Option<Menu<DocAction>> {
        self.menu_of(doc, false)
    }

    /// The same from its row in the list, where it can also be opened, and has keys of its own.
    pub(super) fn menu_in_list(&self, doc: &DocSummaryDto) -> Option<Menu<DocAction>> {
        self.menu_of(doc, true)
    }

    fn menu_of(&self, doc: &DocSummaryDto, in_list: bool) -> Option<Menu<DocAction>> {
        use DocAction::*;
        let (change, take_out) = (self.may_change(doc), self.may_take_out(doc));
        if !change {
            return None;
        }
        let mut menu = Menu::new("doc-menu", doc.title.clone());
        if in_list {
            let open = MenuItem::new(Open, "Open").icon(match is_folder(doc) {
                true => Icon::ShowInFolder,
                false => Icon::File,
            });
            menu = menu.item(open.shortcut(keys::OPEN_DOC.shown()));
        }
        if self.takes_more(doc) {
            menu = menu
                .item(MenuItem::new(NewPage, "New page inside").icon(Icon::File))
                .item(MenuItem::new(NewFolder, "New folder inside").icon(Icon::Folder))
                .separator();
        }
        let rename = MenuItem::new(Rename, "Rename").icon(Icon::Edit);
        menu = menu.item(match in_list {
            true => rename.shortcut(keys::RENAME_DOC.shown()),
            false => rename,
        });
        if in_list && !is_folder(doc) {
            menu = menu.item(MenuItem::new(History, "History").icon(Icon::Pending));
        }
        if take_out && self.client.server_has_doc_trees() {
            menu = menu.item(MenuItem::new(Move, "Move…").icon(Icon::Move));
        }
        if self.may_set_access(doc) {
            let access =
                MenuItem::new(Access, "Who can see and change it…").icon(Icon::PrivateChannel);
            menu = menu.item(access);
        }
        if self.may_delete(doc) {
            let delete = MenuItem::new(Delete, "Delete").icon(Icon::Delete).danger();
            menu = menu.separator().item(delete);
        }
        Some(menu)
    }

    /// Something in `doc`'s menu was chosen, or it was left.
    pub(super) fn choose_from_menu(
        &mut self,
        event: MenuEvent<DocAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let doc = self.menu.close(window, cx).and_then(|id| {
            // One that was just made is open before it's in the list.
            let open = self.inside.as_ref().map(|inside| &inside.about);
            self.find(id).or(open.filter(|doc| doc.id == id))
        });
        if let (MenuEvent::Chose(action), Some(doc)) = (event, doc.cloned()) {
            let inside = Spot {
                workspace: doc.workspace_id,
                parent: Some(doc.id),
                name: doc.title.clone(),
            };
            match action {
                DocAction::Open => self.go_to(Some(doc), cx),
                DocAction::NewPage => self.write(Subject::New(inside), window, cx),
                DocAction::NewFolder => cx.emit(DocsAsk::Name(Naming::Folder(inside))),
                DocAction::Rename => self.ask_for_name(doc, cx),
                DocAction::Move => self.ask_where_to(doc, cx),
                DocAction::Access => self.show_access(doc, cx),
                DocAction::Delete => self.ask_to_delete(&doc, cx),
                DocAction::Copy => self.copy_as_markdown(cx),
                DocAction::History => {
                    if self.inside.is_none() {
                        self.open(doc, cx);
                    }
                    self.open_history(cx)
                }
            }
        }
        cx.notify();
    }

    /// You may say who sees and changes `doc`: whoever may change the workspace's settings,
    /// and the doc.
    pub(super) fn may_set_access(&self, doc: &DocSummaryDto) -> bool {
        let runs = self
            .place(doc.workspace_id)
            .is_some_and(Place::may_set_access);
        self.client.server_has_doc_access() && runs && self.may_change(doc)
    }

    pub(super) fn show_access(&self, doc: DocSummaryDto, cx: &mut Context<Self>) {
        let over = self.way_to(&doc).last().map(|over| over.title.clone());
        cx.emit(DocsAsk::Access(AccessTarget { doc, over }));
    }

    /// Who sees or changes something in `workspace` was set.
    pub(crate) fn access_changed(&mut self, workspace: WorkspaceId, cx: &mut Context<Self>) {
        self.reload(workspace, cx);
    }

    pub(super) fn ask_for_name(&self, doc: DocSummaryDto, cx: &mut Context<Self>) {
        cx.emit(DocsAsk::Name(Naming::Rename(Box::new(doc))));
    }

    fn ask_where_to(&self, doc: DocSummaryDto, cx: &mut Context<Self>) {
        let Some(place) = self.place(doc.workspace_id) else {
            return;
        };
        let docs = place.docs();
        // Where the server lets only those who manage the workspace open or hide anything.
        let is_free = place.manages() != Some(false);
        let may_put = |to: Option<&DocSummaryDto>| {
            let may_change = match to {
                Some(to) => self.may_change(to),
                None => place.may_write(),
            };
            may_change && (is_free || moving::opens_and_hides_nothing(docs, &doc, to))
        };
        // The same servers let everyone write at the top.
        let workspace = (&place.name[..], place.manages().is_some());
        let targets = moving::targets(docs, &doc, workspace, may_put);
        cx.emit(DocsAsk::Move(Box::new(doc), targets));
    }

    /// Put `doc` where someone chose, with what's in it.
    pub(crate) fn move_to(&mut self, doc: &DocSummaryDto, to: &Target, cx: &mut Context<Self>) {
        if self.is_asking(&format!("{} isn’t moved", doc.title), cx) {
            return;
        }
        let (client, id, into) = (self.client.clone(), doc.id, to.into);
        let job = (self.rt).spawn(async move { client.move_doc(id, into).await });
        let (workspace, name) = (doc.workspace_id, to.name.clone());
        // Open all the way down to it, or it would seem gone.
        let over = into.and_then(|to| self.find(to));
        let over = over.map_or(Vec::new(), |to| self.way_to(to));
        let way: Vec<DocId> = over.iter().map(|d| d.id).chain(into).collect();
        self.carry_out(job, cx, move |this, (), cx| {
            this.opened.extend(way);
            this.cursor = Some(id);
            this.reload(workspace, cx);
            cx.emit(DocsAsk::Say(format!("Moved to {name}.").into()));
        });
    }

    pub(super) fn ask_to_delete(&self, doc: &DocSummaryDto, cx: &mut Context<Self>) {
        let inside = self.inside_of(doc).len();
        cx.emit(DocsAsk::Delete(Box::new(doc.clone()), inside));
    }

    /// `doc` was made, or is called something else now: show where it is.
    pub(crate) fn named(&mut self, doc: &DocSummaryDto, cx: &mut Context<Self>) {
        let is_made = self.find(doc.id).is_none();
        if is_made && is_folder(doc) {
            self.show_folders(cx);
        }
        self.opened.extend(doc.parent);
        self.cursor = Some(doc.id);
        self.reload(doc.workspace_id, cx);
        cx.notify();
    }
}
