//! Writing a doc: its title, its text as plain Markdown, and Preview, which shows how it
//! reads. ⌘S or ⌘Enter saves. Pictures are put in by [`super::adding`].
//!
//! A save names the version it was written on. If someone saved another meanwhile, nothing
//! is lost: what you wrote stays, theirs can be looked at, and saving again puts yours on
//! top of theirs, which stays in the doc's history.

use std::borrow::Cow;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Div, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point,
    Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Task,
    Window, actions, div, px,
};
use yapp_client_core::{ClientHandle, DocSaved};
use yapp_domain::{DocId, DocText, DocTitle, MAX_DOC_CHARS, WorkspaceId};
use yapp_protocol::docs::DocDto;

use super::adding::{AddsTo, TakesPictures};
use super::nameable::{self, Everyone, Nameable};
use super::pictures::DocPictures;
use super::reader::{COLUMN, Heard, OnHeard, Reader};
use super::text_editor::{PressedName, TextEditor};
use super::{Spot, who_changed};
use crate::errors;
use crate::form;
use crate::icons::Icon;
use crate::remote::Remote;
use crate::shell::input_colors;
use crate::text_input::{Cancel, Changed, PastedFiles, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::icon_button::icon_button;
use crate::ui::in_view::{follow, in_view};
use crate::ui::problem::{alert, problem, too_long};
use crate::ui::say;
use crate::ui::scroll_keys::{self, scrolls};
use crate::ui::scrollbar::Scrolls as _;

pub(crate) const EDITOR_CONTEXT: &str = "DocEditor";

/// The count shows once the text is this close to its limit.
const NEARLY_FULL: usize = MAX_DOC_CHARS / 10 * 9;

actions!(yapp_docs, [SaveDoc]);

/// What's being written.
pub(crate) enum Subject {
    /// A new page there.
    New(Spot),
    Change(Box<DocDto>),
}

pub(crate) enum EditorEvent {
    Saved(Box<DocDto>),
    /// This is saved, and more was written since: it goes on.
    SavedSoFar(Box<DocDto>),
    /// Leave it: whoever shows it asks first if something would be lost.
    Leave,
    Link(SharedString, SharedString),
    /// Somebody's name was pressed, for their card under there.
    Name(SharedString, Point<Pixels>),
    /// The same in the text that's written, which keeps the keys.
    NameInText(PressedName, Entity<TextEditor>),
}

impl EventEmitter<EditorEvent> for DocEditor {}

/// Instead of the text: how something reads.
enum Reading {
    Mine(Reader),
    Theirs(Reader),
}

pub(crate) struct DocEditor {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    subject: Subject,
    title: Entity<TextInput>,
    text: Entity<TextEditor>,
    reading: Option<Reading>,
    /// What someone else saved since the version this was written on.
    theirs: Option<Box<DocDto>>,
    busy: bool,
    went_wrong: Option<String>,
    /// What reads instead of the text: it scrolls with the keys.
    preview: FocusHandle,
    scroll: ScrollHandle,
    save: Option<Task<()>>,
    /// A picture on its way to the server.
    adding: Option<Task<()>>,
    /// Those of what reads instead of the text.
    pictures: Entity<DocPictures>,
}

impl Focusable for DocEditor {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match (&self.reading, &self.subject) {
            (Some(_), _) => self.preview.clone(),
            (None, Subject::New(_)) => self.title.focus_handle(cx),
            (None, Subject::Change(_)) => self.text.focus_handle(cx),
        }
    }
}

/// How much more fits into a page of `long` characters, once that matters.
pub(super) fn room_left(long: usize, t: &Theme) -> Option<AnyElement> {
    (long > NEARLY_FULL).then(|| match MAX_DOC_CHARS.checked_sub(long) {
        Some(left) => div()
            .child(format!("{left} characters left."))
            .into_any_element(),
        None => too_long(
            format!("Too long by {} characters.", long - MAX_DOC_CHARS),
            t,
        )
        .into_any_element(),
    })
}

