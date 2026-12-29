//! "Your copy": what you wrote in a page and couldn't be joined with it, kept beside it to take
//! over by hand. It's said on the page and over the list, until you discard it.

use std::rc::Rc;

use gpui::{
    AnyElement, ClipboardItem, Context, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};
use time::OffsetDateTime;
use yapp_client_core::live_docs::{DocCopy, WhyCopied};
use yapp_domain::DocId;

use super::super::editor::read_with;
use super::super::nameable::Nameable;
use super::super::reader::{COLUMN, Heard, OnHeard, Reader};
use super::{DocsAsk, DocsPage, Part};
use crate::icons::{Icon, icon};
use crate::keys;
use crate::theme::Theme;
use crate::thread_summary::ago;
use crate::ui::button;
use crate::ui::icon_button::{IconButton, danger_icon_button};
use crate::ui::scroll_keys::{self, scrolls};
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::way_back::{self, back_to};

/// However many copies there are, the page or the list keeps its place under them.
const AT_MOST_HIGH: f32 = 180.0;

/// The copy that's being read.
pub(super) struct Seeing {
    pub copy: DocCopy,
    pub reader: Reader,
}

fn why(copy: &DocCopy) -> &'static str {
    match copy.why {
        WhyCopied::TooLate => {
            "You were away too long for what you wrote to be put in this page. Your copy has it."
        }
        WhyCopied::ReadsOnly => {
            "You can only read this page now. What you wrote last isn’t in it. Your copy has it."
        }
        WhyCopied::Gone => {
            "You don’t have this page any more, and what you wrote last isn’t in it. Your copy has it."
        }
        WhyCopied::Unreadable => {
            "What you wrote last couldn’t be read again. Your copy has the words that were found, \
             maybe not where they stood."
        }
        WhyCopied::Refused => {
            "The server didn’t take what you wrote last, perhaps because the page is too long now. \
             Your copy has it."
        }
    }
}

impl DocsPage {
    /// Read which copies there are.
    pub(crate) fn look_for_copies(&mut self, cx: &mut Context<Self>) {
        match self.client.doc_copies() {
            Ok(copies) => self.copies_are(copies, cx),
            Err(e) => log::warn!("reading your copies of docs: {e}"),
        }
    }

    pub(crate) fn copies_are(&mut self, copies: Vec<DocCopy>, cx: &mut Context<Self>) {
        if copies != self.copies {
            self.copies = copies;
            cx.notify();
        }
    }

    /// Whose copies are shown, if any are: those of the open page, or over the list all.
    fn copies_of(&self) -> Option<Option<DocId>> {
        if self.writing.is_some() || self.seeing.is_some() || self.bin.is_some() {
            return None;
        }
        match &self.inside {
            Some(inside) if !matches!(inside.part, Part::Newest) => None,
            Some(inside) => Some(Some(inside.about.id)),
            None => Some(None),
        }
    }

    pub(crate) fn shows_copies_of(&self, doc: DocId) -> bool {
        self.copies_of()
            .is_some_and(|of| of.is_none_or(|page| page == doc))
    }

    pub(super) fn see_copy(&mut self, id: i64, cx: &mut Context<Self>) {
        if let Some(copy) = self.copies.iter().find(|copy| copy.id == id).cloned() {
            self.cover_live(cx);
            // First: over the list it lets go of all pictures.
            self.turned(cx);
            let reader = (self.pictures).update(cx, |pictures, cx| {
                read_with(pictures, copy.doc, &copy.text, cx)
            });
            self.seeing = Some(Seeing { copy, reader });
        }
    }

    fn take_copy(&mut self, id: i64, cx: &mut Context<Self>) {
        if let Some(copy) = self.copies.iter().find(|copy| copy.id == id) {
            cx.write_to_clipboard(ClipboardItem::new_string(copy.text.clone()));
            cx.emit(DocsAsk::Say("Copied as Markdown.".into()));
        }
    }

