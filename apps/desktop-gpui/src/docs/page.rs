//! The Docs page of a community: its docs, under its name, as a tree. ↑ ↓ Home End move, → and ←
//! show and hide what's inside, Enter opens one, inside this page ("Docs / House rules"),
//! and from there its history ([`history`]). Escape and the back key lead back a step at a time. How
//! the list is drawn, and its other two ways, are in [`overview`].
//!
//! Those who may change a doc also get Edit, Restore, Rename and Delete, and make others in it.
//! Whether you may is what the server said with the list. What's about the tree is in
//! [`branches`], the same tree beside an open page in [`side_tree`], moving one in [`moves`], how it's all drawn in [`view`]. What was deleted is in
//! the [`bin`], a page of its own over the list.
//!
//! On a server with `docs.live.v1` a page is open for typing together instead ([`Together`]):
//! there's no Edit, and going elsewhere closes it, as others see who's there.

mod bin;
mod branches;
mod copies;
#[cfg(feature = "drawing-bench")]
mod for_bench;
mod history;
mod moves;
mod overview;
mod side_tree;
mod text_menu;
mod view;
mod way;
mod who;

use std::borrow::Cow;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    Pixels, Point, ScrollHandle, SharedString, Subscription, Task, WeakEntity, Window, actions,
};
use jiff::tz::TimeZone;
use time::OffsetDateTime;
use yapp_client_core::live_docs::{DocCopy, DocsOpenNow};
use yapp_client_core::{ClientError, ClientHandle, DocSaved};
use yapp_domain::{DocCommentId, DocId, DocKind, DocPictureId, UserId, WorkspaceId};
use yapp_protocol::docs::{DocDto, DocSummaryDto, DocsResponse};

use self::bin::Bin;
use self::copies::Seeing;
use self::history::History;
pub(crate) use self::moves::{Moved, NOT_IN_IT};
pub(crate) use self::overview::FIND_CONTEXT;
use self::overview::{Overview, Shows};
use self::side_tree::SideTree;
use self::text_menu::TextSpot;
use super::access::AccessTarget;
use super::comments::Comments;
use super::editor::{DocEditor, EditorEvent, Subject, read_with};
use super::here::{Known, Readers, Watching};
use super::moving::Target;
use super::nameable::{self, Everyone};
use super::naming::Naming;
use super::person::Someone;
use super::pictures::DocPictures;
use super::reader::Reader;
use super::text_editor::{PressedName, TextEditor};
use super::together::{Together, TogetherEvent};
use super::{Everywhere, Whose};
use crate::avatar::ProfileImages;
use crate::file_menu::FileAction;
use crate::job::Answer;
use crate::remote::Remote;
use crate::theme::Theme;
use crate::ui::menu::ContextMenu;

pub(crate) const LIST_CONTEXT: &str = "Docs";
pub(crate) const PAGE_CONTEXT: &str = "DocsPage";
/// The list of pages with what's over it, and nothing that's opened from it.
pub(crate) const OVERVIEW_CONTEXT: &str = "DocsOverview";

actions!(
    yapp_docs,
    [
        NextDoc,
        PreviousDoc,
        FirstDoc,
        LastDoc,
        OpenDoc,
        OpenBranch,
        CloseBranch,
        CopyFromDoc,
        CommentOnDoc,
        BackInDocs,
        FindDoc,
        NewDoc,
        NewDocFolder,
        RenameDoc
    ]
);

/// Whether For you waits behind Docs, as you opened a page from there.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ForYou {
    No,
    /// Back leads there from the page.
    BehindPage,
    /// You've seen the list since: back leads there from that.
    BehindList,
}

/// Where the first step back out of a page leads.
enum LeadsTo {
    List,
    ForYou,
    Chat,
}

/// What the page asks of the shell.
pub(crate) enum DocsAsk {
    /// Back to For you, which waits.
    BackToForYou,
    /// Back to the chat this page is beside.
    BackToChat,
    OpenLink(SharedString, SharedString),
    /// Show the card of whoever this names (`@ada`), at that point.
    Person(SharedString, Point<Pixels>),
    /// The same for a name clicked in the text that's written, which keeps the keys.
    PersonInText(PressedName, Entity<TextEditor>),
    /// Somebody's picture or name was pressed: their card, or the menu they have everywhere.
    Someone(Someone),
    /// Do this with a picture of a page, which is said to show that.
    Picture(FileAction, DocId, DocPictureId, SharedString),
    /// Ask first, saying how many are inside it, then [`DocsPage::delete`].
    Delete(Box<DocSummaryDto>, usize),
    /// Show who sees and changes it, then [`DocsPage::access_changed`].
    Access(AccessTarget),
    /// Ask which of these it goes to, then [`DocsPage::move_to`].
    Move(Box<DocSummaryDto>, Vec<Target>),
    /// Others see it there than now: ask first, then [`DocsPage::move_to`].
    MoveSeen(Box<DocSummaryDto>, Target),
    /// Ask for a name, then [`DocsPage::named`].
    Name(Naming),
    /// Ask first, then [`DocsPage::discard_copy`].
    DiscardCopy(Box<DocCopy>),
    /// Ask first, saying how many answers go with it, then [`Comments::delete`].
    DeleteComment(WeakEntity<Comments>, DocCommentId, usize),
    /// Ask first, then [`DocsPage::stop_writing`].
    Discard,
    /// The editor was left: nothing is unsaved here any more.
    LeftWriting,
    Say(SharedString),
    /// Say that a doc of a workspace is deleted, with Undo: [`DocsPage::undo_delete`].
    Deleted(SharedString, DocId, WorkspaceId),
    /// Say that a doc is moved, with Undo: [`DocsPage::undo_move`].
    Moved(SharedString, Moved),
}

impl EventEmitter<DocsAsk> for DocsPage {}

/// A community with its docs.
struct Place {
    id: WorkspaceId,
    name: String,
    docs: Remote<DocsResponse>,
    /// Who has which open, while the list is shown.
    watching: Option<Watching>,
    open: DocsOpenNow,
    /// What's said while they may be old: they couldn't be loaded again.
    old: Option<String>,
    /// They're only those this device kept: the list wasn't here since the start.
    is_kept: bool,
    asked: Asked,
    changed: Changed,
    _load: Option<Task<()>>,
}

/// What others changed in a workspace's list since it was asked for.
enum Changed {
    Nothing,
    /// It's asked for in a moment: more changes may come until then.
    JustNow {
        _wait: Task<()>,
    },
    /// It's asked for as soon as the one that's on its way is here.
    Since,
}

