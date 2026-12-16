//! The app's own picker of what to share (M2b slice 3), where there's no system picker:
//! Windows, and Linux without Wayland. It lists your screens and windows by name (the
//! engine reads names only, never pictures), one of them picked; Share starts sharing
//! it. Arrow keys move the pick, Enter shares, Escape closes.
//!
//! [`Choices`] is the list and the pick, in plain Rust; [`SharePickerDialog`] draws it.

use gpui::{
    AnyElement, App, ClickEvent, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled, Task, Toggled, Window, div, prelude::FluentBuilder,
    px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{ShareSource, ShareTarget};

use crate::form;
use crate::icons::{Icon, icon, icon_button};
use crate::theme::Theme;

/// What there is to share, screens first (there are few, and they're shared most), then
/// windows; and which one is picked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Choices {
    sources: Vec<ShareSource>,
    /// Into `sources`; meaningless while it's empty.
    picked: usize,
}

impl Choices {
    /// `listed` as the engine lists it, the first one picked.
    pub(crate) fn new(listed: Vec<ShareSource>) -> Self {
        let (mut sources, windows): (Vec<_>, Vec<_>) =
            listed.into_iter().partition(|s| is_screen(s.target));
        sources.extend(windows);
        Choices { sources, picked: 0 }
    }

    /// The screens, by their place in the list.
    pub(crate) fn screens(&self) -> impl Iterator<Item = (usize, &ShareSource)> {
        self.of_kind(true)
    }

    /// The windows, by their place in the list.
    pub(crate) fn windows(&self) -> impl Iterator<Item = (usize, &ShareSource)> {
        self.of_kind(false)
    }

    fn of_kind(&self, screens: bool) -> impl Iterator<Item = (usize, &ShareSource)> {
        (self.sources.iter().enumerate()).filter(move |(_, s)| is_screen(s.target) == screens)
    }

    pub(crate) fn picked(&self) -> Option<&ShareSource> {
        self.sources.get(self.picked)
    }

    pub(crate) fn is_picked(&self, ix: usize) -> bool {
        ix == self.picked && ix < self.sources.len()
    }

    pub(crate) fn pick(&mut self, ix: usize) {
        if ix < self.sources.len() {
            self.picked = ix;
        }
    }

    /// Move the pick `by` places, stopping at either end.
    pub(crate) fn step(&mut self, by: isize) {
        let last = self.sources.len().saturating_sub(1);
        self.picked = self.picked.saturating_add_signed(by).min(last);
    }
}

pub(crate) enum SharePickerEvent {
    Dismiss,
    /// Share this.
    Picked(ShareSource),
}

impl EventEmitter<SharePickerEvent> for SharePickerDialog {}

/// The list as it's loading, loaded, or why it couldn't be.
enum Listing {
    Loading,
    Listed(Choices),
    Failed(String),
}

pub(crate) struct SharePickerDialog {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    listing: Listing,
    focus: FocusHandle,
    _load: Option<Task<()>>,
}