impl TakesPictures for DocEditor {
    fn adds_to(&self) -> Result<AddsTo, &'static str> {
        match &self.subject {
            _ if !self.client.server_has_doc_pictures() => {
                Err("This server can’t keep pictures in docs yet.")
            }
            Subject::New(..) => Err("Save it once first. Then it can have pictures."),
            Subject::Change(doc) => Ok(AddsTo {
                rt: self.rt.clone(),
                client: self.client.clone(),
                doc: doc.summary.id,
                text: self.text.clone(),
            }),
        }
    }

    fn words(&self) -> Option<Entity<TextEditor>> {
        Some(self.text.clone())
    }

    fn adding(&mut self) -> &mut Option<Task<()>> {
        &mut self.adding
    }

    fn went(&mut self, wrong: Option<String>, cx: &mut Context<Self>) {
        self.went_wrong = wrong;
        cx.notify();
    }
}

impl Subject {
    fn workspace(&self) -> WorkspaceId {
        match self {
            Subject::New(spot) => spot.workspace,
            Subject::Change(doc) => doc.summary.workspace_id,
        }
    }
}

impl DocEditor {
    /// Whose people can be named in it.
    pub(super) fn workspace(&self) -> WorkspaceId {
        self.subject.workspace()
    }

    pub(crate) fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        subject: Subject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (title, text) = match &subject {
            Subject::New(_) => Default::default(),
            Subject::Change(doc) => (doc.summary.title.clone(), doc.text.clone()),
        };
        let colors = input_colors(&theme);
        let title = cx.new(|cx| TextInput::new("House rules", colors, cx).with_text(title));
        let scroll = ScrollHandle::new();
        let text = cx.new(|cx| {
            let hint = "Write it here";
            TextEditor::new(&text, "Text, in Markdown", hint, scroll.clone(), theme, cx)
        });
        cx.subscribe(&title, |this: &mut Self, _, _: &Changed, cx| {
            this.changed(cx)
        })
        .detach();
        cx.subscribe(&text, |this: &mut Self, _, _: &Changed, cx| {
            this.changed(cx)
        })
        .detach();
        cx.subscribe(&title, |_, _, _: &Cancel, cx| cx.emit(EditorEvent::Leave))
            .detach();
        cx.subscribe(&text, |_, _, _: &Cancel, cx| cx.emit(EditorEvent::Leave))
            .detach();
        // Enter in the title goes on to the text.
        cx.subscribe_in(
            &title,
            window,
            |this: &mut Self, _, _: &Submit, window, cx| {
                window.focus(&this.text.focus_handle(cx), cx)
            },
        )
        .detach();
        cx.subscribe(&text, |this: &mut Self, _, _: &Submit, cx| this.save(cx))
            .detach();
        cx.subscribe(&text, |this: &mut Self, _, files: &PastedFiles, cx| {
            this.pasted(files.0.clone(), cx)
        })
        .detach();
        let pictures = DocPictures::new(rt.clone(), client.clone(), cx);
        cx.observe(&pictures, |_, _, cx| cx.notify()).detach();
        let workspace = subject.workspace();
        pictures.update(cx, |pictures, _| pictures.are_in(workspace));
        nameable::ask(workspace, &client, &rt, cx);
        cx.observe_global::<Everyone>(|this, cx| this.show_names(cx))
            .detach();
        cx.subscribe(&text, |_, text, pressed: &PressedName, cx| {
            cx.emit(EditorEvent::NameInText(pressed.clone(), text))
        })
        .detach();
        let people = Nameable::of(&client, Some(workspace), cx);
        text.update(cx, |text, cx| text.set_nameable(people, cx));
        DocEditor {
            theme,
            rt,
            client,
            subject,
            title,
            text,
            reading: None,
            theirs: None,
            busy: false,
            went_wrong: None,
            preview: cx.focus_handle().tab_stop(true),
            scroll,
            save: None,
            adding: None,
            pictures,
        }
    }

    pub(crate) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        (self.title).update(cx, |i, cx| i.set_colors(input_colors(&theme), cx));
        self.text.update(cx, |text, cx| text.set_theme(theme, cx));
        cx.notify();
    }

    /// The people of its workspace are known, or others than before.
    fn show_names(&mut self, cx: &mut Context<Self>) {
        let people = Nameable::of(&self.client, Some(self.subject.workspace()), cx);
        self.text
            .update(cx, |text, cx| text.set_nameable(people, cx));
        cx.notify();
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.went_wrong = None;
        cx.notify();
    }

    #[cfg(feature = "drawing-bench")]
    pub(crate) fn text_for_bench(&self) -> &Entity<TextEditor> {
        &self.text
    }

    #[cfg(feature = "drawing-bench")]
    pub(crate) fn read_for_bench(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_preview(window, cx);
    }

    pub(crate) fn is_saving(&self) -> bool {
        self.busy
    }

    /// Whether leaving would lose something you wrote.
    pub(crate) fn has_unsaved(&self, cx: &App) -> bool {
        let (title, text) = (self.title.read(cx).text(), self.text.read(cx).text());
        match &self.subject {
            Subject::New(_) => !(title.trim().is_empty() && text.trim().is_empty()),
            Subject::Change(doc) => title != doc.summary.title || text != doc.text,
        }
    }

    /// The title and the text, as they are now.
    fn written(&self, cx: &App) -> (String, String) {
        let title = self.title.read(cx).text().to_owned();
        (title, self.text.read(cx).text())
    }

    pub(crate) fn save(&mut self, cx: &mut Context<Self>) {
        // With a picture on its way, it would be left out.
        if self.busy || self.adding.is_some() {
            return;
        }
        let sent = self.written(cx);
        let title = DocTitle::parse(&sent.0).map_err(|e| e.to_string());
        let text = DocText::parse(&sent.1).map_err(|e| e.to_string());
        let (title, text) = match title.and_then(|title| Ok((title, text?))) {
            Ok(both) => both,
            Err(why) => {
                self.went_wrong = Some(errors::sentence(&why));
                return cx.notify();
            }
        };
        let client = self.client.clone();
        // The one just written on, or the one that came meanwhile, which has been shown.
        let to = match (&self.subject, &self.theirs) {
            (Subject::New(spot), _) => Err((spot.workspace, spot.parent)),
            (Subject::Change(doc), None) => Ok((**doc).clone()),
            (Subject::Change(_), Some(theirs)) => Ok((**theirs).clone()),
        };
        let job = self.rt.spawn(async move {
            let (title, text) = (title.as_str(), text.as_str());
            let was = match to {
                Ok(was) => was,
                Err((workspace, parent)) => {
                    let made = client.new_doc(workspace, parent, title, text).await?;
                    return Ok((made, true));
                }
            };
            match client.save_doc(&was, title, text).await? {
                DocSaved::Saved(saved) => Ok((*saved, true)),
                DocSaved::ChangedMeanwhile => {
                    let now = client.doc(was.summary.id).await?;
                    // Sent before, it went in, and only the answer was lost.
                    let is_this = now.summary.title == title && now.text == text;
                    Ok((now, is_this))
                }
            }
        });
        (self.busy, self.went_wrong) = (true, None);
        self.save = Some(cx.spawn(async move |this, cx| {
            let result = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    // A picture on its way will be written, too.
                    Remote::Loaded((doc, true))
                        if this.adding.is_none() && this.written(cx) == sent =>
                    {
                        cx.emit(EditorEvent::Saved(Box::new(doc)))
                    }
                    Remote::Loaded((doc, true)) => {
                        this.subject = Subject::Change(Box::new(doc.clone()));
                        this.theirs = None;
                        cx.emit(EditorEvent::SavedSoFar(Box::new(doc)));
                    }
                    Remote::Loaded((theirs, false)) => {
                        // Shown already, it's an older one by now.
                        if let Some(Reading::Theirs(reader)) = &mut this.reading {
                            *reader = this.pictures.update(cx, |pictures, cx| {
                                read_with(pictures, theirs.summary.id, &theirs.text, cx)
                            });
                        }
                        this.theirs = Some(Box::new(theirs));
                    }
                    Remote::Failed(why) => this.went_wrong = Some(why),
                    Remote::Loading => {}
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// `text`, to read, with its pictures.
    fn reader_of(&self, text: &str, cx: &mut Context<Self>) -> Reader {
        match &self.subject {
            Subject::New(..) => Reader::new(text),
            Subject::Change(doc) => (self.pictures).update(cx, |pictures, cx| {
                read_with(pictures, doc.summary.id, text, cx)
            }),
        }
    }

    fn toggle_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let reading = match self.reading {
            None => {
                self.text.update(cx, |text, cx| text.end_composing(cx));
                let text = self.text.read(cx).text();
                Some(Reading::Mine(self.reader_of(&text, cx)))
            }
            Some(_) => None,
        };
        self.read(reading, window, cx);
    }

    /// Show `reading`, or the text again, with the keys in it.
    fn read(&mut self, reading: Option<Reading>, window: &mut Window, cx: &mut Context<Self>) {
        let keys = match reading {
            Some(_) => self.preview.clone(),
            None => self.text.focus_handle(cx),
        };
        self.reading = reading;
        self.scroll.set_offset(gpui::Point::default());
        window.focus(&keys, cx);
        cx.notify();
    }

    fn toggle_theirs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let theirs = match (&self.reading, &self.theirs) {
            (Some(Reading::Theirs(_)), _) | (_, None) => None,
            (_, Some(theirs)) => Some(theirs.text.clone()),
        };
        let reading = theirs.map(|text| Reading::Theirs(self.reader_of(&text, cx)));
        self.read(reading, window, cx);
    }

    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let name: SharedString = match &self.subject {
            Subject::New(spot) => format!("New page in {}", spot.name).into(),
            Subject::Change(doc) => format!("Edit {}", doc.summary.title).into(),
        };
        let (preview, eye) = match self.reading {
            None => ("Preview", Icon::Show),
            Some(_) => ("Write", Icon::Edit),
        };
        let adding = self.adding.is_some();
        let may_add = self.reading.is_none() && self.client.server_has_doc_pictures();
        let save = match (self.busy, &self.theirs) {
            _ if adding => "Adding…",
            (true, _) => "Saving…",
            (false, Some(_)) => "Save mine on top",
            (false, None) => "Save",
        };
        div()
            .flex_none()
            .h(px(t.layout.header_height))
            .px(Theme::space(4))
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .border_b_1()
            .border_color(c.line)
            .child(
                div()
                    .id("doc-editor-title")
                    .role(Role::Heading)
                    .aria_label(name.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(name),
            )
            // Here and not over the text, so Tab still goes from the title to it.
            .children(may_add.then(|| {
                icon_button("doc-add-picture", Icon::Picture, "Add a picture", &t)
                    .debug_selector(|| "doc-add-picture".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| {
                        // What it shows is written there next.
                        window.focus(&this.text.focus_handle(cx), cx);
                        this.pick_pictures(cx);
                    }))
            }))
            .child(
                icon_button("doc-preview", eye, preview, &t)
                    .debug_selector(|| "doc-preview".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_preview(window, cx))),
            )
            .child(
                button::secondary_button("doc-leave", "Cancel", &t)
                    .debug_selector(|| "doc-leave".to_owned())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Leave))),
            )
            .child(
                button::primary_button("doc-save", save, !(self.busy || adding), &t)
                    .debug_selector(|| "doc-save".to_owned())
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            )
            .into_any_element()
    }

    /// That someone else saved it too, and what can be done.
    fn render_clash(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (t, c) = (self.theme, self.theme.colors);
        let theirs = self.theirs.as_ref()?;
        let words = format!(
            "{} saved this doc while you were writing. Yours isn’t saved yet. If you save it now, \
             it goes on top, and theirs stays in History.",
            who_changed(&theirs.summary)
        );
        let label = match self.reading {
            Some(Reading::Theirs(_)) => "Back to mine",
            _ => "Show theirs",
        };
        Some(
            alert(words.clone())
                .p(Theme::space(3))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(c.line)
                .bg(c.panel)
                .flex()
                .items_center()
                .gap(Theme::space(3))
                .child(div().flex_1().min_w_0().child(words))
                .child(
                    say::quiet(button::secondary_button("doc-theirs", label, &t))
                        .flex_none()
                        .debug_selector(|| "doc-theirs".to_owned())
                        .on_click(
                            cx.listener(|this, _, window, cx| this.toggle_theirs(window, cx)),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_reader(&self, reader: &Reader, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        if reader.is_empty() {
            let nothing = div().text_color(t.colors.muted);
            return self.read_with_keys(nothing.child("Nothing written yet."));
        }
        let editor = cx.entity().downgrade();
        let on: OnHeard = Rc::new(move |heard, window, cx| {
            let _ = editor.update(cx, |this, cx| {
                match (heard, &mut this.reading) {
                    (Heard::Name(who, at), _) => cx.emit(EditorEvent::Name(who, at)),
                    (Heard::Link(text, address), _) => cx.emit(EditorEvent::Link(text, address)),
                    (
                        Heard::Select(block, event),
                        Some(Reading::Mine(reader) | Reading::Theirs(reader)),
                    ) => reader.select(block, event),
                    (
                        Heard::Right(pressed),
                        Some(Reading::Mine(reader) | Reading::Theirs(reader)),
                    ) => {
                        reader.pressed_right(pressed);
                        window.focus(&this.preview, cx);
                    }
                    (Heard::Select(..) | Heard::Right(_), None) => {}
                }
                cx.notify();
            });
        });
        let people = Nameable::of(&self.client, Some(self.subject.workspace()), cx);
        self.read_with_keys(reader.render(self.pictures.read(cx), &people, &t, &on))
    }

    fn read_with_keys(&self, words: Div) -> AnyElement {
        scrolls(div().id("doc-preview-text"), &self.scroll)
            .role(Role::Document)
            .aria_label("Preview")
            .key_context(scroll_keys::KEY_CONTEXT)
            .track_focus(&self.preview)
            .child(words)
            .into_any_element()
    }

    /// The text, while that's what is shown.
    pub(super) fn writes_in(&self) -> Option<&Entity<TextEditor>> {
        self.reading.is_none().then_some(&self.text)
    }

    /// What's shown instead of the text.
    pub(super) fn reader(&mut self) -> Option<&mut Reader> {
        match self.reading.as_mut()? {
            Reading::Mine(reader) | Reading::Theirs(reader) => Some(reader),
        }
    }

    /// The Markdown of what's shown, and the page it's of.
    pub(super) fn shown_text(&self, cx: &App) -> (String, Option<DocId>) {
        let doc = match &self.subject {
            Subject::New(_) => None,
            Subject::Change(doc) => Some(doc.summary.id),
        };
        let text = match (&self.reading, &self.theirs) {
            (Some(Reading::Theirs(_)), Some(theirs)) => theirs.text.clone(),
            _ => self.text.read(cx).text(),
        };
        (text, doc)
    }

    /// What's selected of what's shown instead of the text.
    pub(crate) fn selection(&self) -> Option<Cow<'_, str>> {
        match self.reading.as_ref()? {
            Reading::Mine(reader) | Reading::Theirs(reader) => reader.selection(),
        }
    }

    fn render_fields(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let focused = self.text.focus_handle(cx).is_focused(window);
        let count = room_left(self.text.read(cx).chars(), &t);
        let title = form::field("Title", &self.title, &t, window, cx);
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .child(in_view("doc-title", title))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(1))
                    .child(
                        div()
                            .text_size(px(t.size.small))
                            .font_weight(FontWeight::MEDIUM)
                            .child("Text"),
                    )
                    .child(
                        div()
                            .id("doc-text")
                            .debug_selector(|| "doc-text".to_owned())
                            .min_h(px(320.0))
                            .px(Theme::space(3))
                            .py(Theme::space(2))
                            .rounded(px(t.radius.md))
                            .border_1()
                            .border_color(if focused { c.focus_ring } else { c.line })
                            .line_height(gpui::relative(1.5))
                            .cursor_text()
                            // Under the last line is still the text.
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                window.focus(&this.text.focus_handle(cx), cx)
                            }))
                            .child(self.text.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .gap(Theme::space(3))
                            .text_size(px(t.size.caption))
                            .text_color(c.muted)
                            .child(div().min_w_0().child(
                                "Markdown: # Heading, - point, - [ ] to do, > quote, **bold**, \
                                 [link](https://…). A table: | Boss | Tries |, and \
                                 |---|---| on the line below.",
                            ))
                            .children(count),
                    ),
            )
            .into_any_element()
    }
}

