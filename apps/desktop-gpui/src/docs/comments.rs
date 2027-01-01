//! What's said about a page people write in (`docs.comments.v1`, docs/plans/2026-12-27-docs.md,
//! slice 15): the threads beside its text, a box for a new one, and one to answer in.
//!
//! The threads are client-core's ([`LiveDoc::threads`]), read again whenever something about the
//! page may be new. What you write stays in its box until the server has it, also over leaving
//! the page. The words a new comment is about are held in the text by [`TextEditor`], so they
//! stay the same words while others type.
//!
//! How it's drawn is in [`view`], the people offered after an `@` in [`names`].

mod names;
mod view;

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, Global, Pixels,
    Point, ScrollHandle, SharedString, Subscription, WeakEntity, Window,
};
use jiff::tz::TimeZone;
use yapp_client_core::live_docs::{LiveDoc, LiveState};
use yapp_client_core::{AccountKey, ClientError, ClientHandle};
use yapp_domain::{DocCommentId, DocId, MAX_DOC_COMMENT_CHARS, MAX_DOC_COMMENT_LINES};
use yapp_protocol::docs_comments::{DocCommentDto, DocThreadDto};
use yapp_protocol::docs_live::DocSelection;
use yapp_protocol::http::UserDto;

use super::nameable::Everyone;
use super::names::{Names, not_told};
use super::person::Someone;
use super::text_editor::{Noted, TextEditor};
use super::together::Together;
use crate::avatar::ProfileImages;
use crate::job::{Answer, Jobs};
use crate::shell::input_colors;
use crate::text_input::{Cancel, CaretMoved, Changed, Navigate, Submit, TextInput};
use crate::theme::Theme;

/// How many rows of a box are seen before it scrolls.
const BOX_ROWS: usize = 8;

/// A box to write in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// For a new thread.
    New,
    /// For an answer in this one.
    In(DocCommentId),
}

pub(super) enum CommentsEvent {
    /// The box for a new one was pressed, with nothing in it: it's about what's selected.
    Begins,
    /// Bring these words of the page into view.
    GoTo(usize),
    Link(SharedString, SharedString),
    /// Somebody's name was pressed, for their card under there.
    Name(SharedString, Point<Pixels>),
    /// Who wrote one was pressed.
    Someone(Someone),
    /// Ask first, then [`Comments::delete`]. So many answers go with it.
    Delete(DocCommentId, usize),
    /// What came of it, for who left the page meanwhile.
    Say(String),
    Close,
    /// The keys go back to the page.
    Leave,
}

impl EventEmitter<CommentsEvent> for Comments {}

/// What came of closing a thread, opening it again or deleting something in it.
#[derive(Debug, PartialEq, Eq)]
enum Asked {
    /// Nothing yet. Until then its buttons do nothing.
    Waiting,
    /// It isn't done, and why.
    Refused(String),
}

/// What somebody wrote and didn't send, by whose account and in which page. Kept until YAPP quits.
#[derive(Default)]
struct Unsaid(HashMap<(AccountKey, DocId), Written>);

impl Global for Unsaid {}

/// Whether `whose` left something unsent in the page `doc`.
#[cfg(test)]
pub(super) fn has_unsaid(whose: AccountKey, doc: DocId, cx: &App) -> bool {
    (cx.try_global::<Unsaid>()).is_some_and(|all| all.0.contains_key(&(whose, doc)))
}

#[derive(Clone, Default, PartialEq, Eq)]
struct Written {
    new: String,
    answer: Option<(DocCommentId, String)>,
}

