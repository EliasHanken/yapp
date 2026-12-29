//! Alone in a call you leave it by yourself after a while: client-core decides when
//! (`crates/client-core/src/alone.rs`). For the last half minute your bar says so, with a
//! way to stay; afterwards a line in its place says that you left and why, until you put
//! it away or are in a call again. Neither makes a sound or asks for your attention.

use std::time::Duration;

use gpui::{
    Context, Div, InteractiveElement as _, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Task, div, px,
};
use yapp_client_core::AloneBecause;

use crate::form;
use crate::icons::{Icon, icon};
use crate::shell::Shell;

/// What a screen reader says once: the seconds would be read out one by one.
const LEAVING: &str =
    "Nobody else is here. You leave the call within half a minute, unless you stay.";

fn leaving_line(left: Duration) -> String {
    let seconds = left.as_millis().div_ceil(1_000);
    let unit = if seconds == 1 { "second" } else { "seconds" };
    format!("Nobody else is here. You leave in {seconds} {unit}.")
}

fn left_line(because: AloneBecause, call: &str) -> String {
    let why = match because {
        AloneBecause::OthersLeft => "everyone else had left",
        AloneBecause::NobodyCame => "nobody else came",
    };
    format!("You left {call}, as {why}.")
}

#[cfg(test)]
mod shell_tests;

impl Shell {
    /// Voice changed: count the last seconds down, or take in that you left by yourself.
    pub(crate) fn follow_time_alone(&mut self, cx: &mut Context<Self>) {
        if self.client.left_alone().is_some() && self.client.voice_here().is_none() {
            // You weren't taken out of it.
            self.last_call.leaving();
        }
        if self.alone_ticker.is_none() && self.client.leaving_alone().is_some() {
            self.alone_ticker = Some(self.count_down(cx));
        }
    }

    /// Redraws as each second ends.
    fn count_down(&self, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                let left = this.update(cx, |this, cx| {
                    cx.notify();
                    let left = this.client.leaving_alone();
                    if left.is_none() {
                        this.alone_ticker = None;
                    }
                    left
                });
                let Ok(Some(left)) = left else { return };
                let to_the_next = Duration::from_nanos(left.subsec_nanos().into());
                cx.background_executor()
                    .timer(to_the_next + Duration::from_millis(5))
                    .await;
            }
        })
    }

    /// The same in one sentence that doesn't change by the second, for the rail.
    pub(crate) fn about_to_leave_alone(&self) -> Option<&'static str> {
        self.client.leaving_alone().map(|_| LEAVING)
    }

    /// In your bar, that you're about to leave the call you're alone in, and Stay. It has
    /// the place of all else the bar says of the call: this alone can't wait.
    pub(crate) fn render_leaving_alone(&self, cx: &mut Context<Self>) -> Option<Div> {
        let left = self.client.leaving_alone()?;
        let t = self.theme;
        let stay = form::link("voice-stay", "Stay", t.colors.accent_text, &t)
            .aria_label("Stay in the call")
            .on_click(cx.listener(|this, _, window, cx| {
                this.client.stay_alone();
                // Stay goes, and the keys were on it.
                this.focus_where_you_were(window, cx);
                cx.notify();
            }));
        Some(self.render_line("leaving-alone", leaving_line(left), LEAVING.into(), stay))
    }

    /// Where the call was in your bar, that you left it by yourself and why.
    pub(crate) fn render_left_alone(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let left = self.client.left_alone()?;
        let t = self.theme;
        let line = left_line(left.because, &self.room_name(left.channel));
        let seen = form::link("left-alone-seen", "OK", t.colors.accent_text, &t).on_click(
            cx.listener(|this, _, window, cx| {
                this.client.seen_left_alone();
                this.focus_where_you_were(window, cx);
                cx.notify();
            }),
        );
        let said = SharedString::from(&line);
        Some(
            div()
                .id("left-alone-note")
                .debug_selector(|| "left-alone-note".into())
                .flex()
                .gap(px(4.0))
                .pt(px(6.0))
                .pb(px(4.0))
                .pl(px(8.0))
                .child(icon(Icon::LeaveVoice, t.layout.icon, t.colors.muted))
                .child(self.render_line("left-alone", line, said, seen)),
        )
    }

    /// `line` over its one `action`: beside it, a long line would leave it no room.
    fn render_line(
        &self,
        name: &'static str,
        line: String,
        said: SharedString,
        action: Stateful<Div>,
    ) -> Div {
        let t = self.theme;
        div().flex_1().min_w_0().px(px(8.0)).child(
            div()
                .id(name)
                .debug_selector(move || name.into())
                .role(Role::Status)
                .aria_label(said)
                .flex()
                .flex_col()
                .items_start()
                .gap(px(2.0))
                .text_size(px(t.size.caption))
                .child(div().w_full().text_color(t.colors.text).child(line))
                .child(action),
        )
    }
}
