//! Voice messages in the composer (docs/plans/2026-12-22-voice-messages.md): hold the
//! microphone button and talk, or press it once and stop later; listen; then send it or
//! delete it. Letting go or stopping never sends.
//!
//! There's one at a time in the whole app, and it belongs to the channel or thread it was
//! begun in. It's kept in memory only, so quitting or signing out asks first.
//!
//! The first time, macOS asks the person about the microphone. Nothing is opened, no call
//! goes quiet and no time runs until they answered ([`Asking`]).
//!
//! The microphone is open only while you can see that it is: the recording line, in a
//! window that shows. Anything over it ends the recording, and keeps it. In a call, the
//! call neither hears you nor plays here meanwhile ([`CallQuiet`]), so nobody's voice
//! gets into a recording they don't know of.
//!
//! Voice messages others sent play in their messages ([`listening`]).

mod bar;
mod bubble;
mod devices;
mod listening;
mod patience;
mod playing;
#[cfg(any(test, debug_assertions))]
mod pretend;
mod recording;
mod sending;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use gpui::{App, Context, FocusHandle, Task, Window};
use yapp_client_core::ClientHandle;
use yapp_client_core::cache::Timeline;
use yapp_client_core::call::{CallQuiet, QuietCall};
use yapp_domain::ChannelUse;
use yapp_media_livekit::capture::Permission;
use yapp_media_livekit::clips::Recorded;
use yapp_protocol::voice_messages::VoiceDto;

use crate::composer::{ComposeTarget, notice_line};
use crate::confirm::{Confirmation, asks};
use crate::escape::Layer;
use crate::mic_test::streams;
use crate::shell::Shell;
use crate::ui::toast::OnUndo;

use devices::Devices;
use listening::Listener;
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
const HELD: Duration = Duration::from_millis(if cfg!(test) { 2_000 } else { 400 });
/// How many of the last levels the bar shows.
const LEVELS: usize = 60;
/// A microphone that gave no sound at all for this long probably isn't ours to use.
const NOTHING_HEARD_AFTER: Duration = Duration::from_millis(1500);
/// In a call, the microphone opens this much later: what the call was saying is still on
/// its way to the speakers.
const CALL_FADES: Duration = Duration::from_millis(150);

/// What just stopped playing is in the air for this long yet, and in what the microphone
/// is about to give.
const LAST_SOUND: Duration = Duration::from_millis(300);

/// What to do about a microphone that gives nothing.
const NOTHING_HEARD: &str = "No sound came from your microphone. Check that YAPP may use it in \
                             your system's privacy settings, and that it isn't muted.";

/// Said beside whatever else is, or alone if all went well.
const DIDNT_CLOSE: &str = "Your microphone didn't close: your system may show it in use until \
                           you quit YAPP.";
const STILL_STUCK: &str = "Your microphone is still stuck from your last recording. Try again \
                           in a moment, or quit YAPP and open it again.";
/// To answer the system's question, whoever held the button had to let it go.
const PRESS_AGAIN: &str = "YAPP may use your microphone now: press its button again to record.";

/// The voice message being made and the one being played, and what goes with them.
pub(crate) struct VoiceMessages {
    now: Option<VoiceMessage>,
    /// The last recording's: see [`Recording::microphone`].
    microphone: Weak<()>,
    listener: Listener,
    /// Keeps any call quiet while the microphone or speakers are in use.
    quiet: Option<QuietCall>,
    /// Lets the call hear you again once the last sound is gone.
    fading: Option<Task<()>>,
    /// The Stop button's focus while you record, and Play's after: when a recording ends
    /// by itself, an Enter meant for Stop then sends nothing.
    main_button: FocusHandle,
    /// The shortcut was pressed to stop: the key event that follows says if it's only
    /// held down.
    stop_pressed: bool,
    ticker: Option<Task<()>>,
}

struct VoiceMessage {
    /// Where it was begun, and where it goes.
    timeline: Timeline,
    stage: Stage,
}

enum Stage {
    Asking(Asking),
    Recording(UnderWay),
    /// Recorded and not sent: yours to listen to, send or delete.
    Ready {
        recorded: Arc<Recorded>,
        /// It was to be sent silently, and wasn't sent.
        silent: bool,
    },
    Going(Going),
}

