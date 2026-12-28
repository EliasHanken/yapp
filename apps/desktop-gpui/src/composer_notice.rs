//! What shows under the composer when something didn't work: a problem, which stays
//! until it's dismissed, replaced, or you send or move to another channel; or a wait for
//! a limit, which counts down and then clears itself.

use std::time::{Duration, Instant};

use gpui::accesskit::Live;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement as _, Styled, div, px,
};
use yapp_client_core::ClientError;
use yapp_client_core::error::MAX_RETRY_AFTER_S;
use yapp_protocol::http::RateLimitKind;

use crate::composer::ComposeTarget;
use crate::errors;
use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::icon_button::icon_button;
use crate::ui::problem::alert;
use crate::ui::say;

/// The line under the composer when something didn't work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ComposerNotice {
    /// Something failed, in a sentence.
    Problem(String),
    /// A limit was reached: what was limited, and until when.
    Wait {
        limit: Option<RateLimitKind>,
        until: Instant,
    },
}

impl ComposerNotice {
    /// The notice for `e`, which failed at `now`. `what` says what didn't happen ("Not
    /// sent"); a wait leaves it out, since it says itself what was limited.
    pub(crate) fn failed(what: Option<&str>, e: &ClientError, now: Instant) -> Self {
        if let ClientError::RateLimited {
            retry_after_s,
            limit,
        } = e
        {
            // Held to a day here too: the error may not have come from a server reply.
            let wait = Duration::from_secs((*retry_after_s).min(MAX_RETRY_AFTER_S));
            return ComposerNotice::Wait {
                limit: *limit,
                until: now.checked_add(wait).unwrap_or(now),
            };
        }
        let why = errors::user_message(e, "the server");
        ComposerNotice::Problem(match what {
            Some(what) => format!("{what}: {why}"),
            None => why,
        })
    }

    /// The line to show at `now`; none once a wait is over.
    pub(crate) fn line(&self, now: Instant) -> Option<String> {
        match self {
            ComposerNotice::Problem(text) => Some(text.clone()),
            ComposerNotice::Wait { limit, until } => {
                let left = until.checked_duration_since(now).filter(|d| !d.is_zero())?;
                Some(format!(
                    "{}. Try again in {}.",
                    errors::what_is_limited(*limit),
                    errors::wait_clock(left)
                ))
            }
        }
    }

    /// Whether this is a wait for a limit (drawn as a notice, not an error).
    pub(crate) fn is_wait(&self) -> bool {
        matches!(self, ComposerNotice::Wait { .. })
    }

    /// How long after `now` the line changes by itself: a wait's next second. None for
    /// a problem, or a wait that's over.
    pub(crate) fn next_change(&self, now: Instant) -> Option<Duration> {
        let ComposerNotice::Wait { until, .. } = self else {
            return None;
        };
        let left = until.checked_duration_since(now).filter(|d| !d.is_zero())?;
        // The clock rounds up, so it ticks when the time left crosses a whole second.
        let into_second = Duration::from_nanos(u64::from(left.subsec_nanos()));
        Some(if into_second.is_zero() {
            Duration::from_secs(1)
        } else {
            into_second
        })
    }

    /// Whether it still applies in another channel: a limit is on you, wherever you
    /// are; a problem was about the channel it happened in.
    pub(crate) fn outlives_channel(&self) -> bool {
        self.is_wait()
    }
}

impl Shell {
    /// Show `text` under the composer, until it's dismissed or replaced.
    pub(crate) fn show_problem(&mut self, text: impl Into<String>) {
        self.composer_notice = Some(ComposerNotice::Problem(text.into()));
        self.notice_ticker = None;
    }

    /// Show `text` under `target`'s composer: the channel's notice line, or the
    /// thread's own.
    pub(crate) fn show_problem_in(&mut self, target: ComposeTarget, text: impl Into<String>) {
        match (target, self.thread.as_mut()) {
            (ComposeTarget::Thread, Some(panel)) => panel.error = Some(text.into()),
            _ => self.show_problem(text),
        }
    }

    /// Clear what's said under `target`'s composer.
    pub(crate) fn drop_problem_in(&mut self, target: ComposeTarget) {
        match (target, self.thread.as_mut()) {
            (ComposeTarget::Thread, Some(panel)) => panel.error = None,
            _ => self.drop_problem(),
        }
    }

    /// Show that `e` happened under `target`'s composer: `what` says what didn't.
    pub(crate) fn show_failure_in(
        &mut self,
        target: ComposeTarget,
        what: &str,
        e: &ClientError,
        cx: &mut Context<Self>,
    ) {
        match target {
            ComposeTarget::Thread => self.show_problem_in(target, format!("{what}: {e}")),
            ComposeTarget::Channel => self.show_failure(Some(what), e, cx),
        }
    }

