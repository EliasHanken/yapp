//! Voice messages in the composer (docs/plans/2026-12-22-voice-messages.md): hold the
//! microphone button and talk, or press it once and stop later; listen; then send it or
//! delete it. Letting go or stopping never sends.
//!
//! There's one at a time in the whole app, and it belongs to the channel or thread it was
//! begun in. It's kept in memory only, so quitting or signing out asks first.

mod bar;
mod call_mic;
mod devices;
mod playing;
#[cfg(any(test, debug_assertions))]
mod pretend;
mod recording;
mod sending;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{Context, FocusHandle, Task, Window};
use yapp_client_core::cache::Timeline;
use yapp_media_livekit::clips::Recorded;

use crate::composer::{ComposeTarget, notice_line};
use crate::shell::Shell;
use crate::ui::toast::OnUndo;

use call_mic::{Call, CallMic};
use devices::Devices;
use playing::Playing;
use recording::{End, Outcome, Recording};
use sending::Going;

gpui::actions!(
    voice_message,
    [
        /// Record a voice message where you're writing, or stop recording it.
        RecordVoiceMessage
    ]
);

/// How often the bar is drawn anew, and what's recorded or played looked at.
const TICK: Duration = Duration::from_millis(100);
/// Pressed this long, the microphone button was held: letting go stops. Less is a press,
/// and it records on until you stop it.
const HELD: Duration = Duration::from_millis(400);
/// How many of the last levels the bar shows.
const LEVELS: usize = 60;
/// A microphone that gave no sound at all for this long probably isn't ours to use.
const NOTHING_HEARD_AFTER: Duration = Duration::from_millis(1500);

/// What to do about a microphone that gives nothing.
const NOTHING_HEARD: &str = "No sound came from your microphone. Check that YAPP may use it in \
                             your system's privacy settings, and that it isn't muted.";

/// The voice message being made, and what goes with it.
pub(crate) struct VoiceMessages {
    now: Option<VoiceMessage>,
    call_mic: CallMic,
    /// The bar's Stop button: it has focus while you record.
    stop_button: FocusHandle,
    ticker: Option<Task<()>>,
}

struct VoiceMessage {
    /// Where it was begun, and where it goes.
    timeline: Timeline,
    stage: Stage,
}

enum Stage {
    Recording(UnderWay),
    /// Recorded and not sent: yours to listen to, send or delete.
    Ready {
        recorded: Arc<Recorded>,
        playing: Option<Playing>,
    },
    Going(Going),
}

struct UnderWay {
    recording: Recording,
    /// Since when the microphone button is down, if it still is.
    pressed: Option<Instant>,
    levels: VecDeque<f32>,
    /// Asked to end, and what to do with it then.
    ending: Option<After>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum After {
    Keep,
    Delete,
}

impl UnderWay {
    fn end(&mut self, after: After) {
        self.recording.stop();
        // Deleting wins over stopping, whichever came first.
        if self.ending != Some(After::Delete) {
            self.ending = Some(after);
        }
    }
}

impl VoiceMessages {
    pub(crate) fn new(stop_button: FocusHandle) -> VoiceMessages {
        VoiceMessages {
            now: None,
            call_mic: CallMic::default(),
            stop_button,
            ticker: None,
        }
    }

    /// Whether the microphone or the speakers are in use.
    fn is_busy(&self) -> bool {
        self.now.as_ref().is_some_and(|voice| match &voice.stage {
            Stage::Recording(_) => true,
            Stage::Ready { playing, .. } => playing.is_some(),
            Stage::Going(_) => false,
        })
    }

    /// Whether there's one that hasn't reached the server: quitting would lose it.
    pub(crate) fn is_unsent(&self) -> bool {
        self.now.is_some()
    }

    /// Forget it, closing the microphone.
    pub(crate) fn drop_it(&mut self) {
        self.now = None;
        self.ticker = None;
    }

    /// You muted or unmuted yourself in the call.
    pub(crate) fn call_mic_changed_by_you(&mut self) {
        self.call_mic.changed_by_you();
    }

    fn stage_in(&self, timeline: Timeline) -> Option<&Stage> {
        let voice = self.now.as_ref().filter(|v| v.timeline == timeline)?;
        Some(&voice.stage)
    }
}

/// What's said about how a recording ended, if anything.
fn ending_line(outcome: &Outcome) -> Option<String> {
    let kept = outcome.recorded.is_some();
    match &outcome.end {
        End::Failed(why) if kept => Some(format!(
            "The recording ended early: {why}. What you said before is here."
        )),
        End::Failed(why) => Some(format!("Couldn't record: {why}")),
        End::Stopped if !kept => Some("That was too short: nothing was recorded".into()),
        _ if !outcome.heard => Some(NOTHING_HEARD.into()),
        End::Full => Some("Recording ended: a voice message is at most 5 minutes".into()),
        End::Stopped => None,
    }
}

impl Shell {
    /// Whether `target`'s composer offers to record: not on a server without voice
    /// messages, nor in a forum, where it writes a new post.
    pub(crate) fn may_record_in(&self, target: ComposeTarget) -> bool {
        self.client.server_has_voice_messages()
            && self.timeline_of(target).is_some()
            && !(target == ComposeTarget::Channel && self.forum.is_some())
    }

