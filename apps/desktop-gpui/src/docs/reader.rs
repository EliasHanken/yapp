//! A doc as it reads: its blocks ([`markdown`]) drawn in a column of a comfortable width.
//! Its words can be selected, a block at a time, and its links pressed; whoever shows it
//! hears both ([`Heard`]).

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Div, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::format::{Rendered, Segment, Style, rendered};

use super::markdown::{self, Kind, Mark};
use crate::message_body::code_box;
use crate::rich_text::RichColors;
use crate::selectable_text::{SelectEvent, SelectableText};
use crate::shell::input_colors;
use crate::theme::Theme;
use crate::ui::check_box::check_box;

/// How wide the lines get.
pub(crate) const COLUMN: f32 = 680.0;
/// The room for an item's mark, and how much further in each list stands.
const MARK_WIDTH: f32 = 22.0;

/// What the pointer did to a doc.
pub(crate) enum Heard {
    /// Selected in this block.
    Select(usize, SelectEvent),
    /// Pressed a link: its text and its address.
    Link(SharedString, SharedString),
}

pub(crate) type OnHeard = Rc<dyn Fn(Heard, &mut Window, &mut App)>;

struct Shown {
    kind: Kind,
    language: Option<String>,
    text: SharedString,
    segments: Vec<Segment>,
}

struct Selected {
    block: usize,
    /// Where it began, and where it is now.
    from: usize,
    to: usize,
    dragging: bool,
}

impl Selected {
    fn range(&self) -> Range<usize> {
        self.from.min(self.to)..self.from.max(self.to)
    }
}

/// A doc's text, read once, with what's selected of it.
pub(crate) struct Reader {
    blocks: Vec<Shown>,
    selected: Option<Selected>,
}

