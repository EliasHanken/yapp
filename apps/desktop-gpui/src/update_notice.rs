//! A new version, said at the foot of every sidebar, over your call: which one, and the
//! button that gets it. In a call or a share that's a restart for when it ends. What comes of
//! the button is said here too (`restarting.rs`).
//! It can be put away until YAPP starts again; the dots on your picture and on Settings stay, and Settings ›
//! About and updates has the same button.

use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};

use crate::icons::Icon;
use crate::settings::SettingsTab;
use crate::settings::find::Found;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::button::{primary_button, secondary_button};
use crate::ui::icon_button::icon_button;
use crate::ui::problem::problem;
use crate::updates::{self, RestartOffer, RestartPress, TAKE_BACK, Waiting};

#[cfg(test)]
pub(crate) mod tests;

/// What the notice says of `waiting`.
fn says(waiting: &Waiting) -> String {
    match waiting {
        Waiting::Restart(v) => format!("Version {v} is ready"),
        Waiting::Download(v) => format!("Version {v} is out"),
    }
}

/// The button of the restart, here and in Settings: the main one while it's what gets you the
/// version, a quiet one where it can wait.
pub(crate) fn restart_button(id: &'static str, offer: RestartOffer, t: &Theme) -> Stateful<Div> {
    let button = match offer.press {
        Some(RestartPress::WhenCallEnds | RestartPress::TakeBack) => {
            secondary_button(id, offer.button, t)
        }
        press => primary_button(id, offer.button, press.is_some(), t),
    };
    button.debug_selector(move || id.to_owned())
}

/// Whether `click` was for `press`. The second half of a double click isn't for what the first
/// one put in the button's place.
pub(crate) fn meant(press: RestartPress, click: &ClickEvent) -> bool {
    match press {
        RestartPress::Now | RestartPress::WhenCallEnds => true,
        RestartPress::Anyway | RestartPress::TakeBack => click.click_count() == 1,
    }
}

impl Shell {
    pub(crate) fn render_update_notice(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // Nothing is restarted now, so nothing offers it.
        if self.signing_out {
            return None;
        }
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
        let in_a_call = self.restart_has_to_wait();
        let offer =
            matches!(waiting, Waiting::Restart(_)).then(|| updates.restart_offer(in_a_call));
        let t = self.theme;
        let c = t.colors;
        let says_restart = offer.and_then(|o| o.says);
        let words = says_restart.map_or_else(|| says(&waiting), str::to_owned);
        // Read out too while the button says it, which a screen reader may not notice.
        let spoken = match offer {
            Some(o) if o.press.is_none() => format!("{words}. {}", o.button),
            _ => words.clone(),
        };
        // Two of them fit beside each other in the narrowest sidebar.
        let small = |button: Stateful<Div>| {
            (button.px(Theme::space(2)).py(px(2.0))).text_size(px(t.size.small))
        };
        let button = match offer {
            Some(offer) => restart_button("update-notice-restart", offer, &t)
                .map(small)
                .when_some(offer.press, |b, press| {
                    b.on_click(cx.listener(move |this, click, window, cx| {
                        if meant(press, click) {
                            this.restart_pressed(press, window, cx)
                        }
                    }))
                })
                .into_any_element(),
            None => primary_button("update-notice-download", "Download", true, &t)
                .py(px(2.0))
                .on_click(|_, _, cx| cx.open_url(updates::DOWNLOAD_PAGE))
                .into_any_element(),
        };
        let take_back = offer.is_some_and(|o| o.may_take_back).then(|| {
            secondary_button("update-notice-cancel", TAKE_BACK, &t)
                .debug_selector(|| "update-notice-cancel".to_owned())
                .map(small)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.restart_pressed(RestartPress::TakeBack, window, cx)
                }))
        });
        // While a restart is on its way it's said here, so it stays.
        let put_away = (!updates.restart_asked()).then(|| {
            icon_button("update-notice-close", Icon::Close, "Put away", &t)
                .size(px(20.0))
                .on_click(cx.listener(Self::put_update_notice_away))
        });
        let title = div()
            .id("update-notice-says")
            .role(Role::Status)
            .aria_label(spoken)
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
        // Beside a call's card there's little room.
        let tight = offer.is_some() && in_a_call;
        let (first, second) = match tight {
            true => (row().child(title).children(put_away), row().child(button)),
            false => (row().child(title), row().child(button).children(put_away)),
        };
        let second = second.children(take_back);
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
                .py(px(if tight { 3.0 } else { 6.0 }))
                .flex()
                .flex_col()
                .gap(px(if tight { 0.0 } else { 2.0 }))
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

    /// "Check for updates" from ⌘K, where the answer shows.
    pub(crate) fn check_for_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(updates) = updates::updates(cx) {
            updates.update(cx, |u, _| u.check_now());
        }
        self.open_setting(Found::on(SettingsTab::About, "Updates"), window, cx);
    }
}
