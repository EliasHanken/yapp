//! A new version, said over your bar at the bottom of the sidebar: which one, and the
//! button that gets it. In a call or a share it says what the restart waits for instead.
//! It can be put away until YAPP starts again; the dot on Settings stays, and Settings ›
//! About and updates has the same button.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};

use crate::icons::Icon;
use crate::settings::SettingsTab;
use crate::settings::find::Found;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::button::primary_button;
use crate::ui::icon_button::icon_button;
use crate::ui::problem::problem;
use crate::updates::{self, Waiting};

#[cfg(test)]
mod tests;

/// What the notice says of `waiting`.
fn says(waiting: &Waiting) -> String {
    match waiting {
        Waiting::Restart(v) => format!("Version {v} is ready"),
        Waiting::Download(v) => format!("Version {v} is out"),
    }
}

impl Shell {
    pub(crate) fn render_update_notice(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let updates = updates::updates(cx)?.read(cx);
        let Some(waiting) = updates.notice().cloned() else {
            // Put away with the keys on it: they stay in its place, where Enter does
            // nothing, and Tab goes on from there.
            let place = div()
                .id("update-notice-place")
                .track_focus(&self.update_notice);
            let held = self.update_notice.is_focused(window);
            return held.then(|| place.into_any_element());
        };
        let failed = updates.restart_error().map(str::to_owned);
        let t = self.theme;
        let c = t.colors;
        let words = says(&waiting);
        let blocked = matches!(waiting, Waiting::Restart(_))
            .then(|| self.restart_blocked())
            .flatten();
        let what_to_do = match (&waiting, blocked) {
            (_, Some(until)) => div()
                .id("update-notice-waits")
                .role(Role::Note)
                .aria_label(until)
                .text_size(px(t.size.caption))
                .text_color(c.muted)
                .child(until)
                .into_any_element(),
            (Waiting::Restart(_), None) => {
                primary_button("update-notice-restart", "Restart to update", true, &t)
                    .py(px(2.0))
                    .on_click(cx.listener(|this, _, window, cx| this.ask_to_restart(window, cx)))
                    .into_any_element()
            }
            (Waiting::Download(_), None) => {
                primary_button("update-notice-download", "Download", true, &t)
                    .py(px(2.0))
                    .on_click(|_, _, cx| cx.open_url(updates::DOWNLOAD_PAGE))
                    .into_any_element()
            }
        };
        let put_away = icon_button("update-notice-close", Icon::Close, "Put away", &t)
            .size(px(20.0))
            .on_click(cx.listener(Self::put_update_notice_away));
        let title = div()
            .id("update-notice-says")
            .role(Role::Status)
            .aria_label(words.clone())
            .flex_1()
            .min_w_0()
            .truncate()
            .text_size(px(t.size.small))
            .font_weight(FontWeight::SEMIBOLD)
            .child(words);
        let row = || {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(Theme::space(1))
        };
        // Beside a call's card there's little room, and no button to stand before the ×.
        let waits = blocked.is_some();
        let (first, second) = match waits {
            true => (row().child(title).child(put_away), row().child(what_to_do)),
            false => (row().child(title), row().child(what_to_do).child(put_away)),
        };
        Some(
            div()
                .id("update-notice")
                .role(Role::Group)
                .aria_label("New version")
                .debug_selector(|| "update-notice".to_owned())
                .flex_none()
                .mx(Theme::space(2))
                .mt(Theme::space(2))
                .px(px(6.0))
                .py(px(if waits { 3.0 } else { 6.0 }))
                .flex()
                .flex_col()
                .gap(px(if waits { 0.0 } else { 2.0 }))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(c.line)
                .bg(c.panel)
                .child(first)
                .child(second)
                .when_some(failed, |d, why| {
                    d.child(problem(why, &t).text_size(px(t.size.caption)))
                })
                .into_any_element(),
        )
    }

    fn put_update_notice_away(
        &mut self,
        pressed: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(updates) = updates::updates(cx) {
            updates.update(cx, |u, _| u.put_notice_away());
        }
        if pressed.is_keyboard() {
            window.focus(&self.update_notice, cx);
        }
        cx.notify();
    }

    /// Why "Restart to update" waits now, if it does.
    pub(crate) fn restart_blocked(&self) -> Option<&'static str> {
        updates::restart_blocked(self.client.call_state(), &self.client.screen_share())
    }

    /// "Restart to update", wherever it's pressed: it asks first if a voice message would
    /// be lost.
    pub(crate) fn ask_to_restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.before_quitting(window, cx, |this, cx| this.restart_to_update(cx));
    }

    /// "Check for updates" from ⌘K, where the answer shows.
    pub(crate) fn check_for_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(updates) = updates::updates(cx) {
            updates.update(cx, |u, _| u.check_now());
        }
        self.open_setting(Found::on(SettingsTab::About, "Updates"), window, cx);
    }
}
