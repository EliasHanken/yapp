//! What stands over you in the box at the foot of every sidebar (`profile_bar.rs`): your
//! call, with who's in it (`call_faces.rs`) and its buttons, and what you play
//! (docs/plans/2026-12-29-for-you.md, slice 4). Without either there's only you.

use gpui::{
    AnyElement, Context, Div, Hsla, InteractiveElement as _, ParentElement as _, Stateful,
    Styled as _, Window, div, px,
};
use yapp_client_core::ConnectionState;

use crate::shell::Shell;
use crate::theme::Theme;
use crate::voice::CallBox;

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
}

/// The bar's frame.
pub(crate) fn bar_frame(t: &Theme) -> Div {
    let c = t.colors;
    div()
        .relative()
        .flex()
        .flex_col()
        .p(px(INSET))
        .rounded(px(t.radius.xl))
        .border_1()
        .border_color(c.line)
        .bg(c.panel)
        .shadow_sm()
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
