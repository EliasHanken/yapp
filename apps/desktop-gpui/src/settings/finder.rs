//! The field over the settings menu, and what it finds, in the menu's place while
//! something is typed.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement as _,
    KeyBinding, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
};

use super::find::{self, Found};
use super::{SettingsEvent, SettingsPanel, SettingsTab, helper_text};
use crate::icons::{Icon, icon};
use crate::search::{SelectNext, SelectPrev};
use crate::shell::input_colors;
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;

const KEY_CONTEXT: &str = "SettingsFinder";

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", SelectPrev, Some(KEY_CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(KEY_CONTEXT)),
    ]);
}

/// The field, and the one of its results that Enter opens.
pub(super) struct Finder {
    pub input: Entity<TextInput>,
    selected: usize,
}

impl Finder {
    pub(super) fn new(
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<SettingsPanel>,
    ) -> (Self, Vec<Subscription>) {
        let input = cx.new(|cx| {
            let mut input = TextInput::new("Find a setting", input_colors(theme), cx);
            input.set_label("Find a setting", cx);
            input
        });
        let subs = vec![
            cx.subscribe(&input, |this, _, _: &Changed, cx| {
                this.finder.selected = 0;
                cx.notify();
            }),
            cx.subscribe_in(&input, window, |this, _, _: &Submit, window, cx| {
                if let Some(&found) = this.found(cx).get(this.finder.selected) {
                    this.open_found(found, window, cx);
                }
            }),
            // Escape drops what's typed first, then closes Settings.
            cx.subscribe(&input, |_, input, _: &Cancel, cx| {
                if input.read(cx).text().is_empty() {
                    cx.emit(SettingsEvent::Dismiss);
                } else {
                    input.update(cx, |i, cx| i.set_text("", cx));
                }
            }),
        ];
        (Finder { input, selected: 0 }, subs)
    }
}

impl SettingsPanel {
    /// The pages in the menu now.
    pub(super) fn pages(&self, cx: &App) -> Vec<SettingsTab> {
        let groups = self.menu(cx).into_iter();
        groups.flat_map(|group| group.tabs).collect()
    }

    pub(super) fn found(&self, cx: &App) -> Vec<Found> {
        let typed = self.finder.input.read(cx).text();
        find::matching(typed, &self.pages(cx), |tab, name| {
            find::offered(&self.client, tab, name, cx)
        })
    }

    /// Move the choice among what's found by one, round at the ends.
    fn step_found(&mut self, down: bool, cx: &mut Context<Self>) {
        let count = self.found(cx).len();
        if count > 0 {
            let step = if down { 1 } else { count - 1 };
            self.finder.selected = (self.finder.selected + step) % count;
            cx.notify();
        }
    }

    /// Open one of the results: the menu comes back, and the keys go on from the dialog.
    fn open_found(&mut self, found: Found, window: &mut Window, cx: &mut Context<Self>) {
        self.finder.input.update(cx, |i, cx| i.set_text("", cx));
        window.focus(&self.focus, cx);
        self.show_found(found, cx);
    }

    /// Open `found`'s page with it in view, marked for a moment.
    pub(crate) fn show_found(&mut self, found: Found, cx: &mut Context<Self>) {
        self.select_tab(found.tab, cx);
        // It's on the page itself, not on one left open inside it.
        self.go_back(cx);
        if found.name == find::SENSITIVITY {
            self.voice.show_advanced();
        }
        let colour = self.theme.colors.accent;
        find::seek(found.name, self.page_scroll.clone(), colour, cx);
        cx.notify();
    }

    pub(super) fn render_finder(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        div()
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step_found(true, cx)))
            .on_action(cx.listener(|this, _: &SelectPrev, _, cx| this.step_found(false, cx)))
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
            .child(div().flex_1().min_w_0().child(self.finder.input.clone()))
            .into_any_element()
    }

    /// What was found, in place of the menu; `None` while nothing is typed.
    pub(super) fn render_found(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        if self.finder.input.read(cx).text().trim().is_empty() {
            return None;
        }
        let found = self.found(cx);
        if found.is_empty() {
            let none = "No setting by that name.";
            return Some(
                helper_text(none, &t)
                    .id("settings-found-none")
                    .role(Role::Status)
                    .aria_label(none)
                    .px(Theme::space(2))
                    .into_any_element(),
            );
        }
        let rows = found.into_iter().enumerate().map(|(i, found)| {
            let label: SharedString = match found.page() {
                Some(page) => format!("{}, in {page}", found.name).into(),
                None => found.name.into(),
            };
            let selected = i == self.finder.selected;
            div()
                .id(("settings-found", i))
                .role(Role::ListBoxOption)
                .aria_label(label)
                .aria_selected(selected)
                .debug_selector(move || format!("settings-found-{i}"))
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
                .on_click(
                    cx.listener(move |this, _, window, cx| this.open_found(found, window, cx)),
                )
        });
        Some(
            div()
                .id("settings-found")
                .role(Role::ListBox)
                .aria_label("Settings found")
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(rows)
                .into_any_element(),
        )
    }
}
