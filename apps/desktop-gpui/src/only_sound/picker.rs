//! Which program's sound to share (#714): those that play something now, by name, one of them
//! picked. They're looked for as this opens and each time you ask again, never else, and the
//! list stays on this computer. You read who will hear it and what name they see before
//! anything is sent. Arrow keys move the pick, Enter shares, Escape closes.

use gpui::{
    AnyElement, App, ClickEvent, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled, Task, Window, div, prelude::FluentBuilder, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{ProgramSound, ShareSoundState};

use super::{named, why_not};
use crate::form;
use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::grid::{Grid, GridKey, Step, Went};
use crate::ui::icon_button::icon_button;
use crate::watchers::{Doing, Watchers, name_of};

const TITLE: &str = "Share only sound";
const NAMELESS: &str = "A program without a name";
/// Said where the list is of what plays now.
const NOT_HERE: &str = "Not here? Start playing in it, then look again.";
/// Of macOS, where it can't be told whose sound it is that comes from a part any app may use,
/// as Safari's pages, or from a program that isn't an app.
const NEVER: &str = "Safari is never in the list, nor are some players that aren't apps: their \
                     sound can't be shared by itself. Try sharing Safari's window instead, with \
                     the window's sound on.";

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
    /// With which of them is picked; meaningless while there's none.
    Listed(Vec<ProgramSound>, usize),
    Failed(String),
}

impl Listing {
    fn picked(&self) -> Option<&ProgramSound> {
        match self {
            Listing::Listed(programs, at) => programs.get(*at),
            _ => None,
        }
    }

    fn count(&self) -> usize {
        match self {
            Listing::Listed(programs, _) => programs.len(),
            _ => 0,
        }
    }

    fn pick(&mut self, ix: usize) {
        if let Listing::Listed(programs, at) = self
            && ix < programs.len()
        {
            *at = ix;
        }
    }
}

pub(crate) struct SoundPickerDialog {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    /// The call it goes to.
    room: String,
    listing: Listing,
    /// The programs: the one the keys are on is the pick.
    grid: Grid,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _load: Option<Task<()>>,
}

impl SoundPickerDialog {
    pub(crate) fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        room: String,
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
            grid: Grid::new(scroll.clone(), cx),
            scroll,
            focus: cx.focus_handle(),
            _load: None,
        };
        dialog.look(cx);
        dialog
    }

    /// Look which programs play now, keeping the pick if it still does.
    fn look(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if let Some(why) = why_not(&self.client) {
            self.listing = Listing::NotHere(why);
            return;
        }
        let before = self.listing.picked().cloned();
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.program_sounds().await });
        self.listing = Listing::Loading;
        self._load = Some(cx.spawn(async move |this, cx| {
            let listing = match job.await {
                Ok(Ok(programs)) => {
                    let still = |p: &ProgramSound| Some(p.id) == before.as_ref().map(|b| b.id);
                    let at = programs.iter().position(still).unwrap_or(0);
                    Listing::Listed(programs, at)
                }
                Ok(Err(e)) => Listing::Failed(e.to_string()),
                Err(e) => Listing::Failed(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                if let Listing::Listed(_, at) = &listing {
                    this.grid.holds(listing.count());
                    this.grid.light(*at);
                }
                this.listing = listing;
                cx.notify();
            });
        }));
    }

    fn share(&mut self, cx: &mut Context<Self>) {
        if let Some(program) = self.listing.picked() {
            cx.emit(SoundPickerEvent::Picked(program.clone()));
        }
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

    fn grid_key(&mut self, key: &GridKey, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            GridKey::Go(step) => self.go(*step, window, cx),
            // It's the pick already. Enter is the dialog's; Space must not start it.
            GridKey::Pick => cx.propagate(),
        }
    }

    fn go(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        if self.listing.count() > 0
            && self.grid.enter(window, cx)
            && let Went::To(ix) = self.grid.step(step)
        {
            self.listing.pick(ix);
        }
        cx.notify();
    }

    /// A row was clicked: pick it, and share it at once on a double click.
    fn clicked(&mut self, ix: usize, double: bool, cx: &mut Context<Self>) {
        self.listing.pick(ix);
        self.grid.light(ix);
        if double {
            self.share(cx);
        }
        cx.notify();
    }

    fn render_programs(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = self.theme;
        let c = t.colors;
        let Listing::Listed(programs, picked) = &self.listing else {
            return Vec::new();
        };
        let rows = programs.iter().enumerate().map(|(ix, program)| {
            let picked = ix == *picked;
            let name = SharedString::from(program.name.clone().unwrap_or(NAMELESS.to_owned()));
            let row = div()
                .id(("program-sound", ix))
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

    /// What there is to know before sharing the pick.
    fn before_you_do(&self) -> Vec<String> {
        let Some(program) = self.listing.picked() else {
            return Vec::new();
        };
        let mut says = vec![match &program.name {
            Some(name) => format!("Others see its name: “{name}”."),
            None => "Others see that you share a program's sound, without a name.".to_owned(),
        }];
        // An app from before may play it unasked.
        let old_apps = Watchers {
            cant_say: (self.client.cant_say_they_watch().into_iter())
                .map(|user| name_of(self.client.known_user(user).as_ref()))
                .collect(),
            doing: Doing::Listen,
            ..Watchers::default()
        };
        says.extend(old_apps.who_cant_say());
        says.push("Use headphones, or others may hear it twice.".to_owned());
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
        let t = self.theme;
        let c = t.colors;
        self.grid.holds(self.listing.count());
        let here = !matches!(self.listing, Listing::NotHere(_));
        let words = |text: String, colour| div().text_color(colour).child(text);
        let status = match &self.listing {
            Listing::NotHere(why) => Some((
                format!("{why} You can still listen to what others share."),
                c.text,
            )),
            Listing::Loading => Some(("Looking which programs play something…".into(), c.muted)),
            Listing::Failed(why) => Some((format!("Couldn't list what plays: {why}"), c.danger)),
            Listing::Listed(programs, _) if programs.is_empty() => Some((
                "No program whose sound can be shared plays anything now.".into(),
                c.muted,
            )),
            Listing::Listed(..) => None,
        };
        let status = status.map(|(text, colour)| {
            let said = SharedString::from(text.clone());
            let status = div().id("sound-picker-status").role(Role::Status);
            status.aria_label(said).child(words(text, colour))
        });
        let about = here.then(|| {
            format!(
                "Everything the program plays goes to {}, from all its windows and tabs. \
                 The others choose whether to listen.",
                self.room
            )
        });
        let can_share = self.listing.picked().is_some();
        let list = can_share.then(|| {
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
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(self.render_programs(window, cx))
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
                        .child(again),
                )
                .when(cfg!(target_os = "macos"), |d| d.child(NEVER))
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
                    .on_click(cx.listener(|this, _, _, cx| this.share(cx))),
            ),
            false => buttons.child(close("sound-picker-done", "Close")),
        };
        form::trap_focus(div().id("sound-picker"), &self.focus)
            .role(Role::Dialog)
            .aria_label(TITLE)
            .when_some(about.clone(), |d, about| {
                let never = if cfg!(target_os = "macos") { NEVER } else { "" };
                let says = format!("{about} {NOT_HERE} {never}");
                d.aria_description(SharedString::from(says.trim_end().to_owned()))
            })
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
                TITLE,
                about.map(Into::into),
                icon_button("sound-picker-close", Icon::Close, "Close (Esc)", &t)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SoundPickerEvent::Dismiss))),
                &t,
            ))
            .children(status)
            .children(list)
            .children(before)
            .children(look_again)
            .child(buttons)
    }
}