/// The system asks the person whether YAPP may use the microphone.
#[derive(Debug, Clone, Copy, Default)]
struct Asking {
    /// As in [`UnderWay`].
    pressed: Option<Instant>,
    /// The microphone button was let go.
    let_go: bool,
    /// Stopped, deleted or out of sight: whatever the answer is, nothing records.
    is_over: bool,
}

struct UnderWay {
    recording: Recording,
    /// Since when the microphone button is down, if it still is.
    pressed: Option<Instant>,
    levels: VecDeque<f32>,
    /// Asked to end, and why.
    ending: Option<Ending>,
}

/// Why a recording was asked to end. Deleting wins, whichever came first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Ending {
    /// Nobody could see any more that it was going on.
    OutOfSight,
    Stopped,
    Deleted,
}

impl UnderWay {
    fn end(&mut self, why: Ending) {
        self.recording.stop();
        self.ending = self.ending.max(Some(why));
    }
}

/// Work for the server, stopped when this is dropped, as signing out does.
struct Job(tokio::task::AbortHandle);

impl Drop for Job {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl VoiceMessages {
    pub(crate) fn new(client: &ClientHandle, main_button: FocusHandle) -> VoiceMessages {
        VoiceMessages {
            now: None,
            microphone: Weak::new(),
            listener: Listener::new(client),
            quiet: None,
            fading: None,
            main_button,
            stop_pressed: false,
            ticker: None,
        }
    }

    /// How quiet a call has to be now: that the microphone or the speakers are in use.
    fn call_quiet(&self) -> Option<CallQuiet> {
        match self.is_recording() {
            true => Some(CallQuiet::Everything),
            false => (self.listener.is_playing()).then_some(CallQuiet::Microphone),
        }
    }

    fn is_recording(&self) -> bool {
        matches!(&self.now, Some(voice) if matches!(voice.stage, Stage::Recording(_)))
    }

    /// The bar is there to stop: it records, or will once the system allows it.
    fn has_bar(&self) -> bool {
        matches!(&self.now, Some(voice) if matches!(voice.stage, Stage::Asking(_) | Stage::Recording(_)))
    }

    /// Something goes on by itself, and is to be looked at.
    fn is_busy(&self) -> bool {
        self.has_bar() || self.listener.is_on()
    }

    /// Whether there's one that hasn't reached the server: quitting would lose it.
    pub(crate) fn is_unsent(&self) -> bool {
        (self.now.as_ref()).is_some_and(|voice| !matches!(voice.stage, Stage::Asking(_)))
    }

    /// Forget it, closing the microphone, and play nothing.
    pub(crate) fn drop_it(&mut self) {
        self.now = None;
        self.listener.stop();
        self.quiet = None;
        self.fading = None;
        self.ticker = None;
    }

    fn stage_in(&self, timeline: Timeline) -> Option<&Stage> {
        let voice = self.now.as_ref().filter(|v| v.timeline == timeline)?;
        Some(&voice.stage)
    }
}

/// What a screen reader calls a voice message among other words.
pub(crate) fn spoken(voice: VoiceDto) -> String {
    let length = Duration::from_millis(voice.duration_ms.into());
    format!("voice message, {}", bar::in_words(length))
}

/// What's said once a recording has ended, if anything.
fn ending_line(outcome: &Outcome) -> Option<String> {
    let says = how_it_ended(outcome);
    if outcome.closed {
        return says;
    }
    Some(match says {
        Some(says) => format!("{}. {DIDNT_CLOSE}", says.trim_end_matches('.')),
        None => DIDNT_CLOSE.into(),
    })
}

fn how_it_ended(outcome: &Outcome) -> Option<String> {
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

    /// Whether `target`'s composer is there to see: in a window that shows, with no dialog,
    /// page or enlarged share over it, and not replaced by a note saying why you can't
    /// write.
    fn composer_is_shown(&self, target: ComposeTarget, window: &Window, cx: &App) -> bool {
        let Some(timeline) = self.timeline_of(target) else {
            return false;
        };
        let replaced = target == ComposeTarget::Channel
            && (self.is_open(Layer::EnlargedShare, cx)
                || self.thread_covers_the_chat()
                || self.render_blocked_note().is_some());
        window.is_visible()
            && !self.window_covered()
            && !self.page_open()
            && !replaced
            && !self.rules_wait_here()
            && self.client.timed_out_in(timeline.channel()).is_none()
            && (self.client).may_use(timeline.channel(), ChannelUse::Post)
    }

    /// Whether you can see the voice message, whatever is happening to it.
    fn voice_message_is_shown(&self, window: &Window, cx: &App) -> bool {
        (self.voice_messages.now.as_ref())
            .and_then(|voice| self.composer_showing(voice.timeline))
            .is_some_and(|target| self.composer_is_shown(target, window, cx))
    }

    /// The window shows, or doesn't: hidden, minimized or behind another app's.
    pub(crate) fn mind_voice_message_sight(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.voice_message_is_shown(window, cx) {
            self.voice_message_out_of_sight(cx);
        }
    }

    /// Nobody can see it any more: it stops recording, keeping what was said, or playing.
    pub(crate) fn voice_message_out_of_sight(&mut self, cx: &mut Context<Self>) {
        match self.voice_messages.now.as_mut().map(|v| &mut v.stage) {
            Some(Stage::Asking(asking)) if !asking.is_over => asking.is_over = true,
            Some(Stage::Recording(under_way)) if under_way.ending.is_none() => {
                under_way.end(Ending::OutOfSight);
            }
            Some(Stage::Ready { .. }) if self.voice_messages.listener.stop_draft() => {
                self.keep_call_quiet(cx);
            }
            _ => return,
        }
        cx.notify();
    }

    /// ⌘⇧R: record where you're writing, or stop.
    pub(crate) fn toggle_voice_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_recording() {
            // Only with the key event behind it (`voice_shortcut_down`).
            self.voice_messages.stop_pressed = true;
            return cx.propagate();
        }
        self.record_voice_message(self.writing_in(), None, window, cx);
    }

