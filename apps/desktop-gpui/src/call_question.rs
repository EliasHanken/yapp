//! "How was the call?" (docs/plans/2026-12-27-how-was-the-call.md): after a call you left, a
//! notice asks once, says what is kept with the answer, and goes by itself. One press
//! answers, and nothing is sent without one. It asks at most once a week on this device
//! ([`kept`]), never while something else is open, and never on a server that doesn't take
//! answers (`call_answers.v1`).

pub(crate) mod kept;
#[cfg(test)]
mod shell_tests;

use std::time::{Duration, Instant};

use gpui::{AnyElement, Context, StatefulInteractiveElement as _};
use time::OffsetDateTime;
use yapp_client_core::call::CallState;
use yapp_protocol::call_answers::{CallAnswer, CallAnswerRequest};

use crate::notice::{self, Stay};
use crate::shell::Shell;
use kept::Kept;

pub(crate) const QUESTION: &str = "How was the call?";

/// How long you were connected with someone else there for a call to be asked about: a
/// shorter one was hardly a call.
const A_REAL_CALL: Duration = Duration::from_secs(5 * 60);

/// How long you've been in company in the call you're in.
#[derive(Debug, Default)]
struct InCompany {
    before: Duration,
    since: Option<Instant>,
}

impl InCompany {
    /// Someone else is connected with you now, or not.
    fn observe(&mut self, now_in_company: bool, now: Instant) {
        match (self.since, now_in_company) {
            (None, true) => self.since = Some(now),
            (Some(since), false) => {
                self.before += now.saturating_duration_since(since);
                self.since = None;
            }
            _ => {}
        }
    }

    /// The call is over: how long it was so.
    fn end(&mut self, now: Instant) -> Duration {
        self.observe(false, now);
        std::mem::take(self).before
    }
}

/// The question, and the call it may come after.
#[derive(Default)]
pub(crate) struct CallQuestion {
    in_company: InCompany,
    asking: Option<Stay>,
}

#[cfg(any(test, feature = "drawing-bench"))]
impl CallQuestion {
    /// The call you're in took long enough (the picture tool's `call-over`).
    pub(crate) fn was_a_real_call(&mut self) {
        self.in_company.before = A_REAL_CALL;
    }
}

/// All that's sent with `answer`.
fn request(answer: CallAnswer) -> CallAnswerRequest {
    CallAnswerRequest {
        answer,
        app_version: env!("CARGO_PKG_VERSION").into(),
        os: std::env::consts::OS.into(),
    }
}

/// What the notice says is kept, as [`request`] sends it and the server counts it.
fn whats_kept() -> String {
    let CallAnswerRequest {
        answer: _,
        app_version,
        os,
    } = request(CallAnswer::Good);
    let os = match os.as_str() {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    };
    format!("This server counts it with the date, YAPP {app_version} and {os}, not who said it.")
}

impl Shell {
    /// Voice or the call changed. `you_leave` is whether a call that's over now is one you
    /// left, or that YAPP left as you were alone.
    pub(crate) fn question_follows_call(&mut self, you_leave: bool, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let me = self.client.user_id();
        if let Some(channel) = self.client.voice_here() {
            let others = self.client.voice_in(channel);
            let company = self.client.call_state() == CallState::Connected
                && others.iter().any(|seat| seat.user_id != me);
            self.call_question.in_company.observe(company, now);
            // In a call again, the one before is no news.
            self.call_question_goes(cx);
            return;
        }
        let together = self.call_question.in_company.end(now);
        if you_leave && together >= A_REAL_CALL {
            self.ask_about_call(cx);
        }
    }

    /// Ask, unless something is open or you were asked not long ago. Then this call isn't
    /// asked about at all: a question that waits for its turn is in the way later.
    fn ask_about_call(&mut self, cx: &mut Context<Self>) {
        let busy = self.window_covered() || self.has_other_notice();
        if busy || !self.client.server_takes_call_answers() {
            return;
        }
        let may = cx
            .try_global::<Kept>()
            .is_some_and(|kept| kept.take_turn(OffsetDateTime::now_utc()));
        if !may {
            return;
        }
        self.call_question.asking = Some(Stay::whole());
        self.run_call_question(cx);
        cx.notify();
    }