pub(crate) struct Comments {
    theme: Theme,
    rt: Jobs,
    client: ClientHandle,
    live: Arc<LiveDoc>,
    /// It has to stay while something is sent, so that it's said how that went.
    page: WeakEntity<Together>,
    editor: Entity<TextEditor>,
    tz: TimeZone,
    threads: Vec<DocThreadDto>,
    new: Entity<TextInput>,
    /// The words a new comment is about, as they were when they were chosen.
    about: Option<String>,
    answer: Option<(DocCommentId, Entity<TextInput>, [Subscription; 5])>,
    names: Names,
    /// Which box they were last offered for.
    names_at: Option<Place>,
    /// The one whose words are marked.
    chosen: Option<DocCommentId>,
    /// To choose once it's there.
    wanted: Option<DocCommentId>,
    shows_done: bool,
    /// Comments of people you blocked that you asked to see.
    shown_anyway: HashSet<DocCommentId>,
    sending: Option<Place>,
    /// The threads something was asked about, each by itself.
    asked: HashMap<DocCommentId, Asked>,
    /// Why something wasn't done, and where that's said.
    wrong: Option<(Place, String)>,
    /// This may have got to the server.
    maybe_sent: Option<(Place, String)>,
    /// Put in the box for a new one by the panel itself: what's said about it stays.
    put: Option<String>,
    /// The box that had the keys and is gone: if it still has them, they go to the other.
    gone_box: Option<FocusHandle>,
    /// Who wasn't told, though they're mentioned.
    not_told: Option<String>,
    images: ProfileImages,
    scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

impl Focusable for Comments {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.new.focus_handle(cx)
    }
}

/// Listen to the box at `place`.
fn listen(
    place: Place,
    input: &Entity<TextInput>,
    cx: &mut Context<Comments>,
) -> [Subscription; 5] {
    [
        cx.subscribe(input, move |this, input, _: &Changed, cx| {
            let is_ours = this
                .put
                .take()
                .is_some_and(|put| put == input.read(cx).text());
            if is_ours {
                return this.typed(place, cx);
            }
            if this.wrong.as_ref().is_some_and(|(at, _)| *at == place) {
                this.wrong = None;
            }
            this.forget_refused(place);
            this.not_told = None;
            this.typed(place, cx);
        }),
        cx.subscribe(input, move |this, _, _: &CaretMoved, cx| {
            this.typed(place, cx)
        }),
        cx.subscribe(input, move |this, _, _: &Submit, cx| this.send(place, cx)),
        cx.subscribe(input, move |this, _, key: &Navigate, cx| {
            this.name_key(key.0, cx)
        }),
        cx.subscribe(input, move |this, _, _: &Cancel, cx| {
            this.escaped(place, cx)
        }),
    ]
}

impl Comments {
    pub(super) fn new(
        rt: Jobs,
        client: ClientHandle,
        theme: Theme,
        live: Arc<LiveDoc>,
        page: WeakEntity<Together>,
        editor: Entity<TextEditor>,
        cx: &mut Context<Self>,
    ) -> Self {
        let whose = (client.account_key(), live.id());
        let new = cx.new(|cx| {
            let mut input = TextInput::new("Write a comment", input_colors(&theme), cx);
            input.set_label("Write a comment", cx);
            input.multiline(BOX_ROWS)
        });
        let mut subs = Vec::from(listen(Place::New, &new, cx));
        subs.push(cx.observe_global::<Everyone>(|_, cx| cx.notify()));
        subs.push(cx.on_release(move |this: &mut Self, cx| {
            let written = this.written(cx);
            let all = &mut cx.default_global::<Unsaid>().0;
            match written == Written::default() {
                true => all.remove(&whose),
                false => all.insert(whose, written),
            };
        }));
        let mut this = Comments {
            theme,
            rt,
            client,
            live,
            page,
            editor,
            tz: TimeZone::system(),
            threads: Vec::new(),
            new,
            about: None,
            answer: None,
            names: Names::default(),
            names_at: None,
            chosen: None,
            wanted: None,
            shows_done: false,
            shown_anyway: HashSet::new(),
            sending: None,
            asked: HashMap::new(),
            wrong: None,
            maybe_sent: None,
            put: None,
            gone_box: None,
            not_told: None,
            images: ProfileImages::default(),
            scroll: ScrollHandle::new(),
            _subs: subs,
        };
        if let Some(written) = cx.default_global::<Unsaid>().0.remove(&whose) {
            this.new.update(cx, |i, cx| i.set_text(written.new, cx));
            if let Some((thread, text)) = written.answer {
                this.open_answer(thread, &text, cx);
            }
        }
        this.follow(cx);
        this
    }

    fn written(&self, cx: &App) -> Written {
        let text = |input: &Entity<TextInput>| input.read(cx).text().trim().to_owned();
        let answer = self.answer.as_ref();
        Written {
            new: text(&self.new),
            answer: answer
                .map(|(thread, input, _)| (*thread, text(input)))
                .filter(|(_, text)| !text.is_empty()),
        }
    }