impl Render for DocEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let header = self.render_header(cx);
        let clash = self.render_clash(cx);
        let wrong = self.went_wrong.clone().map(|why| problem(why, &t));
        // Over what scrolls: someone who writes at the end of a long page sees it, too.
        let says = (clash.is_some() || wrong.is_some()).then(|| {
            div()
                .debug_selector(|| "doc-editor-says".to_owned())
                .flex_none()
                .px(Theme::space(5))
                .pt(Theme::space(3))
                .child(
                    div()
                        .w_full()
                        .max_w(px(COLUMN))
                        .mx_auto()
                        .flex()
                        .flex_col()
                        .gap(Theme::space(3))
                        .children(clash)
                        .children(wrong),
                )
        });
        let body = match &self.reading {
            Some(Reading::Mine(reader) | Reading::Theirs(reader)) => self.render_reader(reader, cx),
            None => self.render_fields(window, cx),
        };
        div()
            .id("doc-editor")
            .debug_selector(|| "doc-editor".to_owned())
            .key_context(EDITOR_CONTEXT)
            .size_full()
            .flex()
            .flex_col()
            .on_action(cx.listener(|this, _: &SaveDoc, _, cx| this.save(cx)))
            .child(header)
            .children(says)
            .child(
                div()
                    .on_children_prepainted(follow(&self.scroll))
                    .id("doc-editor-scroll")
                    .flex_1()
                    .min_h_0()
                    .p(Theme::space(5))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(COLUMN))
                            .mx_auto()
                            .flex()
                            .flex_col()
                            .child(body),
                    )
                    .scrolls_with(&self.scroll, &t),
            )
    }
}

