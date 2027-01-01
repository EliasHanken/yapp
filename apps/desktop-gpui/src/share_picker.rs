//! The app's own picker of what to share (M2b slice 3), where there's no system picker:
//! Windows, and Linux without Wayland. A tab each lists your screens and your windows by name
//! (the engine reads names only, never pictures), one of them picked; Share starts sharing
//! it, with its sound if you turn that on. The third tab shares only the sound of a program
//! ([`SoundPickerDialog`]), and which play is looked for once you go to it. Arrow keys move the
//! pick, and ← and → on the tabs go to the next; Enter shares, Escape closes.
//!
//! [`Choices`] is a list and its pick, in plain Rust; [`SharePickerDialog`] draws it.

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render,
    Role, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled, Subscription, Task,
    Window, div, point, prelude::FluentBuilder, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{ProgramSound, ShareSource, ShareTarget};
use yapp_domain::ChannelId;
use yapp_protocol::share::ShareSlot;

use crate::form;
use crate::icons::{Icon, icon};
use crate::only_sound::{self, SoundPickerDialog, SoundPickerEvent};
use crate::share_sound::{SECOND_IS_SILENT, no_sound_here, sound_before};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::focus::says_disabled;
use crate::ui::gliding::{Look, here, pill, words};
use crate::ui::grid::{Grid, GridKey, Step, Went};
use crate::ui::icon_button::icon_button;
use crate::ui::problem::problem;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::switch::switch_row;
use crate::ui::tabs::Tabs;

/// What there is to share of one kind, and which one is picked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Choices {
    sources: Vec<ShareSource>,
    /// Into `sources`, and never one that's shared now.
    picked: Option<usize>,
    /// What you share now, which can't be shared once more.
    shared: Vec<ShareTarget>,
}

impl Choices {
    /// `sources` as the engine lists them, the first one that isn't `shared` yet picked.
    pub(crate) fn new(sources: Vec<ShareSource>, shared: Vec<ShareTarget>) -> Self {
        let mut choices = Choices {
            picked: None,
            sources,
            shared,
        };
        choices.picked = choices.first_free();
        choices
    }

    /// The same to show one instead of what a share shows now. Nothing is picked: Enter
    /// pressed too early would show it to everyone who watches.
    pub(crate) fn to_switch(sources: Vec<ShareSource>, shared: Vec<ShareTarget>) -> Self {
        Choices {
            picked: None,
            ..Choices::new(sources, shared)
        }
    }

    /// Whether you share this one now.
    fn is_shared_now(&self, ix: usize) -> bool {
        let source = self.sources.get(ix);
        source.is_some_and(|source| self.shared.contains(&source.target))
    }

    /// The first that can be picked.
    fn first_free(&self) -> Option<usize> {
        (0..self.sources.len()).find(|ix| !self.is_shared_now(*ix))
    }

    pub(crate) fn picked(&self) -> Option<&ShareSource> {
        self.sources.get(self.picked?)
    }

    pub(crate) fn is_picked(&self, ix: usize) -> bool {
        Some(ix) == self.picked
    }

    pub(crate) fn pick(&mut self, ix: usize) {
        if ix < self.sources.len() && !self.is_shared_now(ix) {
            self.picked = Some(ix);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Screens,
    Windows,
    /// The sound of a program without a picture (`only_sound/picker.rs`).
    OnlySound,
}

impl Tab {
    fn name(self) -> &'static str {
        match self {
            Tab::Screens => "Screens",
            Tab::Windows => "Windows",
            Tab::OnlySound => "Only sound",
        }
    }
}

pub(crate) enum SharePickerEvent {
    Dismiss,
    /// Share this, `with_sound` or without.
    Picked {
        source: ShareSource,
        with_sound: bool,
    },
    /// Share only this one's sound.
    OnlySound(ProgramSound),
}

impl EventEmitter<SharePickerEvent> for SharePickerDialog {}

/// The list as it's loading, loaded, or why it couldn't be.
enum Listing {
    Loading,
    /// The screens, then the windows.
    Listed([Choices; 2]),
    Failed(String),
}

impl Listing {
    /// `shared` is what you share now, and `switching` whether one of those is to show
    /// something else.
    fn listed(sources: Vec<ShareSource>, shared: &[ShareTarget], switching: bool) -> Self {
        let (screens, windows): (Vec<_>, Vec<_>) =
            sources.into_iter().partition(|s| is_screen(s.target));
        Listing::Listed([screens, windows].map(|of_kind| match switching {
            true => Choices::to_switch(of_kind, shared.to_vec()),
            false => Choices::new(of_kind, shared.to_vec()),
        }))
    }

