//! Listening: to your recording before it's sent, or to a voice message somebody sent.
//! One thing plays at a time in the whole app. A voice message goes on playing while you
//! read elsewhere, with a line on top that says so and stops it.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{Context, Task, Window};
use yapp_client_core::cache::MessageView;
use yapp_client_core::{ClientError, ClientHandle, VoiceSpeed};
use yapp_domain::{AttachmentId, ChannelId, MessageId, Seq};
use yapp_protocol::http::AttachmentDto;
use yapp_protocol::voice_messages::{VoiceDto, Waveform};

use super::Stage;
use super::devices::Devices;
use super::playing::{CantPlay, Playing};
use crate::composer::{ComposeTarget, notice_line};
use crate::job::Job;
use crate::message_row::shown_name;
use crate::search::{Reply, Target};
use crate::shell::Shell;
use crate::ui::slides::Slide;

/// A download this long under way is worth saying.
const SLOW: Duration = Duration::from_millis(300);
/// Stopped this near its end, it starts over the next time.
const NEAR_END: Duration = Duration::from_millis(500);
/// What an arrow key moves by.
pub(super) const STEP: Duration = Duration::from_secs(5);

/// A voice message in a message: what's needed to play it, and to find it again.
#[derive(Debug)]
pub(crate) struct Heard {
    pub(super) file: AttachmentDto,
    pub(super) voice: VoiceDto,
    /// Who sent it.
    pub(super) who: String,
    pub(super) mine: bool,
    channel: ChannelId,
    local_id: i64,
    id: Option<MessageId>,
    seq: Option<Seq>,
    thread_root: Option<MessageId>,
}

impl Heard {
    pub(super) fn length(&self) -> Duration {
        Duration::from_millis(self.voice.duration_ms.into())
    }

    fn target(&self) -> Target {
        match (self.id, self.seq, self.thread_root) {
            (Some(message), Some(seq), _) => Target::Remote { message, seq },
            (_, None, Some(root)) => Target::InThread {
                root,
                reply: Reply::Held(self.local_id),
            },
            _ => Target::Local(self.local_id),
        }
    }
}

pub(super) enum What {
    /// Your recording in the composer.
    Draft,
    Message(Rc<Heard>),
}

pub(super) enum State {
    /// Being downloaded, to play `from` there.
    Fetching {
        from: Duration,
        since: Instant,
        _job: (Job, Task<()>),
    },
    Playing(Playing),
}

struct Listening {
    what: What,
    state: State,
}

impl Listening {
    fn position(&self) -> Duration {
        match &self.state {
            State::Fetching { from, .. } => *from,
            State::Playing(playing) => playing.position(),
        }
    }

    fn heard(&self) -> Option<&Rc<Heard>> {
        match &self.what {
            What::Draft => None,
            What::Message(heard) => Some(heard),
        }
    }
}

/// How a voice message stands, for drawing it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Standing {
    Stopped,
    /// `slow` once it takes noticeably long.
    Fetching {
        slow: bool,
    },
    Playing,
    /// It can't be played, however often you try.
    Damaged,
}

/// Whether the last draw of the channel, and of the thread, showed what plays.
#[derive(Clone, Default)]
pub(super) struct Drawn {
    channel: Rc<Cell<bool>>,
    thread: Rc<Cell<bool>>,
}

impl Drawn {
    pub(super) fn in_pane(&self, pane: ComposeTarget) -> &Rc<Cell<bool>> {
        match pane {
            ComposeTarget::Channel => &self.channel,
            ComposeTarget::Thread => &self.thread,
        }
    }
}

/// What a tick can change on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Shown {
    seconds: u64,
    bars: usize,
    standing: Standing,
    out_of_view: bool,
}

/// What's listened to, and what this device keeps about listening.
pub(super) struct Listener {
    now: Option<Listening>,
    played: HashSet<AttachmentId>,
    /// Where you stopped, until you quit.
    left_at: HashMap<AttachmentId, Duration>,
    damaged: HashSet<AttachmentId>,
    pub(super) speed: VoiceSpeed,
    pub(super) drawn: Drawn,
    /// It's a message that isn't on screen: the line on top is.
    pub(super) out_of_view: bool,
    shown: Option<Shown>,
}

impl Listener {
    pub(super) fn new(client: &ClientHandle) -> Listener {
        Listener {
            now: None,
            played: client.voice_messages_played().unwrap_or_else(|e| {
                log::warn!("which voice messages were played isn't known: {e}");
                HashSet::new()
            }),
            left_at: HashMap::new(),
            damaged: HashSet::new(),
            speed: client.voice_speed(),
            drawn: Drawn::default(),
            out_of_view: false,
            shown: None,
        }
    }

    /// Something plays, or is about to.
    pub(super) fn is_on(&self) -> bool {
        self.now.is_some()
    }

