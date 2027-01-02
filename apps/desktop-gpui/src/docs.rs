//! Docs in the app (`docs.v1`, docs/plans/2026-12-27-docs.md): pages of Markdown that a
//! workspace keeps. Docs in the sidebar opens the page ([`page`]), which lists them as the tree
//! they stand in ([`tree`]), shows one ([`reader`], from the blocks of [`markdown`]) with its
//! history and [`pictures`], and has the editor ([`editor`]). The shell opens links, names
//! folders ([`naming`]), asks where one goes ([`moving`]), who sees it ([`access`]) and before
//! something is lost.
//!
//! Each community has its own, on a page of its own: what's in one is neither shown nor made
//! while you stand in another.
//!
//! What's asked of the server is asked when it's shown, and not kept. Going elsewhere puts
//! the page aside with what's being written in it, until you're back.
//!
//! On a server without docs none of it shows.

mod access;
mod adding;
mod beside;
mod cells;
mod changes;
mod comments;
mod editor;
mod find;
mod found;
mod here;
mod in_place;
mod markdown;
mod marks;
mod moving;
mod nameable;
mod names;
mod naming;
mod page;
mod person;
mod pictures;
mod reader;
mod said;
mod table;
#[cfg(test)]
mod tests;
pub(crate) mod text_editor;
mod together;
mod tree;
mod under;
mod when;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _,
    IntoElement as _, Role, SharedString, StatefulInteractiveElement as _, Subscription, Window,
};
use jiff::tz::TimeZone;
use time::OffsetDateTime;
use yapp_client_core::DocReads;
use yapp_domain::{DocCommentId, DocId, DocKind, DocPictureId, UserId, WorkspaceId};
use yapp_protocol::docs::DocSummaryDto;
use yapp_protocol::http::UserDto;

#[cfg(test)]
pub(crate) use self::access::pretend_access;
#[cfg(feature = "drawing-bench")]
pub(crate) use self::editor::{DocEditor, Subject};
pub(crate) use self::editor::{EDITOR_CONTEXT, SaveDoc};
pub(crate) use self::moving::KEY_CONTEXT as MOVE_CONTEXT;
#[cfg(test)]
pub(crate) use self::moving::pretend_moving;
#[cfg(test)]
pub(crate) use self::naming::pretend_naming;
pub(crate) use self::page::DocsPage;
pub(crate) use self::page::{
    BackInDocs, CloseBranch, CommentOnDoc, CopyFromDoc, FIND_CONTEXT, FindDoc, FirstDoc,
    LIST_CONTEXT, LastDoc, NewDoc, NewDocFolder, NextDoc, OVERVIEW_CONTEXT, OpenBranch, OpenDoc,
    PAGE_CONTEXT, PreviousDoc, RenameDoc,
};
use self::page::{DocsAsk, NOT_IN_IT};
pub(crate) use self::pictures::still;
use crate::attachments::LocalFile;
use crate::blocking::shown_name;
use crate::confirm::{Confirmation, asks};
use crate::file_menu::FileAction;
use crate::icons::{Icon, icon};
use crate::remote::Remote;
use crate::shell::Shell;
use crate::thread_summary::ago;
use crate::ui::row::{Row, named};
use crate::ui::toast::OnUndo;

/// The community whose docs they are; `None` while you're in none, for your copies alone.
type Whose = Option<WorkspaceId>;

/// The Docs pages, from when Docs was first opened.
pub(crate) struct Docs {
    /// One for each community it was opened in.
    pages: HashMap<Whose, (Entity<DocsPage>, Subscription)>,
    /// Whose has the main area, if not something else does.
    open: Option<Whose>,
    /// Beside the chat.
    beside: Option<beside::Beside>,
    /// The one that was there, until it's back in its card.
    leaves: Option<beside::Beside>,
    everywhere: Rc<Everywhere>,
}

/// What all of the pages go by.
#[derive(Default)]
struct Everywhere {
    /// How far you've read. It's kept as one, so no page has its own.
    reads: RefCell<DocReads>,
    /// The comments are shown beside a page, until YAPP quits.
    shows_comments: Cell<bool>,
    /// You hid the pages beside an open one. Kept on this device.
    hides_tree: Cell<bool>,
}

/// Where something new goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Spot {
    workspace: WorkspaceId,
    /// What it's made in; none for the top of the workspace's.
    parent: Option<DocId>,
    /// What that, or the workspace, is called.
    name: String,
}

fn is_folder(doc: &DocSummaryDto) -> bool {
    doc.kind == DocKind::Folder
}

