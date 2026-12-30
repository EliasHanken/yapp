//! The app's own picker of what to share (M2b slice 3), where there's no system picker:
//! Windows, and Linux without Wayland. It lists your screens and windows by name (the
//! engine reads names only, never pictures), one of them picked; Share starts sharing
//! it, with its sound if you turn that on. Arrow keys move the pick, Enter shares, Escape
//! closes.
//!
//! [`Choices`] is the list and the pick, in plain Rust; [`SharePickerDialog`] draws it.

use gpui::{
    AnyElement, App, ClickEvent, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled, Task, Window, div, prelude::FluentBuilder, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{ShareSource, ShareTarget};
use yapp_protocol::share::ShareSlot;

use crate::form;
use crate::icons::{Icon, icon};
use crate::share_sound::{SECOND_IS_SILENT, no_sound_here, sound_before};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::grid::{Grid, GridKey, Step, Went};
use crate::ui::icon_button::icon_button;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::section_label::section_label;
use crate::ui::switch::switch_row;

/// What there is to share, screens first (there are few, and they're shared most), then
/// windows; and which one is picked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Choices {
    sources: Vec<ShareSource>,
    /// Into `sources`.
    picked: Option<usize>,
    /// What's shared now, which another is to take the place of.
    now: Option<ShareTarget>,
}

impl Choices {
    /// `listed` as the engine lists it, the first one picked.
    pub(crate) fn new(listed: Vec<ShareSource>) -> Self {
        let (mut sources, windows): (Vec<_>, Vec<_>) =
            listed.into_iter().partition(|s| is_screen(s.target));
        sources.extend(windows);
        Choices {
            picked: (!sources.is_empty()).then_some(0),
            sources,
            now: None,
        }
    }

    /// The same to show one instead of what's shared `now`. Nothing is picked: Enter pressed
    /// too early would show it to everyone who watches.
    pub(crate) fn instead_of(now: ShareTarget, listed: Vec<ShareSource>) -> Self {
        Choices {
            picked: None,
            now: Some(now),
            ..Choices::new(listed)
        }
    }

    /// Whether others see this one now.
    fn is_shared_now(&self, ix: usize) -> bool {
        let source = self.sources.get(ix);
        source.is_some_and(|source| Some(source.target) == self.now)
    }

    /// What's picked, if it can be shared: not again what is.
    pub(crate) fn to_share(&self) -> Option<&ShareSource> {
        self.picked()
            .filter(|source| Some(source.target) != self.now)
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
        self.sources.get(self.picked?)
    }

    pub(crate) fn is_picked(&self, ix: usize) -> bool {
        Some(ix) == self.picked
    }

    pub(crate) fn pick(&mut self, ix: usize) {
        if ix < self.sources.len() {
            self.picked = Some(ix);
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.sources.len()
    }
}

pub(crate) enum SharePickerEvent {
    Dismiss,
    /// Share this, `with_sound` or without.
    Picked {
        source: ShareSource,
        with_sound: bool,
    },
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
    rt: crate::job::Jobs,
    client: ClientHandle,
    /// Which of two it's for.
    slot: ShareSlot,
    /// What that shows now, if it's to show something else.
    instead: Option<ShareTarget>,
    listing: Listing,
    /// Whether the sound of what's shared can go along here.
    can_have_sound: bool,
    /// Its sound goes along: off each time this opens.
    with_sound: bool,
    /// The sources: the one the keys are on is the pick.
    grid: Grid,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _load: Option<Task<()>>,
}

impl SharePickerDialog {
    pub(crate) fn new(
        slot: ShareSlot,
        instead: Option<ShareTarget>,
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let scroll = ScrollHandle::new();
        let can_have_sound = client.share_support().system_audio && !slot.is_second();
        let mut dialog = SharePickerDialog {
            theme,
            slot,
            instead,
            can_have_sound,
            rt,
            client,
            listing: Listing::Loading,
            with_sound: false,
            grid: Grid::new(scroll.clone(), cx),
            scroll,
            focus: cx.focus_handle(),
            _load: None,
        };
        dialog.load(cx);
        dialog
    }