    /// Drop the copy `id`: whoever calls this asked first.
    pub(crate) fn discard_copy(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.asking.is_some() {
            return;
        }
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.forget_doc_copy(id).await });
        let not = "Your copy isn’t discarded".to_owned();
        self.carry_out(not, job, cx, move |this, (), cx| {
            if this.seeing.take_if(|s| s.copy.id == id).is_some() {
                this.turned(cx);
            }
            this.look_for_copies(cx);
        });
    }

    /// The copies that belong to what's shown: those of the open page, or over the list all.
    pub(super) fn render_copies(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let page = self.copies_of()?;
        let copies = self.copies.iter();
        let copies = copies.filter(|copy| page.is_none_or(|page| page == copy.doc));
        let copies: Vec<AnyElement> = copies
            .map(|copy| self.render_copy(copy, page.is_none(), cx))
            .collect();
        if copies.is_empty() {
            return None;
        }
        let all = div()
            .id("doc-copies")
            .flex_none()
            .max_h(px(AT_MOST_HIGH))
            .flex()
            .flex_col()
            .children(copies)
            .scrolls(&self.theme);
        Some(all.into_any_element())
    }

    fn render_copy(&self, copy: &DocCopy, in_list: bool, cx: &mut Context<Self>) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let id = copy.id;
        let says: SharedString = match in_list {
            true => format!("{}: {}", copy.title, why(copy)).into(),
            false => why(copy).into(),
        };
        let named = |what: &str| SharedString::from(format!("{what} of {}", copy.title));
        div()
            .id(SharedString::from(format!("doc-copy-{id}")))
            .debug_selector(|| "doc-copy".to_owned())
            .role(Role::Status)
            .aria_label(says.clone())
            .flex_none()
            .mx(Theme::space(3))
            .mt(Theme::space(2))
            .px(Theme::space(3))
            .py(Theme::space(2))
            .rounded(px(t.radius.md))
            .bg(c.panel)
            .border_1()
            .border_color(c.line)
            .flex()
            .flex_wrap()
            .items_center()
            .gap(Theme::space(2))
            .child(icon(Icon::File, t.layout.icon, c.muted).flex_none())
            .child(div().flex_1().min_w(px(200.0)).child(says))
            .child(
                button::ghost_button(SharedString::from(format!("doc-copy-see-{id}")), "See", &t)
                    .debug_selector(|| "doc-copy-see".to_owned())
                    .aria_label(named("See your copy"))
                    .on_click(cx.listener(move |this, _, _, cx| this.see_copy(id, cx))),
            )
            .child(
                button::ghost_button(
                    SharedString::from(format!("doc-copy-take-{id}")),
                    "Copy",
                    &t,
                )
                .debug_selector(|| "doc-copy-take".to_owned())
                .aria_label(named("Copy the text of your copy"))
                .on_click(cx.listener(move |this, _, _, cx| this.take_copy(id, cx))),
            )
            .child(
                button::ghost_button(
                    SharedString::from(format!("doc-copy-drop-{id}")),
                    "Discard",
                    &t,
                )
                .debug_selector(|| "doc-copy-drop".to_owned())
                .aria_label(named("Discard your copy"))
                .on_click(cx.listener({
                    let copy = copy.clone();
                    move |_, _, _, cx| cx.emit(DocsAsk::DiscardCopy(Box::new(copy.clone())))
                })),
            )
            .into_any_element()
    }

    /// The copy that's being read, under its header.
    pub(super) fn render_seeing(&self, seeing: &Seeing, cx: &mut Context<Self>) -> [AnyElement; 2] {
        let (t, c) = (self.theme, self.theme.colors);
        let (copy, id) = (seeing.copy.clone(), seeing.copy.id);
        let name = SharedString::from(format!("Your copy of {}", copy.title));
        let to = if self.inside.is_some() { "Doc" } else { "Docs" };
        let header = self
            .header()
            .child(
                back_to("docs-back", to, Some(keys::BACK.here(cx)), &t)
                    .track_focus(&self.back)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.go_back(window, cx);
                    })),
            )
            .child(way_back::inside(&t))
            .child(self.heading(name.clone()))
            .child(
                IconButton::new("doc-copy-text", Icon::Copy, "Copy as Markdown")
                    .build(&t)
                    .debug_selector(|| "doc-copy-text".to_owned())
                    .on_click(cx.listener(move |this, _, _, cx| this.take_copy(id, cx))),
            )
            .child(
                danger_icon_button("doc-copy-discard", Icon::Delete, "Discard your copy", &t)
                    .debug_selector(|| "doc-copy-discard".to_owned())
                    .on_click(cx.listener({
                        let copy = copy.clone();
                        move |_, _, _, cx| cx.emit(DocsAsk::DiscardCopy(Box::new(copy.clone())))
                    })),
            );
        let open = self.inside.as_ref().map(|inside| &inside.about);
        let about = open
            .filter(|about| about.id == copy.doc)
            .or(self.find(copy.doc));
        let people = Nameable::of(&self.client, about.map(|about| about.workspace_id), cx);
        let page = cx.entity().downgrade();
        let on: OnHeard = Rc::new(move |heard, window, cx| {
            let _ = page.update(cx, |this, cx| match heard {
                Heard::Link(text, address) => cx.emit(DocsAsk::OpenLink(text, address)),
                Heard::Name(who, at) => cx.emit(DocsAsk::Person(who, at)),
                Heard::Select(place, event) => {
                    window.focus(&this.reading, cx);
                    if let Some(seeing) = &mut this.seeing {
                        seeing.reader.select(place, event);
                    }
                    cx.notify();
                }
                Heard::Right(pressed) => {
                    window.focus(&this.reading, cx);
                    if let Some(seeing) = &mut this.seeing {
                        seeing.reader.pressed_right(pressed);
                    }
                }
            });
        });
        let now = OffsetDateTime::now_utc()
            .unix_timestamp()
            .saturating_mul(1000);
        let when = ago(copy.at_ms, now, &self.tz);
        let region = div()
            .id("doc-seeing")
            .debug_selector(|| "doc-seeing".to_owned());
        let body = scrolls(region, &self.text_scroll)
            .role(Role::Document)
            .aria_label(name)
            .key_context(scroll_keys::KEY_CONTEXT)
            .track_focus(&self.reading)
            .flex_1()
            .min_h_0()
            .p(Theme::space(6))
            .child(
                div()
                    .w_full()
                    .max_w(px(COLUMN))
                    .mx_auto()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .mb(Theme::space(5))
                            .text_size(px(t.size.small))
                            .text_color(c.muted)
                            .child(format!("The whole page as you had it, {when}.")),
                    )
                    .child(
                        seeing
                            .reader
                            .render(self.pictures.read(cx), &people, &t, &on),
                    ),
            )
            .scrolls_with(&self.text_scroll, &t);
        [header.into_any_element(), body.into_any_element()]
    }
}
