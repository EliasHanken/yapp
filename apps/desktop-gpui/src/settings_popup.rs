//! Your settings lie over the app, which stays in sight around them. They're one of the dialogs
//! ([`ModalKind::Settings`]), but any other goes over them and leads back to them, and so do a
//! call that rings and what your call's buttons open.
//!
//! What's under them is as you left it: the channel at its message, what you'd written, the
//! thread or the page that was open. Going anywhere else (⌘K, a workspace's keys, a
//! notification) puts them away; what would be lost by that asks first, as closing them does.
//! Your call goes on at the foot of their list, with Mute and Leave.

use std::cell::Cell;

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable as _, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Styled as _, Window, div, prelude::FluentBuilder as _,
    px,
};

use crate::confirm::Confirmation;
use crate::paged::{self, Paged};
use crate::palette::Command;
use crate::search::SearchEvent;
use crate::settings::SettingsPanel;
use crate::shell::{Modal, ModalKind, Shell};
use crate::theme::Theme;
use crate::voice::CallBox;

/// The keys in what lies over a large dialog and wants an answer.
pub(crate) struct Cards {
    /// The calls that ring.
    pub(crate) rings: FocusHandle,
    /// You were moved, your call was lost, or an edit was.
    pub(crate) notices: FocusHandle,
    /// What you ask a bot aloud.
    pub(crate) ask: FocusHandle,
}

impl Cards {
    pub(crate) fn new(cx: &App) -> Cards {
        Cards {
            rings: cx.focus_handle(),
            notices: cx.focus_handle(),
            ask: cx.focus_handle(),
        }
    }

    fn all(&self) -> [FocusHandle; 3] {
        [self.rings.clone(), self.notices.clone(), self.ask.clone()]
    }
}

/// In a window lower than this, your call under the list is in short, so the pages have room.
const LOW: f32 = 480.0;

impl Shell {
    /// Your settings, while they're open: also under a dialog that was opened over them.
    pub(crate) fn settings_popup(&self) -> Option<Entity<SettingsPanel>> {
        let mut dialogs = self.open_dialogs();
        let settings = dialogs.find(|modal| modal.is(ModalKind::Settings))?;
        settings.shows::<SettingsPanel>()
    }

    /// Whether another dialog than the settings is open.
    pub(crate) fn has_dialog(&self) -> bool {
        self.has_modal() && !self.modal_is(ModalKind::Settings)
    }

    /// Whether the open dialog is one of the two large ones: your settings, or the page that
    /// runs a community. Cards that want an answer lie over those.
    pub(crate) fn cards_lie_over_the_dialog(&self) -> bool {
        self.open_dialogs().next().is_some_and(Modal::is_large)
    }

    /// Where Tab goes round while such a one is open, itself first ([`form::step_focus_round`]).
    pub(crate) fn round_of_the_large(&self, cx: &App) -> Option<Vec<FocusHandle>> {
        let settings = self.settings_panel().map(|panel| panel.focus_handle(cx));
        let large = settings.or_else(|| self.run_panel().map(|panel| panel.focus_handle(cx)))?;
        Some(std::iter::once(large).chain(self.cards.all()).collect())
    }

    /// Have Tab in `panel` go on to the cards over it.
    pub(crate) fn reach_cards_from<V: Paged>(&self, panel: &Entity<V>, cx: &mut Context<Self>) {
        let over = self.cards.all().into();
        panel.update(cx, |panel, _| panel.frame_mut().over = over);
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

    /// Before each draw: what got its keys back from the settings has them like anything else
    /// once it was drawn.
    pub(crate) fn settle_settings(&mut self, window: &Window) {
        self.back_from_settings
            .take_if(|keys| keys.is_rendered(window) || !keys.is_focused(window));
    }

    /// Something else was opened under them. They stay if something in them would be lost: only
    /// [`Self::leave_settings_then`] can ask.
    pub(crate) fn put_settings_away(&mut self, cx: &mut Context<Self>) {
        let Some(settings) = self.settings_popup() else {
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
        let Some(settings) = self.settings_popup() else {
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
            if let Some(settings) = this.settings_popup() {
                settings.update(cx, |settings, cx| settings.forget_uncopied(cx));
            }
            if let Some(go) = go.take() {
                this.leave_settings_then(window, cx, go);
            }
        });
        self.ask(ask.or_stay(stay), window, cx);
    }

    /// The box of your call that you use now, as [`Self::uses_box`] says of each.
    pub(crate) fn box_in_use(&self, window: &Window) -> CallBox {
        match self.settings_popup() {
            Some(_) => box_in_settings(window),
            None => CallBox::Sidebar,
        }
    }

    /// Your call at the foot of the settings' list, as it is at the foot of the sidebar, which
    /// they lie over. In a small window it's in short.
    pub(crate) fn render_call_in_settings(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let call = self.render_call_on_bar(box_in_settings(window), None, window, cx);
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

/// How much of your call there's room for at the foot of the settings' list.
fn box_in_settings(window: &Window) -> CallBox {
    let room = window.viewport_size();
    match paged::is_narrow(room) || room.height < px(LOW) {
        true => CallBox::SettingsInShort,
        false => CallBox::Settings,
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