    /// Show that `e` happened: `what` says what didn't ("Not sent"). A limit counts
    /// down under the composer and clears itself.
    pub(crate) fn show_failure(
        &mut self,
        what: Option<&str>,
        e: &ClientError,
        cx: &mut Context<Self>,
    ) {
        let notice = ComposerNotice::failed(what, e, Instant::now());
        let ticks = notice.is_wait();
        if let Some(line) = notice.line(Instant::now()).filter(|_| ticks) {
            self.say(line, Live::Assertive, cx);
        }
        self.composer_notice = Some(notice);
        self.notice_ticker = ticks.then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    let next = this.update(cx, |s, _| {
                        let notice = s.composer_notice.as_ref()?;
                        notice.next_change(Instant::now())
                    });
                    let Ok(Some(next)) = next else { break };
                    cx.background_executor().timer(next).await;
                    let _ = this.update(cx, |s, cx| {
                        let over = s
                            .composer_notice
                            .as_ref()
                            .is_some_and(|n| n.line(Instant::now()).is_none());
                        if over {
                            s.composer_notice = None;
                        }
                        cx.notify();
                    });
                }
            })
        });
    }

    /// A problem goes (you sent something, or moved on); a wait stays, since the limit
    /// still holds.
    pub(crate) fn drop_problem(&mut self) {
        if self
            .composer_notice
            .as_ref()
            .is_some_and(|n| !n.outlives_channel())
        {
            self.composer_notice = None;
        }
    }

    /// The × on the notice.
    pub(crate) fn dismiss_notice(&mut self) {
        self.composer_notice = None;
        self.notice_ticker = None;
    }

    /// The notice's line under the composer, if there is one now: a wait as a calm
    /// notice with a timer, a problem in the danger colour; either can be closed.
    pub(crate) fn render_composer_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let notice = self.composer_notice.as_ref()?;
        let line = notice.line(Instant::now())?;
        let t = self.theme;
        let c = t.colors;
        let (glyph, tone, text) = match notice.is_wait() {
            true => (Icon::Limited, c.warning, c.text),
            false => (Icon::Failed, c.danger, c.danger),
        };
        let element = match notice.is_wait() {
            // Its words change every second: they were said as it began (`show_failure`).
            true => (div().id("composer-notice").role(Role::Status)).aria_label(line.clone()),
            false => alert(line.clone()),
        };
        let element = element
            .flex()
            .items_center()
            .gap(Theme::space(1))
            .child(icon(glyph, 12.0, tone))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(text)
                    .font_weight(FontWeight::MEDIUM)
                    .child(line),
            )
            .child(
                say::quiet(icon_button(
                    "composer-notice-close",
                    Icon::Close,
                    "Dismiss",
                    &t,
                ))
                .size(px(20.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.dismiss_notice();
                    cx.notify();
                })),
            );
        Some(element.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Messaging someone who takes messages only from people they already talk to (DM
    /// safety): the person menu's Message and a profile card's say so under the
    /// composer, as the server put it.
    #[test]
    fn a_closed_conversation_says_who_takes_messages_from_whom() {
        let why = "Mira only takes messages from people they already talk to.";
        let e = ClientError::Refused(why.into());
        let notice = ComposerNotice::failed(None, &e, Instant::now());
        assert_eq!(notice, ComposerNotice::Problem(why.into()));
        // The New message dialog shows the same sentence.
        assert_eq!(errors::user_message(&e, "the server"), why);
    }

    fn s(secs: u64) -> Duration {
        Duration::from_secs(secs)
    }

    fn calls_wait(now: Instant, secs: u64) -> ComposerNotice {
        let e = ClientError::RateLimited {
            retry_after_s: secs,
            limit: Some(RateLimitKind::Calls),
        };
        ComposerNotice::failed(Some("Not joined"), &e, now)
    }

    #[test]
    fn a_wait_counts_down_and_then_clears_itself() {
        let t0 = Instant::now();
        let wait = calls_wait(t0, 231);
        assert!(wait.is_wait());
        assert_eq!(
            wait.line(t0).as_deref(),
            Some("Too many calls started. Try again in 3:51.")
        );
        assert_eq!(
            wait.line(t0 + s(1)).as_deref(),
            Some("Too many calls started. Try again in 3:50.")
        );
        assert_eq!(
            wait.line(t0 + s(222)).as_deref(),
            Some("Too many calls started. Try again in 0:09.")
        );
        assert_eq!(
            wait.line(t0 + Duration::from_millis(230_500)).as_deref(),
            Some("Too many calls started. Try again in 0:01."),
            "never 0:00 while there's time left"
        );
        assert_eq!(wait.line(t0 + s(231)), None);
        assert_eq!(wait.line(t0 + s(500)), None);
    }

    #[test]
    fn a_wait_too_long_to_count_is_held_to_a_day() {
        let t0 = Instant::now();
        let wait = calls_wait(t0, u64::MAX);
        assert_eq!(
            wait.line(t0).as_deref(),
            Some("Too many calls started. Try again in 1440:00.")
        );
    }

    #[test]
    fn a_wait_changes_on_each_second_until_its_end() {
        let t0 = Instant::now();
        let wait = calls_wait(t0, 3);
        assert_eq!(wait.next_change(t0), Some(s(1)));
        assert_eq!(
            wait.next_change(t0 + Duration::from_millis(1_250)),
            Some(Duration::from_millis(750))
        );
        assert_eq!(wait.next_change(t0 + s(3)), None, "over");
    }

    #[test]
    fn a_problem_says_what_failed_and_why_and_stays() {
        let t0 = Instant::now();
        let problem = ComposerNotice::failed(Some("Not sent"), &ClientError::NotFound, t0);
        assert!(!problem.is_wait());
        let want = "Not sent: That's gone, or you're no longer a member.";
        assert_eq!(problem.line(t0).as_deref(), Some(want));
        assert_eq!(problem.line(t0 + s(3600)).as_deref(), Some(want));
        assert_eq!(problem.next_change(t0), None);
        let bare = ComposerNotice::failed(None, &ClientError::NotFound, t0);
        assert_eq!(
            bare.line(t0).as_deref(),
            Some("That's gone, or you're no longer a member.")
        );
    }

    #[test]
    fn a_wait_outlives_the_channel_and_a_problem_doesnt() {
        let t0 = Instant::now();
        assert!(calls_wait(t0, 10).outlives_channel());
        assert!(!ComposerNotice::Problem("Not pinned".into()).outlives_channel());
    }
}