/// What a doc is called among people: "folder" or "page".
fn kind_in_words(kind: DocKind) -> &'static str {
    match kind {
        DocKind::Folder => "folder",
        DocKind::Page | DocKind::Unknown => "page",
    }
}

/// Who wrote this version, as far as they're named.
fn authors(version: &DocSummaryDto) -> &[UserDto] {
    match version.authors.is_empty() {
        true => version.changed_by.as_slice(),
        false => &version.authors,
    }
}

/// Who wrote this version, in words: "Ada, Tom, Mo +2".
fn who_changed(version: &DocSummaryDto) -> String {
    who_changed_to(version, None)
}

/// The same in a sentence said to `you`: "Ada, you".
fn who_changed_to(version: &DocSummaryDto, you: Option<UserId>) -> String {
    let named = |author: &UserDto| match Some(author.id) == you {
        true => "you".to_owned(),
        false => shown_name(author).to_owned(),
    };
    let names: Vec<String> = authors(version).iter().map(named).collect();
    match (names.join(", "), version.more_authors) {
        (names, _) if names.is_empty() => "Someone".to_owned(),
        (names, 0) => names,
        (names, more) => format!("{names} +{more}"),
    }
}

/// "Ada, 5 min ago".
fn who_and_when(version: &DocSummaryDto, now: OffsetDateTime, tz: &TimeZone) -> String {
    let ms = |at: OffsetDateTime| at.unix_timestamp().saturating_mul(1000);
    let when = ago(ms(version.changed_at), ms(now), tz);
    format!("{}, {when}", who_changed(version))
}

impl Shell {
    /// Whether to show docs: on a server that has them, once you're somewhere, or while a copy
    /// of yours is there to take over.
    pub(crate) fn offers_docs(&self) -> bool {
        let is_any = !self.workspaces.is_empty() || self.has_doc_copies;
        !self.fixture && self.client.server_has_docs() && is_any
    }

    pub(crate) fn docs_open(&self) -> bool {
        self.docs_page().is_some()
    }

    /// The page, while it has the main area.
    pub(crate) fn docs_page(&self) -> Option<&Entity<DocsPage>> {
        let docs = self.docs.as_ref()?;
        docs.pages.get(&docs.open?).map(|(page, _)| page)
    }

    /// The page that's in front of you: in the main area, or beside the chat.
    pub(crate) fn docs_in_sight(&self) -> Option<&Entity<DocsPage>> {
        let beside = || Some(&self.docs.as_ref()?.beside.as_ref()?.page);
        self.docs_page().or_else(beside)
    }

    /// Something is being written that's gone if it isn't saved, also where you left it to go to
    /// a channel. Not in a page people write in together: that's kept as it's written.
    pub(crate) fn has_unsaved_doc(&self, cx: &App) -> bool {
        self.unsaved_docs(cx).next().is_some()
    }

    /// The communities in whose docs something is being written like that.
    fn unsaved_docs<'a>(&'a self, cx: &'a App) -> impl Iterator<Item = Whose> + 'a {
        let pages = self.docs.iter().flat_map(|docs| &docs.pages);
        let unsaved = pages.filter(|(_, (page, _))| page.read(cx).has_unsaved(cx));
        let beside = self.docs.iter().flat_map(Docs::beside_ones);
        let beside = beside.filter(|one| one.page.read(cx).has_unsaved(cx));
        let beside = beside.map(|one| Some(one.workspace));
        unsaved.map(|(whose, _)| *whose).chain(beside)
    }

    fn is_in_workspace(&self, id: WorkspaceId) -> bool {
        self.workspaces.iter().any(|w| w.id == id)
    }

    /// Something else takes the main area.
    pub(crate) fn close_docs(&mut self, cx: &mut Context<Self>) {
        if let Some(page) = self.docs_page().cloned() {
            page.update(cx, |p, cx| p.put_aside(cx));
        }
        if let Some(docs) = &mut self.docs {
            docs.open = None;
        }
    }

    /// Something about a page that's open for typing together may be new; `None` for any.
    pub(crate) fn live_doc_changed(&self, doc: Option<DocId>, cx: &mut Context<Self>) {
        if let Some(page) = self.docs_in_sight() {
            page.update(cx, |p, cx| p.live_doc_changed(doc, cx));
        }
        self.see_doc_mentions(cx);
    }

    /// The page in front of you is read: where it mentions you is seen. Not in its comments,
    /// which stand elsewhere ([`yapp_client_core::ClientHandle::saw_doc_mentions`]).
    pub(crate) fn see_doc_mentions(&self, cx: &App) {
        if !self.window_active || self.window_covered() {
            return;
        }
        if let Some(doc) = self
            .docs_in_sight()
            .and_then(|page| page.read(cx).reads_now(cx))
        {
            self.client.saw_doc_mentions(doc, None);
        }
    }