    pub(super) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        let answer = self.answer.as_ref().map(|(_, input, _)| input);
        for input in answer.into_iter().chain([&self.new]) {
            input.update(cx, |i, cx| i.set_colors(input_colors(&theme), cx));
        }
        cx.notify();
    }

    /// Something about the page may be new. What others wrote is in the text already, so the
    /// threads' places fit it.
    pub(super) fn follow(&mut self, cx: &mut Context<Self>) {
        let threads = self.live.threads();
        let is_done = |this: &Self| {
            let chosen = this.chosen.and_then(|id| this.thread(id));
            chosen.is_some_and(|thread| thread.done_at.is_some())
        };
        let was_done = is_done(self);
        if self.threads != threads {
            self.threads = threads;
            if !was_done && !self.shows_done && is_done(self) {
                // It was closed elsewhere, and is folded away.
                self.chosen = None;
            }
            cx.notify();
        }
        self.see_if_it_was_sent(cx);
        if self.live.knows_threads() {
            let threads = &self.threads;
            (self.asked).retain(|id, _| threads.iter().any(|thread| thread.id == *id));
            self.answered_is_gone(cx);
        }
        if let Some(wanted) = self.wanted.filter(|id| self.thread(*id).is_some()) {
            self.wanted = None;
            self.choose(wanted, cx);
        }
        self.tint(cx);
    }

    /// Something was asked of the server that it hasn't answered. It may be seen here already.
    #[cfg(test)]
    pub(crate) fn is_waiting(&self) -> bool {
        self.sending.is_some() || self.asked.values().any(|a| *a == Asked::Waiting)
    }

    fn thread(&self, id: DocCommentId) -> Option<&DocThreadDto> {
        self.threads.iter().find(|thread| thread.id == id)
    }

    /// How many aren't closed.
    pub(super) fn open_ones(&self) -> usize {
        let open = self.threads.iter().filter(|t| t.done_at.is_none());
        open.count()
    }

    /// Tint the words with comments: those of closed ones only while they're looked at.
    fn tint(&self, cx: &mut Context<Self>) {
        let threads = self.threads.iter();
        let noted = threads.filter_map(|thread| {
            let (at, is_chosen) = (thread.at?, self.chosen == Some(thread.id));
            (is_chosen || thread.done_at.is_none()).then(|| Noted {
                id: thread.id,
                words: at.from.min(at.to)..at.from.max(at.to),
                is_chosen,
            })
        });
        let noted = noted.collect();
        self.editor.update(cx, |e, cx| e.set_noted(noted, cx));
    }

    /// `thread` is the one you look at, so where it mentions you is seen.
    fn look_at(&mut self, thread: DocCommentId) {
        self.chosen = Some(thread);
        (self.client).saw_doc_mentions(self.live.id(), Some(thread));
    }

    /// Mark the words of `thread`, and bring it into view here.
    pub(super) fn choose(&mut self, thread: DocCommentId, cx: &mut Context<Self>) {
        let Some(at) = self.thread(thread) else {
            // Not heard of yet.
            self.wanted = Some(thread);
            return;
        };
        let (at, is_done) = (at.at, at.done_at.is_some());
        self.shows_done |= is_done;
        self.look_at(thread);
        if let Some(ix) = self.listed().iter().position(|l| l.is(thread)) {
            self.scroll.scroll_to_item(ix);
        }
        if let Some(at) = at {
            cx.emit(CommentsEvent::GoTo(at.from.min(at.to)));
        }
        self.tint(cx);
        cx.notify();
    }

    /// The panel is closed: no words are looked at any more.
    pub(super) fn choose_none(&mut self, cx: &mut Context<Self>) {
        if self.chosen.take().is_some() {
            self.tint(cx);
            cx.notify();
        }
    }

    /// The words of `thread` were pressed in the page: they're in view there.
    pub(super) fn pressed_on(&mut self, thread: DocCommentId, cx: &mut Context<Self>) {
        self.look_at(thread);
        if let Some(ix) = self.listed().iter().position(|l| l.is(thread)) {
            self.scroll.scroll_to_item(ix);
        }
        self.tint(cx);
        cx.notify();
    }

    /// Nothing is chosen for a new comment, or written in its box.
    pub(super) fn is_free(&self, cx: &App) -> bool {
        self.about.is_none() && self.new.read(cx).text().trim().is_empty()
    }

    /// A new comment is about what's selected in the page's text, if anything is.
    pub(super) fn about_selected(&mut self, cx: &mut Context<Self>) {
        let words = self.editor.update(cx, |e, cx| e.hold_words(cx));
        if words.is_some() {
            self.about = words;
        }
        cx.notify();
    }

    /// A new comment is about `words`, which were selected where the page reads as it will look.
    /// There's no telling which are meant if the text has them more than once.
    pub(super) fn about_read(&mut self, words: &str, cx: &mut Context<Self>) {
        let words = words.trim();
        let text = self.editor.read(cx).text();
        match only_place(&text, words) {
            Some(at) => {
                self.about = Some(words.to_owned());
                self.editor.update(cx, |e, cx| e.hold_these(at, cx));
            }
            None if words.is_empty() => {}
            None => {
                let why = "Those words can’t be found in the page by themselves. Select others, \
                           or a few more, or comment on the page.";
                self.wrong = Some((Place::New, why.to_owned()));
            }
        }
        cx.notify();
    }

    /// The new comment is about the page after all.
    fn about_the_page(&mut self, cx: &mut Context<Self>) {
        self.about = None;
        if matches!(self.wrong, Some((Place::New, _))) {
            self.wrong = None;
        }
        self.editor.update(cx, |e, cx| e.let_go_of_words(cx));
        cx.notify();
    }

    fn open_answer(&mut self, thread: DocCommentId, text: &str, cx: &mut Context<Self>) {
        let (theme, text) = (self.theme, text.to_owned());
        let input = cx.new(|cx| {
            let mut input = TextInput::new("Write an answer", input_colors(&theme), cx);
            input.set_label("Write an answer", cx);
            input.multiline(BOX_ROWS).with_text(text)
        });
        let subs = listen(Place::In(thread), &input, cx);
        self.answer = Some((thread, input, subs));
        cx.notify();
    }

    /// Open the box to answer in `thread`. One with something in it stays.
    fn answer_in(&mut self, thread: DocCommentId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((other, input, _)) = &self.answer
            && *other != thread
            && !input.read(cx).text().trim().is_empty()
        {
            let other = *other;
            let why = "This answer isn’t sent yet. Send it or empty it first.";
            self.wrong = Some((Place::In(other), why.to_owned()));
            self.choose(other, cx);
        } else if self.answer.as_ref().is_none_or(|(at, ..)| *at != thread) {
            self.open_answer(thread, "", cx);
            self.choose(thread, cx);
        }
        if let Some((_, input, _)) = &self.answer {
            window.focus(&input.focus_handle(cx), cx);
        }
    }

    /// The thread somebody was answering in was deleted: what they wrote goes to the other box.
    fn answered_is_gone(&mut self, cx: &mut Context<Self>) {
        let gone = |(thread, ..): &mut (DocCommentId, _, _)| {
            !self.threads.iter().any(|t| t.id == *thread)
                && self.sending != Some(Place::In(*thread))
        };
        let Some((_, input, _)) = self.answer.take_if(gone) else {
            return;
        };
        self.gone_box = Some(input.focus_handle(cx));
        let text = input.read(cx).text().trim().to_owned();
        if text.is_empty() {
            return cx.notify();
        }
        let before = self.new.read(cx).text().trim_end();
        let both = match before.is_empty() {
            true => text,
            false => format!("{before}\n{text}"),
        };
        self.put_in_new(both, cx);
        let why = "The comment you were answering was deleted. What you wrote is here.";
        self.wrong = Some((Place::New, why.to_owned()));
        cx.notify();
    }

    fn put_in_new(&mut self, text: String, cx: &mut Context<Self>) {
        self.put = Some(text.clone());
        self.new.update(cx, |input, cx| input.set_text(text, cx));
    }

    fn input(&self, place: Place) -> Option<&Entity<TextInput>> {
        match place {
            Place::New => Some(&self.new),
            Place::In(thread) => {
                let answer = self.answer.as_ref().filter(|(at, ..)| *at == thread);
                answer.map(|(_, input, _)| input)
            }
        }
    }

    fn escaped(&mut self, place: Place, cx: &mut Context<Self>) {
        if self.names.close() {
            return self.typed(place, cx);
        }
        let is_empty = |input: &Entity<TextInput>| input.read(cx).text().trim().is_empty();
        if let Place::In(_) = place
            && self.input(place).is_some_and(is_empty)
        {
            self.answer = None;
        }
        cx.emit(CommentsEvent::Leave);
        cx.notify();
    }

    /// Why what's in the box can't be sent as it is.
    fn too_long(text: &str) -> Option<String> {
        let (chars, lines) = (text.chars().count(), text.lines().count());
        if chars > MAX_DOC_COMMENT_CHARS {
            let over = chars - MAX_DOC_COMMENT_CHARS;
            return Some(format!("That’s {over} characters too long for a comment."));
        }
        (lines > MAX_DOC_COMMENT_LINES)
            .then(|| format!("A comment has at most {MAX_DOC_COMMENT_LINES} lines."))
    }

    fn send(&mut self, place: Place, cx: &mut Context<Self>) {
        let text = self.input(place).map(|input| input.read(cx).text().trim());
        let text = text.filter(|text| !text.is_empty() && self.sending.is_none());
        let Some(text) = text.map(str::to_owned) else {
            return;
        };
        if let Some(why) = Self::too_long(&text) {
            self.wrong = Some((place, why));
            return cx.notify();
        }
        let held = self.editor.read(cx).held_words();
        let about = match (place, &self.about) {
            (Place::New, Some(_)) => {
                let Some(words) = held.filter(|words| !words.is_empty()) else {
                    let why = "The words this is about aren’t in the page any more. Choose \
                               others, or comment on the page.";
                    self.wrong = Some((place, why.to_owned()));
                    return cx.notify();
                };
                Some(DocSelection {
                    from: words.start,
                    to: words.end,
                })
            }
            _ => None,
        };
        let (live, says) = (self.live.clone(), text.clone());
        let job: Answer<Result<Vec<UserDto>, ClientError>> = self.rt.spawn(async move {
            match place {
                Place::New => live.comment(about, &says).await,
                Place::In(thread) => live.answer(thread, &says).await,
            }
        });
        (self.sending, self.wrong, self.not_told) = (Some(place), None, None);
        self.forget_refused(place);
        self.maybe_sent = None;
        // Both stay until it's known: who left the page is told if it isn't sent.
        let (this, page) = (cx.entity(), self.page.upgrade());
        cx.spawn(async move |_, cx| {
            let said = job.await;
            this.update(cx, |this, cx| {
                this.sending = None;
                match said {
                    Ok(Ok(cant_see)) => {
                        this.is_sent(place, &text, cx);
                        this.not_told = not_told(&cant_see);
                    }
                    Ok(Err(e)) => this.isnt_sent(place, text, &e, cx),
                    Err(e) => this.wrong = Some((place, e.to_string())),
                }
                cx.notify();
            });
            drop(page);
        })
        .detach();
        cx.notify();
    }

    /// The server has `text`: its box is free, unless something else is in it by now.
    fn is_sent(&mut self, place: Place, text: &str, cx: &mut Context<Self>) {
        let is_same = |input: &Entity<TextInput>| input.read(cx).text().trim() == text;
        if !self.input(place).is_some_and(is_same) {
            return;
        }
        match place {
            Place::New => {
                self.put_in_new(String::new(), cx);
                self.about_the_page(cx);
            }
            Place::In(_) => {
                self.answer = None;
                cx.emit(CommentsEvent::Leave);
            }
        }
    }

    fn isnt_sent(&mut self, place: Place, text: String, e: &ClientError, cx: &mut Context<Self>) {
        let why = match e {
            ClientError::MaybeSent => {
                self.maybe_sent = Some((place, text));
                "The server didn’t answer. Your comment may be there already.".to_owned()
            }
            ClientError::Network(_) => {
                "It isn’t sent: there’s no connection. Try again once you’re connected.".to_owned()
            }
            e => crate::errors::user_message(e, "the server"),
        };
        cx.emit(CommentsEvent::Say(why.clone()));
        self.wrong = Some((place, why));
        self.see_if_it_was_sent(cx);
    }

    /// What may have got to the server did, if it's among the threads.
    fn see_if_it_was_sent(&mut self, cx: &mut Context<Self>) {
        let me = self.client.user_id();
        let is_there = |sent: &mut (Place, String)| {
            let (place, text) = &*sent;
            let threads = self.threads.iter().filter(|thread| match place {
                Place::New => true,
                Place::In(id) => thread.id == *id,
            });
            let mut last = threads.filter_map(|thread| match place {
                Place::New => thread.comments.first(),
                Place::In(_) => thread.comments.last(),
            });
            last.any(|c| c.text == *text && c.author.as_ref().is_some_and(|a| a.id == me))
        };
        if let Some((place, text)) = self.maybe_sent.take_if(is_there) {
            self.wrong = None;
            self.is_sent(place, &text, cx);
            cx.notify();
        }
    }

    pub(super) fn set_done(&mut self, thread: DocCommentId, done: bool, cx: &mut Context<Self>) {
        if self.waits(thread) {
            return;
        }
        let live = self.live.clone();
        let job = (self.rt).spawn(async move { live.set_thread_done(thread, done).await });
        self.ask(thread, job, cx);
        if done && self.chosen == Some(thread) {
            self.chosen = None;
            self.tint(cx);
        }
    }

    /// Delete `comment`: whoever calls this asked first.
    pub(crate) fn delete(&mut self, comment: DocCommentId, cx: &mut Context<Self>) {
        let has = |t: &&DocThreadDto| t.comments.iter().any(|c| c.id == comment);
        let Some(thread) = self.threads.iter().find(has).map(|t| t.id) else {
            return;
        };
        let live = self.live.clone();
        let job = (self.rt).spawn(async move { live.delete_comment(comment).await });
        self.ask(thread, job, cx);
    }

    /// Something was asked about `thread`, and isn't answered.
    fn waits(&self, thread: DocCommentId) -> bool {
        self.asked.get(&thread) == Some(&Asked::Waiting)
    }

    /// Something else is done at `place`: why the last thing wasn't is read.
    fn forget_refused(&mut self, place: Place) {
        if let Place::In(thread) = place
            && !self.waits(thread)
        {
            self.asked.remove(&thread);
        }
    }

    /// Wait for what's asked about `thread`. That it's done shows by itself.
    fn ask(
        &mut self,
        thread: DocCommentId,
        job: Answer<Result<(), ClientError>>,
        cx: &mut Context<Self>,
    ) {
        self.asked.insert(thread, Asked::Waiting);
        if matches!(self.wrong, Some((Place::In(at), _)) if at == thread) {
            self.wrong = None;
        }
        cx.spawn(async move |this, cx| {
            let why = match job.await {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(crate::errors::user_message(&e, "the server")),
                Err(e) => Some(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                // Its entry goes with the thread, and then there's nobody to tell.
                if this.asked.remove(&thread).is_some()
                    && let Some(why) = why
                {
                    this.asked.insert(thread, Asked::Refused(why));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `comment` isn't shown: you blocked who wrote it, and didn't ask to see it.
    fn is_folded(&self, comment: &DocCommentDto) -> bool {
        let author = comment.author.as_ref();
        author.is_some_and(|author| self.client.is_blocked(author.id))
            && !self.shown_anyway.contains(&comment.id)
    }

    fn is_offline(&self) -> bool {
        self.live.now().state == LiveState::Offline
    }
}

/// Where `words` are in `text`, in characters, if they're there once.
fn only_place(text: &str, words: &str) -> Option<Range<usize>> {
    let mut found = text.match_indices(words).filter(|_| !words.is_empty());
    let (at, _) = found.next().filter(|_| found.next().is_none())?;
    let from = text[..at].chars().count();
    Some(from..from + words.chars().count())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn words_are_found_only_if_theres_no_doubt_which() {
        assert_eq!(only_place("Å, bring jam", "jam"), Some(9..12));
        assert_eq!(only_place("jam and jam", "jam"), None);
        assert_eq!(only_place("**jam**y", "jamy"), None);
        assert_eq!(only_place("jam", ""), None);
    }
}
