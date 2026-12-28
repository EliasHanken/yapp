//! A page that others may write in at the same time (`docs.live.v1`,
//! docs/plans/2026-12-27-docs.md, slices 13 and 14): no Edit and no Save. Those who may change
//! it click and type; the others read, and see it change.
//!
//! The text is in [`TextEditor`], also where it's only read. It asks [`LiveDoc::write`] before
//! each change, so what's on screen and what's sent never part. What others wrote comes with
//! [`Together::follow`]. Sending, waiting without a connection and joining it all is
//! `yapp_client_core::live_docs`: closing the page loses nothing.

#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::live_docs::{CantWrite, LiveDoc, LiveDocNow, LiveState};
use yapp_domain::{DocEdit, DocEditError, DocId, MAX_DOC_CHARS, MAX_DOC_LINES};
use yapp_protocol::docs::DocSummaryDto;
use yapp_protocol::docs_live::DocSelection;

use super::editor::room_left;
use super::reader::{Heard, OnHeard, Reader};
use super::text_editor::{Edited, NotTaken, TextEditor};
use crate::icons::Icon;
use crate::text_input::Cancel;
use crate::theme::Theme;
use crate::ui::empty_state::empty_state;

/// Everything has to be sent for so long before it says "Saved": while someone types, one word
/// stays there and doesn't flicker.
const SAVED_AFTER: Duration = Duration::from_millis(800);
/// Under the last line is still the page: a click there goes to its end.
const UNDER_THE_TEXT: f32 = 240.0;

pub(crate) enum TogetherEvent {
    /// Its name, who's here or how it goes with it.
    Changed,
    /// The keys belong elsewhere in it now: it's there, or you may only read it.
    Turned,
    Link(SharedString, SharedString),
    Leave,
}

impl EventEmitter<TogetherEvent> for Together {}

pub(crate) struct Together {
    theme: Theme,
    live: Rc<LiveDoc>,
    now: LiveDocNow,
    /// Once the text is here.
    editor: Option<Entity<TextEditor>>,
    /// How it reads, while that's shown.
    reader: Option<Reader>,
    /// You may write, and look at how it reads.
    previews: bool,
    /// Why the last letter wasn't taken.
    refused: Rc<Cell<Option<CantWrite>>>,
    went_wrong: Option<String>,
    /// It says "Saving…".
    is_sending: bool,
    saved_soon: Option<Task<()>>,
    /// What reads: it scrolls with the keys.
    reading: FocusHandle,
    scroll: ScrollHandle,
    _subs: Vec<Subscription>,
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
        rt: &crate::job::Jobs,
        client: &ClientHandle,
        doc: DocId,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let live = {
            let _in = rt.enter();
            Rc::new(client.open_doc(doc))
        };
        let mut this = Together {
            theme,
            now: live.now(),
            live,
            editor: None,
            reader: None,
            previews: false,
            refused: Rc::default(),
            went_wrong: None,
            is_sending: false,
            saved_soon: None,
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
        cx.notify();
    }

    pub(crate) fn id(&self) -> DocId {
        self.live.id()
    }

    /// Its name and whether you may change it, once it was opened.
    pub(crate) fn about(&self) -> Option<&DocSummaryDto> {
        self.now.doc.as_ref()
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

    /// What's selected of what reads.
    pub(crate) fn selection(&self) -> Option<&str> {
        self.reader.as_ref()?.selection()
    }

    pub(crate) fn may_write(&self) -> bool {
        (self.about()).is_some_and(|doc| doc.may_change == Some(true))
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
        self.now = self.live.now();
        self.mind_sending(cx);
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

    fn new_editor(&mut self, cx: &mut Context<Self>) -> Entity<TextEditor> {
        let (text, scroll, theme) = (self.live.text(), self.scroll.clone(), self.theme);
        let (live, refused) = (self.live.clone(), self.refused.clone());
        let editor = cx.new(|cx| {
            let hint = "Write here. # Heading, - point, - [ ] to do, **bold**";
            let mut editor = TextEditor::new(&text, "Text, in Markdown", hint, scroll, theme, cx)
                .from_the_start();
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
            cx.subscribe(&editor, |this, _, _: &Edited, cx| {
                if this.went_wrong.take().is_some() {
                    cx.emit(TogetherEvent::Changed);
                }
            }),
            cx.subscribe(&editor, |this, _, _: &NotTaken, cx| {
                this.went_wrong = this.refused.take().and_then(why_not);
                cx.emit(TogetherEvent::Changed);
            }),
            cx.subscribe(&editor, |_, _, _: &Cancel, cx| {
                cx.emit(TogetherEvent::Leave)
            }),
        ];
        editor
    }

    /// The text as it reads, if that's what is shown.
    fn show_reader(&mut self, cx: &mut Context<Self>) {
        let text = self.editor.as_ref().filter(|_| self.reads());
        let Some(text) = text.map(|editor| editor.read(cx).text()) else {
            self.reader = None;
            return;
        };
        match &mut self.reader {
            Some(reader) => reader.rewrite(&text),
            None => self.reader = Some(Reader::new(&text).scrolls_with(self.scroll.clone())),
        }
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

    /// How it goes with what you write, and more about it if it's not as it should be.
    pub(crate) fn status(&self) -> Option<(&'static str, Option<&'static str>)> {
        self.about()?;
        let writes = self.may_write();
        match self.now.state {
            LiveState::Gone => None,
            LiveState::Offline if writes => {
                Some(("Not connected.", Some("What you write is kept here.")))
            }
            LiveState::Offline => Some(("Not connected.", Some("This may not be the newest."))),
            // Asked anew now and then, which is no news.
            LiveState::Live | LiveState::Opening if !writes => None,
            LiveState::Live | LiveState::Opening => match self.is_sending {
                true => Some(("Saving…", None)),
                false => Some(("Saved", None)),
            },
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
                let loading = div().text_color(t.colors.muted).child("Loading…");
                return Some(loading.into_any_element());
            }
        };
        let says = SharedString::from(format!("{title}. {hint}"));
        let shown = empty_state(glyph, title, Some(hint.into()), &t)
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
        reader.render(&t, &on)
    }

    fn render_editor(&self, editor: &Entity<TextEditor>, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let under = {
            let editor = editor.clone();
            div()
                .id("doc-under-text")
                .debug_selector(|| "doc-under-text".to_owned())
                .h(px(UNDER_THE_TEXT))
                .cursor_text()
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
                    .child(editor.clone()),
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
        if let Some(reader) = &self.reader {
            return self.render_reader(reader, cx).into_any_element();
        }
        let Some(editor) = &self.editor else {
            return div().into_any_element();
        };
        // Others see where you are once you're in the text.
        if editor.focus_handle(cx).is_focused(window) {
            let (from, to) = editor.read(cx).selected_chars();
            self.live.point(DocSelection { from, to });
        }
        self.render_editor(editor, cx).into_any_element()
    }
}