    /// Others opened docs in `workspace`, or left them.
    pub(crate) fn docs_open_changed(&self, workspace: WorkspaceId, cx: &mut Context<Self>) {
        if let Some(page) = self.docs_in_sight() {
            page.update(cx, |p, cx| p.docs_open_changed(workspace, cx));
        }
    }

    /// What you wrote in the doc `new` couldn't be joined with it, or for `None` you discarded a
    /// copy or some may have come. A new one is said where it can't be seen.
    pub(crate) fn doc_copies_changed(&mut self, new: Option<DocId>, cx: &mut Context<Self>) {
        let copies = match self.client.doc_copies() {
            Ok(copies) => copies,
            Err(e) => return log::warn!("reading your copies of docs: {e}"),
        };
        self.has_doc_copies = !copies.is_empty();
        let new = copies.iter().find(|copy| Some(copy.doc) == new);
        let new = new.map(|copy| (copy.doc, copy.title.clone()));
        let page = self.docs_in_sight().cloned();
        if let Some(page) = &page {
            page.update(cx, |p, cx| p.copies_are(copies, cx));
        }
        if let Some((doc, title)) = new
            && !page.is_some_and(|page| page.read(cx).shows_copies_of(doc))
        {
            let says = format!(
                "What you wrote in {title} isn’t all in it. Your copy is above the list in Docs."
            );
            self.show_toast(says, None, cx);
        }
        cx.notify();
    }

    /// Someone's name or picture may be another.
    pub(crate) fn doc_user_changed(&self, user: UserId, cx: &mut Context<Self>) {
        if let Some(page) = self.docs_in_sight() {
            page.update(cx, |p, cx| p.user_changed(user, cx));
        }
    }

    /// Which docs there are in `workspace`, or who sees them, changed.
    pub(crate) fn doc_list_changed(&self, workspace: WorkspaceId, cx: &mut Context<Self>) {
        if let Some(page) = self.docs_in_sight() {
            page.update(cx, |p, cx| p.list_changed(workspace, cx));
        }
    }

    pub(crate) fn retheme_docs(&self, cx: &mut Context<Self>) {
        if let Some(docs) = &self.docs {
            let theme = self.theme;
            let beside = docs.beside_ones().map(|one| &one.page);
            for page in docs.pages.values().map(|(page, _)| page).chain(beside) {
                page.update(cx, |p, cx| p.set_theme(theme, cx));
            }
        }
    }

    /// Your workspaces, the connection or whether this server has docs may have changed.
    pub(crate) fn docs_changed(&mut self, cx: &mut Context<Self>) {
        if self.docs.is_none() {
            return;
        }
        // A server on an older version for a moment doesn't cost anyone what they wrote.
        if !self.client.server_has_docs() {
            self.close_docs(cx);
            self.doc_beside_leaves(cx);
            return cx.notify();
        }
        self.docs_go_by_where_you_are(cx);
        self.tell_docs_where(cx);
    }

    /// You may be in another community than before, or have left one. The pages of one never show
    /// beside the channels of another; only something that would be lost stays until it's saved or
    /// discarded.
    fn docs_go_by_where_you_are(&mut self, cx: &mut Context<Self>) {
        let unsaved: Vec<Whose> = self.unsaved_docs(cx).collect();
        let here = self.shown_workspace();
        let open = self.docs.as_ref().and_then(|docs| docs.open);
        if open.is_some_and(|whose| whose != here && !unsaved.contains(&whose)) {
            self.close_docs(cx);
            cx.notify();
        }
        let left = |whose: &Whose| whose.is_some_and(|id| !self.is_in_workspace(id));
        let pages = self.docs.iter().flat_map(|docs| docs.pages.keys());
        let drop: Vec<Whose> = pages
            .filter(|whose| left(whose) && !unsaved.contains(whose))
            .copied()
            .collect();
        if let Some(docs) = &mut self.docs {
            docs.pages.retain(|whose, _| !drop.contains(whose));
        }
    }

    /// The connection is back: what the list missed is fetched.
    pub(crate) fn docs_connected(&self, cx: &mut Context<Self>) {
        if let Some(page) = self.docs_in_sight() {
            page.update(cx, |p, cx| p.connected_again(cx));
        }
    }