    /// What `tab` shows of it.
    fn of(&self, tab: Tab) -> Option<&Choices> {
        match (self, tab) {
            (Listing::Listed([screens, _]), Tab::Screens) => Some(screens),
            (Listing::Listed([_, windows]), Tab::Windows) => Some(windows),
            _ => None,
        }
    }

    fn pick(&mut self, tab: Tab, ix: usize) {
        match (self, tab) {
            (Listing::Listed([choices, _]), Tab::Screens)
            | (Listing::Listed([_, choices]), Tab::Windows) => choices.pick(ix),
            _ => {}
        }
    }
}

pub(crate) struct SharePickerDialog {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    /// Which of two it's for.
    slot: ShareSlot,
    /// What that shows now, if it's to show something else.
    instead: Option<ShareTarget>,
    /// The call you were in as it opened, and what that is called.
    room: (Option<ChannelId>, String),
    tab: Tab,
    tabs: Tabs,
    /// The tab for only sound, once you went to it.
    sound: Option<(Entity<SoundPickerDialog>, Subscription)>,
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
        room: (Option<ChannelId>, String),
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
            room,
            // Where what's shared now is.
            tab: match instead {
                Some(ShareTarget::Window(_)) => Tab::Windows,
                _ => Tab::Screens,
            },
            tabs: Tabs::new(cx),
            sound: None,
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
        let job = self.rt.spawn(async move { client.share_sources().await });
        self.listing = Listing::Loading;
        self._load = Some(cx.spawn(async move |this, cx| {
            let sources = match job.await {
                Ok(Ok(sources)) => Ok(sources),
                Ok(Err(e)) => Err(e.to_string()),
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                match sources {
                    Ok(sources) => this.list(sources),
                    Err(why) => this.listing = Listing::Failed(why),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// These are there to share, but for what either of your shares shows.
    fn list(&mut self, sources: Vec<ShareSource>) {
        let yours = |slot| self.client.your_share(slot).target();
        let shared: Vec<_> = ShareSlot::BOTH.into_iter().filter_map(yours).collect();
        self.listing = Listing::listed(sources, &shared, self.instead.is_some());
        self.keys_begin();
    }

    /// The keys begin at the pick on the tab that's open, or at the first that can be one.
    fn keys_begin(&mut self) {
        if let Some(choices) = self.listing.of(self.tab) {
            let at = choices.picked.or(choices.first_free());
            self.grid.holds(choices.sources.len());
            self.grid.light(at.unwrap_or(0));
        }
    }

    /// The tabs there are: only sound where your role may share that, and not for a second share,
    /// which has none, nor in the place of a picture. Where this computer or the server can't,
    /// that's said in it.
    fn offered(&self) -> Vec<Tab> {
        let may = !self.slot.is_second() && self.instead.is_none();
        let sound = (may && only_sound::offered(&self.client)).then_some(Tab::OnlySound);
        [Tab::Screens, Tab::Windows]
            .into_iter()
            .chain(sound)
            .collect()
    }

    /// Show `tab`, as you left it.
    fn turn_to(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.scroll.set_offset(point(px(0.0), px(0.0)));
        self.keys_begin();
        if tab == Tab::OnlySound && self.sound.is_none() {
            let (rt, client, room) = (self.rt.clone(), self.client.clone(), self.room.clone());
            let (within, theme) = (Some(self.focus.clone()), self.theme);
            let sound = cx.new(|cx| SoundPickerDialog::new(rt, client, room, within, theme, cx));
            let hears = cx.subscribe(&sound, |_, _, event, cx| {
                cx.emit(match event {
                    SoundPickerEvent::Dismiss => SharePickerEvent::Dismiss,
                    SoundPickerEvent::Picked(program) => {
                        SharePickerEvent::OnlySound(program.clone())
                    }
                })
            });
            self.sound = Some((sound, hears));
        }
        cx.notify();
    }

    /// The call it was opened in may have ended, or you're in another: it goes with that.
    pub(crate) fn follow_call(&self, cx: &mut Context<Self>) {
        if self.client.voice_here() != self.room.0 {
            cx.emit(SharePickerEvent::Dismiss);
        }
    }

    fn picked(&self) -> Option<&ShareSource> {
        self.listing.of(self.tab)?.picked()
    }

    fn share(&mut self, cx: &mut Context<Self>) {
        if let Some(source) = self.picked() {
            cx.emit(SharePickerEvent::Picked {
                source: source.clone(),
                with_sound: self.with_sound,
            });
        }
    }

    /// Whether its sound goes along, for what's picked; `None` where none can, or with
    /// nothing picked.
    fn render_sound(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let target = self.picked()?.target;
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
        if let (Tab::OnlySound, Some((sound, _))) = (self.tab, &self.sound) {
            return sound.update(cx, |sound, cx| sound.key_down(e, window, cx));
        }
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
        if self.grid.enter(window, cx) {
            // The first arrow picks where the keys are, if nothing was yet.
            let to = match (self.picked(), self.grid.lit()) {
                (None, Some(lit)) => Some(lit),
                _ => self.step_to_free(step),
            };
            if let Some(ix) = to {
                self.listing.pick(self.tab, ix);
            }
        }
        cx.notify();
    }

    /// Move the keys by `step`, and on past what you share now. They stay where they are if
    /// there's nothing to pick that way.
    fn step_to_free(&mut self, mut step: Step) -> Option<usize> {
        let from = self.grid.lit()?;
        loop {
            match self.grid.step(step) {
                Went::To(ix) if self.listing.of(self.tab)?.is_shared_now(ix) => {
                    step = match step {
                        Step::First | Step::Down | Step::Right | Step::PageDown => Step::Down,
                        Step::Last | Step::Up | Step::Left | Step::PageUp => Step::Up,
                    };
                }
                Went::To(ix) => return Some(ix),
                Went::Above | Went::Below | Went::Nowhere => {
                    self.grid.light(from);
                    return None;
                }
            }
        }
    }

    /// A row was clicked: pick it, and share it at once on a double click.
    fn clicked(&mut self, ix: usize, double: bool, cx: &mut Context<Self>) {
        self.listing.pick(self.tab, ix);
        self.grid.light(ix);
        if double {
            self.share(cx);
        }
        cx.notify();
    }

    fn render_tabs(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let offered = self.offered();
        let at = offered.iter().position(|tab| *tab == self.tab);
        let tabs: Vec<_> = (offered.iter().enumerate())
            .map(|(i, &tab)| {
                let chosen = tab == self.tab;
                let el = div()
                    .id(("share-tab", i))
                    .debug_selector(move || format!("share-tab-{i}"))
                    .aria_label(tab.name());
                (self.tabs.tab(el, chosen, window, &t))
                    .px(Theme::space(2))
                    .py(px(2.0))
                    .rounded(px(t.radius.sm))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if chosen { c.accent_text } else { c.muted })
                    .when(chosen, |d| d.child(here()))
                    .when(!chosen, |d| d.hover(|s| s.bg(c.hover)))
                    .cursor_pointer()
                    .child(words(tab.name(), chosen, [c.muted, c.accent_text]))
                    .on_click(cx.listener(move |this, _, _, cx| this.turn_to(tab, cx)))
            })
            .collect();
        let row = div().id("share-tabs").role(Role::TabList);
        let (count, this) = (offered.len(), cx.weak_entity());
        self.tabs
            .row(row, at.unwrap_or(0), count, window, move |i, _, cx| {
                let _ = this.update(cx, |this, cx| this.turn_to(offered[i], cx));
            })
            .aria_label("What to share")
            .child(pill(Look::new(c.accent_pill, t.radius.sm)))
            .flex()
            .flex_wrap()
            .gap(px(2.0))
            .children(tabs)
    }
}

/// Each of `choices` as a row to pick, but for what you share now: that one is dimmed and says
/// so. A click on one calls `clicked` with its place and
/// whether it was a double click. Apart from the dialog so it can be drawn on its own in tests.
fn source_rows<V: 'static>(
    choices: &Choices,
    grid: &Grid,
    window: &Window,
    t: &Theme,
    clicked: fn(&mut V, usize, bool, &mut Context<V>),
    cx: &mut Context<V>,
) -> Vec<AnyElement> {
    let c = t.colors;
    let rows = choices.sources.iter().enumerate().map(|(ix, source)| {
        let picked = choices.is_picked(ix);
        let shared_now = choices.is_shared_now(ix);
        let name = match shared_now {
            true => format!("{}, shared now", source.title),
            false => source.title.clone(),
        };
        let glyph = match is_screen(source.target) {
            true => Icon::Screen,
            false => Icon::Window,
        };
        let row = div()
            .id(("share-source", ix))
            .debug_selector(move || format!("share-source-{ix}"))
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
            .when(!shared_now, |d| {
                d.hover(|s| s.bg(c.hover))
                    .cursor_pointer()
                    .on_click(cx.listener(move |view, click: &ClickEvent, _, cx| {
                        clicked(view, ix, click.click_count() >= 2, cx)
                    }))
            })
            .when(shared_now, |d| says_disabled(d).cursor_default())
            .child(icon(glyph, 15.0, if picked { c.accent } else { c.muted }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(shared_now, |d| d.text_color(c.muted))
                    .child(source.title.clone()),
            )
            .when(shared_now, |d| {
                let words = div().flex_none().text_color(c.muted);
                d.child(words.text_size(px(t.size.caption)).child("Shared now"))
            });
        grid.cell(ix, row, window, t).into_any_element()
    });
    rows.collect()
}

impl Focusable for SharePickerDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SharePickerDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let choices = self.listing.of(self.tab);
        self.grid
            .holds(choices.map_or(0, |choices| choices.sources.len()));
        let note = |text: &'static str| {
            let line = crate::ui::note::note(text, &t).py(Theme::space(2));
            line.into_any_element()
        };
        let (list, can_share) = match &self.listing {
            Listing::Loading => (vec![note("Looking for screens and windows…")], false),
            Listing::Failed(why) => (
                vec![
                    problem(format!("Couldn't list what to share: {why}"), &t)
                        .py(Theme::space(2))
                        .into_any_element(),
                    form::link("share-picker-retry", "Try again", c.accent_text, &t)
                        .on_click(cx.listener(|this, _, _, cx| this.load(cx)))
                        .into_any_element(),
                ],
                false,
            ),
            Listing::Listed(_) => match self.listing.of(self.tab) {
                Some(choices) if !choices.sources.is_empty() => {
                    let clicked = |this: &mut Self, ix, double, cx: &mut Context<Self>| {
                        this.clicked(ix, double, cx)
                    };
                    let rows = source_rows(choices, &self.grid, window, &t, clicked, cx);
                    (rows, choices.picked().is_some())
                }
                _ => {
                    let none = match self.tab {
                        Tab::Screens => "There's no screen to share.",
                        _ => "There's no window to share.",
                    };
                    (vec![note(none)], false)
                }
            },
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
        let sound = self.sound.as_ref().filter(|_| self.tab == Tab::OnlySound);
        let title = match sound {
            Some(_) => only_sound::TITLE,
            None => title,
        };
        let dialog = form::trap_focus(div().id("share-picker"), &self.focus)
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
                None,
                icon_button("share-picker-close", Icon::Close, "Close (Esc)", &t)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SharePickerEvent::Dismiss))),
                &t,
            ))
            .child(self.render_tabs(window, cx));
        if let Some((sound, _)) = sound {
            return dialog.child(sound.clone());
        }
        dialog
            .child(crate::ui::note::note(about, &t))
            .child(
                self.grid
                    .frame(
                        div().id("share-sources").aria_label(self.tab.name()),
                        window,
                        cx.listener(Self::grid_key),
                    )
                    .role(Role::RadioGroup)
                    .max_h(px(320.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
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
    fn screens_and_windows_have_a_tab_each_with_the_first_one_picked() {
        let listing = Listing::listed(listed(), &[], false);
        let titles = |tab| {
            let choices = listing.of(tab).expect("listed");
            let picked = choices.picked().map(|s| s.title.as_str());
            let all = choices.sources.iter().map(|s| s.title.as_str());
            (all.collect::<Vec<_>>(), picked)
        };
        assert_eq!(titles(Tab::Screens), (vec!["Screen 1"], Some("Screen 1")));
        assert_eq!(
            titles(Tab::Windows),
            (vec!["Notes", "Budget"], Some("Notes")),
            "windows keep the engine's order"
        );
    }

    #[test]
    fn a_pick_is_one_of_them() {
        let mut choices = Choices::new(listed(), Vec::new());
        choices.pick(1);
        assert_eq!(choices.picked().map(|s| s.title.as_str()), Some("Budget"));
        choices.pick(9);
        assert_eq!(
            choices.picked().map(|s| s.title.as_str()),
            Some("Budget"),
            "a place past the end picks nothing new"
        );
    }

    #[test]
    fn what_you_share_now_is_never_the_pick() {
        let shared = vec![ShareTarget::Window(11), ShareTarget::Screen(0)];
        let mut choices = Choices::new(listed(), shared);
        let title = |choices: &Choices| choices.picked().map(|s| s.title.clone());
        assert_eq!(title(&choices).as_deref(), Some("Budget"), "the first free");
        for ix in [0, 2] {
            choices.pick(ix);
            assert_eq!(title(&choices).as_deref(), Some("Budget"), "not {ix}");
        }
        let all = listed().iter().map(|source| source.target).collect();
        assert_eq!(Choices::new(listed(), all).picked(), None);
    }

    #[gpui::test]
    fn the_keys_pass_over_what_you_share_now(cx: &mut gpui::TestAppContext) {
        let (dialog, _said, cx) = dialog(cx);
        let screens = (1..=5).map(|n| source(ShareTarget::Screen(n), &format!("Screen {n}")));
        let shared = [1, 3, 5].map(ShareTarget::Screen);
        dialog.update(cx, |d, cx| {
            d.listing = Listing::listed(screens.collect(), &shared, false);
            d.keys_begin();
            cx.notify();
        });
        cx.run_until_parked();
        for (key, title) in [
            ("up", "Screen 2"),
            ("down", "Screen 4"),
            ("down", "Screen 4"),
            ("up", "Screen 2"),
            ("end", "Screen 4"),
            ("home", "Screen 2"),
        ] {
            cx.simulate_keystrokes(key);
            let picked = dialog.read_with(cx, |d, _| d.picked().map(|s| s.title.clone()));
            assert_eq!(picked.as_deref(), Some(title), "after {key}");
        }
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
        let room = (None, String::new());
        let (dialog, cx) = cx.add_window_view(|_, cx| {
            let mut dialog = SharePickerDialog::new(
                ShareSlot::First,
                None,
                handle,
                client,
                room,
                Theme::load(true),
                cx,
            );
            dialog._load = None;
            dialog.listing = Listing::listed(listed(), &[], false);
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
                    SharePickerEvent::OnlySound(_) => "only sound".into(),
                })
            };
            cx.subscribe(&dialog, heard).detach();
        });
        cx.run_until_parked();
        (dialog, said, cx)
    }

    #[gpui::test]
    fn who_sees_it_is_there_for_a_screen_reader(cx: &mut gpui::TestAppContext) {
        let (_dialog, _said, cx) = dialog(cx);
        let tree = crate::a11y_tree::tree(cx);
        assert_eq!(tree.with_role("Note").len(), 1, "{:#?}", tree.nodes);
        assert_eq!(tree.notes_said_twice(), Vec::<&str>::new());
    }

    #[gpui::test]
    fn why_theres_nothing_to_pick_is_said_at_once(cx: &mut gpui::TestAppContext) {
        const WHY: &str = "Couldn't list what to share: not allowed";
        let (dialog, _said, cx) = dialog(cx);
        dialog.update(cx, |d, cx| {
            d.listing = Listing::Failed("not allowed".into());
            cx.notify();
        });
        let tree = crate::a11y_tree::tree(cx);
        assert!(
            tree.said().contains(&("Assertive", WHY)),
            "{:?}",
            tree.said()
        );
        assert_eq!(tree.times_said(WHY), 1);
    }

    #[gpui::test]
    fn the_arrows_move_the_pick_and_enter_shares_it(cx: &mut gpui::TestAppContext) {
        let (dialog, said, cx) = dialog(cx);
        let picked = |cx: &mut gpui::VisualTestContext| {
            dialog.read_with(cx, |d, _| d.picked().map(|s| s.title.clone()))
        };
        for (key, title) in [
            ("up", "Screen 1"),
            ("down", "Screen 1"),
            // Back to the tabs, and on to the next.
            ("shift-tab", "Screen 1"),
            ("right", "Notes"),
            ("right", "Notes"),
            ("up", "Notes"),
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
            d.listing = Listing::listed(listed(), &[now], true);
            cx.notify();
        });
        cx.run_until_parked();
        let shown = crate::a11y_tree::tree(cx);
        assert!(shown.has("Dialog", "Switch what you share"));
        assert!(shown.has("RadioButton", "Screen 1, shared now"));
        cx.simulate_keystrokes("enter");
        assert!(said.borrow().is_empty(), "nothing is picked");
        // The only screen is what's shared now, so there's nothing for the arrow to pick.
        cx.simulate_keystrokes("down enter");
        assert!(said.borrow().is_empty(), "it's shown already");
        // Nor is anything picked on the tab beside it, until an arrow does.
        cx.simulate_keystrokes("shift-tab right tab enter");
        assert!(said.borrow().is_empty(), "nothing is picked there");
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
        cx.simulate_keystrokes("down shift-tab right down");
        assert!(switch(cx).0.ends_with("from its other windows too"));

        // By keyboard: from the list, the next stop.
        cx.simulate_keystrokes("tab space");
        let keystroke = gpui::Keystroke::parse("space").expect("a key");
        cx.simulate_event(gpui::KeyUpEvent { keystroke });
        assert_eq!(switch(cx).1, "True");
        cx.simulate_keystrokes("shift-tab enter");
        assert_eq!(*said.borrow(), ["Budget with sound"]);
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
            self.grid.holds(self.choices.sources.len());
            let clicked = |this: &mut Self, ix, _, cx: &mut Context<Self>| {
                this.choices.pick(ix);
                cx.notify();
            };
            let rows = source_rows(&self.choices, &self.grid, window, &t, clicked, cx);
            div().size_full().children(rows)
        }
    }

    #[gpui::test]
    fn every_screen_and_window_is_a_named_choice_and_the_pick_is_checked(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_, cx) = cx.add_window_view(|_, cx| List {
            choices: Choices::new(listed(), Vec::new()),
            grid: Grid::new(ScrollHandle::new(), cx),
        });
        let tree = crate::a11y_tree::tree(cx);
        let choices = tree.with_role("RadioButton");
        let mut names: Vec<_> = choices.iter().filter_map(|c| c.label.clone()).collect();
        names.sort();
        assert_eq!(names, ["Budget", "Notes", "Screen 1"]);
        for choice in &choices {
            assert!(choice.accepts("Click"), "{choice:?}");
        }
        assert_eq!(tree.labelled("Notes").toggled.as_deref(), Some("True"));
        assert_eq!(tree.labelled("Budget").toggled.as_deref(), Some("False"));
    }

    #[test]
    fn with_nothing_to_share_nothing_is_picked() {
        let mut choices = Choices::new(Vec::new(), Vec::new());
        assert_eq!(choices.picked(), None);
        choices.pick(0);
        assert_eq!(choices.picked(), None);
    }
}