impl Reader {
    pub(crate) fn new(markdown: &str) -> Reader {
        let blocks = markdown::blocks(markdown).into_iter().map(|b| {
            let Rendered { text, segments, .. } = match b.kind {
                Kind::Code => as_code(b.text),
                _ => rendered(&b.text),
            };
            Shown {
                kind: b.kind,
                language: b.language,
                text: text.into(),
                segments,
            }
        });
        Reader {
            blocks: blocks.collect(),
            selected: None,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// The pointer did `event` in `block`.
    pub(crate) fn select(&mut self, block: usize, event: SelectEvent) {
        let at = |from, to, dragging| {
            Some(Selected {
                block,
                from,
                to,
                dragging,
            })
        };
        match event {
            SelectEvent::Start(from) => self.selected = at(from, from, true),
            SelectEvent::Select(range) => self.selected = at(range.start, range.end, false),
            SelectEvent::Extend(to) => {
                if let Some(s) = self.selected.as_mut().filter(|s| s.block == block) {
                    s.to = to;
                }
            }
            SelectEvent::Finish => {
                if let Some(s) = &mut self.selected {
                    s.dragging = false;
                }
            }
        }
    }

    /// The selected words, if any are.
    pub(crate) fn selection(&self) -> Option<&str> {
        let s = self.selected.as_ref()?;
        let words = self.blocks.get(s.block)?.text.get(s.range())?;
        (!words.is_empty()).then_some(words)
    }

    pub(crate) fn render(&self, t: &Theme, on: &OnHeard) -> Div {
        let blocks = self.blocks.iter().enumerate();
        div()
            .w_full()
            .max_w(px(COLUMN))
            .flex()
            .flex_col()
            // A little more air than a message has: this is read, not skimmed.
            .line_height(gpui::relative(1.6))
            .children(blocks.map(|(ix, block)| self.render_block(ix, block, t, on)))
    }

    /// Whether the item at `ix` comes after one of another list: points after numbers, say.
    fn starts_a_list(&self, ix: usize) -> bool {
        let outer = |b: &&Shown| matches!(b.kind, Kind::Item { depth: 0, .. });
        let alike = |a: Kind, b: Kind| match (a, b) {
            (Kind::Item { mark: a, .. }, Kind::Item { mark: b, .. }) => {
                std::mem::discriminant(&a) == std::mem::discriminant(&b)
            }
            _ => false,
        };
        let is_item = |b: &Shown| matches!(b.kind, Kind::Item { .. });
        let (before, here) = self.blocks.split_at(ix);
        let list = before.iter().rev().take_while(|b| is_item(b));
        let last_outer = list.into_iter().find(outer);
        match (last_outer, here.first().filter(outer)) {
            (Some(last), Some(here)) => !alike(last.kind, here.kind),
            _ => false,
        }
    }

    fn render_block(&self, ix: usize, block: &Shown, t: &Theme, on: &OnHeard) -> AnyElement {
        let c = t.colors;
        let ink = match block.kind {
            Kind::Quote
            | Kind::Item {
                mark: Mark::Tick(true),
                ..
            } => c.soft,
            _ => c.text,
        };
        let (select, link) = (on.clone(), on.clone());
        let here = self.selected.as_ref().filter(|s| s.block == ix);
        let text = SelectableText::new(block.text.clone(), ink, move |event, window, cx| {
            select(Heard::Select(ix, event), window, cx)
        })
        .highlight(here.map(Selected::range), input_colors(t).selection)
        .drag_active(here.is_some_and(|s| s.dragging))
        .formatted(block.segments.clone(), RichColors::of(t, ink))
        .on_link(move |text, address, window, cx| link(Heard::Link(text, address), window, cx));
        let named = |role: Role, name: SharedString| {
            div().id(("doc-block", ix)).role(role).aria_label(name)
        };
        let words = block.text.clone();
        match block.kind {
            Kind::Heading(level) => {
                let (size, over) = match level {
                    1 => (t.size.title + 5.0, 5),
                    2 => (t.size.title + 1.0, 5),
                    _ => (t.size.body + 0.5, 4),
                };
                named(Role::Heading, words)
                    .when(ix > 0, |d| d.mt(Theme::space(over)))
                    .mb(Theme::space(1))
                    .text_size(px(size))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(text)
                    .into_any_element()
            }
            Kind::Item { depth, mark } => {
                let (name, sign) = match mark {
                    Mark::Point => (words, div().child("•").into_any_element()),
                    Mark::Number(n) => (
                        format!("{n}. {words}").into(),
                        div().child(format!("{n}.")).into_any_element(),
                    ),
                    Mark::Tick(ticked) => (
                        match ticked {
                            true => format!("Done: {words}").into(),
                            false => format!("Not done: {words}").into(),
                        },
                        div()
                            .pt(px(3.0))
                            .child(check_box(t, ticked))
                            .into_any_element(),
                    ),
                };
                named(Role::ListItem, name)
                    .when(self.starts_a_list(ix), |d| d.mt(Theme::space(2)))
                    .pl(px(MARK_WIDTH * depth as f32))
                    .py(px(1.0))
                    .flex()
                    .items_start()
                    .child(
                        div()
                            .flex_none()
                            .min_w(px(MARK_WIDTH))
                            .pr(px(4.0))
                            .text_color(c.muted)
                            .child(sign),
                    )
                    .child(div().flex_1().min_w_0().child(text))
                    .into_any_element()
            }
            Kind::Quote => named(Role::Blockquote, words)
                .my(Theme::space(2))
                .pl(Theme::space(3))
                .border_l_2()
                .border_color(c.line)
                .child(text)
                .into_any_element(),
            Kind::Code => {
                let (code, language) = (block.text.to_string(), block.language.clone());
                div()
                    .my(Theme::space(1))
                    .child(code_box(text, code, language, (usize::MAX, ix), t))
                    .into_any_element()
            }
            Kind::Line => div()
                .my(Theme::space(4))
                .h(px(1.0))
                .bg(c.line)
                .into_any_element(),
            Kind::Paragraph => named(Role::Paragraph, words)
                .py(Theme::space(1))
                .child(text)
                .into_any_element(),
        }
    }
}

/// `code`, all of it as it's written.
fn as_code(code: String) -> Rendered {
    let style = Style {
        code: true,
        block: true,
        ..Style::default()
    };
    let segments = match code.len() {
        0 => vec![],
        end => vec![Segment {
            range: 0..end,
            style,
        }],
    };
    Rendered {
        text: code,
        segments,
        blocks: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whats_selected_is_what_shows_without_its_markup() {
        let mut reader = Reader::new("# Join\n\nThe address is `mc.example:25565`");
        assert_eq!(reader.selection(), None);
        reader.select(1, SelectEvent::Start(15));
        assert_eq!(reader.selection(), None, "a click selects nothing");
        reader.select(1, SelectEvent::Extend(30));
        reader.select(0, SelectEvent::Extend(2));
        reader.select(1, SelectEvent::Finish);
        assert_eq!(reader.selection(), Some("mc.example:2556"));
        reader.select(0, SelectEvent::Select(0..4));
        assert_eq!(reader.selection(), Some("Join"));
    }

    #[test]
    fn a_list_of_another_kind_stands_a_little_apart() {
        let reader = Reader::new("1. a\n2. b\n   - in b\n\n- [ ] c\n- [x] d\n\nwords\n\n- e");
        let starts: Vec<usize> = (0..reader.blocks.len())
            .filter(|ix| reader.starts_a_list(*ix))
            .collect();
        assert_eq!(starts, [3], "c, after the numbers");
    }

    #[test]
    fn markup_in_code_is_left_alone() {
        let reader = Reader::new("```\n**not bold**\n```");
        assert_eq!(reader.blocks[0].text, "**not bold**");
    }
}
