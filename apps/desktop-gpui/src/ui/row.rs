//! One entry in a list: a channel, a conversation, a person, a setting. An icon or a
//! picture at the start, the label, and something at the end (a count, a time, icon
//! buttons). Quiet by default, lit under the pointer, filled when chosen. The caller
//! gives it its role, accessible name and `.on_click`.

use gpui::{
    AnyElement, Div, ElementId, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, Stateful, Styled as _, div, prelude::FluentBuilder as _, px,
};

use crate::theme::Theme;
use crate::ui::focus::reachable;

/// What a screen reader says for an entry called `name`. That it's the `open` one is in the
/// words, since Windows tells nobody that a button is selected.
pub fn named(name: impl Into<String>, open: bool) -> String {
    let name = name.into();
    match open {
        true => format!("{name}, open"),
        false => name,
    }
}

/// A row, set up by its methods and made by [`Row::build`].
pub struct Row {
    id: ElementId,
    label: SharedString,
    lead: Option<AnyElement>,
    after_label: Vec<AnyElement>,
    end: Vec<AnyElement>,
    selected: bool,
    chosen_on: Option<Hsla>,
    strong: bool,
    faded: bool,
}

impl Row {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Row {
            id: id.into(),
            label: label.into(),
            lead: None,
            after_label: Vec::new(),
            end: Vec::new(),
            selected: false,
            chosen_on: None,
            strong: false,
            faded: false,
        }
    }

    /// The icon or picture at the start.
    pub fn lead(mut self, lead: impl IntoElement) -> Self {
        self.lead = Some(lead.into_any_element());
        self
    }

    /// A small mark right after the label (a muted bell, a call going).
    pub fn after_label(mut self, mark: impl IntoElement) -> Self {
        self.after_label.push(mark.into_any_element());
        self
    }

    /// Something at the end of the row: a count, a time, an icon button.
    pub fn end(mut self, end: impl IntoElement) -> Self {
        self.end.push(end.into_any_element());
        self
    }

    /// The chosen one (the open channel).
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// What the chosen one is filled with, if not the usual.
    pub fn chosen_on(mut self, fill: Option<Hsla>) -> Self {
        self.chosen_on = fill;
        self
    }

    /// Needs a look (unread): full-strength words.
    pub fn strong(mut self, strong: bool) -> Self {
        self.strong = strong;
        self
    }

    /// Stepped back (muted, offline): drawn fainter unless it's the chosen one.
    pub fn faded(mut self, faded: bool) -> Self {
        self.faded = faded;
        self
    }

    pub fn build(self, t: &Theme) -> Stateful<Div> {
        let c = t.colors;
        let lit = self.selected || self.strong;
        div()
            .id(self.id)
            .map(reachable)
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .px(Theme::space(2))
            .py(px(5.0))
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(gpui::transparent_black())
            .text_size(px(t.size.body))
            .text_color(if lit { c.text } else { c.soft })
            .when(lit, |d| d.font_weight(FontWeight::MEDIUM))
            .when(self.selected, |d| {
                d.bg(self.chosen_on.unwrap_or(c.selected))
            })
            .when(self.faded && !self.selected, |d| d.opacity(0.6))
            .when(!self.selected, |d| d.hover(|s| s.bg(c.hover)))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .cursor_pointer()
            .children(self.lead)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(Theme::space(1))
                    .child(div().min_w_0().truncate().child(self.label))
                    .children(self.after_label),
            )
            .children(self.end)
    }
}