    fn tell_docs_where(&self, cx: &mut Context<Self>) {
        let beside = |docs: &Docs| docs.beside.as_ref().map(|one| one.workspace);
        let docs = self.docs.as_ref();
        let whose = docs.and_then(|docs| docs.open.unwrap_or_else(|| beside(docs)));
        let place = self.workspaces.iter().find(|w| Some(w.id) == whose);
        let place = place.map(|w| (w.id, w.name.clone()));
        if let Some(page) = self.docs_in_sight() {
            page.update(cx, |p, cx| p.set_place(place, cx));
        }
    }

    /// Show the docs of the community you're in: their list, or what you were writing there.
    pub(crate) fn open_docs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let unsaved: Vec<Whose> = self.unsaved_docs(cx).collect();
        // What you wrote in a community you're no longer in can be got at nowhere else.
        let left = |whose: &&Whose| whose.is_some_and(|id| !self.is_in_workspace(id));
        let left = unsaved.iter().find(left).copied();
        let whose = left.unwrap_or_else(|| self.shown_workspace());
        self.show_docs(whose, DocsPage::opened, window, cx);
        let elsewhere = (self.workspaces.iter())
            .filter(|w| Some(w.id) != whose && unsaved.contains(&Some(w.id)));
        let names: Vec<&str> = elsewhere.map(|w| w.name.as_str()).collect();
        if !names.is_empty() {
            let names = names.join(" and ");
            let says = format!("What you’re writing in {names} isn’t saved. It’s in Docs there.");
            self.show_toast(says, None, cx);
        }
    }

    /// Show the page `doc` of `workspace` in the main area, at that `thread` of its comments if
    /// it's about one, and be in that community. Something you're writing there and didn't save
    /// stays instead.
    pub(crate) fn open_doc_at(
        &mut self,
        workspace: WorkspaceId,
        doc: DocId,
        thread: Option<DocCommentId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let show = |p: &mut DocsPage, cx: &mut Context<DocsPage>| {
            p.open_at(workspace, doc, thread, cx);
        };
        self.show_docs(Some(workspace), show, window, cx);
        self.be_in_workspace(workspace, cx);
    }

    /// Give the Docs page of a community the main area, and have it `show` something.
    fn show_docs(
        &mut self,
        whose: Whose,
        show: impl FnOnce(&mut DocsPage, &mut Context<DocsPage>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.offers_docs() {
            return;
        }
        let open = self.docs.as_ref().and_then(|docs| docs.open);
        if open != Some(whose) {
            // Menus belong to what's being covered; the other pages give way.
            self.close_menus();
            self.close_pages(cx);
        }
        // The same page isn't open twice.
        self.doc_beside_leaves(cx);
        self.forget_leaving_doc(cx);
        self.docs_kept().open = Some(whose);
        if self.docs_page().is_none() {
            let made = self.new_docs_page(whose, window, cx);
            self.docs_kept().pages.insert(whose, made);
        }
        if let Some(page) = self.docs_page().cloned() {
            page.update(cx, show);
            self.tell_docs_where(cx);
            window.focus(&page.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn docs_kept(&mut self) -> &mut Docs {
        self.docs.get_or_insert_with(|| Docs {
            pages: HashMap::new(),
            open: None,
            beside: None,
            leaves: None,
            everywhere: Rc::new(Everywhere {
                reads: RefCell::new(self.client.doc_reads()),
                hides_tree: Cell::new(self.client.hides_docs_tree()),
                ..Everywhere::default()
            }),
        })
    }

    fn new_docs_page(
        &mut self,
        whose: Whose,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<DocsPage>, Subscription) {
        let everywhere = self.docs_kept().everywhere.clone();
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let page = cx.new(|cx| DocsPage::new(rt, client, theme, whose, everywhere, cx));
        let asks = cx.subscribe_in(&page, window, Self::docs_ask);
        (page, asks)
    }

    fn docs_ask(
        &mut self,
        page: &Entity<DocsPage>,
        ask: &DocsAsk,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = page.downgrade();
        match ask {
            DocsAsk::BackToForYou => self.back_to_activity(window, cx),
            DocsAsk::BackToChat => self.close_page_beside(window, cx),
            DocsAsk::OpenLink(text, address) => self.open_link(text, address, window, cx),
            DocsAsk::Person(name, at) => self.open_mention_card(name, *at, window, cx),
            DocsAsk::Someone(someone) => self.show_someone(someone, window, cx),
            DocsAsk::PersonInText(name, text) => self.open_card_by_text(name, text, window, cx),
            DocsAsk::Picture(does, doc, id, shows) => {
                self.with_doc_picture((*doc, *id, shows.clone()), *does, window, cx)
            }
            DocsAsk::Say(words) => self.show_toast(words.clone(), None, cx),
            DocsAsk::Deleted(words, doc, workspace) => {
                let (doc, workspace) = (*doc, *workspace);
                let undo: OnUndo<Self> = Rc::new(move |this, _, cx| {
                    let undone = page.update(cx, |p, cx| p.undo_delete(doc, workspace, cx));
                    // It went with its community.
                    if undone.is_err() {
                        this.show_toast(format!("It isn’t back: {NOT_IN_IT}."), None, cx);
                    }
                });
                self.show_toast(words.clone(), Some(undo), cx);
            }
            DocsAsk::Discard => {
                let sure =
                    Confirmation::new(asks::discard_doc(), cx, move |_: &mut Self, window, cx| {
                        let _ = page.update(cx, |p, cx| p.stop_writing(window, cx));
                    })
                    .or_stay("Keep writing");
                self.ask(sure, window, cx);
            }
            DocsAsk::LeftWriting => {
                self.docs_go_by_where_you_are(cx);
                // Its community is gone, and the channel has the main area again.
                if self.docs_in_sight().is_none() {
                    self.focus_composer(window, cx);
                }
            }
            DocsAsk::DiscardCopy(copy) => {
                let (ask, id) = (asks::discard_doc_copy(&copy.title), copy.id);
                let sure = Confirmation::new(ask, cx, move |_, _, cx| {
                    let _ = page.update(cx, |p, cx| p.discard_copy(id, cx));
                })
                .or_stay("Keep it");
                self.ask(sure, window, cx);
            }
            DocsAsk::DeleteComment(comments, id, answers) => {
                let (comments, id) = (comments.clone(), *id);
                let ask = asks::delete_doc_comment(*answers);
                let sure = Confirmation::new(ask, cx, move |_, _, cx| {
                    let _ = comments.update(cx, |c, cx| c.delete(id, cx));
                });
                self.ask(sure, window, cx);
            }
            DocsAsk::Name(naming) => self.name_doc(naming.clone(), page, window, cx),
            DocsAsk::Access(target) => self.open_doc_access(target.clone(), page, window, cx),
            DocsAsk::Move(doc, targets) => {
                self.move_doc((**doc).clone(), targets.clone(), page, window, cx)
            }
            DocsAsk::MoveSeen(doc, to) => {
                self.ask_to_move_doc((**doc).clone(), to.clone(), page, window, cx)
            }
            DocsAsk::Moved(words, moved) => {
                let moved = moved.clone();
                let undo: OnUndo<Self> = Rc::new(move |this, _, cx| {
                    let undone = page.update(cx, |p, cx| p.undo_move(moved.clone(), cx));
                    if undone.is_err() {
                        this.show_toast(moved.is_out_of_reach(), None, cx);
                    }
                });
                self.show_toast(words.clone(), Some(undo), cx);
            }
            DocsAsk::Delete(doc, inside) => {
                let place = self.workspaces.iter().find(|w| w.id == doc.workspace_id);
                let place = place.map_or("the community", |w| &w.name);
                let ask = asks::delete_doc(&doc.title, kind_in_words(doc.kind), *inside, place);
                let (doc, inside) = (doc.clone(), *inside);
                let sure = Confirmation::new(ask, cx, move |_, _, cx| {
                    let _ = page.update(cx, |p, cx| p.delete(&doc, inside, cx));
                });
                self.ask(sure, window, cx);
            }
        }
    }

    /// Do `does` with a picture of a page, as with one in a message: opened, copied or saved.
    fn with_doc_picture(
        &mut self,
        (doc, id, shows): (DocId, DocPictureId, SharedString),
        does: FileAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();
        let job = (self.rt).spawn(async move { client.doc_picture_file(doc, id, &shows).await });
        cx.spawn_in(window, async move |this, cx| {
            let got = Remote::from_result(job.await);
            let _ = this.update_in(cx, |this, window, cx| match got {
                Remote::Loaded((file, path)) => {
                    this.local_files.insert(file.id, LocalFile::Ready(path));
                    this.run_file(does, &file, None, window, cx);
                }
                Remote::Failed(why) => {
                    this.show_problem(format!("The picture can’t be had now. {why}"));
                    cx.notify();
                }
                Remote::Loading => {}
            });
        })
        .detach();
    }

    pub(crate) fn render_docs_place(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let open = self.docs_open();
        let tint = if open { t.colors.text } else { t.colors.muted };
        Row::new("open-docs", "Docs")
            .lead(icon(Icon::Book, t.layout.icon, tint))
            .selected(open)
            .build(&t)
            .role(Role::Button)
            .aria_label(named("Docs", open))
            .debug_selector(|| "open-docs".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.open_docs(window, cx)))
            .into_any_element()
    }
}
