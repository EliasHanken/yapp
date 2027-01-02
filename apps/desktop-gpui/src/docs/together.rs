//! A page that others may write in at the same time (`docs.live.v1`,
//! docs/plans/2026-12-27-docs.md, slices 13 and 14): no Edit and no Save. Those who may change
//! it click and type; the others read, and see it change.
//!
//! The text is in [`TextEditor`], also where it's only read. It asks [`LiveDoc::write`] before
//! each change, so what's on screen and what's sent never part. What others wrote comes with
//! [`Together::follow`]. Sending, waiting without a connection and joining it all is
//! `yapp_client_core::live_docs`: closing the page loses nothing.

mod mentions;
mod saved;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, ExternalPaths,
    FocusHandle, Focusable, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    Point, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, div, px,
};
use time::OffsetDateTime;
use yapp_client_core::ClientHandle;
use yapp_client_core::live_docs::{CantWrite, LiveDoc, LiveDocNow, LiveState};
use yapp_domain::{
    DocCommentId, DocEdit, DocEditError, DocId, DocPictureId, MAX_DOC_CHARS, MAX_DOC_LINES, UserId,
};
use yapp_protocol::docs::DocSummaryDto;
use yapp_protocol::docs_live::DocSelection;
use yapp_protocol::http::UserDto;

use self::mentions::Mentions;
use self::saved::Version;
use super::adding::{AddsTo, TakesPictures};
use super::comments::{Comments, CommentsEvent};
use super::editor::room_left;
use super::found::Wanted;
use super::here::{Known, Paints, Person, name_of};
use super::marks::Rewrite;
use super::nameable::{self, Everyone, Nameable};
use super::person::Someone;
use super::pictures::DocPictures;
use super::reader::{Heard, OnHeard, Reader};
use super::text_editor::{
    Edited, NotTaken, Other, PressedName, PressedOn, PressedOther, TextEditor,
};
use crate::icons::Icon;
use crate::job::Jobs;
use crate::text_input::{Cancel, Navigate, PastedFiles};
use crate::theme::Theme;
use crate::theme::contrast::{Need, darkened_under};
use crate::ui::empty_state::drawn_empty_state;
use crate::ui::waiting::loading;

/// Everything has to be sent for so long before it says "Saved": while someone types, one word
/// stays there and doesn't flicker.
const SAVED_AFTER: Duration = Duration::from_millis(800);
const MINUTE: Duration = Duration::from_secs(60);
/// Under the last line is still the page: a click there goes to its end.
const UNDER_THE_TEXT: f32 = 240.0;

