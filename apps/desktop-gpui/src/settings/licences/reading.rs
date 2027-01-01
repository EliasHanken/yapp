//! One thing in the list: what it is, where its source is, how to build YAPP with a changed one
//! where its licence asks for that, and its licence's whole text.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, InteractiveElement as _, IntoElement as _, ParentElement as _, Role, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_licences::{Step, Thing};

use crate::form;
use crate::paged;
use crate::rich_text::MONO;
use crate::terminal_grid::Cells;
use crate::theme::Theme;
use crate::ui::list::Heights;
use crate::ui::note::note;
use crate::ui::section_label::section_label;

/// The size of a text's letters, all of one width: some texts are drawn with them.
const LETTERS: f32 = 11.5;
const LINE: f32 = 17.0;
/// Around the line between two texts.
const BETWEEN: f32 = 41.0;
/// A part of a text that's drawn or not has no more lines than this.
const PART: usize = 40;
const TAB: &str = "        ";

pub(super) struct Reading {
    thing: Thing,
    licence: SharedString,
    laid: Option<Laid>,
    /// How far down the page the texts begin.
    down: Rc<Cell<f32>>,
}

/// The texts in lines of `letters` at most.
struct Laid {
    letters: usize,
    parts: Vec<Part>,
    heights: Heights,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    /// Lines that belong together, with an empty one after them.
    Lines(Vec<SharedString>),
    /// Another text begins.
    Next,
}

impl Part {
    fn height(&self) -> f32 {
        match self {
            Part::Lines(lines) => LINE * (lines.len() + 1) as f32,
            Part::Next => BETWEEN,
        }
    }
}

impl Laid {
    fn new(texts: &[Arc<str>], letters: usize) -> Laid {
        let mut parts = Vec::new();
        for (ix, text) in texts.iter().enumerate() {
            if ix > 0 {
                parts.push(Part::Next);
            }
            let lines: Vec<&str> = text.lines().collect();
            for together in lines.split(|line| line.trim().is_empty()) {
                let lines: Vec<SharedString> = together
                    .iter()
                    .flat_map(|line| fitted(line, letters))
                    .collect();
                parts.extend(lines.chunks(PART).map(|lines| Part::Lines(lines.to_vec())));
            }
        }
        Laid {
            letters,
            heights: Heights::new(parts.iter().map(Part::height)),
            parts,
        }
    }
}

/// `line` in as many as it takes for each to have `letters` at most: between words if it can be.
fn fitted(line: &str, letters: usize) -> Vec<SharedString> {
    let line = line.replace('\t', TAB);
    let mut rest = line.trim_end();
    let mut lines = Vec::new();
    while let Some((over, _)) = rest.char_indices().nth(letters.max(1)) {
        let words = rest[..over].trim_end_matches(|c: char| c != ' ').trim_end();
        let end = match (rest[over..].starts_with(' '), words.trim().is_empty()) {
            (true, _) | (_, true) => over,
            _ => words.len(),
        };
        lines.push(SharedString::from(rest[..end].to_owned()));
        rest = rest[end..].trim_start();
    }
    lines.push(SharedString::from(rest.to_owned()));
    lines
}

impl Reading {
    pub(super) fn new(thing: &Thing, licence: SharedString) -> Reading {
        Reading {
            thing: thing.clone(),
            licence,
            laid: None,
            down: Rc::default(),
        }
    }

    pub(super) fn name(&self) -> SharedString {
        self.thing.name.clone().into()
    }

    pub(super) fn render(
        &mut self,
        scroll: &ScrollHandle,
        t: &Theme,
        window: &Window,
    ) -> AnyElement {
        let texts = self.render_texts(scroll, t, window);
        let (down, scroll) = (self.down.clone(), scroll.clone());
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .child(self.render_about(t))
            .children(self.render_steps(t))
            .child(
                div()
                    .on_children_prepainted(move |at, _, _| {
                        if let Some(texts) = at.first() {
                            let down_by = scroll.offset().y + scroll.bounds().top();
                            down.set(f32::from(texts.top() - down_by));
                        }
                    })
                    .pt(Theme::space(4))
                    .border_t_1()
                    .border_color(t.colors.line)
                    .child(texts),
            )
            .into_any_element()
    }

