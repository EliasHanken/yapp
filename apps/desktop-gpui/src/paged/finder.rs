//! The field over the list of pages, and what it finds, in the list's place while
//! something is typed.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
};

use super::Paged;
use super::find::{self, Found};
use crate::icons::{Icon, icon};
use crate::search::{SelectNext, SelectPrev};
use crate::settings::helper_text;
use crate::shell::input_colors;
use crate::text_input::{Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::shortcut;

pub(crate) const KEY_CONTEXT: &str = "Finder";

/// The field, and the one of its results that Enter opens.
pub(crate) struct Finder {
    pub input: Entity<TextInput>,
    selected: usize,
    /// How far its results are scrolled.
    scroll: ScrollHandle,
    _subs: [Subscription; 2],
}

impl Finder {
    pub(super) fn new<V: Paged>(
        label: &'static str,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Self {
        let input = cx.new(|cx| {
            let mut input = TextInput::new(label, input_colors(theme), cx);
            input.set_label(label, cx);
            input
        });
        let subs = [
            cx.subscribe(&input, |this: &mut V, _, _: &Changed, cx| {
                let finder = &mut this.frame_mut().finder;
                finder.selected = 0;
                finder.scroll.scroll_to_item(0);
                cx.notify();
            }),
            cx.subscribe_in(&input, window, |this: &mut V, _, _: &Submit, window, cx| {
                let selected = this.frame().finder.selected;
                if let Some(&chosen) = matches(this, cx).get(selected) {
                    open(this, chosen, window, cx);
                }
            }),
        ];
        Finder {
            input,
            selected: 0,
            scroll: ScrollHandle::default(),
            _subs: subs,
        }
    }

    pub(crate) fn set_theme(&self, theme: &Theme, cx: &mut App) {
        let colors = input_colors(theme);
        self.input.update(cx, |i, cx| i.set_colors(colors, cx));
    }
}

/// What's typed finds these.
pub(crate) fn matches<V: Paged>(view: &V, cx: &App) -> Vec<Found<V::Tab>> {
    let typed = view.frame().finder.input.read(cx).text();
    find::matching(typed, &view.pages(cx), |tab, name| {
        view.is_there(tab, name, cx)
    })
}

/// Move the choice among what's found by one, round at the ends.
fn step<V: Paged>(view: &mut V, down: bool, cx: &mut Context<V>) {
    let count = matches(view, cx).len();
    if count > 0 {
        let by = if down { 1 } else { count - 1 };
        let finder = &mut view.frame_mut().finder;
        finder.selected = (finder.selected + by) % count;
        finder.scroll.scroll_to_item(finder.selected);
        cx.notify();
    }
}

/// Open one of the results: the list comes back, and the keys go on from the page.
fn open<V: Paged>(view: &mut V, found: Found<V::Tab>, window: &mut Window, cx: &mut Context<V>) {
    let frame = view.frame();
    frame.finder.input.update(cx, |i, cx| i.set_text("", cx));
    window.focus(&frame.page, cx);
    view.show_found(found, cx);
}

/// `keys_shown`: with the keys that lead to it, where the list has room for them.
pub(super) fn field<V: Paged>(view: &V, keys_shown: bool, cx: &mut Context<V>) -> AnyElement {
    let t = view.theme();
    let empty = view.frame().finder.input.read(cx).text().is_empty();
    let keys = (keys_shown && empty).then(|| {
        div()
            .flex_none()
            .text_size(px(t.size.caption))
            .text_color(t.colors.muted)
            .child(shortcut::label(crate::keys::FIND_SETTING.shown()))
    });
    div()
        .key_context(KEY_CONTEXT)
        .on_action(cx.listener(|this, _: &SelectNext, _, cx| step(this, true, cx)))
        .on_action(cx.listener(|this, _: &SelectPrev, _, cx| step(this, false, cx)))
        .mb(Theme::space(2))
        .px(Theme::space(2))
        .py(px(4.0))
        .rounded(px(t.radius.md))
        .border_1()
        .border_color(t.colors.line)
        .bg(t.colors.panel)
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(icon(Icon::Search, 14.0, t.colors.muted).flex_none())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(view.frame().finder.input.clone()),
        )
        .children(keys)
        .into_any_element()
}

/// What was found, in place of the list; `None` while nothing is typed.
pub(super) fn found<V: Paged>(view: &V, cx: &mut Context<V>) -> Option<AnyElement> {
    let t = view.theme();
    let finder = &view.frame().finder;
    if finder.input.read(cx).text().trim().is_empty() {
        return None;
    }
    let id = |what: &str| SharedString::from(format!("{}-found{what}", V::NAME));
    let found = matches(view, cx);
    if found.is_empty() {
        return Some(
            helper_text(V::NONE_FOUND, &t)
                .id(id("-none"))
                .role(Role::Status)
                .aria_label(V::NONE_FOUND)
                .px(Theme::space(2))
                .into_any_element(),
        );
    }
    let rows = found.into_iter().enumerate().map(|(i, found)| {
        let label: SharedString = match found.page() {
            Some(page) => format!("{}, in {page}", found.name).into(),
            None => found.name.into(),
        };
        let selected = i == finder.selected;
        div()
            .id((id(""), i))
            .role(Role::ListBoxOption)
            .aria_label(label)
            .aria_selected(selected)
            .debug_selector(move || format!("{}-found-{i}", V::NAME))
            .px(Theme::space(2))
            .py(px(5.0))
            .rounded(px(t.radius.sm))
            .cursor_pointer()
            .hover(|s| s.bg(t.colors.hover))
            .when(selected, |d| d.bg(t.colors.selected))
            .flex()
            .flex_col()
            // Whole names, as some are told apart by their ends.
            .child(found.name)
            .children(found.page().map(|page| {
                div()
                    .text_size(px(t.size.caption))
                    .text_color(t.colors.muted)
                    .child(page)
            }))
            .on_click(cx.listener(move |this, _, window, cx| open(this, found, window, cx)))
    });
    Some(
        div()
            .id(id(""))
            .role(Role::ListBox)
            .aria_label("Found")
            .flex_1()
            .min_h_0()
            // The scrollbar is beside them.
            .mr(-Theme::space(3))
            .pr(Theme::space(3))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .children(rows)
            .scrolls_with(&finder.scroll, &t)
            .into_any_element(),
    )
}
