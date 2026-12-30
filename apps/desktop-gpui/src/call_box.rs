//! The box at the foot of every sidebar while there's something for it: your call, with its
//! buttons, and what you play (docs/plans/2026-12-29-for-you.md, slice 4). Without either
//! there's no box. Under it, in a community you help run, is the way to where you do that.

use gpui::{
    AnyElement, Context, Div, Hsla, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use yapp_client_core::ConnectionState;

use crate::icons::{Icon, icon};
use crate::running::pages;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::pill;
use crate::ui::row::Row;

/// The frame's padding.
const INSET: f32 = 3.0;

impl Shell {
    /// Your call as the box has it; one you left by yourself has its place until you've seen
    /// that.
    ///
    /// `live` is what else there is of a call that isn't on screen.
    pub(crate) fn render_call_on_bar(
        &self,
        live: Option<AnyElement>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        (self.render_voice_bar(live, window, cx)).or_else(|| self.render_left_alone(cx))
    }

    /// The box, for the foot of a sidebar: your call and what you play, while there's either.
    pub(crate) fn render_your_call(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let live = self.render_live_call(window, cx);
        let call = self.render_call_on_bar(live, window, cx);
        let playing = self.render_playing(cx);
        let any = call.is_some() || playing.is_some();
        any.then(|| {
            let frame = bar_frame(&self.theme).children(call).children(playing);
            div()
                .debug_selector(|| "your-call".into())
                .flex_none()
                .p(Theme::space(2))
                .child(frame)
        })
    }

    /// "Run Tidepool", with how many reports wait, for those who help with that.
    pub(crate) fn render_run_row(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ix = self.ws_ix;
        let ws = self.workspaces.get(ix).filter(|_| !self.fixture)?;
        if !pages::helps_run(ws.standing, &self.client) {
            return None;
        }
        let t = self.theme;
        let label = format!("Run {}", ws.name);
        let waiting = self.client.open_reports(ws.id);
        let says = match waiting {
            0 => label.clone(),
            1 => format!("{label}, 1 report waiting"),
            n => format!("{label}, {n} reports waiting"),
        };
        let mut row = Row::new("run-community", label).lead(icon(
            Icon::Settings,
            t.layout.icon,
            t.colors.muted,
        ));
        if let Some(n) = crate::unread::badge(waiting) {
            row = row.end(pill::count(n, pill::Count::Mentions, &t));
        }
        let row = row
            .build(&t)
            .role(Role::Button)
            .aria_label(SharedString::from(says))
            .debug_selector(|| "run-community".into())
            .track_focus(&self.sidebar.run)
            .on_click(cx.listener(move |this, _, window, cx| this.run_from_first(ix, window, cx)));
        Some(
            div()
                .flex_none()
                .p(Theme::space(2))
                .border_t_1()
                .border_color(t.colors.line)
                .child(row)
                .into_any_element(),
        )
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
