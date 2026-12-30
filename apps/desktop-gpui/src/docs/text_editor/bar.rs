//! The small bar at what's selected: the formats one press away, each a switch that shows
//! whether it's on. It's over the first row of the selection, or under the last where there's
//! no room, and never on it: with no room in view for either there is none. It takes no keys,
//! so what's selected stays selected and typing goes on.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, Pixels, Point, Role, Size, StatefulInteractiveElement as _, Styled as _,
    Window, deferred, div, point, px, size,
};

use super::super::marks::{self, Markup};
use super::TextEditor;
use super::text::Part;
use crate::theme::Theme;
use crate::ui::icon_button::IconButton;
use crate::ui::look::Look;

/// What's on words, and what's on whole lines. In a narrow page only the first are there.
const ON_WORDS: [Markup; 5] = [
    Markup::Bold,
    Markup::Italic,
    Markup::Strike,
    Markup::Code,
    Markup::Link,
];
const ON_LINES: [Markup; 5] = [
    Markup::Heading(1),
    Markup::Heading(2),
    Markup::Bullets,
    Markup::Tasks,
    Markup::Quote,
];

const APART: f32 = 2.0;
const AROUND: f32 = 3.0;
/// Between the bar and the row it's at.
const FROM_ROW: f32 = 6.0;

/// How large the bar is with `groups` of buttons.
fn bar_size(groups: &[&[Markup]], t: &Theme) -> Size<Pixels> {
    let buttons = groups.iter().map(|group| group.len()).sum::<usize>() as f32;
    let lines = groups.len() as f32 - 1.0;
    let pieces = buttons + lines;
    // Its own edge, on both sides.
    let around = 2.0 * (AROUND + 1.0);
    size(
        px(buttons * t.layout.icon_button + lines + (pieces - 1.0) * APART + around),
        px(t.layout.icon_button + around),
    )
}

impl TextEditor {
    /// Whether there's something selected that the bar is for, and nothing else is going on.
    fn wants_bar(&self, window: &Window) -> bool {
        let selected = self.selection.range();
        let part = |ix: usize| self.text.paragraphs().get(ix).map(|p| p.part);
        !self.selection.is_empty()
            && !self.is_dragging()
            && !self.is_composing()
            && !self.list_open
            && self.focus_handle.is_focused(window)
            && part(selected.start.paragraph) == Some(Part::Words)
            && !self.text.slice(selected).trim().is_empty()
    }

    /// Where a bar of `size` goes, from the top left of the text.
    fn beside_selection(
        &mut self,
        size: Size<Pixels>,
        window: &mut Window,
    ) -> Option<Point<Pixels>> {
        let range = self.selection.range();
        let first = self.shape_now(range.start.paragraph, window)?;
        let start = first.caret(range.start.byte, false);
        let last = self.shape_now(range.end.paragraph, window)?;
        let end = last.caret(range.end.byte, true);
        let over = self.top(range.start.paragraph) + start.y - size.height - px(FROM_ROW);
        let under = self.top(range.end.paragraph) + end.y + last.row + px(FROM_ROW);
        let seen = self.seen.as_ref()?;
        let fits = |y: Pixels| {
            let y = seen.bounds.top() + y;
            seen.view.top() <= y && y + size.height <= seen.view.bottom()
        };
        let y = [over, under].into_iter().find(|y| fits(*y))?;
        Some(point(start.x.min(self.width - size.width).max(px(0.)), y))
    }

    pub(super) fn render_bar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.wants_bar(window) {
            return None;
        }
        let t = self.theme;
        let all: [&[Markup]; 2] = [&ON_WORDS, &ON_LINES];
        let groups = match bar_size(&all, &t).width <= self.width {
            true => &all[..],
            false => &all[..1],
        };
        let at = self.beside_selection(bar_size(groups, &t), window)?;
        let (text, selected) = (self.text(), self.selection());
        let button = |what: Markup| {
            let (glyph, label) = what.look();
            let is_on = marks::is_on(&text, selected.clone(), what);
            let button = IconButton::new(label, glyph, label).look(Look::open(is_on));
            let button = match what.keys() {
                Some(keys) => button.shortcut(keys),
                None => button,
            };
            // Pressed, it leaves the keys and what's selected where they are.
            button
                .build(&t)
                .debug_selector(move || format!("doc-bar: {label}"))
                .tab_stop(false)
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(cx.listener(move |this, _, _, cx| this.mark(what, cx)))
                .into_any_element()
        };
        let mut pieces: Vec<AnyElement> = Vec::new();
        for (ix, group) in groups.iter().enumerate() {
            if ix > 0 {
                let line = div().flex_none().w(px(1.0)).h(px(16.0)).bg(t.colors.line);
                pieces.push(line.into_any_element());
            }
            pieces.extend(group.iter().map(|what| button(*what)));
        }
        let bar = div()
            .id("doc-bar")
            .debug_selector(|| "doc-bar".to_owned())
            .role(Role::Toolbar)
            .aria_label("Format")
            .occlude()
            .cursor_default()
            .flex()
            .items_center()
            .gap(px(APART))
            .p(px(AROUND))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(t.colors.line)
            .bg(t.colors.panel)
            .shadow_lg()
            .children(pieces);
        let shown = div().absolute().left(at.x).top(at.y);
        Some(shown.child(deferred(bar)).into_any_element())
    }
}