/// How it goes with what's written in a page.
pub(super) enum Status {
    Saved,
    /// Something is, in words: in a narrow window, and in full.
    OnItsWay(&'static str, &'static str),
    /// And what that means.
    NotConnected(Cow<'static, str>),
}

pub(crate) enum TogetherEvent {
    /// Its name, who's here or how it goes with it.
    Changed,
    /// The keys belong elsewhere in it now: it's there, or you may only read it.
    Turned,
    Link(SharedString, SharedString),
    /// Somebody's name was pressed, for their card under there.
    Name(SharedString, Point<Pixels>),
    /// Somebody at their cursor, or who wrote a comment.
    Someone(Someone),
    /// A name in the text that's written, which keeps the keys.
    NameInText(PressedName, Entity<TextEditor>),
    /// Why a picture couldn't be sent.
    NotAdded(String),
    /// Why a comment couldn't be sent.
    NotSaid(String),
    /// Ask first, then [`Comments::delete`]. So many answers go with it.
    DeleteComment(DocCommentId, usize),
    Leave,
}

impl EventEmitter<TogetherEvent> for Together {}

pub(crate) struct Together {
    theme: Theme,
    rt: Jobs,
    client: ClientHandle,
    live: Arc<LiveDoc>,
    now: LiveDocNow,
    /// The others who have it open, those there first in front.
    people: Vec<Person>,
    known: Known,
    paints: Paints,
    /// Once the text is here.
    editor: Option<Entity<TextEditor>>,
    /// How it reads, while that's shown.
    reader: Option<Reader>,
    /// Those of what reads, and which it names.
    pictures: Entity<DocPictures>,
    named: Vec<DocPictureId>,
    /// A picture on its way to the server.
    adding: Option<Task<()>>,
    /// You may write, and look at how it reads.
    previews: bool,
    /// What's said about it, on a server with comments, once the text is here.
    comments: Option<Entity<Comments>>,
    /// They're shown beside it.
    shows_comments: bool,
    /// The one to show once they're here.
    wanted: Option<DocCommentId>,
    /// Bring these words into view when it's next drawn.
    show_words: Option<usize>,
    /// What the page was opened for, until it's drawn there.
    wanted_words: Option<Wanted>,
    mentions: Mentions,
    /// Why the last letter wasn't taken.
    refused: Rc<Cell<Option<CantWrite>>>,
    went_wrong: Option<String>,
    /// It says "Saving…".
    is_sending: bool,
    saved_soon: Option<Task<()>>,
    /// Which version it is by now, asked for as you point at the checkmark.
    version: Option<Version>,
    _asking: Option<Task<()>>,
    /// "2 min ago" goes on.
    _minutes: Task<()>,
    /// What reads: it scrolls with the keys.
    reading: FocusHandle,
    scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

/// Only agents wrote what's new in it. What they write is made to be read, and grows while you look.
fn is_an_agents(doc: &DocSummaryDto) -> bool {
    let mut wrote = doc.changed_by.iter().chain(&doc.authors);
    doc.more_authors == 0 && doc.changed_by.is_some() && wrote.all(|who| who.bot)
}

impl Focusable for Together {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.editor {
            Some(editor) if !self.reads() => editor.focus_handle(cx),
            _ => self.reading.clone(),
        }
    }
}

impl Together {
    pub(crate) fn open(
        rt: &Jobs,
        client: &ClientHandle,
        doc: DocId,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let live = {
            let _in = rt.enter();
            Arc::new(client.open_doc(doc))
        };
        let pictures = DocPictures::new(rt.clone(), client.clone(), cx);
        cx.observe(&pictures, |_, _, cx| cx.notify()).detach();
        cx.observe_global::<Everyone>(|_, cx| cx.notify()).detach();
        let mut this = Together {
            theme,
            rt: rt.clone(),
            client: client.clone(),
            people: Vec::new(),
            known: Known::default(),
            paints: Paints::default(),
            now: live.now(),
            live,
            editor: None,
            reader: None,
            pictures,
            named: Vec::new(),
            adding: None,
            previews: false,
            comments: None,
            shows_comments: false,
            wanted: None,
            show_words: None,
            wanted_words: None,
            mentions: Mentions::default(),
            refused: Rc::default(),
            went_wrong: None,
            is_sending: false,
            saved_soon: None,
            version: None,
            _asking: None,
            _minutes: cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(MINUTE).await;
                    let said = this.update(cx, |this, cx| this.a_minute_passed(cx));
                    if said.is_err() {
                        break;
                    }
                }
            }),
            reading: cx.focus_handle().tab_stop(true),
            scroll: ScrollHandle::new(),
            _subs: Vec::new(),
        };
        // What was written here without a connection is there at once.
        this.follow(cx);
        this
    }

    pub(crate) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        if let Some(editor) = &self.editor {
            editor.update(cx, |e, cx| e.set_theme(theme, cx));
        }
        if let Some(comments) = &self.comments {
            comments.update(cx, |c, cx| c.set_theme(theme, cx));
        }
        self.show_who_is_here(cx);
        cx.notify();
    }

    pub(crate) fn id(&self) -> DocId {
        self.live.id()
    }

    /// Its name and whether you may change it, once it was opened.
    pub(crate) fn about(&self) -> Option<&DocSummaryDto> {
        self.now.doc.as_ref()
    }

    fn nameable(&self, cx: &App) -> Nameable {
        let workspace = self.about().map(|about| about.workspace_id);
        Nameable::of(&self.client, workspace, cx)
    }

    pub(crate) fn scroll(&self) -> &ScrollHandle {
        &self.scroll
    }

    pub(crate) fn reading_keys(&self) -> &FocusHandle {
        &self.reading
    }

    /// The text, once it's here.
    pub(crate) fn text(&self, cx: &App) -> Option<String> {
        let is_here = self.now.state != LiveState::Gone;
        let editor = self.editor.as_ref().filter(|_| is_here)?;
        Some(editor.read(cx).text())
    }

    /// The editor, while that's what is shown.
    pub(super) fn writes_in(&self) -> Option<&Entity<TextEditor>> {
        self.editor.as_ref().filter(|_| !self.reads())
    }

    pub(super) fn reader(&mut self) -> Option<&mut Reader> {
        self.reader.as_mut()
    }

    /// Change the text from what reads: by those who may, and by the same way as typing.
    pub(super) fn rewrite(&mut self, made: Rewrite, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.clone().filter(|_| self.may_write()) {
            editor.update(cx, |e, cx| e.rewrite(made, cx));
            self.show_reader(cx);
            cx.notify();
        }
    }

    /// Write where `at` is in the text that reads, in bytes.
    pub(super) fn edit_at(&mut self, at: usize, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.clone().filter(|_| self.may_write()) {
            if self.previews {
                self.toggle_preview(cx);
            }
            editor.update(cx, |e, cx| e.go_to_byte(at, cx));
        }
    }

    /// What's selected of what reads.
    pub(crate) fn selection(&self) -> Option<Cow<'_, str>> {
        self.reader.as_ref()?.selection()
    }

    /// Whether the server said that you may not change it, or not even read it, any more.
    pub(super) fn is_closed_to_you(&self) -> bool {
        let is_there = self.now.state != LiveState::Gone;
        !is_there || (self.about()).is_some_and(|doc| doc.may_change != Some(true))
    }

    /// What's here is what this device kept of it: it can be written in once the server answered.
    fn is_kept(&self) -> bool {
        self.now.kept_at.is_some()
    }

    pub(crate) fn may_write(&self) -> bool {
        let may = (self.about()).is_some_and(|doc| doc.may_change == Some(true));
        may && !self.is_kept()
    }

    /// The text is shown as it reads, and not to write in.
    pub(crate) fn reads(&self) -> bool {
        self.previews || !self.may_write()
    }

    /// Something you wrote isn't on the server yet.
    pub(crate) fn has_unsent(&self) -> bool {
        self.now.unsent
    }

    pub(crate) fn went_wrong(&self) -> Option<&String> {
        self.went_wrong.as_ref()
    }

    /// Ask for pictures to put where the caret is. What they show is written there next.
    pub(crate) fn add_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle(cx), cx);
        self.pick_pictures(cx);
    }

    /// Show how it reads, or the text to write in again.
    pub(crate) fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        self.previews = !self.previews;
        self.scroll.set_offset(gpui::Point::default());
        self.show_reader(cx);
        cx.emit(TogetherEvent::Turned);
        cx.notify();
    }

    /// Something may be new: put in what others wrote, then see how it is.
    pub(crate) fn follow(&mut self, cx: &mut Context<Self>) {
        let was = (self.editor.is_some(), self.reads());
        let mut is_new = false;
        match self.editor.clone() {
            None => {
                let now = self.live.now();
                if now.state == LiveState::Live || now.doc.is_some() {
                    self.previews = now.doc.as_ref().is_some_and(is_an_agents);
                    self.editor = Some(self.new_editor(cx));
                    is_new = true;
                }
            }
            Some(editor) => {
                let theirs = self.live.take();
                is_new = !theirs.is_empty();
                if is_new && !editor.update(cx, |e, cx| e.apply_theirs(&theirs, cx)) {
                    log::error!("a page isn't the one others write in: it's shown anew");
                    let right = self.live.text();
                    editor.update(cx, |e, cx| {
                        let edit = DocEdit::between(&e.text(), &right);
                        e.apply_theirs(&edit, cx)
                    });
                }
            }
        }
        // After what's new was taken: the cursors stand in that text.
        let was_live = self.now.state == LiveState::Live;
        let was_read = self.now.anew;
        self.now = self.live.now();
        if let Some(editor) = self.editor.as_ref().filter(|_| self.now.anew != was_read) {
            // What you deleted may be there again, and undo would put it in twice.
            editor.update(cx, |e, _| e.forget_undo());
        }
        if !was_live && self.now.state == LiveState::Live {
            // Those that couldn't be had without a connection are asked for again.
            self.named.clear();
            self.get_pictures(cx);
            if !self.reads() {
                self.ask_version(cx);
            }
            if let Some(workspace) = self.about().map(|about| about.workspace_id) {
                nameable::ask(workspace, &self.client, &self.rt, cx);
            }
        }
        self.mind_sending(cx);
        self.show_who_is_here(cx);
        self.follow_comments(cx);
        let has_turned = (self.editor.is_some(), self.reads()) != was;
        if has_turned || is_new {
            self.show_reader(cx);
        }
        if has_turned {
            cx.emit(TogetherEvent::Turned);
        }
        cx.emit(TogetherEvent::Changed);
        cx.notify();
    }

    /// What's said about the page, as far as it's known now.
    fn follow_comments(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.clone() else {
            return;
        };
        if self.comments.is_none() && self.client.server_has_doc_comments() {
            let (rt, client, live) = (self.rt.clone(), self.client.clone(), self.live.clone());
            let (theme, page) = (self.theme, cx.entity().downgrade());
            let comments = cx.new(|cx| Comments::new(rt, client, theme, live, page, editor, cx));
            // Also once the page is left: a comment may still be on its way.
            cx.subscribe(&comments, Self::comments_told).detach();
            self.comments = Some(comments);
        }
        if let Some(comments) = self.comments.clone() {
            let wanted = self.wanted.take();
            comments.update(cx, |c, cx| {
                c.follow(cx);
                if let Some(thread) = wanted {
                    c.choose(thread, cx);
                }
            });
        }
    }

    fn comments_told(
        &mut self,
        comments: Entity<Comments>,
        event: &CommentsEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            CommentsEvent::Begins => self.begin_comment(&comments, cx),
            CommentsEvent::GoTo(at) => self.show_words = Some(*at),
            CommentsEvent::Link(text, address) => {
                cx.emit(TogetherEvent::Link(text.clone(), address.clone()))
            }
            CommentsEvent::Name(who, at) => cx.emit(TogetherEvent::Name(who.clone(), *at)),
            CommentsEvent::Someone(someone) => cx.emit(TogetherEvent::Someone(someone.clone())),
            CommentsEvent::Delete(id, answers) => {
                cx.emit(TogetherEvent::DeleteComment(*id, *answers))
            }
            CommentsEvent::Say(why) => cx.emit(TogetherEvent::NotSaid(why.clone())),
            CommentsEvent::Close => self.show_comments(false, cx),
            CommentsEvent::Leave => cx.emit(TogetherEvent::Turned),
        }
        cx.notify();
    }

    /// A new comment is about what's selected, as it's written or as it reads.
    fn begin_comment(&self, comments: &Entity<Comments>, cx: &mut Context<Self>) {
        let read = self.selection().map(Cow::into_owned);
        let reads = self.reads();
        comments.update(cx, |c, cx| match read {
            Some(words) if reads => c.about_read(&words, cx),
            _ if reads => {}
            _ => c.about_selected(cx),
        });
    }

    /// What's said about the page, if there's a page and the server has comments.
    pub(super) fn comments(&self) -> Option<&Entity<Comments>> {
        let is_here = self.now.state != LiveState::Gone;
        self.comments.as_ref().filter(|_| is_here)
    }

    /// The same while it's shown.
    pub(super) fn comments_shown(&self) -> Option<&Entity<Comments>> {
        self.comments().filter(|_| self.shows_comments)
    }

    #[cfg(test)]
    pub(super) fn editor_for_tests(&self) -> Option<Entity<TextEditor>> {
        self.editor.clone()
    }

    pub(super) fn shows_comments(&self) -> bool {
        self.shows_comments
    }

    pub(super) fn show_comments(&mut self, shows: bool, cx: &mut Context<Self>) {
        if self.shows_comments != shows {
            self.shows_comments = shows;
            if !shows {
                if let Some(comments) = &self.comments {
                    comments.update(cx, |c, cx| c.choose_none(cx));
                }
                cx.emit(TogetherEvent::Turned);
            }
            cx.emit(TogetherEvent::Changed);
            cx.notify();
        }
    }

    /// Show the comments, with `thread` in view, and its words.
    pub(super) fn show_thread(&mut self, thread: DocCommentId, cx: &mut Context<Self>) {
        self.wanted = Some(thread);
        self.show_comments(true, cx);
        self.follow_comments(cx);
    }

    /// It was opened for these words: they're brought into view once it's here.
    pub(super) fn show_found(&mut self, wanted: Wanted, cx: &mut Context<Self>) {
        self.wanted_words = Some(wanted);
        cx.notify();
    }

    /// Go to what it was opened for, now that `editor` has the text.
    fn go_to_found(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.clone() else {
            return;
        };
        let Some(wanted) = self.wanted_words.take() else {
            return;
        };
        let text = editor.read(cx).text();
        let Some(words) = wanted.find(&text) else {
            return;
        };
        if self.reads() {
            if let Some(reader) = &mut self.reader {
                reader.show_words(words, &wanted.words, &text);
            }
        } else if !editor.update(cx, |e, cx| e.show_found(words, window, cx)) {
            // Where that is on screen is known once it was drawn.
            self.wanted_words = Some(wanted);
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
    }

    /// Write a comment about what's selected, or about the page. Whether that can be done here.
    pub(super) fn comment(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(comments) = self.comments().cloned() else {
            return false;
        };
        let was_shown = self.shows_comments;
        self.show_comments(true, cx);
        self.begin_comment(&comments, cx);
        // With nothing selected, the ones where you are in the text are what you came for.
        let editor = self.editor.as_ref().filter(|_| !was_shown && !self.reads());
        if let Some(there) = editor.and_then(|e| e.read(cx).noted_at_caret())
            && comments.read(cx).is_free(cx)
        {
            comments.update(cx, |c, cx| c.pressed_on(there, cx));
        }
        window.focus(&comments.focus_handle(cx), cx);
        true
    }

    fn new_editor(&mut self, cx: &mut Context<Self>) -> Entity<TextEditor> {
        let (text, scroll, theme) = (self.live.text(), self.scroll.clone(), self.theme);
        let (live, refused) = (self.live.clone(), self.refused.clone());
        let editor = cx.new(|cx| {
            let hint = "Write here. # Heading, - point, - [ ] to do, **bold**";
            let mut editor =
                TextEditor::new(&text, "Text, in Markdown", hint, scroll, theme, cx).at_the_start();
            editor.kept_by(Rc::new(move |edit| match live.write(edit) {
                Ok(()) => true,
                Err(why) => {
                    refused.set(Some(why));
                    false
                }
            }));
            editor
        });
        self._subs = vec![
            cx.observe(&editor, |this, editor, cx| this.mind_names(&editor, cx)),
            cx.subscribe(&editor, |this, _, key: &Navigate, cx| {
                this.name_key(key.0, cx)
            }),
            cx.subscribe(&editor, |this, editor, _: &Edited, cx| {
                this.offer_names(&editor, cx);
                if this.went_wrong.take().is_some() {
                    cx.emit(TogetherEvent::Changed);
                }
            }),
            cx.subscribe(&editor, |this, _, _: &NotTaken, cx| {
                this.went_wrong = this.refused.take().and_then(why_not);
                cx.emit(TogetherEvent::Changed);
            }),
            cx.subscribe(&editor, |this, _, files: &PastedFiles, cx| {
                this.pasted(files.0.clone(), cx)
            }),
            cx.subscribe(&editor, |this, _, pressed: &PressedOn, cx| {
                if let Some(comments) = this.comments_shown() {
                    let comments = comments.clone();
                    comments.update(cx, |c, cx| c.pressed_on(pressed.0, cx));
                }
            }),
            cx.subscribe(&editor, |this, _, pressed: &PressedOther, cx| {
                let mut cursors = this.now.cursors.iter();
                let who = cursors.find(|c| c.device == pressed.0).map(|c| c.user_id);
                if let Some(user) = who.and_then(|who| this.who_is(who, cx)) {
                    let wants = pressed.1;
                    cx.emit(TogetherEvent::Someone(Someone { user, wants }));
                }
            }),
            cx.subscribe(&editor, |_, editor, pressed: &PressedName, cx| {
                cx.emit(TogetherEvent::NameInText(pressed.clone(), editor))
            }),
            cx.subscribe(&editor, |this, editor, _: &Cancel, cx| {
                if !this.stop_offering(&editor, cx) {
                    cx.emit(TogetherEvent::Leave)
                }
            }),
        ];
        editor
    }

    /// Something else is shown in place of the text.
    pub(crate) fn covered(&self, cx: &mut Context<Self>) {
        if let Some(editor) = &self.editor {
            editor.update(cx, |e, cx| e.end_composing(cx));
        }
    }

    /// The text as it reads, if that's what is shown.
    fn show_reader(&mut self, cx: &mut Context<Self>) {
        let text = self.editor.as_ref().filter(|_| self.reads());
        let Some(text) = text.map(|editor| editor.read(cx).text()) else {
            self.reader = None;
            return;
        };
        self.covered(cx);
        match &mut self.reader {
            Some(reader) => reader.rewrite(&text),
            None => self.reader = Some(Reader::new(&text).scrolls_with(self.scroll.clone())),
        }
        self.get_pictures(cx);
    }

    /// Have the pictures of what reads brought, if it names others than before.
    fn get_pictures(&mut self, cx: &mut Context<Self>) {
        let Some(reader) = &self.reader else {
            return;
        };
        let named: Vec<DocPictureId> = reader.pictures().collect();
        if named != self.named {
            self.named = named.clone();
            let doc = self.live.id();
            let workspace = self.about().map(|about| about.workspace_id);
            self.pictures.update(cx, |pictures, cx| {
                if let Some(workspace) = workspace {
                    pictures.are_in(workspace);
                }
                pictures.show(doc, named, cx)
            });
        }
    }

    /// The others who have it open.
    pub(super) fn people(&self) -> &[Person] {
        &self.people
    }

    /// How many others have it open besides [`Self::people`]: the server names only so many.
    pub(super) fn unnamed_people(&self) -> usize {
        self.now.more_people as usize
    }

    /// Someone's name or picture may be another.
    pub(crate) fn user_changed(&mut self, user: UserId, cx: &mut Context<Self>) {
        if self.known.forget(user) {
            self.show_who_is_here(cx);
            cx.emit(TogetherEvent::Changed);
        }
    }

    /// Scroll to where `user` is in the text.
    pub(crate) fn go_to(&mut self, user: UserId, window: &mut Window, cx: &mut Context<Self>) {
        let theirs = self.now.cursors.iter().find(|c| c.user_id == user);
        if let (Some(cursor), Some(editor)) = (theirs, &self.editor) {
            editor.update(cx, |e, cx| e.go_to_other(cursor.device, window, cx));
        }
    }

    fn show_who_is_here(&mut self, cx: &mut Context<Self>) {
        // Asked anew, which takes a moment: nobody went.
        if self.now.state == LiveState::Opening {
            return;
        }
        let me = self.client.user().id;
        let people = self.now.people.iter().map(|p| p.user_id);
        let people: Vec<UserId> = people.filter(|id| *id != me).collect();
        let people = people.into_iter().map(|id| Person {
            id,
            user: self.who_is(id, cx),
            paint: self.paints.of(id),
            writes: self.now.cursors.iter().any(|c| c.user_id == id),
        });
        self.people = people.collect();
        if let Some(by) = self.now.wrote.and_then(|wrote| wrote.by) {
            self.who_is(by, cx);
        }
        let Some(editor) = self.editor.clone() else {
            return;
        };
        let cursors = self.now.cursors.clone().into_iter().map(|cursor| {
            let paint = self.paints.of(cursor.user_id);
            Other {
                id: cursor.device,
                name: match cursor.user_id == me {
                    true => "You, elsewhere".into(),
                    false => name_of(self.who_is(cursor.user_id, cx).as_ref()),
                },
                color: paint.ring(&self.theme),
                fill: darkened_under(gpui::white(), paint.fill(), Need::Words),
                anchor: cursor.at.from,
                cursor: cursor.at.to,
            }
        });
        let cursors = cursors.collect();
        editor.update(cx, |e, cx| e.set_others(cursors, cx));
    }

    fn who_is(&mut self, id: UserId, cx: &mut Context<Self>) -> Option<UserDto> {
        self.known
            .who(id, &self.client, &self.rt, cx, |this, user, cx| {
                this.known.learn(user);
                this.show_who_is_here(cx);
                cx.emit(TogetherEvent::Changed);
                cx.notify();
            })
    }

    fn mind_sending(&mut self, cx: &mut Context<Self>) {
        if self.now.unsent {
            (self.is_sending, self.saved_soon) = (true, None);
        } else if self.is_sending && self.saved_soon.is_none() {
            self.saved_soon = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SAVED_AFTER).await;
                let _ = this.update(cx, |this, cx| {
                    (this.is_sending, this.saved_soon) = (false, None);
                    cx.emit(TogetherEvent::Changed);
                    cx.notify();
                });
            }));
        }
    }

    /// How it goes with what you write; none for who only reads, while there's nothing to know.
    /// `when` says when something was: `(then, now)` in milliseconds.
    pub(super) fn status(&self, when: impl Fn(i64, i64) -> String) -> Option<Status> {
        let about = self.about()?;
        let writes = self.may_write();
        match self.now.state {
            LiveState::Gone => None,
            LiveState::Offline => Some(Status::NotConnected(match self.now.kept_at {
                Some(at) => {
                    let now = OffsetDateTime::now_utc().unix_timestamp() * 1000;
                    let from = format!("This is from {}.", when(at, now));
                    match about.may_change {
                        Some(true) => format!("{from} You can write here once you’re connected."),
                        _ => from,
                    }
                    .into()
                }
                None if writes => "What you write is kept here.".into(),
                None => "This may not be the newest.".into(),
            })),
            // Asked anew now and then, which is no news.
            LiveState::Live | LiveState::Opening if !writes => None,
            LiveState::Live | LiveState::Opening => Some(match self.adding {
                Some(_) => Status::OnItsWay("Adding…", "Adding a picture…"),
                None if self.is_sending => Status::OnItsWay("Saving…", "Saving…"),
                None => Status::Saved,
            }),
        }
    }

    /// Why there's no text to show, if there's none.
    fn render_nothing(&self) -> Option<AnyElement> {
        let t = self.theme;
        let (glyph, title, hint) = match (self.now.state, self.about()) {
            (LiveState::Gone, _) => (
                Icon::File,
                "This page isn’t here any more",
                "Someone deleted it, or you can’t see it now.",
            ),
            (_, Some(_)) => return None,
            (LiveState::Offline, None) => (
                Icon::Offline,
                "Not connected",
                "The page opens as soon as the server answers.",
            ),
            (_, None) => {
                let loading = loading("Loading…", &t);
                return Some(loading.into_any_element());
            }
        };
        let says = SharedString::from(format!("{title}. {hint}"));
        let shown = drawn_empty_state(glyph, title, Some(hint.into()), &t)
            .id("doc-nothing")
            .role(gpui::Role::Status)
            .aria_label(says);
        Some(shown.into_any_element())
    }

    fn render_reader(&self, reader: &Reader, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        if reader.is_empty() {
            let nothing = div().text_color(t.colors.muted);
            return nothing.child("This page is empty.");
        }
        let this = cx.entity().downgrade();
        let on: OnHeard = Rc::new(move |heard, window, cx| {
            let _ = this.update(cx, |this, cx| {
                match heard {
                    Heard::Link(text, address) => cx.emit(TogetherEvent::Link(text, address)),
                    Heard::Name(who, at) => cx.emit(TogetherEvent::Name(who, at)),
                    Heard::Right(pressed) => {
                        window.focus(&this.reading, cx);
                        if let Some(reader) = &mut this.reader {
                            reader.pressed_right(pressed);
                        }
                    }
                    Heard::Select(place, event) => {
                        window.focus(&this.reading, cx);
                        if let Some(reader) = &mut this.reader {
                            reader.select(place, event);
                        }
                    }
                }
                cx.notify();
            });
        });
        let people = self.nameable(cx);
        reader.render(self.pictures.read(cx), &people, &t, &on)
    }

    fn render_editor(
        &mut self,
        editor: &Entity<TextEditor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let offered = self.render_offered(editor, window, cx);
        let t = self.theme;
        let under = {
            let (editor, takes) = (editor.clone(), editor.clone());
            div()
                .id("doc-under-text")
                .debug_selector(|| "doc-under-text".to_owned())
                .h(px(UNDER_THE_TEXT))
                .cursor_text()
                .on_drop(move |files: &ExternalPaths, window, cx| {
                    takes.update(cx, |e, cx| e.dropped(files, None, window, cx))
                })
                .on_click(cx.listener(move |_, _, window, cx| {
                    window.focus(&editor.focus_handle(cx), cx);
                    editor.update(cx, |e, cx| e.go_to_the_end(cx));
                }))
        };
        let long = editor.read(cx).chars();
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .debug_selector(|| "doc-text".to_owned())
                    .line_height(gpui::relative(1.6))
                    .relative()
                    .child(editor.clone())
                    .children(offered),
            )
            .children(room_left(long, &t).map(|left| {
                div()
                    .mt(Theme::space(3))
                    .text_size(px(t.size.caption))
                    .text_color(t.colors.muted)
                    .child(left)
            }))
            .child(under)
    }
}