    fn render_about(&self, t: &Theme) -> AnyElement {
        let thing = &self.thing;
        let said = |name: &'static str, says: &SharedString| {
            (!says.is_empty()).then(|| {
                let says = says.clone();
                let whole = SharedString::from(format!("{name}: {says}"));
                row(name, t).child(
                    div()
                        .id(name)
                        .role(Role::Note)
                        .aria_label(whole)
                        .flex_1()
                        .min_w_0()
                        .child(says),
                )
            })
        };
        let source = (!thing.source.is_empty()).then(|| {
            let source = div().flex_1().min_w_0().flex();
            row("Source", t).child(source.child(address("source", &thing.source, "Source", t)))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .text_size(px(t.size.small))
            .children(said("Version", &thing.version.clone().into()))
            .children(said("By", &thing.by.clone().into()))
            .children(said("Licence", &self.licence))
            .children(source)
            .children((!thing.note.is_empty()).then(|| {
                let note = note(thing.note.clone(), t);
                div().pt(Theme::space(1)).child(note)
            }))
            .into_any_element()
    }

    /// How to build YAPP with a changed one, one thing to do after the other.
    fn render_steps(&self, t: &Theme) -> Option<AnyElement> {
        let steps = &self.thing.steps;
        let step = |(ix, step): (usize, &Step)| {
            let number = ix + 1;
            let whole = SharedString::from(format!("{number}. {}", step.words));
            let link = (!step.address.is_empty()).then(|| {
                div()
                    .flex()
                    .child(address(("step-link", ix), &step.address, "", t))
            });
            div()
                .flex()
                .gap(Theme::space(2))
                .child(
                    div()
                        .flex_none()
                        .w(px(16.0))
                        .text_color(t.colors.muted)
                        .child(format!("{number}.")),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .id(("step", ix))
                                .role(Role::ListItem)
                                .aria_label(whole)
                                .child(SharedString::from(step.words.clone())),
                        )
                        .children(link),
                )
        };
        let label = "Build YAPP with a changed one";
        (!steps.is_empty()).then(|| {
            div()
                .id("steps")
                .role(Role::List)
                .aria_label(label)
                .flex()
                .flex_col()
                .gap(px(6.0))
                .text_size(px(t.size.small))
                .child(section_label(label, t))
                .children(steps.iter().enumerate().map(step))
                .into_any_element()
        })
    }

    /// The parts of the texts in sight, and empty space for the others.
    fn render_texts(&mut self, scroll: &ScrollHandle, t: &Theme, window: &Window) -> AnyElement {
        let room = window.viewport_size();
        let wide = paged::column(room) / Cells::of(LETTERS, window).width;
        let letters = (wide as usize).max(20);
        if self
            .laid
            .as_ref()
            .is_none_or(|laid| laid.letters != letters)
        {
            self.laid = Some(Laid::new(&self.thing.texts, letters));
        }
        let Some(laid) = &self.laid else {
            return div().into_any_element();
        };
        let down = -f32::from(scroll.offset().y) - self.down.get();
        // The page is never higher than the window.
        let seen = laid.heights.in_sight(down, f32::from(room.height));
        let space = |parts: Range<usize>| div().flex_none().h(px(laid.heights.of(parts)));
        let parts = seen.clone().map(|ix| {
            let part = &laid.parts[ix];
            let place = div().id(("text", ix)).flex_none().h(px(part.height()));
            match part {
                Part::Lines(lines) => {
                    let whole = lines.iter().map(|line| line.trim());
                    let whole = whole.collect::<Vec<_>>().join(" ");
                    place
                        .debug_selector(|| "licence-text".to_owned())
                        .role(Role::Paragraph)
                        .aria_label(SharedString::from(whole))
                        .children(lines.iter().map(|line| {
                            let line = line.clone();
                            div().h(px(LINE)).whitespace_nowrap().child(line)
                        }))
                }
                Part::Next => place
                    .flex()
                    .items_start()
                    .pt(px(BETWEEN / 2.0 - LINE / 2.0))
                    .child(div().w_full().h(px(1.0)).bg(t.colors.line)),
            }
        });
        let parts: Vec<_> = parts.collect();
        div()
            .font_family(MONO)
            .text_size(px(LETTERS))
            .line_height(px(LINE))
            .text_color(t.colors.soft)
            .flex()
            .flex_col()
            .child(space(0..seen.start))
            .children(parts)
            .child(space(seen.end..laid.parts.len()))
            .into_any_element()
    }
}

fn row(name: &'static str, t: &Theme) -> gpui::Div {
    div().flex().gap(Theme::space(2)).child(
        div()
            .flex_none()
            .w(px(64.0))
            .text_color(t.colors.muted)
            .child(name),
    )
}

/// An address that opens in the browser. `of` is what it's for, where that isn't said before it.
fn address(
    id: impl Into<gpui::ElementId>,
    address: &str,
    of: &str,
    t: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let shown = address.trim_start_matches("https://").to_owned();
    let goes = address.to_owned();
    form::link(id, shown.clone(), t.colors.accent_text, t)
        .min_w_0()
        .when(!of.is_empty(), |d| d.aria_label(format!("{of}: {shown}")))
        .on_click(move |_, _, cx| cx.open_url(&goes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_cut_between_words() {
        let cut = |line, letters| {
            fitted(line, letters)
                .iter()
                .map(|l| l.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(cut("one two three", 20), ["one two three"]);
        assert_eq!(cut("one two three", 9), ["one two", "three"]);
        assert_eq!(cut("one two three", 7), ["one two", "three"]);
        assert_eq!(cut("  in by two", 6), ["  in", "by two"]);
        assert_eq!(cut("unbreakable", 4), ["unbr", "eaka", "ble"]);
        assert_eq!(cut("äöü äöü", 3), ["äöü", "äöü"]);
        assert_eq!(cut("", 4), [""]);
    }

    #[test]
    fn nothing_of_a_text_is_lost() {
        let text: Arc<str> = Arc::from("First  line\n  second\n\n\nThird, which is longer\n");
        for letters in [5, 8, 80] {
            let laid = Laid::new(&[text.clone(), text.clone()], letters);
            let said = laid.parts.iter().map(|part| match part {
                Part::Lines(lines) => lines.iter().map(|l| format!("{l} ")).collect(),
                Part::Next => "| ".to_owned(),
            });
            let letters = |s: &str| s.split_whitespace().collect::<String>();
            let whole = format!("{text}|{text}");
            assert_eq!(letters(&said.collect::<String>()), letters(&whole));
        }
    }
}