    /// The speakers are in use.
    pub(super) fn is_playing(&self) -> bool {
        matches!(&self.now, Some(now) if matches!(now.state, State::Playing(_)))
    }

    /// How fast what plays does; 0 if nothing does.
    #[cfg(test)]
    pub(super) fn plays_at(&self) -> f64 {
        match self.now.as_ref().map(|now| &now.state) {
            Some(State::Playing(playing)) => playing.speed(),
            _ => 0.0,
        }
    }

    /// Where your recording in the composer is, if it plays.
    pub(super) fn draft_at(&self) -> Option<Duration> {
        let now = self.now.as_ref()?;
        matches!(now.what, What::Draft).then(|| now.position())
    }

    /// The voice message that plays or is fetched.
    pub(super) fn heard(&self) -> Option<&Rc<Heard>> {
        self.now.as_ref()?.heard()
    }

    pub(super) fn is_at(&self, file: AttachmentId) -> bool {
        self.heard().is_some_and(|heard| heard.file.id == file)
    }

    pub(super) fn standing(&self, file: AttachmentId) -> Standing {
        match &self.now {
            Some(now) if self.is_at(file) => match &now.state {
                State::Fetching { since, .. } => Standing::Fetching {
                    slow: since.elapsed() >= SLOW,
                },
                State::Playing(_) => Standing::Playing,
            },
            _ if self.damaged.contains(&file) => Standing::Damaged,
            _ => Standing::Stopped,
        }
    }

    /// How far into `file` it is, or where you stopped; `None` if it's at its start.
    pub(super) fn position(&self, file: AttachmentId) -> Option<Duration> {
        match &self.now {
            Some(now) if self.is_at(file) => Some(now.position()),
            _ => self.left_at.get(&file).copied(),
        }
    }

    pub(super) fn is_new(&self, heard: &Heard) -> bool {
        !heard.mine && !self.played.contains(&heard.file.id)
    }

    /// Play this now, instead of whatever did.
    fn begin(&mut self, what: What, state: State) {
        self.stop();
        self.now = Some(Listening { what, state });
    }

    /// Stop, keeping where you were in a voice message. Whether something was on.
    pub(super) fn stop(&mut self) -> bool {
        self.out_of_view = false;
        self.shown = None;
        let Some(now) = self.now.take() else {
            return false;
        };
        if let Some(heard) = now.heard() {
            self.leave(heard.file.id, now.position(), heard.length());
        }
        true
    }

    pub(super) fn stop_draft(&mut self) -> bool {
        self.draft_at().is_some() && self.stop()
    }

    fn leave(&mut self, file: AttachmentId, at: Duration, length: Duration) {
        if at.is_zero() || at + NEAR_END >= length {
            self.left_at.remove(&file);
        } else {
            self.left_at.insert(file, at);
        }
    }

    /// Whether something else is to be drawn than last time.
    fn looks_different(&mut self) -> bool {
        let shown = self.now.as_ref().map(|now| {
            let at = now.position();
            let (bars, standing) = match now.heard() {
                Some(heard) => (
                    bars_played(at, heard.length()),
                    self.standing(heard.file.id),
                ),
                // Its bars are drawn from its own length: ten times a second will do.
                None => (at.as_millis() as usize / 100, Standing::Playing),
            };
            Shown {
                seconds: at.as_secs(),
                bars,
                standing,
                out_of_view: self.out_of_view,
            }
        });
        std::mem::replace(&mut self.shown, shown) != shown
    }
}

/// How many of the drawing's bars have been played `at` this far in.
pub(super) fn bars_played(at: Duration, length: Duration) -> usize {
    let part = at.as_secs_f32() / length.as_secs_f32().max(0.001);
    ((part * Waveform::PARTS as f32).round() as usize).min(Waveform::PARTS)
}

/// Where `key` moves to from `at`; `None` for other keys.
pub(super) fn keyed_place(at: Duration, length: Duration, key: &str) -> Option<Duration> {
    Some(match key {
        "right" => (at + STEP).min(length),
        "left" => at.saturating_sub(STEP),
        "home" => Duration::ZERO,
        "end" => length,
        _ => return None,
    })
}

/// Where a screen reader's move of the drawing goes from `at`: the arrows' steps, or a
/// second of its own.
pub(super) fn asked_place(at: Duration, length: Duration, to: Slide) -> Duration {
    match to {
        Slide::More => (at + STEP).min(length),
        Slide::Less => at.saturating_sub(STEP),
        Slide::To(seconds) => {
            Duration::from_secs_f64(seconds.clamp(0.0, length.as_secs_f64())).min(length)
        }
    }
}