    /// List the windows and screens (again).
    fn load(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let instead = self.instead;
        let job = self.rt.spawn(async move { client.share_sources().await });
        self.listing = Listing::Loading;
        self._load = Some(cx.spawn(async move |this, cx| {
            let listing = match job.await {
                Ok(Ok(sources)) => Listing::Listed(match instead {
                    Some(now) => Choices::instead_of(now, sources),
                    None => Choices::new(sources),
                }),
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
            && let Some(source) = choices.to_share()
        {
            cx.emit(SharePickerEvent::Picked {
                source: source.clone(),
                with_sound: self.with_sound,
            });
        }
    }

    /// Whether its sound goes along, for what's picked; `None` where none can, or with
    /// nothing picked.
    fn render_sound(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Listing::Listed(choices) = &self.listing else {
            return None;
        };
        let target = choices.picked()?.target;
        if !self.can_have_sound {
            return None;
        }
        let (on, t) = (self.with_sound, self.theme);
        let picture = icon(
            if on { Icon::Voice } else { Icon::Silent },
            15.0,
            t.colors.muted,
        );
        let what = Some(sound_before(target, std::env::consts::OS).into());
        let row = switch_row(
            "share-picker-sound",
            picture,
            "Share its sound too",
            what,
            on,
            true,
            &t,
        );
        let row = row.on_click(cx.listener(|this, _, _, cx| {
            this.with_sound = !this.with_sound;
            cx.notify();
        }));
        Some(row.into_any_element())
    }

    /// Keys with nothing pressed first: the arrows go into the list, Enter shares the pick.
    /// On a button Enter is that button's.
    fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let on_the_list = self.focus.is_focused(window) || self.grid.has_keys(window);
        match e.keystroke.key.as_str() {
            "enter" if on_the_list => self.share(cx),
            "up" => self.go(Step::Up, window, cx),
            "down" => self.go(Step::Down, window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// A key on the list.
    fn grid_key(&mut self, key: &GridKey, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            GridKey::Go(step) => self.go(*step, window, cx),
            // It's the pick already. Enter is the dialog's; Space must not start a share.
            GridKey::Pick => cx.propagate(),
        }
    }

    fn go(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        if let Listing::Listed(choices) = &mut self.listing
            && self.grid.enter(window, cx)
        {
            // The first arrow picks where the keys are, if nothing was yet.
            let to = match (choices.picked(), self.grid.lit()) {
                (None, Some(lit)) => Went::To(lit),
                _ => self.grid.step(step),
            };
            if let Went::To(ix) = to {
                choices.pick(ix);
            }
        }
        cx.notify();
    }

    /// A row was clicked: pick it, and share it at once on a double click.
    fn clicked(&mut self, ix: usize, double: bool, cx: &mut Context<Self>) {
        if let Listing::Listed(choices) = &mut self.listing {
            choices.pick(ix);
            self.grid.light(ix);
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
    grid: &Grid,
    window: &Window,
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
            let shared_now = choices.is_shared_now(ix);
            let name = match shared_now {
                true => format!("{}, shared now", source.title),
                false => source.title.clone(),
            };
            let row = div()
                .id(("share-source", ix))
                .role(Role::RadioButton)
                .aria_label(SharedString::from(name))
                .aria_toggled(picked.into())
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .px(Theme::space(2))
                .py(px(6.0))
                .rounded(px(t.radius.sm))
                .border_1()
                .border_color(if picked { c.accent } else { c.bg })
                .when(picked, |d| d.bg(c.selected))
                .hover(|s| s.bg(c.hover))
                .cursor_pointer()
                .on_click(cx.listener(move |view, click: &ClickEvent, _, cx| {
                    clicked(view, ix, click.click_count() >= 2, cx)
                }))
                .child(icon(glyph, 15.0, if picked { c.accent } else { c.muted }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(source.title.clone()),
                )
                .when(shared_now, |d| {
                    let words = div().flex_none().text_color(c.muted);
                    d.child(words.text_size(px(t.size.caption)).child("Shared now"))
                });
            grid.cell(ix, row, window, t)
        });
        Some(
            div()
                .id(title)
                .role(Role::Group)
                .aria_label(title)
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(section_label(title, t).px(Theme::space(2)).pb(px(2.0)))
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        self.grid.holds(match &self.listing {
            Listing::Listed(choices) => choices.len(),
            Listing::Loading | Listing::Failed(_) => 0,
        });
        let note = |text: String, color| div().py(Theme::space(2)).text_color(color).child(text);
        let (list, can_share) = match &self.listing {
            Listing::Loading => (
                vec![note("Looking for screens and windows…".into(), c.muted).into_any_element()],
                false,
            ),
            Listing::Failed(why) => (
                vec![
                    note(format!("Couldn't list what to share: {why}"), c.danger)
                        .into_any_element(),
                    form::link("share-picker-retry", "Try again", c.accent_text, &t)
                        .on_click(cx.listener(|this, _, _, cx| this.load(cx)))
                        .into_any_element(),
                ],
                false,
            ),
            Listing::Listed(choices) if choices.len() == 0 => (
                vec![
                    note("There's no screen or window to share.".into(), c.muted)
                        .into_any_element(),
                ],
                false,
            ),
            Listing::Listed(choices) => (
                source_sections(
                    choices,
                    &self.grid,
                    window,
                    &t,
                    |this: &mut Self, ix, double, cx| this.clicked(ix, double, cx),
                    cx,
                ),
                choices.to_share().is_some(),
            ),
        };
        let silent = match (self.slot, self.can_have_sound) {
            (ShareSlot::Second, _) => format!(" {SECOND_IS_SILENT}"),
            (ShareSlot::First, false) => format!(" {}", no_sound_here(std::env::consts::OS)),
            (ShareSlot::First, true) => String::new(),
        };
        let about = match self.instead {
            Some(_) => "Others see what you share now until you switch.",
            None => "Everyone in the call can watch it.",
        };
        let about = format!("{about}{silent}");
        let title = match (self.instead, self.slot) {
            (Some(_), _) => "Switch what you share",
            (None, ShareSlot::First) => "Share your screen",
            (None, ShareSlot::Second) => "Share another screen or window",
        };
        let shares = match self.instead {
            Some(_) => "Switch",
            None => "Share",
        };
        form::trap_focus(div().id("share-picker"), &self.focus)
            .role(Role::Dialog)
            .aria_label(title)
            .on_key_down(cx.listener(Self::key_down))
            .w(px(420.0))
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(t.size.small))
            .child(form::dialog_header(
                title,
                Some(about.into()),
                icon_button("share-picker-close", Icon::Close, "Close (Esc)", &t)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SharePickerEvent::Dismiss))),
                &t,
            ))
            .child(
                self.grid
                    .frame(
                        div().id("share-sources").aria_label("What to share"),
                        window,
                        cx.listener(Self::grid_key),
                    )
                    .role(Role::RadioGroup)
                    .max_h(px(320.0))
                    .flex()
                    .flex_col()
                    .gap(Theme::space(3))
                    .children(list)
                    .scrolls_with(&self.scroll, &t),
            )
            .children(self.render_sound(cx))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(Theme::space(2))
                    .child(
                        button::secondary_button("share-picker-cancel", "Cancel", &t).on_click(
                            cx.listener(|_, _, _, cx| cx.emit(SharePickerEvent::Dismiss)),
                        ),
                    )
                    .child(
                        button::primary_button("share-picker-share", shares, can_share, &t)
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
    use std::cell::RefCell;
    use std::rc::Rc;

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
    fn a_pick_is_one_of_them() {
        let mut choices = Choices::new(listed());
        choices.pick(1);
        assert_eq!(choices.picked().map(|s| s.title.as_str()), Some("Notes"));
        choices.pick(9);
        assert_eq!(
            choices.picked().map(|s| s.title.as_str()),
            Some("Notes"),
            "a place past the end picks nothing new"
        );
    }

    /// The dialog with [`listed`] in it, and what it says.
    fn dialog(
        cx: &mut gpui::TestAppContext,
    ) -> (
        gpui::Entity<SharePickerDialog>,
        Rc<RefCell<Vec<String>>>,
        &mut gpui::VisualTestContext,
    ) {
        cx.update(crate::keys::bind_keys);
        let (rt, client, _dir) = form::testing::offline_client();
        let handle = crate::job::Jobs::on(rt.handle());
        let (dialog, cx) = cx.add_window_view(|_, cx| {
            let mut dialog = SharePickerDialog::new(
                ShareSlot::First,
                None,
                handle,
                client,
                Theme::load(true),
                cx,
            );
            dialog._load = None;
            dialog.listing = Listing::Listed(Choices::new(listed()));
            dialog
        });
        let said = Rc::<RefCell<Vec<String>>>::default();
        let hears = said.clone();
        cx.update(|window, cx| {
            window.focus(&dialog.focus_handle(cx), cx);
            let heard = move |_, e: &SharePickerEvent, _: &mut App| {
                hears.borrow_mut().push(match e {
                    SharePickerEvent::Dismiss => "closed".into(),
                    SharePickerEvent::Picked { source, with_sound } => match with_sound {
                        true => format!("{} with sound", source.title),
                        false => source.title.clone(),
                    },
                })
            };
            cx.subscribe(&dialog, heard).detach();
        });
        cx.run_until_parked();
        (dialog, said, cx)
    }

    #[gpui::test]
    fn the_arrows_move_the_pick_and_enter_shares_it(cx: &mut gpui::TestAppContext) {
        let (dialog, said, cx) = dialog(cx);
        let picked = |cx: &mut gpui::VisualTestContext| {
            dialog.read_with(cx, |d, _| match &d.listing {
                Listing::Listed(choices) => choices.picked().map(|s| s.title.clone()),
                _ => None,
            })
        };
        for (key, title) in [
            ("up", "Screen 1"),
            ("down", "Notes"),
            ("down", "Budget"),
            ("down", "Budget"),
            ("space", "Budget"),
        ] {
            cx.simulate_keystrokes(key);
            assert_eq!(picked(cx).as_deref(), Some(title), "after {key}");
        }
        assert!(said.borrow().is_empty(), "Space doesn't start a share");
        cx.simulate_keystrokes("enter");
        assert_eq!(*said.borrow(), ["Budget"]);
    }

    #[gpui::test]
    fn to_switch_nothing_is_picked_first_and_whats_shared_now_cant_be(
        cx: &mut gpui::TestAppContext,
    ) {
        let (dialog, said, cx) = dialog(cx);
        let now = ShareTarget::Screen(0);
        dialog.update(cx, |d, cx| {
            d.instead = Some(now);
            d.listing = Listing::Listed(Choices::instead_of(now, listed()));
            cx.notify();
        });
        cx.run_until_parked();
        let shown = crate::a11y_tree::tree(cx);
        assert!(shown.has("Dialog", "Switch what you share"));
        assert!(shown.has("RadioButton", "Screen 1, shared now"));
        cx.simulate_keystrokes("enter");
        assert!(said.borrow().is_empty(), "nothing is picked");
        // The first arrow picks where the keys are: what's shared now.
        cx.simulate_keystrokes("down enter");
        assert!(said.borrow().is_empty(), "it's shown already");
        cx.simulate_keystrokes("down enter");
        assert_eq!(*said.borrow(), ["Notes"]);
    }

    #[gpui::test]
    fn its_sound_goes_along_only_if_you_turn_that_on_there(cx: &mut gpui::TestAppContext) {
        let (dialog, said, cx) = dialog(cx);
        const NAME: &str = "Share its sound too";
        assert!(!crate::a11y_tree::tree(cx).has("Switch", NAME), "none can");
        dialog.update(cx, |d, cx| {
            d.can_have_sound = true;
            cx.notify();
        });
        cx.run_until_parked();
        let switch = |cx: &mut gpui::VisualTestContext| {
            let tree = crate::a11y_tree::tree(cx);
            let switch = tree.one("Switch");
            (
                switch.label.clone().unwrap(),
                switch.toggled.clone().unwrap(),
            )
        };
        let (label, on) = switch(cx);
        assert_eq!(on, "False");
        assert!(label.contains("Everything this computer plays, except YAPP"));
        cx.simulate_keystrokes("down");
        assert!(switch(cx).0.ends_with("from its other windows too"));

        // By keyboard: from the list, the next stop.
        cx.simulate_keystrokes("tab space");
        let keystroke = gpui::Keystroke::parse("space").expect("a key");
        cx.simulate_event(gpui::KeyUpEvent { keystroke });
        assert_eq!(switch(cx).1, "True");
        cx.simulate_keystrokes("shift-tab enter");
        assert_eq!(*said.borrow(), ["Notes with sound"]);
    }

    #[gpui::test]
    fn enter_on_cancel_doesnt_share(cx: &mut gpui::TestAppContext) {
        let (_, said, cx) = dialog(cx);
        // Round by the back: Share, then Cancel.
        cx.simulate_keystrokes("shift-tab shift-tab enter");
        let keystroke = gpui::Keystroke::parse("enter").expect("a key");
        cx.simulate_event(gpui::KeyUpEvent { keystroke });
        assert_eq!(*said.borrow(), ["closed"]);
    }

    struct List {
        choices: Choices,
        grid: Grid,
    }

    impl Render for List {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            self.grid.holds(self.choices.len());
            let clicked = |this: &mut Self, ix, _, cx: &mut Context<Self>| {
                this.choices.pick(ix);
                cx.notify();
            };
            let sections = source_sections(&self.choices, &self.grid, window, &t, clicked, cx);
            div().size_full().children(sections)
        }
    }

    #[gpui::test]
    fn every_screen_and_window_is_a_named_choice_and_the_pick_is_checked(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_, cx) = cx.add_window_view(|_, cx| List {
            choices: Choices::new(listed()),
            grid: Grid::new(ScrollHandle::new(), cx),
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
        choices.pick(0);
        assert_eq!(choices.picked(), None);
        assert_eq!(choices.screens().count() + choices.windows().count(), 0);
    }
}