/// `text` of `doc`, to read, with its pictures on their way.
pub(super) fn read_with(
    pictures: &mut DocPictures,
    doc: DocId,
    text: &str,
    cx: &mut Context<DocPictures>,
) -> Reader {
    let reader = Reader::new(text);
    pictures.show(doc, reader.pictures(), cx);
    reader
}

#[cfg(test)]
mod tests {
    use gpui::{Render, TestAppContext};

    use super::*;
    use crate::a11y_tree;

    /// A page of so many characters.
    struct Page(usize);

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().children(room_left(self.0, &Theme::load(false)))
        }
    }

    #[gpui::test]
    fn a_page_too_long_is_said_once_and_not_at_each_key(cx: &mut TestAppContext) {
        let (page, cx) = cx.add_window_view(|_, _| Page(MAX_DOC_CHARS));
        assert!(a11y_tree::tree(cx).said().is_empty(), "it fits");
        let mut said = Vec::new();
        for over in [1, 2, 30] {
            page.update(cx, |page, cx| {
                page.0 = MAX_DOC_CHARS + over;
                cx.notify();
            });
            let tree = a11y_tree::tree(cx);
            tree.labelled(&format!("Too long by {over} characters."));
            let now = tree.said().into_iter();
            said.push(now.map(|(_, w)| w.to_owned()).collect::<Vec<_>>());
        }
        assert_eq!(said[0].len(), 1, "{said:?}");
        assert!(said.iter().all(|now| *now == said[0]), "{said:?}");
    }
}