/// So long others' changes are waited for, to ask for the list once and not for each of them.
const MORE_MAY_COME: Duration = Duration::from_secs(1);

/// Where the question for a workspace's list is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Asked {
    Answered,
    Waiting,
    /// The connection may have come back since it was asked. If it fails, that's from before.
    Overtaken,
}

impl Place {
    fn docs(&self) -> &[DocSummaryDto] {
        self.docs.loaded().map_or(&[], |all| &all.docs)
    }

    fn stop_watching(&mut self) {
        self.watching = None;
        self.open.clear();
    }

    /// You may say who sees and changes its docs. A server that doesn't say so has those who may
    /// write at the top do it.
    fn may_set_access(&self) -> bool {
        self.manages().unwrap_or_else(|| self.may_write())
    }

    /// You manage it. `None` on a server from before every member wrote there.
    fn manages(&self) -> Option<bool> {
        self.docs.loaded()?.may_set_access
    }

    /// Its name, and that everyone writes at its top: the same servers that say who manages it let
    /// them.
    fn top(&self) -> (&str, bool) {
        (&self.name, self.manages().is_some())
    }

    fn may_write(&self) -> bool {
        self.docs.loaded().is_some_and(|all| all.may_write)
    }
}

/// One version of a doc, read.
struct Text {
    doc: DocDto,
    reader: Reader,
}

/// What of the open doc is shown.
enum Part {
    /// Its newest version.
    Newest,
    /// Its versions, and the one of them that's chosen.
    History(Box<History>),
}

/// The doc open inside the page.
struct Inside {
    /// As the list, or the last answer, had it.
    about: DocSummaryDto,
    part: Part,
    /// Of the newest version.
    text: Remote<Text>,
    /// Its newest text, on a server where people type together.
    live: Option<Entity<Together>>,
    _load: Option<Task<()>>,
}

/// What's said of a page opened before it's in a list here, until it or the list has come.
fn not_listed(workspace: WorkspaceId, doc: DocId) -> DocSummaryDto {
    DocSummaryDto {
        id: doc,
        workspace_id: workspace,
        kind: DocKind::Page,
        parent: None,
        closed: false,
        may_change: Some(false),
        may_delete: None,
        title: "Page".into(),
        version: NOT_LISTED,
        changed_by: None,
        changed_at: OffsetDateTime::UNIX_EPOCH,
        authors: Vec::new(),
        more_authors: 0,
    }
}

/// No doc has this version.
const NOT_LISTED: u32 = 0;

impl Inside {
    /// The list says who sees and changes it now, and where it is.
    fn as_listed(&mut self, now: &DocSummaryDto) {
        if self.about.version == NOT_LISTED {
            self.about = now.clone();
        }
        let text = match &mut self.text {
            Remote::Loaded(text) => Some(&mut text.doc.summary),
            _ => None,
        };
        for doc in std::iter::once(&mut self.about).chain(text) {
            (doc.closed, doc.parent) = (now.closed, now.parent);
            (doc.may_change, doc.may_delete) = (now.may_change, now.may_delete);
        }
    }

    /// The page people type in, while it's what is shown.
    fn live(&self) -> Option<&Entity<Together>> {
        let live = self.live.as_ref()?;
        matches!(self.part, Part::Newest).then_some(live)
    }
}

pub(crate) struct DocsPage {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    tz: TimeZone,
    /// The community these are the docs of, while you are in it.
    place: Option<Place>,
    /// Where your call's picture is here, if it is (`call_in_view.rs`).
    call: Option<crate::call_in_view::Place>,
    /// Those of the open doc.
    pictures: Entity<DocPictures>,
    /// The doc the keys are on in the list.
    cursor: Option<DocId>,
    /// You went there. Else it's only the first one, which says nothing of where you want to be.
    went_there: bool,
    /// Those whose insides are shown in the list, until YAPP quits.
    opened: HashSet<DocId>,
    /// What can be done with one, from its row.
    menu: ContextMenu<DocId>,
    /// Of the text that's shown.
    text_menu: ContextMenu<TextSpot>,
    /// The names on the path that there's no room for.
    way_menu: ContextMenu<()>,
    for_you: ForYou,
    /// It's one page beside the chat, not in the main area.
    beside_chat: bool,
    /// Where the name in it was pressed whose menu is open, and the pointer then.
    behind_name: Option<(TextSpot, Point<Pixels>)>,
    inside: Option<Inside>,
    /// What was deleted, in place of the list: nothing is open or being written then.
    bin: Option<Bin>,
    /// Something else has the main area: nobody sees this one, and you're in none of its docs.
    is_aside: bool,
    /// The page people type in that was open when something else took the main area, or that was
    /// saved since.
    was_in: Option<DocSummaryDto>,
    /// Over what's inside, or over the list.
    writing: Option<(Entity<DocEditor>, Subscription)>,
    /// What you wrote and couldn't be joined with its page, the newest first.
    copies: Vec<DocCopy>,
    /// One of them, over the page or the list.
    seeing: Option<Seeing>,
    /// A delete or a restore on its way.
    asking: Option<Task<()>>,
    went_wrong: Option<String>,
    scope: FocusHandle,
    /// The list, also of versions.
    rows: FocusHandle,
    /// The list had them at its last draw.
    list_had_keys: bool,
    /// The text, which scrolls with the keys.
    reading: FocusHandle,
    back: FocusHandle,
    /// The view changed under the keys: they go to where they belong in it.
    refocus: bool,
    list_scroll: ScrollHandle,
    text_scroll: ScrollHandle,
    everywhere: Rc<Everywhere>,
    /// Of who has a page open.
    images: ProfileImages,
    known: Known,
    overview: Overview,
    /// The tree beside the open page.
    side: SideTree,
}

impl Focusable for DocsPage {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match (&self.writing, &self.inside) {
            (Some((editor, _)), _) => editor.focus_handle(cx),
            _ if self.seeing.is_some() => self.reading.clone(),
            (None, Some(inside)) if inside.live().is_some() => inside
                .live()
                .map_or(self.reading.clone(), |live| live.focus_handle(cx)),
            (None, Some(inside)) => match (&inside.part, &inside.text) {
                (Part::History(history), _) if history.has_keys_in_page() => self.reading.clone(),
                (Part::History(history), _) if history.is_listed() => self.rows.clone(),
                (Part::Newest, Remote::Loaded(_)) => self.reading.clone(),
                // Nothing in it takes the keys yet, and Back has to work.
                _ => self.scope.clone(),
            },
            _ => self.rows.clone(),
        }
    }
}

