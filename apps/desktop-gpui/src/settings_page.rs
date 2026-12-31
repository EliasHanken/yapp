//! Your settings have the place of the sidebar and the page (#944): the rail stays, and so does
//! your call. They're kept as the dialogs are ([`ModalKind::Settings`]), so all that waits for
//! those waits for them, but they're drawn where a page is, and any other dialog goes over them
//! and leads back to them.
//!
//! What's under them is as you left it: the channel at its message, what you'd written, the
//! thread or the page that was open. Going anywhere else (the rail, ⌘K, a notification) puts
//! them away; what would be lost by that asks first, as closing them does.

use std::cell::Cell;

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable as _, InteractiveElement as _,
    IntoElement as _, ParentElement as _, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder as _,
};

use crate::activity::FOR_YOU;
use crate::confirm::Confirmation;
use crate::paged::Paged as _;
use crate::palette::Command;
use crate::search::SearchEvent;
use crate::settings::SettingsPanel;
use crate::shell::{ModalKind, Shell};
use crate::sidebar::Sits;
use crate::theme::Theme;
use crate::voice::CallBox;

impl Shell {
    /// Your settings, while they're open: also under a dialog that was opened over them.
    pub(crate) fn settings_page(&self) -> Option<Entity<SettingsPanel>> {
        let mut dialogs = self.open_dialogs();
        let settings = dialogs.find(|modal| modal.is(ModalKind::Settings))?;
        settings.shows::<SettingsPanel>()
    }

    /// Whether a dialog is over the window; the settings are a page.
    pub(crate) fn has_dialog(&self) -> bool {
        self.has_modal() && !self.modal_is(ModalKind::Settings)
    }

    /// What had the keys, for when the settings close: what you write in, or what you came
    /// from by the keyboard. A button that was clicked had them only to be pressed.
    pub(crate) fn keys_before_settings(
        &self,
        window: &mut Window,
        cx: &App,
    ) -> Option<FocusHandle> {
        let keys = window.focused(cx).filter(|keys| *keys != self.focus)?;
        let writing = self.writing_somewhere(window, cx);
        (writing || window.last_input_was_keyboard()).then_some(keys)
    }

    /// Before each draw: the settings know where they lead back to, and what got its keys back
    /// from them has them like anything else once it was drawn.
    pub(crate) fn settle_settings(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.back_from_settings
            .take_if(|keys| keys.is_rendered(window) || !keys.is_focused(window));
        if let Some(settings) = self.settings_page() {
            let (to, call) = (self.under_the_settings(), self.sections.call.clone());
            settings.update(cx, |settings, cx| settings.leads_back(to, call.into(), cx));
            if let Some(open) = &self.friends {
                open.page.update(cx, |page, _| page.rooms_out_of_sight());
            }
        }
    }

    /// What the settings are over, by name.
    fn under_the_settings(&self) -> SharedString {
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

    /// Something else has the page now. They stay if something in them would be lost: only
    /// [`Self::leave_settings_then`] can ask.
    pub(crate) fn put_settings_away(&mut self, cx: &mut Context<Self>) {
        let Some(settings) = self.settings_page() else {
            return;
        };
        if settings.read(cx).loses(cx).is_none() {
            self.drop_settings();
            cx.notify();
        }
    }

    /// Leave the settings if they're open, and do `go`: at once, or once you've said so if
    /// something in them would be lost.
    pub(crate) fn leave_settings_then(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        go: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(settings) = self.settings_page() else {
            return go(self, window, cx);
        };
        let Some((ask, stay)) = settings.read(cx).loses(cx) else {
            // The keys are where you write, for `go` to take them further.
            let had_keys = settings.focus_handle(cx).contains_focused(window, cx);
            self.drop_settings();
            if had_keys {
                self.focus_where_you_were(window, cx);
            }
            cx.notify();
            return go(self, window, cx);
        };
        settings.update(cx, |settings, cx| settings.asked_to_leave(cx));
        let go = Cell::new(Some(go));
        let ask = Confirmation::new(ask, cx, move |this: &mut Self, window, cx| {
            if let Some(settings) = this.settings_page() {
                settings.update(cx, |settings, cx| settings.forget_uncopied(cx));
            }
            if let Some(go) = go.take() {
                this.leave_settings_then(window, cx, go);
            }
        });
        self.ask(ask.or_stay(stay), window, cx);
    }

    /// Your call at the foot of the settings' list, with all its buttons, as it is at the foot
    /// of the sidebar. In a small window it's in the rail.
    pub(crate) fn render_call_in_settings(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let there = self.settings_page().is_some() && self.sidebar_is() == Sits::Beside;
        let call = there
            .then(|| self.render_call_on_bar(CallBox::Settings, None, window, cx))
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

/// Whether what was picked in ⌘K is somewhere the settings are over. A setting, a dialog, and
/// what only does something to your call or to YAPP leave them open.
pub(crate) fn leaves_settings(picked: &SearchEvent) -> bool {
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
mod tests;
