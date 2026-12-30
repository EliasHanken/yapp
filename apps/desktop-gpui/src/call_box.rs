//! The box at the foot of every sidebar while there's something for it: your call, with its
//! buttons, and what you play (docs/plans/2026-12-29-for-you.md, slice 4). Without either
//! there's no box. Under it, in a community you help run, is the way to where you do that.

use gpui::{
    AnyElement, Context, Div, Hsla, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::ConnectionState;
use yapp_client_core::call::YourCamera;

use crate::call_bar::Button;
use crate::call_menu::MenuFrom;
use crate::camera::camera_shown;

use crate::icons::{Icon, icon};
use crate::running::pages;
use crate::shell::Shell;
use crate::sidebar::Sits;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::look::Look;
use crate::ui::pill;
use crate::ui::row::Row;
use crate::ui::tooltip::Tooltip;

#[cfg(test)]
mod tests;

/// The frame's padding.
const INSET: f32 = 3.0;
/// How wide the arrow beside the camera is. The two together are as wide as each button
/// beside them, and the camera keeps an icon button's width.
const ARROW: f32 = 18.0;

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

    /// The camera among the box's buttons, as wide as each of them: it turns yours on and
    /// off, and the arrow beside it opens the camera's menu (`call_menu.rs`), as a right-click
    /// or ⇧F10 on the camera does.
    pub(crate) fn render_camera_in_box(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (camera, menu) = self.box_camera(cx)?;
        let arrow = self
            .has_choices(Button::Camera)
            .then(|| self.render_camera_arrow(cx));
        Some(
            in_the_row(camera)
                .debug_selector(|| "voice-bar-camera-place".into())
                .relative()
                .children(arrow)
                .children(menu),
        )
    }

    /// The camera in the rail, while others see it: there's no room for the arrow.
    pub(crate) fn render_camera_in_rail(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.client.camera() == YourCamera::Off {
            return None;
        }
        let (camera, menu) = self.box_camera(cx)?;
        Some(div().relative().child(camera).children(menu))
    }

    /// Whether the camera is in the box or the rail now.
    pub(crate) fn camera_beside_the_page(&self) -> bool {
        self.camera_action(camera_shown()).is_some()
            && !self.picture_alone()
            && (self.sidebar_is() != Sits::Away || self.client.camera() != YourCamera::Off)
    }

    /// The camera button, and its menu while that's open.
    fn box_camera(&self, cx: &mut Context<Self>) -> Option<(Stateful<Div>, Option<AnyElement>)> {
        let from = MenuFrom::BoxCamera;
        let button = self.camera_button_in("voice-bar-camera", cx)?;
        Some(match self.has_choices(Button::Camera) {
            true => (
                self.opens_choices(from, button, cx),
                self.render_call_menu(from, &[], cx),
            ),
            false => (button, None),
        })
    }

    fn render_camera_arrow(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        const SAYS: &str = "Camera and blur";
        let from = MenuFrom::BoxCamera;
        let t = self.theme;
        let c = t.colors;
        let open = self.call_bar.menu.open_for() == Some(from);
        let paint = Look::open(open).paint(&c);
        div()
            .id("voice-bar-camera-choices")
            .debug_selector(|| "voice-bar-camera-choices".into())
            .role(Role::Button)
            .aria_label(SAYS)
            .aria_expanded(open)
            .map(reachable)
            .tooltip(Tooltip::builder(SAYS, t))
            .flex_none()
            .w(px(ARROW))
            .h(px(t.layout.icon_button))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(gpui::transparent_black())
            .when_some(paint.fill, |d, fill| d.bg(fill))
            .when(!open, |d| d.hover(|s| s.bg(c.hover)))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .cursor_pointer()
            // The menu opens over it.
            .child(icon(Icon::Fold, 12.0, paint.ink))
            .on_click(cx.listener(move |this, click, window, cx| {
                this.press_choices(from, click, window, cx)
            }))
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

/// `button` in its place in the box's row of buttons. The places are equally wide, and it
/// fills its own but for what's added beside it.
pub(crate) fn in_the_row(button: Stateful<Div>) -> Div {
    let button = button.w_auto().flex_1();
    div().flex().flex_1().min_w_0().child(button)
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