impl TakesPictures for Together {
    fn adds_to(&self) -> Result<AddsTo, &'static str> {
        let text = self.words().filter(|_| self.may_write());
        let connected = matches!(self.now.state, LiveState::Live | LiveState::Opening);
        match text {
            _ if !self.client.server_has_doc_pictures() => {
                Err("This server can’t keep pictures in docs yet.")
            }
            Some(_) if !connected => {
                Err("A picture needs the connection. Add it when you’re connected again.")
            }
            Some(text) => Ok(AddsTo {
                rt: self.rt.clone(),
                client: self.client.clone(),
                doc: self.live.id(),
                text,
            }),
            None if self.is_kept() => Err("You can write here once you’re connected."),
            None => Err("You can only read this page."),
        }
    }

    fn words(&self) -> Option<Entity<TextEditor>> {
        self.editor.clone()
    }

    fn adding(&mut self) -> &mut Option<Task<()>> {
        &mut self.adding
    }

    fn went(&mut self, wrong: Option<String>, cx: &mut Context<Self>) {
        if let Some(why) = &wrong {
            cx.emit(TogetherEvent::NotAdded(why.clone()));
        }
        self.went_wrong = wrong;
        cx.emit(TogetherEvent::Changed);
        cx.notify();
    }
}

/// Why something couldn't be put in, in words. `None` where the page shows it by itself.
fn why_not(why: CantWrite) -> Option<String> {
    let doesnt_fit = |most: usize, of: &str| {
        let (thousands, rest) = (most / 1000, most % 1000);
        format!("That doesn’t fit: a page is at most {thousands},{rest:03} {of}.")
    };
    match why {
        CantWrite::Refused(DocEditError::DocTooLong) => {
            Some(doesnt_fit(MAX_DOC_CHARS, "characters"))
        }
        CantWrite::Refused(DocEditError::TooManyLines) => Some(doesnt_fit(MAX_DOC_LINES, "lines")),
        CantWrite::Refused(_) => Some("That can’t be put in a page.".to_owned()),
        CantWrite::NotYet | CantWrite::ReadsOnly | CantWrite::Gone => None,
    }
}

impl Render for Together {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(nothing) = self.render_nothing() {
            return nothing;
        }
        self.go_to_found(window, cx);
        if let (Some(at), Some(editor)) = (self.show_words.take(), &self.editor)
            && !self.reads()
        {
            editor.update(cx, |e, cx| e.go_to_words(at, window, cx));
        }
        if let Some(reader) = &self.reader {
            return self.render_reader(reader, cx).into_any_element();
        }
        let Some(editor) = self.editor.clone() else {
            return div().into_any_element();
        };
        let people = self.nameable(cx);
        editor.update(cx, |e, cx| e.set_nameable(people, cx));
        // Others see where you are once you're in the text.
        if editor.focus_handle(cx).is_focused(window) {
            let (from, to) = editor.read(cx).selected_chars();
            self.live.point(DocSelection { from, to });
        }
        self.render_editor(&editor, window, cx).into_any_element()
    }
}