impl Shell {
    /// `file`, a voice message, as it's in `row` of `channel`.
    pub(super) fn heard_in(
        &self,
        row: &MessageView,
        channel: ChannelId,
        file: &AttachmentDto,
        voice: VoiceDto,
    ) -> Rc<Heard> {
        Rc::new(Heard {
            file: file.clone(),
            voice,
            who: shown_name(&row.author).to_owned(),
            mine: row.author.id == self.client.user_id(),
            channel,
            local_id: row.local_id,
            id: row.id,
            seq: row.seq,
            thread_root: row.thread_root,
        })
    }

    /// Listen to your recording in the composer, from its start, or stop.
    pub(super) fn play_voice_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let voice = self.voice_messages.now.as_ref().map(|voice| &voice.stage);
        let Some(Stage::Ready { recorded, .. }) = voice else {
            return;
        };
        let file = recorded.file.clone();
        let listener = &mut self.voice_messages.listener;
        if !listener.stop_draft() {
            let devices = Devices::chosen(&self.client);
            let playing = Playing::start(devices, file, Duration::ZERO, 1.0);
            listener.begin(What::Draft, State::Playing(playing));
        }
        self.watch_voice_message(window, cx);
        cx.notify();
    }

    /// Play a voice message from where you were, or stop it.
    pub(super) fn press_play(
        &mut self,
        heard: &Rc<Heard>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.voice_messages.listener.is_at(heard.file.id) {
            return self.stop_listening(cx);
        }
        let from = self.voice_messages.listener.position(heard.file.id);
        self.listen_to(heard, from.unwrap_or_default(), window, cx);
    }

    /// Space on a message: play its voice message, or stop it. Whether it has one.
    pub(crate) fn play_row(
        &mut self,
        row: &MessageView,
        pane: ComposeTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let voice = (row.attachments.iter()).find_map(|file| Some((file, file.voice?)));
        let Some((file, voice)) = voice.filter(|_| !row.deleted && !self.is_collapsed(row)) else {
            return false;
        };
        let Some(timeline) = self.timeline_of(pane) else {
            return false;
        };
        let heard = self.heard_in(row, timeline.channel(), file, voice);
        self.press_play(&heard, window, cx);
        true
    }

    /// Play a voice message `from` there.
    pub(super) fn listen_to(
        &mut self,
        heard: &Rc<Heard>,
        from: Duration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_recording() {
            return self.show_toast("Stop recording first, then listen", None, cx);
        }
        let file = heard.file.clone();
        if self.voice_messages.listener.damaged.contains(&file.id) {
            return;
        }
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.voice_recording(&file).await });
        let stops = Job(job.abort_handle());
        // Dropped, with the download, as soon as something else is on.
        let task = cx.spawn_in(window, async move |this, cx| {
            let fetched = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.voice_message_fetched(fetched, window, cx)
            });
        });
        let state = State::Fetching {
            from,
            since: Instant::now(),
            _job: (stops, task),
        };
        (self.voice_messages.listener).begin(What::Message(heard.clone()), state);
        self.watch_voice_message(window, cx);
        cx.notify();
    }

    fn voice_message_fetched(
        &mut self,
        fetched: Result<Result<Vec<u8>, ClientError>, tokio::task::JoinError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let why = match fetched {
            Ok(Ok(file)) => {
                let devices = Devices::chosen(&self.client);
                let listener = &mut self.voice_messages.listener;
                if let Some(now) = &mut listener.now {
                    let speed = listener.speed.times();
                    let playing = Playing::start(devices, file, now.position(), speed);
                    now.state = State::Playing(playing);
                }
                self.watch_voice_message(window, cx);
                return cx.notify();
            }
            Ok(Err(e)) => crate::errors::user_message(&e, "the server"),
            Err(e) => e.to_string(),
        };
        self.stop_listening(cx);
        self.show_toast(format!("Couldn't load the voice message. {why}"), None, cx);
    }

    /// Go `to` this far into a voice message, playing it if `play` or if it already is.
    pub(super) fn go_to_place(
        &mut self,
        heard: &Rc<Heard>,
        to: Duration,
        play: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let listener = &mut self.voice_messages.listener;
        match &mut listener.now {
            Some(now) if now.heard().is_some_and(|h| h.file.id == heard.file.id) => {
                match &mut now.state {
                    State::Fetching { from, .. } => *from = to,
                    State::Playing(playing) => playing.seek(to),
                }
            }
            _ if play => self.listen_to(heard, to, window, cx),
            _ => listener.leave(heard.file.id, to, heard.length()),
        }
    }

    /// The next speed, for this voice message and those after it.
    pub(super) fn change_voice_speed(&mut self, cx: &mut Context<Self>) {
        let listener = &mut self.voice_messages.listener;
        listener.speed = listener.speed.next();
        if let Some(now) = &listener.now
            && let (What::Message(_), State::Playing(playing)) = (&now.what, &now.state)
        {
            playing.set_speed(listener.speed.times());
        }
        if let Err(e) = self.client.set_voice_speed(listener.speed) {
            log::warn!("the speed of voice messages isn't kept: {e}");
        }
        cx.notify();
    }

    /// Stop whatever plays, keeping where you were.
    pub(super) fn stop_listening(&mut self, cx: &mut Context<Self>) {
        if self.voice_messages.listener.stop() {
            self.keep_call_quiet(cx);
            cx.notify();
        }
    }

    /// The window closed, the screen locked, the computer sleeps or somebody else uses
    /// it: nothing records or plays.
    pub(crate) fn voice_messages_put_away(&mut self, cx: &mut Context<Self>) {
        self.voice_message_out_of_sight(cx);
        self.stop_listening(cx);
    }

    /// Call before drawing `pane`'s messages: where what plays was drawn is past.
    pub(crate) fn begin_drawing_voice_messages(&self, pane: ComposeTarget) {
        self.voice_messages.listener.drawn.in_pane(pane).set(false);
    }

    /// Messages changed: one that's gone, or whose author you blocked, plays no more.
    pub(crate) fn mind_what_is_heard(&mut self, cx: &mut Context<Self>) {
        let Some(heard) = self.voice_messages.listener.heard() else {
            return;
        };
        let row = match heard.id {
            Some(id) => self.client.message(id),
            None => self.client.message_at(heard.local_id),
        };
        let is_there = row.ok().flatten().is_some_and(|row| {
            let has_it = row.attachments.iter().any(|file| file.id == heard.file.id);
            has_it && !row.deleted && !self.is_collapsed(&row)
        });
        let still_yours = self.workspace_of(heard.channel).is_some()
            || self.directs.iter().any(|direct| direct.id == heard.channel);
        if !is_there || !still_yours {
            self.stop_listening(cx);
        }
    }

    /// Look at what plays: whether it can be seen, has sounded, or has ended.
    pub(super) fn listening_ticked(&mut self, cx: &mut Context<Self>) {
        let heard = self.voice_messages.listener.heard().cloned();
        // Where one is drawn, the last draw showed it or didn't.
        let drawn = &self.voice_messages.listener.drawn;
        let in_thread = self.thread.is_some() && drawn.thread.get();
        let in_channel = !self.channel_covered(cx) && drawn.channel.get();
        let out_of_view = heard.is_some() && !in_thread && !in_channel;
        let listener = &mut self.voice_messages.listener;
        listener.out_of_view = out_of_view;
        let Some(now) = &mut listener.now else {
            return;
        };
        let State::Playing(playing) = &mut now.state else {
            if listener.looks_different() {
                cx.notify();
            }
            return;
        };
        playing.look(Instant::now());
        let end = playing.end().cloned();
        let sounded = playing.has_sounded() || end == Some(Ok(()));
        if let Some(heard) = heard
            .as_ref()
            .filter(|heard| sounded && listener.is_new(heard))
        {
            listener.played.insert(heard.file.id);
            if let Err(e) = self.client.voice_message_played(heard.file.id) {
                log::warn!("that a voice message was played isn't kept: {e}");
            }
            cx.notify();
        }
        let Some(end) = end else {
            if listener.looks_different() {
                cx.notify();
            }
            return;
        };
        self.stop_listening(cx);
        let listener = &mut self.voice_messages.listener;
        match (end, heard) {
            (Ok(()), Some(heard)) => {
                listener.left_at.remove(&heard.file.id);
            }
            (Ok(()), None) => {}
            (Err(CantPlay::Damaged), Some(heard)) => {
                listener.left_at.remove(&heard.file.id);
                listener.damaged.insert(heard.file.id);
            }
            (Err(CantPlay::Speakers(why)), Some(_)) => {
                self.show_toast(format!("Couldn't play it: {why}"), None, cx)
            }
            (Err(why), None) => self.draft_not_played(why),
        }
    }

    fn draft_not_played(&mut self, why: CantPlay) {
        let why = match why {
            CantPlay::Damaged => "the recording is damaged".into(),
            CantPlay::Speakers(why) => why,
        };
        if let Some(voice) = &self.voice_messages.now {
            let at = notice_line(self.composer_showing(voice.timeline));
            self.show_problem_in(at, format!("Couldn't play it: {why}"));
        }
    }

    /// Show the message whose voice message plays.
    pub(super) fn go_to_what_is_heard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(heard) = self.voice_messages.listener.heard().cloned() else {
            return;
        };
        if self.channel != Some(heard.channel) || self.page_open() {
            self.select_channel(heard.channel, cx);
        }
        self.show_target(heard.channel, heard.target(), window, cx);
        cx.notify();
    }
}