    /// The key event that ⌘⇧R came with, when that's to stop a recording. Held down, it
    /// comes again and again, which mustn't stop what it only just started.
    pub(crate) fn voice_shortcut_down(&mut self, is_held: bool, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.voice_messages.stop_pressed) {
            return;
        }
        cx.stop_propagation();
        if !is_held {
            self.stop_voice_message(cx);
        }
    }

    /// Whether it records, or will once the system allows it.
    pub(crate) fn is_recording(&self) -> bool {
        self.voice_messages.has_bar()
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
        if !self.may_record_in(target) || !self.composer_is_shown(target, window, cx) {
            return;
        }
        let Some(timeline) = self.timeline_of(target) else {
            return;
        };
        cx.notify();
        if let Some(place) = self.voice_message_elsewhere(timeline) {
            let ask = Confirmation::new(
                asks::delete_voice_message(&place),
                cx,
                |this, window, cx| this.delete_voice_message(window, cx),
            );
            return self.ask(ask, window, cx);
        }
        if let Some(why) = self.why_not_record(target, timeline) {
            return self.show_problem_in(target, why);
        }
        let stage = match devices::permission() {
            Permission::Granted => self.open_microphone(pressed),
            Permission::NotAsked => {
                devices::ask();
                Stage::Asking(Asking {
                    pressed,
                    ..Asking::default()
                })
            }
            Permission::Denied => {
                return self.show_problem_in(target, streams::denied(std::env::consts::OS));
            }
        };
        self.drop_problem_in(target);
        self.writing_in = target;
        self.voice_messages.now = Some(VoiceMessage { timeline, stage });
        // Its Enter and Space stop it.
        window.focus(&self.voice_messages.main_button.clone(), cx);
        self.watch_voice_message(window, cx);
    }

    /// The microphone, open or about to be, and what goes with it.
    fn open_microphone(&mut self, pressed: Option<Instant>) -> Stage {
        // What played isn't to be recorded either.
        let sounded = self.voice_messages.listener.stop();
        let wait = match self.client.my_voice_channel() {
            None if !sounded => Duration::ZERO,
            _ => CALL_FADES,
        };
        let recording = Recording::start(Devices::chosen(&self.client), wait);
        self.voice_messages.microphone = recording.microphone();
        Stage::Recording(UnderWay {
            recording,
            pressed,
            levels: VecDeque::new(),
            ending: None,
        })
    }

    /// Whether the system's question is over: answered, or nobody waits for it any more.
    fn look_for_an_answer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(VoiceMessage {
            timeline,
            stage: Stage::Asking(asking),
        }) = self.voice_messages.now
        else {
            return;
        };
        let permission = devices::permission();
        if permission == Permission::NotAsked && !asking.is_over {
            return;
        }
        let had_focus = self.voice_messages.main_button.is_focused(window);
        self.voice_messages.now = None;
        cx.notify();
        let showing = self.composer_showing(timeline);
        if let (Some(target), true) = (showing, had_focus) {
            self.focus_composer_of(target, window, cx);
        }
        if asking.is_over {
            return;
        }
        let says = match (permission, showing) {
            (Permission::Granted, Some(target)) if !asking.let_go => {
                return self.record_voice_message(target, asking.pressed, window, cx);
            }
            (Permission::Granted, _) => PRESS_AGAIN,
            _ => streams::denied(std::env::consts::OS),
        };
        self.show_problem_in(notice_line(showing), says);
    }

    /// Where the voice message is that isn't sent, if that isn't `timeline`.
    fn voice_message_elsewhere(&self, timeline: Timeline) -> Option<String> {
        let voice = self.voice_messages.now.as_ref()?;
        (voice.timeline != timeline && matches!(voice.stage, Stage::Ready { .. }))
            .then(|| self.place_name(voice.timeline.channel()))
    }

    /// Why a recording can't start in `target`'s composer, if it can't.
    fn why_not_record(&self, target: ComposeTarget, timeline: Timeline) -> Option<String> {
        if let Err(e) = self.client.ensure_not_trying_out() {
            return Some(e.to_string());
        }
        if let Some(voice) = &self.voice_messages.now {
            return Some(match voice.stage {
                Stage::Asking(_) => "First say whether YAPP may use your microphone".into(),
                Stage::Recording(_) => "You're recording a voice message already".into(),
                Stage::Ready { .. } => "Send this voice message first, or delete it".into(),
                Stage::Going(_) => "Your last voice message is still being sent".into(),
            });
        }
        if self.voice_messages.microphone.strong_count() > 0 {
            return Some(STILL_STUCK.into());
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
        match self.voice_messages.now.as_mut().map(|v| &mut v.stage) {
            Some(Stage::Asking(asking)) => asking.let_go |= asking.pressed.take().is_some(),
            Some(Stage::Recording(under_way)) => {
                let pressed = under_way.pressed.take();
                if pressed.is_some_and(|at| now.saturating_duration_since(at) >= HELD) {
                    under_way.end(Ending::Stopped);
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    /// Stop recording, to listen to it, send it or delete it.
    pub(crate) fn stop_voice_message(&mut self, cx: &mut Context<Self>) {
        match self.voice_messages.now.as_mut().map(|v| &mut v.stage) {
            Some(Stage::Asking(asking)) => asking.is_over = true,
            Some(Stage::Recording(under_way)) => under_way.end(Ending::Stopped),
            _ => return,
        }
        cx.notify();
    }

    /// Delete it, recorded or still being recorded; the toast can bring it back.
    fn delete_voice_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let Some(mut voice) = self.voice_messages.now.take() else {
            return;
        };
        match voice.stage {
            Stage::Asking(ref mut asking) => {
                asking.is_over = true;
                self.voice_messages.now = Some(voice);
            }
            Stage::Recording(ref mut under_way) => {
                under_way.end(Ending::Deleted);
                self.voice_messages.now = Some(voice);
            }
            Stage::Ready { recorded, silent } => {
                self.voice_messages.listener.stop_draft();
                let timeline = voice.timeline;
                if let Some(target) = self.composer_showing(timeline) {
                    self.drop_problem_in(target);
                    self.focus_composer_of(target, window, cx);
                }
                let undo: OnUndo<Self> = Rc::new(move |this, _, cx| {
                    this.bring_back_voice_message(timeline, recorded.clone(), silent, cx)
                });
                self.show_toast("Voice message deleted", Some(undo), cx);
                self.keep_call_quiet(cx);
            }
            Stage::Going(_) => self.voice_messages.now = Some(voice),
        }
    }

    fn bring_back_voice_message(
        &mut self,
        timeline: Timeline,
        recorded: Arc<Recorded>,
        silent: bool,
        cx: &mut Context<Self>,
    ) {
        if self.voice_messages.now.is_some() {
            return self.show_toast("Not brought back: you've begun another one", None, cx);
        }
        self.voice_messages.now = Some(VoiceMessage {
            timeline,
            stage: Stage::Ready { recorded, silent },
        });
        cx.notify();
    }

    /// Whether it's to be sent silently: kept from a try that failed, until you say
    /// otherwise.
    fn send_voice_message_silently(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(Stage::Ready { silent, .. }) =
            self.voice_messages.now.as_mut().map(|v| &mut v.stage)
        {
            *silent = on;
            cx.notify();
        }
    }

    /// While something is recorded or played: draw it, and act when it ends.
    fn watch_voice_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_call_quiet(cx);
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
        self.mind_voice_message_sight(window, cx);
        self.listening_ticked(cx);
        self.look_for_an_answer(window, cx);
        let mut ended = None;
        if let Some(VoiceMessage {
            stage: Stage::Recording(under_way),
            ..
        }) = &mut self.voice_messages.now
        {
            if under_way.levels.len() == LEVELS {
                under_way.levels.pop_front();
            }
            (under_way.levels).push_back(under_way.recording.take_level());
            under_way.recording.look(Instant::now());
            ended = under_way.recording.take_outcome();
            cx.notify();
        }
        if let Some(outcome) = ended {
            self.recording_ended(outcome, window, cx);
        }
        self.keep_call_quiet(cx);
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
        let ending = under_way.ending;
        let mut says = ending_line(&outcome);
        let had_focus = self.voice_messages.main_button.is_focused(window);
        if let Some(recorded) = outcome.recorded {
            self.voice_messages.now = Some(VoiceMessage {
                timeline,
                stage: Stage::Ready {
                    recorded: Arc::new(recorded),
                    silent: false,
                },
            });
            if ending == Some(Ending::OutOfSight) {
                says = says.or_else(|| Some(self.out_of_sight_line(timeline)));
            }
        }
        let showing = self.composer_showing(timeline);
        // Stopped by you, its caption is next. Ended by itself, Play has the keys.
        let play_has_it = ending < Some(Ending::Stopped) && self.voice_messages.now.is_some();
        if let (Some(target), true, false) = (showing, had_focus, play_has_it) {
            self.focus_composer_of(target, window, cx);
        }
        if ending == Some(Ending::Deleted) {
            self.delete_voice_message(window, cx);
            says = (!outcome.closed).then(|| DIDNT_CLOSE.into());
        }
        if let Some(says) = says {
            self.show_problem_in(notice_line(showing), says);
        }
    }

    /// That a recording stopped as it went out of sight, and where it is.
    fn out_of_sight_line(&self, timeline: Timeline) -> String {
        const STOPPED: &str = "Recording stopped when it went out of sight";
        match self.composer_showing(timeline) {
            Some(_) => format!("{STOPPED}. What you said before is here."),
            None => format!(
                "{STOPPED}. What you said before waits in {}.",
                self.place_name(timeline.channel())
            ),
        }
    }

    /// Have any call as quiet as the voice message needs. What you choose there yourself
    /// (muting, another room) is left alone, and acts once this is over.
    fn keep_call_quiet(&mut self, cx: &mut Context<Self>) {
        let wanted = self.voice_messages.call_quiet();
        let has = self.voice_messages.quiet.as_ref().map(QuietCall::what);
        if has == Some(CallQuiet::Microphone) && wanted.is_none() {
            if self.voice_messages.fading.is_none() {
                self.voice_messages.fading = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(LAST_SOUND).await;
                    let _ = this.update(cx, |this, _| this.voice_messages.quiet = None);
                }));
            }
            return;
        }
        self.voice_messages.fading = None;
        if has != wanted {
            // The next is there before the last goes: the call hears nothing in between.
            let next = wanted.map(|what| self.client.quiet_call(what));
            self.voice_messages.quiet = next;
        }
    }

    /// Whether the call you're in is quiet for the voice message in `target`'s composer.
    fn call_quiet_for(&self, target: ComposeTarget) -> Option<CallQuiet> {
        self.client.voice_here()?;
        match self.voice_messages.stage_in(self.timeline_of(target)?)? {
            Stage::Recording(_) => Some(CallQuiet::Everything),
            Stage::Ready { .. } => {
                (self.voice_messages.listener.draft_at()).map(|_| CallQuiet::Microphone)
            }
            Stage::Asking(_) | Stage::Going(_) => None,
        }
    }

    /// Why unmuting doesn't let the call hear you yet, if it doesn't.
    pub(crate) fn unmuted_for_later(&self) -> Option<&'static str> {
        Some(match self.voice_messages.call_quiet()? {
            CallQuiet::Everything => "The call can't hear you until you stop recording",
            CallQuiet::Microphone => "The call can't hear you until you stop listening",
        })
    }
}
