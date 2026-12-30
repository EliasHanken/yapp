//! What fills the window beside the rail: your settings (#944) and the page that runs a
//! community (#941). It has the place of the sidebar and the page; the rail stays, and so does
//! your call. It's kept as the dialogs are ([`ModalKind`]), so all that waits for those waits
//! for it, but it's drawn where a page is, and any other dialog goes over it and leads back to
//! it.
//!
//! What's under it is as you left it: the channel at its message, what you'd written, the
//! thread or the page that was open. Going anywhere else (the rail, ⌘K, a notification) puts it
//! away; what would be lost by that asks first, as closing it does. There's one at a time: the
//! other has its place, and leads back to where you were before both.

use std::cell::Cell;

use gpui::{
    AnyElement, AnyView, App, Context, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString, Styled as _,
    Window, div, prelude::FluentBuilder as _,
};

use crate::activity::FOR_YOU;
use crate::confirm::{Ask, Confirmation};
use crate::paged::Paged;
use crate::palette::Command;
use crate::running::{RunPanel, pages};
use crate::search::SearchEvent;
use crate::settings::SettingsPanel;
use crate::shell::{Modal, ModalKind, Shell};
use crate::sidebar::Sits;
use crate::theme::Theme;

impl ModalKind {
    /// Whether it fills the window beside the rail, instead of lying over it.
    pub(crate) fn fills(self) -> bool {
        matches!(self, ModalKind::Settings | ModalKind::Run)
    }
}

/// What the shell asks of the one that's open, whichever it is.
pub(crate) trait FullPage {
    fn view(&self) -> AnyView;
    /// What gets the keys as it opens.
    fn keys(&self, cx: &App) -> FocusHandle;
    /// Whether `keys` are in it.
    fn holds(&self, keys: &FocusHandle, window: &Window, cx: &App) -> bool;
    fn has_keys(&self, window: &Window, cx: &App) -> bool {
        let keys = window.focused(cx);
        keys.is_some_and(|keys| self.holds(&keys, window, cx))
    }
    fn leads_back(&self, to: SharedString, call: AnyView, cx: &mut App);
    fn loses(&self, cx: &App) -> Option<(Ask, &'static str)>;
    fn asked_to_leave(&self, cx: &mut App);
    fn forget_uncopied(&self, cx: &mut App);
    fn asks_before_closing(&self, cx: &mut App) -> bool;
}

impl<V: Paged> FullPage for Entity<V> {
    fn view(&self) -> AnyView {
        self.clone().into()
    }

    fn keys(&self, cx: &App) -> FocusHandle {
        self.focus_handle(cx)
    }

    fn holds(&self, keys: &FocusHandle, window: &Window, cx: &App) -> bool {
        self.read(cx).frame().focus.contains(keys, window)
    }

    fn leads_back(&self, to: SharedString, call: AnyView, cx: &mut App) {
        self.update(cx, |page, cx| page.leads_back(to, call, cx));
    }

    fn loses(&self, cx: &App) -> Option<(Ask, &'static str)> {
        self.read(cx).loses(cx)
    }

    fn asked_to_leave(&self, cx: &mut App) {
        self.update(cx, |page, cx| page.asked_to_leave(cx));
    }

    fn forget_uncopied(&self, cx: &mut App) {
        self.update(cx, |page, cx| page.forget_uncopied(cx));
    }

    fn asks_before_closing(&self, cx: &mut App) -> bool {
        self.update(cx, |page, cx| page.asks_before_closing(cx))
    }
}

impl Shell {
    /// Your settings, while they're open: also under a dialog that was opened over them.
    pub(crate) fn settings_page(&self) -> Option<Entity<SettingsPanel>> {
        self.open_dialogs()
            .find(|modal| modal.is(ModalKind::Settings))?
            .shows()
    }

    /// The page that runs a community, likewise.
    pub(crate) fn run_panel(&self) -> Option<Entity<RunPanel>> {
        self.open_dialogs()
            .find(|modal| modal.is(ModalKind::Run))?
            .shows()
    }

    /// Whichever of them is open; the topmost, if a dialog of one's led to the other.
    pub(crate) fn full_page(&self) -> Option<Box<dyn FullPage>> {
        let modal = self.open_dialogs().find(|modal| modal.fills())?;
        match modal.shows::<RunPanel>() {
            Some(run) => Some(Box::new(run)),
            None => Some(Box::new(modal.shows::<SettingsPanel>()?)),
        }
    }

    /// Whether one is open, also under a dialog.
    pub(crate) fn has_full_page(&self) -> bool {
        self.open_dialogs().any(Modal::fills)
    }

    /// Whether one is what you're on: nothing is over it.
    pub(crate) fn on_full_page(&self) -> bool {
        self.full_page_is_on_top() && self.confirming.is_none()
    }

    pub(crate) fn full_page_is_on_top(&self) -> bool {
        self.open_dialogs().next().is_some_and(Modal::fills)
    }

    /// Whether a dialog is over the window.
    pub(crate) fn has_dialog(&self) -> bool {
        self.has_modal() && !self.full_page_is_on_top()
    }

    /// What had the keys, for when it closes: what you write in, or what you came from by the
    /// keyboard. A button that was clicked had them only to be pressed.
    pub(crate) fn keys_before_full_page(
        &self,
        window: &mut Window,
        cx: &App,
    ) -> Option<FocusHandle> {
        let keys = window.focused(cx).filter(|keys| *keys != self.focus)?;
        let writing = self.writing_somewhere(window, cx);
        (writing || window.last_input_was_keyboard()).then_some(keys)
    }