impl DocsPage {
    pub(super) fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        whose: Whose,
        everywhere: Rc<Everywhere>,
        cx: &mut Context<Self>,
    ) -> Self {
        let pictures = DocPictures::new(rt.clone(), client.clone(), cx);
        cx.observe(&pictures, |_, _, cx| cx.notify()).detach();
        cx.observe_global::<Everyone>(|_, cx| cx.notify()).detach();
        let overview = Overview::new(&client, whose, &theme, cx);
        DocsPage {
            theme,
            rt,
            client,
            pictures,
            tz: TimeZone::system(),
            place: None,
            call: None,
            cursor: None,
            went_there: false,
            opened: HashSet::new(),
            menu: ContextMenu::new(cx),
            text_menu: ContextMenu::new(cx),
            way_menu: ContextMenu::new(cx),
            for_you: ForYou::No,
            beside_chat: false,
            behind_name: None,
            inside: None,
            bin: None,
            is_aside: false,
            was_in: None,
            writing: None,
            copies: Vec::new(),
            seeing: None,
            asking: None,
            went_wrong: None,
            scope: cx.focus_handle(),
            rows: cx.focus_handle().tab_stop(true),
            list_had_keys: false,
            reading: cx.focus_handle().tab_stop(true),
            back: cx.focus_handle().tab_stop(true),
            refocus: false,
            list_scroll: ScrollHandle::new(),
            text_scroll: ScrollHandle::new(),
            everywhere,
            images: ProfileImages::default(),
            known: Known::default(),
            overview,
            side: SideTree::new(cx),
        }
    }

    pub(crate) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        self.overview.set_theme(&theme, cx);
        if let Some((editor, _)) = &self.writing {
            editor.update(cx, |e, cx| e.set_theme(theme, cx));
        }
        if let Some(live) = self.inside.as_ref().and_then(|i| i.live.as_ref()) {
            live.update(cx, |live, cx| live.set_theme(theme, cx));
        }
        cx.notify();
    }

    /// Something else takes the main area. A page people type in is closed: the others see
    /// who's there, and what you wrote is sent all the same.
    pub(crate) fn put_aside(&mut self, cx: &mut Context<Self>) {
        (self.is_aside, self.for_you) = (true, ForYou::No);
        self.place.iter_mut().for_each(Place::stop_watching);
        (self.seeing, self.bin) = (None, None);
        self.cover_live(cx);
        if let Some(inside) = self.inside.take_if(|i| i.live.is_some()) {
            self.was_in = Some(inside.about);
            cx.notify();
        }
        if let Some(left) = self.follow_reading() {
            self.reload(left, cx);
        }
        self.keep_time(false, cx);
        self.stop_finding(cx);
        // Coming back starts at the list, unless something is being written.
        if self.writing.is_none() {
            self.pictures.update(cx, |pictures, cx| pictures.let_go(cx));
        }
    }

    /// Docs was chosen in the sidebar: the list, as it is now, unless something is being
    /// written, or you come back to the page you were in.
    pub(crate) fn opened(&mut self, cx: &mut Context<Self>) {
        self.is_aside = false;
        if self.writing.is_none() {
            (self.inside, self.went_wrong) = (None, None);
            self.pictures.update(cx, |pictures, cx| pictures.let_go(cx));
        }
        (self.seeing, self.bin) = (None, None);
        self.look_for_copies(cx);
        if let Some(doc) = self.was_in.take().filter(|_| self.writing.is_none()) {
            self.open(doc, cx);
        }
        self.load_place(cx);
        cx.notify();
    }

    /// The page `doc` was chosen elsewhere: show it, whether or not the list has it yet. With
    /// `thread` of its comments in view, if there's one. Not over something that's being written
    /// and would be lost.
    pub(crate) fn open_at(
        &mut self,
        workspace: WorkspaceId,
        doc: DocId,
        thread: Option<DocCommentId>,
        cx: &mut Context<Self>,
    ) {
        self.is_aside = false;
        let editor = self.writing.as_ref().map(|(editor, _)| editor.read(cx));
        if editor.is_some_and(|editor| editor.has_unsaved(cx) || editor.is_saving()) {
            let says = "You’re still writing this. Save it or leave it, then open the page again.";
            cx.emit(DocsAsk::Say(says.into()));
            return;
        }
        (self.writing, self.was_in) = (None, None);
        self.look_for_copies(cx);
        let about = self.find(doc).cloned();
        self.open(about.unwrap_or_else(|| not_listed(workspace, doc)), cx);
        let live = self.inside.as_ref().and_then(Inside::live).cloned();
        if let (Some(live), Some(thread)) = (live, thread) {
            live.update(cx, |live, cx| live.show_thread(thread, cx));
        }
        self.load_place(cx);
    }

    /// What's shown was opened from For you, which waits.
    pub(crate) fn came_from_for_you(&mut self, cx: &mut Context<Self>) {
        self.for_you = ForYou::BehindPage;
        cx.notify();
    }

    /// It's beside the chat, and back leads there.
    pub(super) fn stands_beside_chat(&mut self) {
        self.beside_chat = true;
    }

    /// It's in the main area from now on.
    pub(super) fn stands_in_docs(&mut self) {
        self.beside_chat = false;
    }

    fn leads_to(&self) -> LeadsTo {
        match self.for_you {
            _ if self.beside_chat => LeadsTo::Chat,
            ForYou::BehindPage => LeadsTo::ForYou,
            ForYou::No | ForYou::BehindList => LeadsTo::List,
        }
    }

    /// The first step back out of what's open.
    fn leave_page(&mut self, cx: &mut Context<Self>) {
        match self.leads_to() {
            LeadsTo::ForYou => cx.emit(DocsAsk::BackToForYou),
            LeadsTo::Chat => cx.emit(DocsAsk::BackToChat),
            LeadsTo::List => {
                self.inside = None;
                self.turned(cx);
            }
        }
    }

    /// Whether the way back to For you is in the header here. What you write in has a header of
    /// its own, without one.
    pub(crate) fn leads_to_for_you(&self) -> bool {
        self.for_you != ForYou::No && self.writing.is_none()
    }

    /// Around all of it that can have the keys.
    pub(crate) fn scope(&self) -> &FocusHandle {
        &self.scope
    }

    /// Whether `doc` is what's open, also while it's on its way.
    pub(crate) fn is_in(&self, doc: DocId) -> bool {
        let inside = self.inside.as_ref().filter(|_| self.writing.is_none());
        inside.is_some_and(|inside| inside.about.id == doc)
    }

    /// The page people type in whose text is what's shown.
    pub(crate) fn reads_now(&self, cx: &App) -> Option<DocId> {
        let is_covered = self.writing.is_some() || self.seeing.is_some();
        let live = self.inside.as_ref().filter(|_| !is_covered)?.live()?;
        let live = live.read(cx);
        live.about().map(|_| live.id())
    }

    /// The community these are the docs of, as it's called now, or `None` once you're not in it.
    /// Its list is asked for if it's new, or couldn't be loaded.
    pub(crate) fn set_place(
        &mut self,
        place: Option<(WorkspaceId, String)>,
        cx: &mut Context<Self>,
    ) {
        let before = self.place.take();
        let mut load = false;
        self.place = place.map(|(id, name)| match before {
            Some(place) => {
                let failed = matches!(place.docs, Remote::Failed(_)) || place.old.is_some();
                let asked = match place.asked {
                    Asked::Answered => {
                        load = failed;
                        Asked::Answered
                    }
                    // What it comes to isn't known yet.
                    Asked::Waiting | Asked::Overtaken => Asked::Overtaken,
                };
                Place {
                    name,
                    asked,
                    ..place
                }
            }
            None => {
                load = true;
                Place {
                    id,
                    name,
                    docs: Remote::Loading,
                    watching: None,
                    open: DocsOpenNow::default(),
                    old: None,
                    is_kept: false,
                    asked: Asked::Answered,
                    changed: Changed::Nothing,
                    _load: None,
                }
            }
        });
        if load {
            self.load_place(cx);
        }
        self.keep_cursor();
        // What couldn't be searched without a connection is now, if it's back.
        self.look_in_texts(cx);
        self.retry_bin(cx);
        self.follow_server(cx);
        cx.notify();
    }

    /// The server may be on another version: with typing together, or without. What you wrote
    /// goes before how it's written.
    fn follow_server(&mut self, cx: &mut Context<Self>) {
        let has = self.client.server_has_live_docs();
        let Some(inside) = self.inside.as_ref().filter(|_| self.writing.is_none()) else {
            return;
        };
        let changes = match &inside.live {
            Some(live) => !has && !live.read(cx).has_unsent(),
            None => has,
        };
        if changes && matches!(inside.part, Part::Newest) {
            let about = inside.about.clone();
            self.open(about, cx);
        }
    }

    /// `doc`, or `None` for any, may have something new in it.
    pub(crate) fn live_doc_changed(&mut self, doc: Option<DocId>, cx: &mut Context<Self>) {
        let live = self.inside.as_ref().and_then(|i| i.live.as_ref());
        if let Some(live) = live
            && doc.is_none_or(|doc| doc == live.read(cx).id())
        {
            let live = live.clone();
            live.update(cx, |live, cx| live.follow(cx));
            if self.history().is_some() && live.read(cx).is_closed_to_you() {
                return self.leave_history(cx);
            }
            if let Some(text) = self.history().and_then(|_| live.read(cx).text(cx)) {
                self.history_goes_on(&text, cx);
            }
        }
    }

    /// Write a comment on the page that's open. Whether that can be done here.
    fn comment(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let live = self.inside.as_ref().and_then(Inside::live);
        let is_covered = self.writing.is_some() || self.seeing.is_some();
        let live = live.filter(|_| !is_covered).cloned();
        live.is_some_and(|live| live.update(cx, |live, cx| live.comment(window, cx)))
    }

    fn shows_list(&self) -> bool {
        self.writing.is_none() && self.inside.is_none()
    }

    /// Where the page is whose history is open.
    fn in_history(&self) -> Option<WorkspaceId> {
        self.history()?;
        Some(self.inside.as_ref()?.about.workspace_id)
    }

    /// The connection is back, or another one: what was to be heard in between wasn't.
    pub(crate) fn connected_again(&mut self, cx: &mut Context<Self>) {
        if self.shows_list() || self.side.is_shown {
            self.load_place(cx);
        } else if let Some(workspace) = self.in_history() {
            self.reload(workspace, cx);
            self.ask_again_for_versions(cx);
        }
    }

    /// Hear who has which docs open, and what changes in the list, while the list is what's shown,
    /// or stands beside a page, or the bin: that's also how it's heard that one is deleted or restored.
    /// In a page's history that's how it's known that there's a new version, or that you may no
    /// longer read the old ones.
    fn mind_the_list(&mut self, cx: &mut Context<Self>) {
        let (shows_list, in_history) = (self.shows_list(), self.in_history());
        self.keep_time(shows_list, cx);
        if shows_list && self.for_you == ForYou::BehindPage {
            self.for_you = ForYou::BehindList;
        }
        // Below that: a page with the tree beside it isn't the list.
        let shows_list = shows_list || self.side.is_shown;
        if !shows_list {
            self.overview.missed = true;
        } else if self.overview.missed {
            // Nobody said what changed in them while something else was shown.
            self.load_place(cx);
        }
        let has = self.client.server_has_live_docs();
        if let Some(place) = &mut self.place {
            if !has || !(shows_list || in_history == Some(place.id)) {
                place.stop_watching();
            } else if place.watching.is_none() {
                let watching = Watching::begin(&self.rt, &self.client, place.id);
                place.watching = Some(watching);
            }
        }
    }

    /// Others opened docs in `workspace`, or left them.
    pub(crate) fn docs_open_changed(&mut self, workspace: WorkspaceId, cx: &mut Context<Self>) {
        let place = self.place.as_mut().filter(|p| p.id == workspace);
        let Some((place, watching)) = place.and_then(|p| {
            let now = p.watching.as_ref()?.now();
            Some((p, now))
        }) else {
            return;
        };
        let me = self.client.user().id;
        place.open = watching;
        for by in place.open.values_mut() {
            by.people.retain(|id| *id != me);
        }
        let people = place.open.values().flat_map(|by| &by.people).copied();
        for id in people.collect::<Vec<_>>() {
            self.known
                .who(id, &self.client, &self.rt, cx, |this, user, cx| {
                    this.known.learn(user);
                    cx.notify();
                });
        }
        cx.notify();
    }

    /// Who else has `doc` open, as far as the list was told.
    fn who_is_in(&self, doc: &DocSummaryDto) -> Readers {
        let place = self.place(doc.workspace_id);
        let Some(by) = place.and_then(|p| p.open.get(&doc.id)) else {
            return Readers::default();
        };
        let users = by.people.iter().map(|id| self.known.get(*id).cloned());
        Readers {
            users: users.collect(),
            unnamed: by.more as usize,
        }
    }

    /// Someone's name or picture may be another.
    pub(crate) fn user_changed(&mut self, user: UserId, cx: &mut Context<Self>) {
        if self.known.forget(user) {
            self.known
                .who(user, &self.client, &self.rt, cx, |this, user, cx| {
                    this.known.learn(user);
                    cx.notify();
                });
            cx.notify();
        }
        if let Some(live) = self.inside.as_ref().and_then(|i| i.live.as_ref()) {
            live.clone()
                .update(cx, |live, cx| live.user_changed(user, cx));
        }
    }

    #[cfg(test)]
    pub(crate) fn focus_back_for_tests(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.back, cx);
    }

    #[cfg(test)]
    pub(crate) fn editor_for_tests(&self, cx: &App) -> Option<Entity<TextEditor>> {
        self.inside.as_ref()?.live()?.read(cx).editor_for_tests()
    }

    #[cfg(test)]
    pub(crate) fn comments_for_tests(&self, cx: &App) -> Option<Entity<Comments>> {
        self.inside.as_ref()?.live()?.read(cx).comments().cloned()
    }

    #[cfg(test)]
    pub(crate) fn scroll_for_tests(&self, cx: &App) -> ScrollHandle {
        let live = self.inside.as_ref().and_then(Inside::live);
        live.map_or(self.text_scroll.clone(), |l| l.read(cx).scroll().clone())
    }

    /// Open `doc` for typing together, if this server has that.
    fn open_live(&self, doc: DocId, cx: &mut Context<Self>) -> Option<Entity<Together>> {
        if !self.client.server_has_live_docs() {
            return None;
        }
        let live = cx.new(|cx| {
            let mut live = Together::open(&self.rt, &self.client, doc, self.theme, cx);
            live.show_comments(self.everywhere.shows_comments.get(), cx);
            live
        });
        // Also once it's left: a picture may still be on its way into it.
        cx.subscribe(&live, Self::live_told).detach();
        Some(live)
    }

    fn live_told(&mut self, live: Entity<Together>, event: &TogetherEvent, cx: &mut Context<Self>) {
        let open = self.inside.as_ref().and_then(|i| i.live.as_ref());
        if open != Some(&live) {
            let title = live.read(cx).about().map(|doc| doc.title.clone());
            let title = title.unwrap_or_else(|| "the page".to_owned());
            let says = match event {
                TogetherEvent::NotAdded(why) => {
                    format!("A picture wasn’t added to {title}. {why}")
                }
                TogetherEvent::NotSaid(why) => format!(
                    "Your comment on {title} may not be sent. {why} It’s still in the box there."
                ),
                _ => return,
            };
            cx.emit(DocsAsk::Say(says.into()));
            return;
        }
        match event {
            // It says so itself.
            TogetherEvent::NotAdded(_) | TogetherEvent::NotSaid(_) => {}
            TogetherEvent::Name(who, at) => cx.emit(DocsAsk::Person(who.clone(), *at)),
            TogetherEvent::Someone(someone) => cx.emit(DocsAsk::Someone(someone.clone())),
            TogetherEvent::NameInText(name, text) => {
                cx.emit(DocsAsk::PersonInText(name.clone(), text.clone()))
            }
            TogetherEvent::DeleteComment(id, answers) => {
                if let Some(comments) = live.read(cx).comments().map(|c| c.downgrade()) {
                    cx.emit(DocsAsk::DeleteComment(comments, *id, *answers));
                }
            }
            TogetherEvent::Changed => {
                let shows = live.read(cx).shows_comments();
                self.everywhere.shows_comments.set(shows);
                if let (Some(inside), Some(about)) = (&mut self.inside, live.read(cx).about()) {
                    let listed = &inside.about;
                    // Who sees it and where it is, the list knows better.
                    let (closed, parent) = match listed.version {
                        NOT_LISTED => (about.closed, about.parent),
                        _ => (listed.closed, listed.parent),
                    };
                    inside.about = DocSummaryDto {
                        closed,
                        parent,
                        ..about.clone()
                    };
                }
            }
            TogetherEvent::Turned => self.refocus = true,
            TogetherEvent::Link(text, address) => {
                cx.emit(DocsAsk::OpenLink(text.clone(), address.clone()))
            }
            TogetherEvent::Leave => self.leave_page(cx),
        }
        cx.notify();
    }

    fn load_place(&mut self, cx: &mut Context<Self>) {
        self.overview.missed = false;
        let Some(place) = &mut self.place else {
            return;
        };
        let (client, id) = (self.client.clone(), place.id);
        let job = self.rt.spawn(async move { client.docs(id).await });
        if !matches!(place.docs, Remote::Loaded(_)) {
            place.docs = Remote::Loading;
        }
        (place.asked, place.changed) = (Asked::Waiting, Changed::Nothing);
        place._load = Some(cx.spawn(async move |this, cx| {
            let docs = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                this.heard_docs(docs, cx);
                let place = this.place.as_ref();
                if place.is_some_and(|p| matches!(p.changed, Changed::Since)) {
                    this.load_place(cx);
                }
            });
        }));
        // What left the list may be in the bin, and the other way round.
        self.load_bin(cx);
    }

    /// The list came, or why it couldn't be had.
    fn heard_docs(&mut self, docs: Remote<DocsResponse>, cx: &mut Context<Self>) {
        let stood = self.open_stands_in();
        let Some(place) = &mut self.place else {
            return;
        };
        let id = place.id;
        let asked = std::mem::replace(&mut place.asked, Asked::Answered);
        if asked == Asked::Overtaken && matches!(docs, Remote::Failed(_)) {
            return self.load_place(cx);
        }
        if matches!(docs, Remote::Failed(_)) {
            self.overview.forget_left(id);
        }
        let said = place.old.take();
        let has_list = place.docs.loaded().is_some() && !place.is_kept;
        if matches!(docs, Remote::Failed(_)) && !has_list {
            // Anew each time: some of them may be gone from this computer since.
            let kept = self.client.kept_docs(id);
            place.is_kept = !kept.docs.is_empty();
            place.docs = match place.is_kept {
                true => Remote::Loaded(kept),
                false => Remote::Loading,
            };
        }
        match docs {
            // What was there stays.
            Remote::Failed(why) if place.docs.loaded().is_some() => {
                let says = match place.is_kept {
                    true => format!("These are only the pages kept on this computer. {why}"),
                    false => format!("This list may be old. {why}"),
                };
                place.old = Some(says.clone());
                let is_free = self.went_wrong.is_none() || self.went_wrong == said;
                if is_free && self.bin.is_none() {
                    self.went_wrong = Some(says);
                }
                return cx.notify();
            }
            docs => (place.docs, place.is_kept) = (docs, false),
        }
        if said.is_some() && self.went_wrong == said {
            self.went_wrong = None;
        }
        if let Some(inside) = &mut self.inside {
            let open = inside.about.id;
            let listed = place.docs().iter().find(|d| d.id == open).cloned();
            if let Some(now) = &listed {
                inside.as_listed(now);
                // It may have been opened before it was known where it is, or have moved. Else what
                // you closed around it stays closed.
                let moved = self.open_stands_in() != stood;
                if moved {
                    self.reveal(open);
                }
                self.side.heard(open, moved);
            }
            self.history_is_listed(listed, cx);
        }
        self.keep_cursor();
        self.heard_list();
        self.ask_who_its_for(id, cx);
        cx.notify();
    }

    /// Which docs there are in `workspace`, or who sees them, changed for someone. Where many
    /// write that's often, so the list is asked for once for all that changes within a moment.
    pub(crate) fn list_changed(&mut self, workspace: WorkspaceId, cx: &mut Context<Self>) {
        let place = self.place.as_mut().filter(|p| p.id == workspace);
        let Some(place) = place.filter(|p| matches!(p.changed, Changed::Nothing)) else {
            return;
        };
        let _wait = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(MORE_MAY_COME).await;
            let _ = this.update(cx, |this, cx| {
                match &mut this.place {
                    Some(place) if place.asked != Asked::Answered => place.changed = Changed::Since,
                    _ => this.load_place(cx),
                };
            });
        });
        place.changed = Changed::JustNow { _wait };
    }

    /// Ask for the list at once: you did something in it.
    pub(crate) fn reload(&mut self, workspace: WorkspaceId, cx: &mut Context<Self>) {
        if self.place(workspace).is_some() {
            self.load_place(cx);
        }
    }

    /// Whether nothing is asked about the list that isn't answered yet.
    #[cfg(test)]
    pub(crate) fn has_its_list(&self) -> bool {
        let place = self.place.as_ref();
        place.is_some_and(|p| p.asked == Asked::Answered)
    }

    /// How far down the open page is scrolled.
    #[cfg(test)]
    pub(crate) fn scrolled(&self, cx: &gpui::App) -> gpui::Pixels {
        let live = self.inside.as_ref().and_then(Inside::live);
        -live.expect("an open page").read(cx).scroll().offset().y
    }

    /// Whether others see you in a page.
    #[cfg(test)]
    pub(crate) fn is_seen_for_tests(&self) -> bool {
        self.inside.as_ref().is_some_and(|i| i.live.is_some())
    }

    /// How many pictures of the open page are in memory.
    #[cfg(test)]
    pub(crate) fn pictures_here(&self, cx: &App) -> usize {
        self.pictures.read(cx).are_here()
    }

    /// Whether the page that's open says that only some see it.
    #[cfg(test)]
    pub(crate) fn says_only_some(&self) -> bool {
        let text = self.inside.as_ref().and_then(|i| i.text.loaded());
        text.is_some_and(|text| text.doc.summary.closed)
    }

    fn may_write_in(&self, workspace: WorkspaceId) -> bool {
        self.place(workspace).is_some_and(Place::may_write)
    }

    /// As the list is drawn: whether Tab or another key brought the keys to it since the last time.
    /// Then where they are is to be in sight.
    fn list_got_keys(&mut self, window: &Window) -> bool {
        let has_keys = self.rows.is_focused(window);
        let had_keys = std::mem::replace(&mut self.list_had_keys, has_keys);
        has_keys && !had_keys && window.last_input_was_keyboard()
    }

    fn step(&mut self, to: impl FnOnce(usize, usize) -> usize, cx: &mut Context<Self>) {
        if self.bin.is_some() {
            self.step_in_bin(to);
        } else if self.inside.is_some() {
            self.step_in_history(to);
        } else {
            let all = self.walked_docs();
            if let Some(last) = all.len().checked_sub(1) {
                let at = all.iter().position(|id| Some(*id) == self.cursor);
                self.go_on(all[to(at.unwrap_or(0), last).min(last)]);
                self.bring_into_sight();
            }
        }
        cx.notify();
    }

    fn open_at_keys(&mut self, cx: &mut Context<Self>) {
        match &self.inside {
            _ if self.bin.is_some() => self.restore_at_keys(cx),
            Some(_) => {
                if let Some(at) = self.history().map(History::at) {
                    self.open_version(at, true, cx);
                }
            }
            None => {
                if let Some(doc) = self.cursor.and_then(|at| self.find(at)).cloned() {
                    self.press(doc, cx);
                }
            }
        }
    }

    fn open(&mut self, doc: DocSummaryDto, cx: &mut Context<Self>) {
        self.stop_finding(cx);
        self.reveal(doc.id);
        self.side.goes_to(doc.id);
        (self.seeing, self.bin) = (None, None);
        // First: it goes on with the text it had if it's the same page.
        let live = self.open_live(doc.id, cx);
        self.inside = Some(Inside {
            about: doc,
            part: Part::Newest,
            text: Remote::Loading,
            live,
            _load: None,
        });
        self.load_text(cx);
        self.turned(cx);
    }

    /// Something is shown in place of the page people type in.
    fn cover_live(&self, cx: &mut Context<Self>) {
        if let Some(live) = self.inside.as_ref().and_then(Inside::live) {
            live.update(cx, |live, cx| live.covered(cx));
        }
    }

    /// Something else is shown: it starts at its top, and the keys go there.
    fn turned(&mut self, cx: &mut Context<Self>) {
        (self.refocus, self.went_wrong) = (true, None);
        // Or it's open again over the next page that has one.
        self.way_menu.dismiss();
        self.side.chose();
        let place = self.inside.as_ref().map(|i| i.about.workspace_id);
        self.pictures.update(cx, |pictures, cx| match place {
            Some(workspace) => pictures.are_in(workspace),
            None => pictures.let_go(cx),
        });
        self.text_scroll.set_offset(gpui::Point::default());
        cx.notify();
    }

    /// Ask for the text of what's shown inside.
    fn load_text(&mut self, cx: &mut Context<Self>) {
        let Some(inside) = &mut self.inside else {
            return;
        };
        if inside.live.is_some() || !matches!(inside.part, Part::Newest) {
            return;
        }
        nameable::ask(inside.about.workspace_id, &self.client, &self.rt, cx);
        let (client, doc) = (self.client.clone(), inside.about.id);
        let job = self.rt.spawn(async move { client.doc(doc).await });
        inside.text = Remote::Loading;
        inside._load = Some(cx.spawn(async move |this, cx| {
            let doc = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                let Some(inside) = &mut this.inside else {
                    return;
                };
                inside.text = match doc {
                    Remote::Loaded(doc) => {
                        if matches!(inside.part, Part::Newest) {
                            inside.about = doc.summary.clone();
                        }
                        let reader = this.pictures.update(cx, |pictures, cx| {
                            read_with(pictures, doc.summary.id, &doc.text, cx)
                        });
                        Remote::Loaded(Text { doc, reader })
                    }
                    Remote::Failed(why) => Remote::Failed(why),
                    Remote::Loading => Remote::Loading,
                };
                this.refocus = true;
                cx.notify();
            });
        }));
    }

    /// Try again what couldn't be loaded.
    fn retry(&mut self, cx: &mut Context<Self>) {
        match self.inside.as_ref().map(|i| &i.part) {
            Some(Part::History(_)) => self.load_versions(cx),
            Some(_) => self.load_text(cx),
            None => {
                let place = self.place.as_ref();
                if place.is_some_and(|p| matches!(p.docs, Remote::Failed(_))) {
                    self.load_place(cx);
                }
            }
        }
        cx.notify();
    }

    fn write(&mut self, subject: Subject, window: &mut Window, cx: &mut Context<Self>) {
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let editor = cx.new(|cx| DocEditor::new(rt, client, theme, subject, window, cx));
        let sub = cx.subscribe_in(&editor, window, |this, _, event, window, cx| match event {
            EditorEvent::Saved(doc) => {
                this.writing = None;
                this.saved(doc, cx);
            }
            EditorEvent::SavedSoFar(doc) => {
                this.saved(doc, cx);
                let says = "Saved, without what you wrote since.";
                cx.emit(DocsAsk::Say(says.into()));
            }
            EditorEvent::Name(who, at) => cx.emit(DocsAsk::Person(who.clone(), *at)),
            EditorEvent::NameInText(name, text) => {
                cx.emit(DocsAsk::PersonInText(name.clone(), text.clone()))
            }
            EditorEvent::Leave => {
                this.go_back(window, cx);
            }
            EditorEvent::Link(text, address) => {
                cx.emit(DocsAsk::OpenLink(text.clone(), address.clone()))
            }
        });
        (self.writing, self.bin) = (Some((editor, sub)), None);
        self.turned(cx);
    }

    /// Write on the open doc, as it's shown.
    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.inside.as_ref().and_then(|i| i.text.loaded());
        if let Some(text) = text {
            let subject = Subject::Change(Box::new(text.doc.clone()));
            self.write(subject, window, cx);
        }
    }

    /// `doc` is what the server has now: show it, under what's being written. Put aside, it's
    /// opened for typing once you're back: the others see who's there.
    fn saved(&mut self, doc: &DocDto, cx: &mut Context<Self>) {
        // Until the list says so too, a new one isn't in it.
        self.go_on(doc.summary.id);
        self.opened.extend(doc.summary.parent);
        let id = doc.summary.id;
        let open = self.inside.take().filter(|i| i.about.id == id);
        let live = open.and_then(|i| i.live);
        let live = match self.is_aside {
            true => {
                self.was_in = Some(doc.summary.clone());
                live
            }
            false => live.or_else(|| self.open_live(id, cx)),
        };
        let reader =
            (self.pictures).update(cx, |pictures, cx| read_with(pictures, id, &doc.text, cx));
        self.inside = Some(Inside {
            about: doc.summary.clone(),
            part: Part::Newest,
            text: Remote::Loaded(Text {
                doc: doc.clone(),
                reader,
            }),
            live,
            _load: None,
        });
        self.reload(doc.summary.workspace_id, cx);
        // The keys stay where they are in the editor.
        if self.writing.is_none() {
            self.turned(cx);
        }
    }

    /// Something is being written that isn't saved.
    pub(crate) fn has_unsaved(&self, cx: &App) -> bool {
        (self.writing.as_ref()).is_some_and(|(editor, _)| editor.read(cx).has_unsaved(cx))
    }

    /// Leave the editor, with what's in it.
    pub(crate) fn stop_writing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.writing = None;
        self.turned(cx);
        // What was saved so far may not be open for typing yet.
        self.follow_server(cx);
        window.focus(&self.focus_handle(cx), cx);
        cx.emit(DocsAsk::LeftWriting);
    }

    /// Back a step. Says whether there was one.
    pub(crate) fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.carries() {
            self.put_back(window, cx);
            return true;
        }
        if let Some((editor, _)) = &self.writing {
            let editor = editor.read(cx);
            match editor.has_unsaved(cx) {
                // It couldn't be discarded: the server has it by now, or will.
                _ if editor.is_saving() => {
                    let says = "It’s being saved. You can leave once that’s done.";
                    cx.emit(DocsAsk::Say(says.into()));
                }
                true => cx.emit(DocsAsk::Discard),
                false => self.stop_writing(window, cx),
            }
            return true;
        }
        if self.seeing.take().is_some() {
            self.turned(cx);
            window.focus(&self.focus_handle(cx), cx);
            return true;
        }
        if self.inside.is_none() {
            return self.leave_bin(window, cx) || self.stop_finding(cx);
        }
        if self.back_to_versions() {
            // The list is under it.
        } else if self.history().is_some() {
            self.close_history(cx);
        } else {
            self.leave_page(cx);
            if self.inside.is_some() {
                return true;
            }
        }
        self.turned(cx);
        window.focus(&self.focus_handle(cx), cx);
        true
    }

    fn copy_as_markdown(&mut self, cx: &mut Context<Self>) {
        let Some(inside) = &self.inside else { return };
        let text = match inside.live() {
            Some(live) => live.read(cx).text(cx),
            None => inside.text.loaded().map(|text| text.doc.text.clone()),
        };
        if let Some(text) = text {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            cx.emit(DocsAsk::Say("Copied as Markdown.".into()));
        }
    }

    /// What's selected of what's read.
    fn selected_words<'a>(&'a self, cx: &'a App) -> Option<Cow<'a, str>> {
        match (&self.writing, &self.inside) {
            (Some((editor, _)), _) => editor.read(cx).selection(),
            _ if self.seeing.is_some() => self.seeing.as_ref().and_then(|s| s.reader.selection()),
            (None, Some(inside)) if inside.live().is_some() => {
                inside.live().and_then(|live| live.read(cx).selection())
            }
            (None, Some(inside)) => match &inside.part {
                Part::History(history) => history.reader()?.selection(),
                Part::Newest => inside.text.loaded()?.reader.selection(),
            },
            (None, None) => None,
        }
    }

    /// Copy what's selected of the text. Says whether something was.
    fn copy_selection(&self, cx: &mut Context<Self>) -> bool {
        let Some(selected) = self.selected_words(cx).map(Cow::into_owned) else {
            return false;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(selected));
        true
    }

    /// Delete `doc`: whoever calls this asked first, and said that `inside` others go too.
    pub(crate) fn delete(&mut self, doc: &DocSummaryDto, inside: usize, cx: &mut Context<Self>) {
        let not = format!("{} isn’t deleted", doc.title);
        if self.is_asking(&not, cx) {
            return;
        }
        let (client, id, workspace) = (self.client.clone(), doc.id, doc.workspace_id);
        let with = self.inside_of(doc).into_iter().map(|d| d.id);
        let with: HashSet<DocId> = with.chain([id]).collect();
        let job = (self.rt).spawn(async move { client.delete_doc(id, inside).await });
        self.carry_out(not, job, cx, move |this, (), cx| {
            let gone = this.inside.take_if(|i| with.contains(&i.about.id));
            if gone.is_some() {
                this.turned(cx);
            }
            this.reload(workspace, cx);
            let words = match inside {
                0 => "It’s deleted.",
                _ => "It’s deleted, with what was in it.",
            };
            cx.emit(DocsAsk::Deleted(words.into(), id, workspace));
        });
    }

    /// Have `doc`, which was just deleted, back in `workspace`.
    pub(crate) fn undo_delete(
        &mut self,
        doc: DocId,
        workspace: WorkspaceId,
        cx: &mut Context<Self>,
    ) {
        let not = "It isn’t back".to_owned();
        if self.is_asking(&not, cx) {
            return;
        }
        let client = self.client.clone();
        let job = (self.rt).spawn(async move { client.take_out_of_bin(doc).await });
        self.carry_out(not, job, cx, move |this, (), cx| {
            this.reload(workspace, cx);
            cx.emit(DocsAsk::Say("It’s back.".into()));
        });
    }

    /// That older version of `doc` is what's shown, with nothing being written over it.
    fn shows_old(&self, doc: DocId, version: u32) -> bool {
        if self.is_aside {
            return false;
        }
        let old = self.history().filter(|_| self.writing.is_none());
        let old = old.and_then(History::to_restore).map(|old| &old.summary);
        old.is_some_and(|old| old.id == doc && old.version == version)
    }

    /// Make the older version that's shown the newest: it's saved again, so what was newest
    /// stays in the history.
    fn restore(&mut self, cx: &mut Context<Self>) {
        let Some(inside) = self.inside.as_ref().filter(|_| self.asking.is_none()) else {
            return;
        };
        let history = self.history();
        let old = history.and_then(History::to_restore).cloned();
        let (Some(old), Some(newest)) = (old, history.and_then(History::newest)) else {
            return;
        };
        let client = self.client.clone();
        let (about, workspace) = (inside.about.clone(), inside.about.workspace_id);
        let (id, version) = (old.summary.id, old.summary.version);
        let job = self
            .rt
            .spawn(async move { client.restore_doc(&old, newest).await });
        let not = format!("{} isn’t restored", about.title);
        self.carry_out(not, job, cx, move |this, saved, cx| match saved {
            _ if !this.shows_old(id, version) => {
                this.reload(workspace, cx);
                // The page itself, or its history.
                let open = this.inside.as_ref().filter(|i| i.about.id == id);
                if open.is_some() && this.writing.is_none() {
                    this.retry(cx);
                }
                let title = &about.title;
                match saved {
                    DocSaved::Saved(_) => cx.emit(DocsAsk::Say(
                        format!("{title} is restored. What it replaced is in its History.").into(),
                    )),
                    DocSaved::ChangedMeanwhile => {
                        let why = "someone saved it meanwhile. Their version is the newest now.";
                        this.say_wrong(format!("{title} isn’t restored: {why}"), cx);
                    }
                }
            }
            DocSaved::Saved(doc) => {
                this.saved(&doc, cx);
                cx.emit(DocsAsk::Say(
                    "Restored. What it replaced is in History.".into(),
                ));
            }
            DocSaved::ChangedMeanwhile => {
                this.open_history(cx);
                this.went_wrong = Some(
                    "Not restored: someone saved this doc meanwhile. Their version is at the \
                     top now."
                        .to_owned(),
                );
            }
        });
    }

    /// Whether something else is on its way: then it says so, and that this is `not` done.
    fn is_asking(&self, not: &str, cx: &mut Context<Self>) -> bool {
        let asking = self.asking.is_some();
        if asking {
            let says = format!("{not}: the last change isn’t done yet. Try again in a moment.");
            cx.emit(DocsAsk::Say(says.into()));
        }
        asking
    }

    /// Say what went wrong: over the list or the page, or where you are if this one is put aside.
    fn say_wrong(&mut self, says: String, cx: &mut Context<Self>) {
        match self.is_aside {
            true => cx.emit(DocsAsk::Say(says.into())),
            false => self.went_wrong = Some(says),
        }
    }

    /// Wait for `job`, one at a time, then do `then` with what came of it or say why not. `not`
    /// says what wasn't done then, for who doesn't see where it was asked any more.
    fn carry_out<T: 'static>(
        &mut self,
        not: String,
        job: Answer<Result<T, ClientError>>,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        self.went_wrong = None;
        self.asking = Some(cx.spawn(async move |this, cx| {
            let result = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                this.asking = None;
                match result {
                    Remote::Loaded(done) => then(this, done, cx),
                    Remote::Failed(why) => {
                        let says = match this.is_aside {
                            true => format!("{not}. {why}"),
                            false => why,
                        };
                        this.say_wrong(says, cx);
                        // It was asked from a list that may be old by now.
                        this.load_place(cx);
                    }
                    Remote::Loading => {}
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}