impl SharePickerDialog {
    pub(crate) fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut dialog = SharePickerDialog {
            theme,
            rt,
            client,
            listing: Listing::Loading,
            focus: cx.focus_handle(),
            _load: None,
        };
        dialog.load(cx);
        dialog
    }

    /// List the windows and screens (again).
    fn load(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.share_sources().await });
        self.listing = Listing::Loading;
        self._load = Some(cx.spawn(async move |this, cx| {
            let listing = match job.await {
                Ok(Ok(sources)) => Listing::Listed(Choices::new(sources)),
                Ok(Err(e)) => Listing::Failed(e.to_string()),
                Err(e) => Listing::Failed(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                this.listing = listing;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn share(&mut self, cx: &mut Context<Self>) {
        if let Listing::Listed(choices) = &self.listing
            && let Some(source) = choices.picked()
        {
            cx.emit(SharePickerEvent::Picked(source.clone()));
        }
    }

    fn key_down(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let Listing::Listed(choices) = &mut self.listing else {
            return;
        };
        match e.keystroke.key.as_str() {
            "up" => choices.step(-1),
            "down" => choices.step(1),
            "enter" => return self.share(cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// A row was clicked: pick it, and share it at once on a double click.
    fn clicked(&mut self, ix: usize, double: bool, cx: &mut Context<Self>) {
        if let Listing::Listed(choices) = &mut self.listing {
            choices.pick(ix);
        }
        if double {
            self.share(cx);
        }
        cx.notify();
    }
}

/// The list's sections, "Screens" then "Windows", each a row to pick; empty sections are
/// left out. A click on a row calls `clicked` with its place and whether it was a double
/// click. Apart from the dialog so it can be drawn on its own in tests.
fn source_sections<V: 'static>(
    choices: &Choices,
    t: &Theme,
    clicked: fn(&mut V, usize, bool, &mut Context<V>),
    cx: &mut Context<V>,
) -> Vec<AnyElement> {
    let c = t.colors;
    let section = |title: &'static str, glyph: Icon, rows: Vec<(usize, &ShareSource)>| {
        if rows.is_empty() {
            return None;
        }
        let rows = rows.into_iter().map(|(ix, source)| {
            let picked = choices.is_picked(ix);
            div()
                .id(("share-source", ix))
                .role(Role::RadioButton)
                .aria_label(SharedString::from(source.title.clone()))
                .aria_toggled(if picked {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .tab_stop(true)
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .px(Theme::space(2))
                .py(px(6.0))
                .rounded(px(t.radius.sm))
                .border_1()
                .border_color(if picked { c.accent } else { c.surface_base })
                .when(picked, |d| d.bg(c.surface_hover))
                .hover(|s| s.bg(c.surface_hover))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .cursor_pointer()
                .on_click(cx.listener(move |view, click: &ClickEvent, _, cx| {
                    clicked(view, ix, click.click_count() >= 2, cx)
                }))
                .child(icon(
                    glyph,
                    15.0,
                    if picked { c.accent } else { c.ink_muted },
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(source.title.clone()),
                )
        });
        Some(
            div()
                .id(title)
                .role(Role::Group)
                .aria_label(title)
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    form::section_heading(title, t)
                        .px(Theme::space(2))
                        .pb(px(2.0)),
                )
                .children(rows)
                .into_any_element(),
        )
    };
    let screens = section("Screens", Icon::Screen, choices.screens().collect());
    let windows = section("Windows", Icon::Window, choices.windows().collect());
    screens.into_iter().chain(windows).collect()
}

impl Focusable for SharePickerDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SharePickerDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let note = |text: String, color| div().py(Theme::space(2)).text_color(color).child(text);
        let (list, can_share) = match &self.listing {
            Listing::Loading => (
                vec![
                    note("Looking for screens and windows…".into(), c.ink_muted).into_any_element(),
                ],
                false,
            ),
            Listing::Failed(why) => (
                vec![
                    note(format!("Couldn't list what to share: {why}"), c.danger)
                        .into_any_element(),
                    form::link("share-picker-retry", "Try again", c.accent, &t)
                        .on_click(cx.listener(|this, _, _, cx| this.load(cx)))
                        .into_any_element(),
                ],
                false,
            ),
            Listing::Listed(choices) if choices.picked().is_none() => (
                vec![
                    note("There's no screen or window to share.".into(), c.ink_muted)
                        .into_any_element(),
                ],
                false,
            ),
            Listing::Listed(choices) => (
                source_sections(
                    choices,
                    &t,
                    |this: &mut Self, ix, double, cx| this.clicked(ix, double, cx),
                    cx,
                ),
                true,
            ),
        };
        div()
            .id("share-picker")
            .track_focus(&self.focus)
            .role(Role::Dialog)
            .aria_label("Share your screen")
            .on_key_down(cx.listener(|this, e, _, cx| this.key_down(e, cx)))
            .w(px(420.0))
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.surface_base)
            .text_color(c.ink)
            .text_size(px(t.size.small))
            .child(form::dialog_header(
                "Share your screen",
                Some("Everyone in the call can watch it. The sound of what you share isn't sent yet.".into()),
                icon_button("share-picker-close", Icon::Close, "Close (Esc)", &t)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SharePickerEvent::Dismiss))),
                &t,
            ))
            .child(
                div()
                    .id("share-sources")
                    .role(Role::RadioGroup)
                    .aria_label("What to share")
                    .max_h(px(320.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(3))
                    .children(list),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(Theme::space(2))
                    .child(
                        form::secondary_button("share-picker-cancel", "Cancel", &t).on_click(
                            cx.listener(|_, _, _, cx| cx.emit(SharePickerEvent::Dismiss)),
                        ),
                    )
                    .child(
                        form::primary_button("share-picker-share", "Share", can_share, &t)
                            .on_click(cx.listener(|this, _, _, cx| this.share(cx))),
                    ),
            )
    }
}

/// Whether `target` is a whole screen.
fn is_screen(target: ShareTarget) -> bool {
    matches!(target, ShareTarget::Screen(_))
}

#[cfg(test)]
mod tests {
    use gpui::Render;

    use super::*;

    fn source(target: ShareTarget, title: &str) -> ShareSource {
        ShareSource {
            target,
            title: title.into(),
        }
    }

    fn listed() -> Vec<ShareSource> {
        vec![
            source(ShareTarget::Window(11), "Notes"),
            source(ShareTarget::Window(12), "Budget"),
            source(ShareTarget::Screen(0), "Screen 1"),
        ]
    }

    #[test]
    fn screens_come_first_and_the_first_one_is_picked() {
        let choices = Choices::new(listed());
        let titles = |it: Vec<(usize, &ShareSource)>| {
            it.into_iter()
                .map(|(i, s)| (i, s.title.clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            titles(choices.screens().collect()),
            [(0, "Screen 1".to_owned())]
        );
        assert_eq!(
            titles(choices.windows().collect()),
            [(1, "Notes".to_owned()), (2, "Budget".to_owned())],
            "windows keep the engine's order"
        );
        assert_eq!(
            choices.picked().map(|s| s.target),
            Some(ShareTarget::Screen(0))
        );
        assert!(choices.is_picked(0));
        assert!(!choices.is_picked(1));
    }

    #[test]
    fn the_arrow_keys_move_the_pick_and_stop_at_the_ends() {
        let mut choices = Choices::new(listed());
        choices.step(-1);
        assert_eq!(choices.picked().map(|s| s.title.as_str()), Some("Screen 1"));
        choices.step(1);
        assert_eq!(choices.picked().map(|s| s.title.as_str()), Some("Notes"));
        choices.step(5);
        assert_eq!(choices.picked().map(|s| s.title.as_str()), Some("Budget"));
        choices.pick(1);
        assert_eq!(choices.picked().map(|s| s.title.as_str()), Some("Notes"));
        choices.pick(9);
        assert_eq!(
            choices.picked().map(|s| s.title.as_str()),
            Some("Notes"),
            "a place past the end picks nothing new"
        );
    }

    struct List {
        choices: Choices,
    }

    impl Render for List {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            let clicked = |this: &mut Self, ix, _, cx: &mut Context<Self>| {
                this.choices.pick(ix);
                cx.notify();
            };
            div()
                .size_full()
                .children(source_sections(&self.choices, &t, clicked, cx))
        }
    }

    #[gpui::test]
    fn every_screen_and_window_is_a_named_choice_and_the_pick_is_checked(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_, cx) = cx.add_window_view(|_, _| List {
            choices: Choices::new(listed()),
        });
        let tree = crate::a11y_tree::tree(cx);
        let groups: Vec<_> = tree
            .with_role("Group")
            .iter()
            .map(|g| g.label.clone())
            .collect();
        assert_eq!(groups, [Some("Screens".into()), Some("Windows".into())]);
        let choices = tree.with_role("RadioButton");
        let mut names: Vec<_> = choices.iter().filter_map(|c| c.label.clone()).collect();
        names.sort();
        assert_eq!(names, ["Budget", "Notes", "Screen 1"]);
        for choice in &choices {
            assert!(choice.accepts("Click"), "{choice:?}");
        }
        assert_eq!(tree.labelled("Screen 1").toggled.as_deref(), Some("True"));
        assert_eq!(tree.labelled("Notes").toggled.as_deref(), Some("False"));
    }

    #[test]
    fn with_nothing_to_share_nothing_is_picked() {
        let mut choices = Choices::new(Vec::new());
        assert_eq!(choices.picked(), None);
        choices.step(1);
        choices.pick(0);
        assert_eq!(choices.picked(), None);
        assert_eq!(choices.screens().count() + choices.windows().count(), 0);
    }
}