    /// Before each draw: it knows where it leads back to, and what got its keys back from it
    /// has them like anything else once it was drawn.
    pub(crate) fn settle_full_page(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.back_from_full_page
            .take_if(|keys| keys.is_rendered(window) || !keys.is_focused(window));
        if let Some(page) = self.full_page() {
            page.leads_back(
                self.under_the_full_page(),
                self.sections.call.clone().into(),
                cx,
            );
            if let Some(open) = &self.friends {
                open.page.update(cx, |page, _| page.rooms_out_of_sight());
            }
        }
    }

    /// What it's over, by name.
    fn under_the_full_page(&self) -> SharedString {
        let page = [
            (self.in_for_you(), FOR_YOU),
            (self.events_open(), "Events"),
            (self.docs_open(), "Docs"),
            (self.requests_open(), "Message requests"),
            (self.friends_open(), "Friends"),
        ];
        let page = page.into_iter().find(|(open, _)| *open);
        match (page, self.channel.filter(|_| self.gone.is_none())) {
            (Some((_, name)), _) => name.into(),
            (None, Some(channel)) => self.place_name(channel).into(),
            (None, None) => SharedString::default(),
        }
    }

    /// Something else has the page now. It stays if something in it would be lost: only
    /// [`Self::leave_full_page_then`] can ask.
    pub(crate) fn put_full_page_away(&mut self, cx: &mut Context<Self>) {
        let Some(page) = self.full_page() else {
            return;
        };
        if page.loses(cx).is_none() {
            self.drop_full_page();
            cx.notify();
        }
    }

    /// Leave it if one is open, and do `go`: at once, or once you've said so if something in
    /// it would be lost.
    pub(crate) fn leave_full_page_then(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        go: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.once_nothing_is_lost(window, cx, |this, window, cx| {
            if let Some(page) = this.full_page() {
                // The keys are where you write, for `go` to take them further.
                let had_keys = page.has_keys(window, cx);
                this.drop_full_page();
                if had_keys {
                    this.focus_where_you_were(window, cx);
                }
                cx.notify();
            }
            go(this, window, cx)
        });
    }

    /// Do `go`, which has the open one's place or shows something else in it: at once, or once
    /// you've said so if something in it would be lost.
    pub(crate) fn once_nothing_is_lost(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        go: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let lost = self
            .full_page()
            .and_then(|page| Some((page.loses(cx)?, page)));
        let Some(((ask, stay), page)) = lost else {
            return go(self, window, cx);
        };
        page.asked_to_leave(cx);
        let go = Cell::new(Some(go));
        let ask = Confirmation::new(ask, cx, move |this: &mut Self, window, cx| {
            if let Some(page) = this.full_page() {
                page.forget_uncopied(cx);
            }
            if let Some(go) = go.take() {
                this.once_nothing_is_lost(window, cx, go);
            }
        });
        // Once what waits for the answer there has given the keys back.
        cx.defer_in(window, move |this, window, cx| {
            this.ask_on_full_page(ask.or_stay(stay), window, cx)
        });
    }

    /// The communities were read again: if you're no longer in the one whose page is open, or
    /// don't help run it any more, the page goes, with what was asked on it. A dialog it opened
    /// goes too once you aren't there.
    pub(crate) fn mind_who_runs_it(&mut self, cx: &mut Context<Self>) {
        let Some(run) = self.run_panel() else {
            return;
        };
        let run = run.read(cx);
        let (id, name) = (run.workspace(), run.workspace_name().to_owned());
        let here = self.workspaces.iter().find(|w| w.id == id);
        let helps = |standing| pages::helps_run(standing, &self.client);
        let said = match here {
            None => format!("You're no longer in {name}"),
            Some(now) if helps(run.standing()) && !helps(now.standing) => {
                format!("You no longer help run {name}")
            }
            Some(_) => return,
        };
        let gone = here.is_none();
        if gone {
            self.drop_what_its_page_opened();
        }
        self.drop_full_page();
        self.show_toast(said, None, cx);
        cx.notify();
    }

    /// Your call at the foot of its list, with all its buttons, as it is at the foot of the
    /// sidebar. In a small window it's in the rail.
    pub(crate) fn render_call_on_full_page(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let there = self.has_full_page() && self.sidebar_is() == Sits::Beside;
        let call = there
            .then(|| self.render_call_on_bar(None, window, cx))
            .flatten();
        let t = self.theme;
        div()
            .when_some(call, |d, call| {
                let frame = crate::call_box::bar_frame(&t)
                    .debug_selector(|| "call-under-list".to_owned())
                    .child(call);
                d.p(Theme::space(2)).child(frame)
            })
            .into_any_element()
    }
}

/// Whether what was picked in ⌘K is somewhere the full page is over. A setting, a page that
/// runs the community, a dialog, and what only does something to your call or to YAPP leave it
/// open or take its place themselves.
pub(crate) fn leaves_full_page(picked: &SearchEvent) -> bool {
    match picked {
        SearchEvent::Open { .. } | SearchEvent::OpenPanel(_) | SearchEvent::OpenPerson(_) => true,
        SearchEvent::Run(command) => matches!(
            command,
            Command::YourPlace
                | Command::Activity
                | Command::Events
                | Command::Docs
                | Command::CatchUp
                | Command::Friends
                | Command::Requests
                | Command::StartRoom
                | Command::StartPrivateRoom
                | Command::Sounds
                | Command::OnlyPicture
                | Command::FoldCall
                | Command::GoToTile
                | Command::Sidebar
                | Command::Details
                | Command::StatusSentence
                | Command::InComposer(_)
        ),
        SearchEvent::TalkAside(_)
        | SearchEvent::OpenSetting(_)
        | SearchEvent::OpenRunning(_)
        | SearchEvent::Dismiss => false,
    }
}

#[cfg(test)]
mod run_tests;
#[cfg(test)]
mod tests;