    /// Whether `target`'s composer is there to see: not covered by a page or an enlarged
    /// share, and not replaced by a note saying why you can't write.
    fn composer_is_shown(&self, target: ComposeTarget) -> bool {
        let Some(timeline) = self.timeline_of(target) else {
            return false;
        };
        let covered = target == ComposeTarget::Channel
            && (self.enlarged_share_here().is_some() || self.render_blocked_note().is_some());
        !covered
            && !self.page_open()
            && !self.rules_wait_here()
            && self.client.timed_out_in(timeline.channel()).is_none()
    }

    /// ⌘⇧R: record where you're writing, or stop.
    pub(crate) fn toggle_voice_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_recording() {
            return self.stop_voice_message(cx);
        }
        self.record_voice_message(self.writing_in(), None, window, cx);
    }

    pub(crate) fn is_recording(&self) -> bool {
        let now = self.voice_messages.now.as_ref();
        now.is_some_and(|voice| matches!(voice.stage, Stage::Recording(_)))
    }

    /// Start recording in `target`'s composer; `pressed` is when the mouse went down on
    /// the button, if it did.
    pub(crate) fn record_voice_message(
        &mut self,
        target: ComposeTarget,
        pressed: Option<Instant>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.may_record_in(target) || !self.composer_is_shown(target) {
            return;
        }
        let Some(timeline) = self.timeline_of(target) else {
            return;
        };
        cx.notify();
        if let Some(why) = self.why_not_record(target, timeline) {
            return self.show_problem_in(target, why);
        }
        self.drop_problem_in(target);
        self.writing_in = target;
        let recording = Recording::start(Devices::chosen(&self.client));
        self.voice_messages.now = Some(VoiceMessage {
            timeline,
            stage: Stage::Recording(UnderWay {
                recording,
                pressed,
                levels: VecDeque::new(),
                ending: None,
            }),
        });
        // Its Enter and Space stop it.
        window.focus(&self.voice_messages.stop_button.clone(), cx);
        self.watch_voice_message(window, cx);
    }

    /// Why a recording can't start in `target`'s composer, if it can't.
    fn why_not_record(&self, target: ComposeTarget, timeline: Timeline) -> Option<String> {
        if let Some(voice) = &self.voice_messages.now {
            return Some(match voice.stage {
                Stage::Recording(_) => "You're recording a voice message already".into(),
                Stage::Ready { .. } => format!(
                    "You have a voice message in {} that isn't sent. Send or delete it first",
                    self.place_name(voice.timeline.channel())
                ),
                Stage::Going(_) => "Your last voice message is still being sent".into(),
            });
        }
        self.goes_alone(target, timeline).map(str::to_owned)
    }

