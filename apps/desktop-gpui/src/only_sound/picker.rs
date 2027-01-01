//! Which program's sound to share (#714): those that play something now, by name, one of them
//! picked. They're looked for as this opens and each time you ask again, never else, and the
//! list stays on this computer. You read who will hear it and what name they see before
//! anything is sent. Arrow keys move the pick, Enter shares, Escape closes.
//!
//! It's a dialog of its own, or the tab "Only sound" in the app's own share picker
//! (`share_picker.rs`), which has the keys then and hands them on.

use gpui::{
    AnyElement, App, ClickEvent, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, KeyDownEvent, MouseDownEvent, ParentElement, Render, Role, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled, Task, Window, div,
    prelude::FluentBuilder, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{ProgramSound, ShareSoundState};
use yapp_domain::ChannelId;

use super::{named, why_not};
use crate::form;
use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::grid::{Grid, GridKey, Step, Went};
use crate::ui::icon_button::icon_button;
use crate::ui::problem::problem;
use crate::ui::scrollbar::Scrolls as _;
use crate::watchers::{Doing, Watchers, name_of};

pub(crate) const TITLE: &str = "Share only sound";
const NAMELESS: &str = "A program without a name";
/// Said where the list is of what plays now.
const NOT_HERE: &str = "Not here? Start playing in it, then look again.";
/// Of macOS, where it can't be told whose sound it is that comes from a part any app may use,
/// as Safari's pages, or from a program that isn't an app.
const NEVER: &str = "Safari's sound can't be shared here.";
/// Of macOS too: turning the computer down changes nothing for the others.
const HOW_LOUD: &str = "How loud others hear it is set in the player, not with your Mac's volume.";
/// Of Windows, which gives a program's sound only with that of all it started, such as a call
/// opened from a link in a browser.
const AND_WHAT_IT_STARTS: &str = " Programs it starts are heard too.";
/// Said while the server hasn't told who is there, or some may not be back after a restart.
const NOT_KNOWN: &str =
    "It isn't known yet who is in the call. Someone's old app may play it unasked.";

pub(crate) enum SoundPickerEvent {
    Dismiss,
    Picked(ProgramSound),
}

impl EventEmitter<SoundPickerEvent> for SoundPickerDialog {}

/// The list as it's loading, loaded, or why it couldn't be.
enum Listing {
    /// None can be shared from here, and why.
    NotHere(String),
    Loading,
    Listed(Vec<ProgramSound>),
    Failed(String),
}

impl Listing {
    fn programs(&self) -> &[ProgramSound] {
        match self {
            Listing::Listed(programs) => programs,
            _ => &[],
        }
    }
}

/// Which program is to be shared. It's never swapped for another by itself.
enum Pick {
    /// The first there is, until there was one.
    First,
    /// This one, as long as it's in the list.
    This(ProgramSound),
}

pub(crate) struct SoundPickerDialog {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    /// The call it goes to, and what that is called.
    room: (Option<ChannelId>, String),
    listing: Listing,
    pick: Pick,
    /// The row clicked last: a double-click has both of its clicks on one.
    clicked: Option<ProgramSound>,
    /// The clicks going on began in here, not on what opened it.
    clicks_are_ours: bool,
    /// The programs: the one the keys are on is the pick.
    grid: Grid,
    scroll: ScrollHandle,
    /// The dialog's: its own, or that of the one it's a tab of.
    focus: FocusHandle,
    in_a_tab: bool,
    _load: Option<Task<()>>,
}

impl SoundPickerDialog {
    pub(crate) fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        room: (Option<ChannelId>, String),
        within: Option<FocusHandle>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let scroll = ScrollHandle::new();
        let mut dialog = SoundPickerDialog {
            theme,
            rt,
            client,
            room,
            listing: Listing::Loading,
            pick: Pick::First,
            clicked: None,
            clicks_are_ours: false,
            grid: Grid::new(scroll.clone(), cx),
            scroll,
            in_a_tab: within.is_some(),
            focus: within.unwrap_or_else(|| cx.focus_handle()),
            _load: None,
        };
        dialog.look(cx);
        dialog
    }

    /// The call it names may have ended, or you're in another: it goes with that.
    pub(crate) fn follow_call(&self, cx: &mut Context<Self>) {
        if self.client.voice_here() != self.room.0 {
            cx.emit(SoundPickerEvent::Dismiss);
        }
    }

    /// Where in the list the pick is: nowhere, once it no longer plays.
    fn picked_at(&self) -> Option<usize> {
        let Pick::This(pick) = &self.pick else {
            return None;
        };
        self.listing.programs().iter().position(|p| p == pick)
    }

    fn picked(&self) -> Option<&ProgramSound> {
        self.listing.programs().get(self.picked_at()?)
    }

    fn pick(&mut self, ix: usize) {
        if let Some(program) = self.listing.programs().get(ix) {
            self.pick = Pick::This(program.clone());
        }
    }

    /// These play now.
    fn listed(&mut self, listing: Listing) {
        self.listing = listing;
        if matches!(self.pick, Pick::First) {
            self.pick(0);
        }
        self.grid.holds(self.listing.programs().len());
        self.grid.light(self.picked_at().unwrap_or(0));
    }

    /// The system couldn't list what plays.
    #[cfg(test)]
    pub(super) fn pretend_failed(&mut self, why: &str, cx: &mut Context<Self>) {
        self._load = None;
        self.listed(Listing::Failed(why.into()));
        cx.notify();
    }

    /// Look which programs play now.
    fn look(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if let Some(why) = why_not(&self.client) {
            self.listing = Listing::NotHere(why);
            return;
        }
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.program_sounds().await });
        self.listing = Listing::Loading;
        self._load = Some(cx.spawn(async move |this, cx| {
            let listing = match job.await {
                Ok(Ok(programs)) => Listing::Listed(programs),
                Ok(Err(e)) => Listing::Failed(e.to_string()),
                Err(e) => Listing::Failed(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                this.listed(listing);
                cx.notify();
            });
        }));
    }

    fn share(&mut self, cx: &mut Context<Self>) {
        if let Some(program) = self.picked() {
            cx.emit(SoundPickerEvent::Picked(program.clone()));
        }
    }

    /// Keys with nothing pressed first: the arrows go into the list, Enter shares the pick.
    /// On a button Enter is that button's.
    pub(crate) fn key_down(
        &mut self,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let on_the_list = self.focus.is_focused(window) || self.grid.has_keys(window);
        match e.keystroke.key.as_str() {
            // Not one still held from what opened this.
            "enter" if on_the_list => {
                if !e.is_held {
                    self.share(cx)
                }
            }
            "up" => self.go(Step::Up, window, cx),
            "down" => self.go(Step::Down, window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn grid_key(&mut self, key: &GridKey, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            GridKey::Go(step) => self.go(*step, window, cx),
            // It's the pick already. Enter is the dialog's; Space must not start it.
            GridKey::Pick => cx.propagate(),
        }
    }

    fn go(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        if self.grid.enter(window, cx) {
            // With nothing picked, begin where the keys are.
            let went = match self.picked_at() {
                Some(_) => self.grid.step(step),
                None => self.grid.lit().map_or(Went::Nowhere, Went::To),
            };
            if let Went::To(ix) = went {
                self.pick(ix);
            }
        }
        cx.notify();
    }

    /// A row was clicked: pick it, and share it at once if both of two clicks were on it.
    fn clicked(&mut self, ix: usize, double: bool, cx: &mut Context<Self>) {
        self.pick(ix);
        self.grid.light(ix);
        let program = self.picked().cloned();
        let before = std::mem::replace(&mut self.clicked, program.clone());
        if double && before == program {
            self.share(cx);
        }
        cx.notify();
    }

    /// A press anywhere in here. The second click on what opened this is about that: nothing
    /// in here hears of it.
    fn pressed(&mut self, press: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.clicks_are_ours |= press.click_count == 1;
        if !self.clicks_are_ours {
            cx.stop_propagation();
        }
    }

    fn render_programs(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = self.theme;
        let c = t.colors;
        let programs = self.listing.programs();
        let at = self.picked_at();
        let rows = programs.iter().enumerate().map(|(ix, program)| {
            let picked = at == Some(ix);
            let name = SharedString::from(program.name.clone().unwrap_or(NAMELESS.to_owned()));
            let row = div()
                .id(("program-sound", ix))
                .debug_selector(move || format!("program-sound-{ix}"))
                .role(Role::RadioButton)
                .aria_label(name.clone())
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
                .on_click(cx.listener(move |this, click: &ClickEvent, _, cx| {
                    this.clicked(ix, click.click_count() >= 2, cx)
                }))
                .child(icon(
                    Icon::Sounds,
                    15.0,
                    if picked { c.accent } else { c.muted },
                ))
                .child(div().flex_1().min_w_0().truncate().child(name));
            self.grid.cell(ix, row, window, &t).into_any_element()
        });
        rows.collect()
    }

    /// Whether it's known of everyone in the call if their app could play it unasked.
    fn all_known(&self) -> bool {
        self.client.company_known() && !self.client.watchers_coming_back()
    }

    /// Those whose apps are from before this, and may play it unasked.
    fn old_apps(&self) -> Watchers {
        let cant_say = self.client.cant_say_they_watch().into_iter();
        Watchers {
            cant_say: cant_say
                .map(|user| name_of(self.client.known_user(user).as_ref()))
                .collect(),
            doing: Doing::Listen,
            ..Watchers::default()
        }
    }

    /// What there is to know before sharing the pick.
    fn before_you_do(&self) -> Vec<String> {
        let Some(program) = self.picked() else {
            return Vec::new();
        };
        let mut says = vec![match &program.name {
            Some(name) => format!("Others see its name: “{name}”."),
            None => "Others see that you share a program's sound, without a name.".to_owned(),
        }];
        says.extend(self.old_apps().who_cant_say());
        says.extend((!self.all_known()).then(|| NOT_KNOWN.to_owned()));
        says.push("Use headphones, or others may hear it twice.".to_owned());
        says.extend(cfg!(target_os = "macos").then(|| HOW_LOUD.to_owned()));
        if let Some(before) = self.client.only_sound().of() {
            says.push(format!("It takes the place of {}.", named(before)));
        }
        let screens = self.client.your_share_sound().map(|sound| sound.state);
        if matches!(
            screens,
            Some(ShareSoundState::Starting | ShareSoundState::On | ShareSoundState::NotAllowed)
        ) {
            says.push("Your screen goes on without its own sound.".to_owned());
        }
        says
    }
}

impl Focusable for SoundPickerDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SoundPickerDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        self.grid.holds(self.listing.programs().len());
        let here = !matches!(self.listing, Listing::NotHere(_));
        let words = |text: String, colour| div().text_color(colour).child(text);
        let status = match &self.listing {
            Listing::NotHere(why) => Some((
                format!("{why} You can still listen to what others share."),
                c.text,
            )),
            Listing::Loading => Some(("Looking which programs play something…".into(), c.muted)),
            Listing::Failed(why) => Some((format!("Couldn't list what plays: {why}"), c.danger)),
            Listing::Listed(programs) if programs.is_empty() => Some((
                "No program whose sound can be shared plays anything now.".into(),
                c.muted,
            )),
            Listing::Listed(_) => match &self.pick {
                Pick::This(gone) if self.picked_at().is_none() => {
                    let gone = gone.name.as_deref();
                    let gone = gone.map_or("What you picked".to_owned(), |n| format!("“{n}”"));
                    let says = format!("{gone} no longer plays anything. Pick another.");
                    Some((says, c.text))
                }
                _ => None,
            },
        };
        let status = status.map(|(text, colour)| {
            if matches!(self.listing, Listing::Failed(_)) {
                return problem(text, &t);
            }
            let said = SharedString::from(text.clone());
            let status = div().id("sound-picker-status").role(Role::Status);
            status.aria_label(said).child(words(text, colour))
        });
        // Not beside an app that may play it all the same.
        let they_choose = self.all_known() && self.old_apps().cant_say.is_empty();
        let about = here.then(|| {
            let they_choose = match they_choose {
                true => " The others choose whether to listen.",
                false => "",
            };
            let and_what_it_starts = match cfg!(target_os = "windows") {
                true => AND_WHAT_IT_STARTS,
                false => "",
            };
            format!(
                "Everything the program plays goes to {}, from all its windows and tabs.\
                 {and_what_it_starts}{they_choose}",
                self.room.1
            )
        });
        let can_share = self.picked().is_some();
        let list = (!self.listing.programs().is_empty()).then(|| {
            self.grid
                .frame(
                    div()
                        .id("program-sounds")
                        .aria_label("Whose sound to share"),
                    window,
                    cx.listener(Self::grid_key),
                )
                .role(Role::RadioGroup)
                .max_h(px(240.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(self.render_programs(window, cx))
                .scrolls_with(&self.scroll, &t)
        });
        let look_again = here.then(|| {
            let again = form::link("sound-picker-again", "Look again", c.accent_text, &t)
                .debug_selector(|| "sound-picker-again".into())
                .on_click(cx.listener(|this, _, _, cx| this.look(cx)));
            div()
                .flex()
                .flex_col()
                .gap(Theme::space(1))
                .text_color(c.muted)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(Theme::space(2))
                        .child(NOT_HERE)
                        .when(cfg!(target_os = "macos"), |d| d.child(NEVER))
                        .child(again),
                )
        });
        let before = self.before_you_do();
        let before = (!before.is_empty()).then(|| {
            div()
                .id("sound-picker-before")
                // Read out again with another pick, as its name changes.
                .role(Role::Status)
                .aria_label(SharedString::from(before.join(" ")))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(before.into_iter().map(|says| words(says, c.text)))
        });
        let close = |id, words| {
            button::secondary_button(id, words, &t)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(SoundPickerEvent::Dismiss)))
        };
        let buttons = div().flex().justify_end().gap(Theme::space(2));
        let buttons = match here {
            true => buttons.child(close("sound-picker-cancel", "Cancel")).child(
                button::primary_button("sound-picker-share", "Share sound", can_share, &t)
                    .debug_selector(|| "sound-picker-share".into())
                    .on_click(cx.listener(|this, click: &ClickEvent, _, cx| {
                        // The first of two would have shared already.
                        if click.click_count() == 1 {
                            this.share(cx)
                        }
                    })),
            ),
            false => buttons.child(close("sound-picker-done", "Close")),
        };
        let picker = div().id("sound-picker");
        let picker = match self.in_a_tab {
            true => picker.role(Role::TabPanel),
            false => form::trap_focus(picker, &self.focus)
                .role(Role::Dialog)
                .on_key_down(cx.listener(Self::key_down))
                .w(px(420.0))
                .p(Theme::space(5))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(c.line)
                .bg(c.bg)
                .text_color(c.text)
                .text_size(px(t.size.small)),
        };
        let header = match self.in_a_tab {
            true => div().text_color(c.muted).children(about.clone()),
            false => form::drawn_dialog_header(
                TITLE,
                about.clone().map(Into::into),
                icon_button("sound-picker-close", Icon::Close, "Close (Esc)", &t)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SoundPickerEvent::Dismiss))),
                &t,
            ),
        };
        picker
            .aria_label(TITLE)
            .when_some(about, |d, about| {
                let never = if cfg!(target_os = "macos") { NEVER } else { "" };
                let says = format!("{about} {NOT_HERE} {never}");
                d.aria_description(SharedString::from(says.trim_end().to_owned()))
            })
            .capture_any_mouse_down(cx.listener(Self::pressed))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .child(header)
            .children(status)
            .children(list)
            .children(before)
            .children(look_again)
            .child(buttons)
    }
}
