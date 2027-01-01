//! What stands over you in the box at the foot of every sidebar (`profile_bar.rs`): your
//! call, with who's in it (`call_faces.rs`) and its buttons, and what you play
//! (docs/plans/2026-12-29-for-you.md, slice 4). Without either there's only you.

use gpui::{
    AnyElement, Context, Div, Hsla, InteractiveElement as _, ParentElement as _, Stateful,
    Styled as _, Window, div, px,
};
use yapp_client_core::ConnectionState;
use yapp_client_core::call::YourCamera;

use crate::call_bar::Button;
use crate::call_menu::MenuFrom;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::theme::contrast::over;
use crate::voice::CallBox;

#[cfg(test)]
mod tests;

/// The frame's padding.
pub(crate) const INSET: f32 = 3.0;

impl Shell {
    /// Your call as the box has it; one you left by yourself has its place until you've seen
    /// that.
    ///
    /// `live` is who's in it, and what else there is of a call that isn't on screen.
    pub(crate) fn render_call_on_bar(
        &self,
        place: CallBox,
        live: Option<AnyElement>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        (self.render_voice_bar(place, live, window, cx)).or_else(|| self.render_left_alone(cx))
    }

    /// What's in the box: your call and what you play, while there's either.
    pub(crate) fn render_call_rows(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let live = self.render_live_call(window, cx);
        let call = self.render_call_on_bar(CallBox::Sidebar, live, window, cx);
        let playing = self.render_playing(cx);
        let any = call.is_some() || playing.is_some();
        any.then(|| {
            div()
                .debug_selector(|| "your-call".into())
                .flex()
                .flex_col()
                .children(call)
                .children(playing)
        })
    }

    /// Whether the box at `place` has `button`. In short the camera and your screen are there
    /// while the others get something from them.
    fn is_in_box(&self, place: CallBox, button: Button) -> bool {
        let short = place == CallBox::SettingsInShort;
        match button {
            Button::Camera => !short || self.client.camera() != YourCamera::Off,
            Button::Screen => !short || self.your_sign().is_some(),
            _ => true,
        }
    }

    /// The quick settings of one of the box's buttons, for the box's frame: right over all of
    /// it, so nothing in it is covered, and going from one to the next moves nothing.
    pub(crate) fn render_box_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let from = self.call_bar.menu.open_for();
        let from = from.filter(|from| matches!(from, MenuFrom::Box(_)))?;
        self.render_call_menu(from, &[], cx)
    }

    /// The box's buttons and what's `last` among them, all equally wide.
    pub(crate) fn render_box_buttons(
        &self,
        place: CallBox,
        last: Option<Stateful<Div>>,
        cx: &mut Context<Self>,
    ) -> Div {
        let all = [
            Button::Microphone,
            Button::Headphones,
            Button::Camera,
            Button::Screen,
        ];
        let buttons = all.into_iter().filter(|b| self.is_in_box(place, *b));
        let buttons = buttons.filter_map(|b| self.render_quick(MenuFrom::Box(b), cx));
        let buttons: Vec<_> = (buttons.chain(last))
            .map(|button| button.w_auto().flex_1())
            .collect();
        div()
            .debug_selector(|| "voice-bar-buttons".to_owned())
            .flex()
            // Room for the keyboard's ring, 4 px around a button.
            .gap(px(5.0))
            .px(px(5.0))
            .py(px(4.0))
            .children(buttons)
    }

    /// Whether `button` is among your call's in the rail: the camera is while others see it.
    pub(crate) fn is_in_rail(&self, button: Button) -> bool {
        match button {
            Button::Microphone => true,
            Button::Camera => self.client.camera() != YourCamera::Off,
            _ => false,
        }
    }
}

/// What the bar lies on, as one colour: a mark's rim and the corners of a picture need it.
pub(crate) fn bar_ground(t: &Theme) -> Hsla {
    over(t.colors.fill, t.colors.sidebar).into()
}

/// The bar's frame: a sheet of its own on the sidebar, without a line around it.
pub(crate) fn bar_frame(t: &Theme) -> Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .p(px(INSET))
        .rounded(px(t.radius.xl))
        .bg(bar_ground(t))
}

/// What's said of a `connection` that isn't there, and in which colour.
pub(crate) fn connection_words(connection: &ConnectionState, t: &Theme) -> Option<(String, Hsla)> {
    let c = t.colors;
    match connection {
        ConnectionState::Online => None,
        ConnectionState::Connecting => Some(("Connecting…".to_owned(), c.muted)),
        ConnectionState::Offline { retry_in_ms } => {
            let seconds = retry_in_ms.div_ceil(1000);
            Some((format!("Offline · retrying in {seconds} s"), c.warning))
        }
        ConnectionState::AuthExpired => Some(("Session expired".to_owned(), c.danger)),
    }
}
