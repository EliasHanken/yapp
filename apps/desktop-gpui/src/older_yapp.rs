//! What an older YAPP shows where a newer one was used before it: that your messages are safe,
//! and the ways to a newer one. It can't read what the newer one saved, and leaves it alone.
//!
//! It comes at the start, or when somebody signs in to an account that a newer one kept here.

use gpui::{
    Context, FocusHandle, Focusable, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, prelude::FluentBuilder as _, px,
};

use crate::form;
use crate::shell::Quit;
use crate::theme::Theme;
use crate::ui::button::{primary_button, secondary_button};
use crate::ui::problem::{alert, outcome, problem};
use crate::update_notice::restart_button;
use crate::updates::{self, DOWNLOAD_PAGE, RestartPress, Waiting};

#[cfg(test)]
mod tests;

const TITLE: &str = "This is an older YAPP";
/// Quitting comes first: while this one runs, starting the newer one only brings this one to
/// the front (`yapp-single-instance`).
const WHAT_TO_DO: &str = "A newer YAPP was used on this computer before, and this one can't open \
                          what it saved. Your messages are safe. Quit this YAPP and open the \
                          newer one. If you can't find it, download the newest.";

pub(crate) struct OlderYapp {
    focus: FocusHandle,
    _updates: Option<Subscription>,
}

impl Focusable for OlderYapp {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl OlderYapp {
    pub(crate) fn new(cx: &mut Context<Self>) -> OlderYapp {
        // The updater keeps nothing a newer YAPP saves another way, so it works here too. Now,
        // and not in a minute: there's nothing else to wait for.
        let updates = updates::updates(cx);
        if let Some(updates) = &updates {
            updates.update(cx, |u, _| u.check_now());
        }
        OlderYapp {
            focus: cx.focus_handle(),
            _updates: updates.map(|updates| cx.observe(&updates, |_, _, cx| cx.notify())),
        }
    }

    /// There's nothing to save first: no account is open.
    fn restart(cx: &mut Context<Self>) {
        if let Some(updates) = updates::updates(cx) {
            updates.update(cx, |u, cx| {
                if u.begin_restart() {
                    u.restart(cx);
                }
            });
        }
    }
}

impl Render for OlderYapp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = crate::appearance::theme(window, cx);
        let updates = updates::updates(cx);
        let updates = updates.as_ref().map(|updates| updates.read(cx));
        let on_its_way = updates.and_then(|u| u.gets_one());
        let failed = updates.and_then(|u| u.restart_error().map(str::to_owned));
        let ready = updates.filter(|u| matches!(u.waiting(), Some(Waiting::Restart(_))));
        let restart = ready.map(|u| {
            let offer = u.restart_offer(false);
            restart_button("older-yapp-restart", offer, &t)
                .when(offer.press == Some(RestartPress::Now), |b| {
                    b.on_click(cx.listener(|_, _, _, cx| Self::restart(cx)))
                })
        });
        let download = match &restart {
            None => primary_button("older-yapp-download", "Download YAPP", true, &t),
            Some(_) => secondary_button("older-yapp-download", "Download YAPP", &t),
        };
        let words = alert(format!("{TITLE}. {WHAT_TO_DO}"))
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(
                div()
                    .id("older-yapp-title")
                    .role(Role::Heading)
                    .aria_label(TITLE)
                    .text_size(px(t.size.title))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(TITLE),
            )
            .child(div().text_color(t.colors.muted).child(WHAT_TO_DO));
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p(Theme::space(6))
            .child(
                form::trap_focus(div().id("older-yapp"), &self.focus)
                    .role(Role::Group)
                    .aria_label(TITLE)
                    .debug_selector(|| "older-yapp".to_owned())
                    .w_full()
                    .max_w(px(420.0))
                    .flex()
                    .flex_col()
                    .gap(Theme::space(4))
                    .child(words)
                    .children(on_its_way.map(|line| outcome(Ok(line), &t)))
                    .children(failed.map(|why| problem(why, &t)))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(Theme::space(2))
                            .children(restart)
                            .child(download.on_click(|_, _, cx| cx.open_url(DOWNLOAD_PAGE)))
                            .child(
                                secondary_button("older-yapp-quit", "Quit YAPP", &t).on_click(
                                    |_, window, cx| window.dispatch_action(Box::new(Quit), cx),
                                ),
                            ),
                    ),
            )
    }
}