    /// Something you opened after it, or another notice, has the place now: the question goes
    /// for good, rather than lie over that or come back after it.
    pub(crate) fn settle_call_question(&mut self) {
        if self.call_question.asking.is_some() && (self.window_covered() || self.has_other_notice())
        {
            self.call_question.asking = None;
        }
    }

    /// Another notice has the place, and says more than this one.
    fn has_other_notice(&self) -> bool {
        self.call_lost.is_some() || self.says_you_moved() || self.lost_edits.is_some()
    }

    /// The question's time runs while the window is active, and only then.
    pub(crate) fn run_call_question(&mut self, cx: &mut Context<Self>) {
        if let Some(stay) = self.call_question.asking.as_mut() {
            stay.run(self.window_active, Self::call_question_goes, cx);
        }
    }

    fn call_question_goes(&mut self, cx: &mut Context<Self>) {
        if self.call_question.asking.take().is_some() {
            cx.notify();
        }
    }

    fn answer_about_call(&mut self, answer: CallAnswer, cx: &mut Context<Self>) {
        // One question, one answer: a second press finds none.
        if self.call_question.asking.is_none() {
            return;
        }
        self.call_question_goes(cx);
        let client = self.client.clone();
        let job = (self.rt).spawn(async move { client.send_call_answer(&request(answer)).await });
        cx.spawn(async move |this, cx| {
            let sent = matches!(job.await, Ok(Ok(())));
            let _ = this.update(cx, |this, cx| {
                let said = match sent {
                    true => "Thanks. Your answer was counted.",
                    false => "Your answer couldn't be sent, and isn't kept.",
                };
                this.show_toast(said, None, cx);
            });
        })
        .detach();
    }

    fn never_ask_about_calls(&mut self, cx: &mut Context<Self>) {
        self.call_question_goes(cx);
        let saved = cx.try_global::<Kept>().map(|kept| kept.set_asks(false));
        let said = match saved {
            Some(Ok(())) => "You won't be asked again. Settings › Voice has the switch.".into(),
            Some(Err(e)) => format!("Couldn't save that: {e}"),
            None => return,
        };
        self.show_toast(said, None, cx);
    }

    pub(crate) fn render_call_question(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.call_question.asking.as_ref()?;
        let t = &self.theme;
        let actions = [
            notice::action(t, "call-was-good", "Good").on_click(
                cx.listener(|this, _, _, cx| this.answer_about_call(CallAnswer::Good, cx)),
            ),
            notice::action(t, "call-had-bad-sound", "Bad sound").on_click(
                cx.listener(|this, _, _, cx| this.answer_about_call(CallAnswer::BadSound, cx)),
            ),
            notice::action(t, "call-never-ask", "Don't ask again")
                .on_click(cx.listener(|this, _, _, cx| this.never_ask_about_calls(cx))),
        ];
        let kept = Some(whats_kept().into());
        Some(notice::render(
            self,
            "call-question",
            QUESTION.into(),
            kept,
            actions,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_time_with_others_counts_and_a_break_doesnt_start_it_over() {
        let start = Instant::now();
        let at = |minutes: u64| start + Duration::from_secs(minutes * 60);
        let mut call = InCompany::default();
        call.observe(false, at(0));
        call.observe(true, at(10));
        call.observe(true, at(11));
        call.observe(false, at(13));
        call.observe(true, at(20));
        assert_eq!(call.end(at(22)), Duration::from_secs(5 * 60));
        assert_eq!(
            call.end(at(60)),
            Duration::ZERO,
            "the next call has its own"
        );
    }

    #[test]
    fn it_says_all_that_is_sent() {
        let sent = serde_json::to_value(request(CallAnswer::BadSound)).expect("JSON");
        let fields: Vec<&String> = sent.as_object().expect("an object").keys().collect();
        assert_eq!(fields, ["answer", "app_version", "os"]);
        let said = whats_kept();
        assert!(said.contains("with the date"), "{said}");
        assert!(said.contains(env!("CARGO_PKG_VERSION")), "{said}");
    }
}