    /// What in `target`'s draft can't go with a voice message, if anything.
    fn goes_alone(&self, target: ComposeTarget, timeline: Timeline) -> Option<&'static str> {
        let composer = self.composer(target)?;
        if composer.command().is_some() || composer.model().form().is_some() {
            return Some("A command can't go with a voice message: finish or cancel it first");
        }
        let carries =
            !composer.model().attachments().is_empty() || self.draft_gifs.get(timeline).is_some();
        carries.then_some("Files and GIFs can't go with a voice message: send or remove them first")
    }

    /// The mouse button went up, wherever it was: if it held the microphone button down,
    /// that ends the recording. Only that: nothing is sent.
    pub(crate) fn voice_button_let_go(&mut self, now: Instant, cx: &mut Context<Self>) {
        if let Some(VoiceMessage {
            stage: Stage::Recording(under_way),
            ..
        }) = &mut self.voice_messages.now
            && let Some(pressed) = under_way.pressed.take()
            && now.saturating_duration_since(pressed) >= HELD
        {
            under_way.end(After::Keep);
            cx.notify();
        }
    }

    /// Stop recording, to listen to it, send it or delete it.
    pub(crate) fn stop_voice_message(&mut self, cx: &mut Context<Self>) {
        if let Some(VoiceMessage {
            stage: Stage::Recording(under_way),
            ..
        }) = &mut self.voice_messages.now
        {
            under_way.end(After::Keep);
            cx.notify();
        }
    }

    /// Delete it, recorded or still being recorded; the toast can bring it back.
    fn delete_voice_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let Some(mut voice) = self.voice_messages.now.take() else {
            return;
        };
        match voice.stage {
            Stage::Recording(ref mut under_way) => {
                under_way.end(After::Delete);
                self.voice_messages.now = Some(voice);
            }
            Stage::Ready { recorded, .. } => {
                let timeline = voice.timeline;
                if let Some(target) = self.composer_showing(timeline) {
                    self.drop_problem_in(target);
                    self.focus_composer_of(target, window, cx);
                }
                let undo: OnUndo<Self> = Rc::new(move |this, _, cx| {
                    this.bring_back_voice_message(timeline, recorded.clone(), cx)
                });
                self.show_toast("Voice message deleted", Some(undo), cx);
                self.mind_call_mic(cx);
            }
            Stage::Going(_) => self.voice_messages.now = Some(voice),
        }
    }

    fn bring_back_voice_message(
        &mut self,
        timeline: Timeline,
        recorded: Arc<Recorded>,
        cx: &mut Context<Self>,
    ) {
        if self.voice_messages.now.is_some() {
            return self.show_toast("Not brought back: you've begun another one", None, cx);
        }
        self.voice_messages.now = Some(VoiceMessage {
            timeline,
            stage: Stage::Ready {
                recorded,
                playing: None,
            },
        });
        cx.notify();
    }

    /// Listen to it, from its start, or stop listening.
    fn play_voice_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let devices = Devices::chosen(&self.client);
        if let Some(VoiceMessage {
            stage: Stage::Ready { recorded, playing },
            ..
        }) = &mut self.voice_messages.now
        {
            *playing = match playing.take() {
                Some(_) => None,
                None => Some(Playing::start(devices, recorded.clone())),
            };
            self.watch_voice_message(window, cx);
        }
        cx.notify();
    }

    /// While something is recorded or played: draw it, and act when it ends.
    fn watch_voice_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.mind_call_mic(cx);
        if !self.voice_messages.is_busy() {
            self.voice_messages.ticker = None;
            return;
        }
        self.voice_messages.ticker = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let busy = this.update_in(cx, |this, window, cx| {
                    this.voice_message_ticked(window, cx);
                    this.voice_messages.is_busy()
                });
                if !busy.unwrap_or(false) {
                    return;
                }
            }
        }));
    }

    fn voice_message_ticked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = (self.voice_messages.now.as_ref())
            .and_then(|voice| self.composer_showing(voice.timeline))
            .is_some_and(|target| self.composer_is_shown(target));
        let mut ended = None;
        let mut unplayed = None;
        match self.voice_messages.now.as_mut().map(|v| &mut v.stage) {
            Some(Stage::Recording(under_way)) => {
                if under_way.levels.len() == LEVELS {
                    under_way.levels.pop_front();
                }
                (under_way.levels).push_back(under_way.recording.take_level());
                ended = under_way.recording.take_outcome();
                // You went elsewhere: nothing is recorded that you can't see is.
                if !shown && under_way.ending.is_none() {
                    under_way.end(After::Keep);
                }
            }
            Some(Stage::Ready { playing, .. }) => {
                let end = playing.as_ref().and_then(|p| p.end().cloned());
                if end.is_some() || !shown {
                    *playing = None;
                }
                unplayed = end.and_then(Result::err);
            }
            _ => {}
        }
        if let Some(outcome) = ended {
            self.recording_ended(outcome, window, cx);
        }
        if let (Some(why), Some(voice)) = (unplayed, &self.voice_messages.now) {
            let at = notice_line(self.composer_showing(voice.timeline));
            self.show_problem_in(at, format!("Couldn't play it: {why}"));
        }
        self.mind_call_mic(cx);
        cx.notify();
    }

    /// The microphone is closed: what was recorded waits for you, unless you deleted it.
    fn recording_ended(&mut self, outcome: Outcome, window: &mut Window, cx: &mut Context<Self>) {
        let Some(VoiceMessage {
            timeline,
            stage: Stage::Recording(under_way),
        }) = self.voice_messages.now.take()
        else {
            return;
        };
        let deleted = under_way.ending == Some(After::Delete);
        let says = ending_line(&outcome);
        let had_focus = self.voice_messages.stop_button.is_focused(window);
        if let Some(recorded) = outcome.recorded {
            self.voice_messages.now = Some(VoiceMessage {
                timeline,
                stage: Stage::Ready {
                    recorded: Arc::new(recorded),
                    playing: None,
                },
            });
        }
        let showing = self.composer_showing(timeline);
        if let (Some(target), true) = (showing, had_focus) {
            self.focus_composer_of(target, window, cx);
        }
        if deleted {
            return self.delete_voice_message(window, cx);
        }
        if let Some(says) = says {
            self.show_problem_in(notice_line(showing), says);
        }
    }

    /// Your microphone in a call is off while you record or listen (see [`CallMic`]).
    fn mind_call_mic(&mut self, cx: &mut Context<Self>) {
        let choice = self.client.voice_choice();
        let call = Call {
            here: self.client.voice_here().is_some(),
            muted: choice.self_mute || choice.self_deaf,
        };
        let busy = self.voice_messages.is_busy();
        let (next, mute) = self.voice_messages.call_mic.step(busy, call);
        self.voice_messages.call_mic = next;
        if let Some(mute) = mute {
            let client = self.client.clone();
            self.voice_job(async move { client.set_self_mute(mute).await }, cx);
        }
    }
}
