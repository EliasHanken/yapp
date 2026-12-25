//! Videos that play in their message (docs/plans/2026-12-24-videos-in-chat.md). What's
//! played was downloaded first, and written again by our own reader before the system
//! decodes it.
//!
//! One plays at a time in the whole app, voice messages included. It plays only while you
//! can see it: scrolled away, covered or with the window hidden it pauses, and stays where
//! it was. In a call, the call doesn't hear you while its sound plays, as with a voice
//! message.

mod card;
pub(crate) mod decoder;
mod film;
mod playing;
#[cfg(test)]
mod pretend;
mod stills;
#[cfg(test)]
mod tests;
mod turns;

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, Context, Entity, Task, Window};
use yapp_client_core::ClientError;
use yapp_client_core::cache::MessageView;
use yapp_domain::{AttachmentId, ChannelId, MessageId};
use yapp_protocol::http::AttachmentDto;
use yapp_protocol::videos::{VideoCodec, VideoDto};

use crate::composer::ComposeTarget;
use crate::job::Job;
use crate::message_row::shown_name;
use crate::share_video::Video;
use crate::shell::Shell;
use crate::voice_message::devices::Devices;
use crate::voice_message::{in_words, total};

use film::Source;
use playing::{CantShow, Pictures, Playing, Start};
use stills::Stills;
use turns::Turns;

/// How often what plays is looked at.
const TICK: Duration = Duration::from_millis(100);
/// A download this long under way is worth saying.
const SLOW: Duration = Duration::from_millis(300);
/// Paused this near its end, it starts over the next time.
const NEAR_END: Duration = Duration::from_millis(500);

/// A video where a few words stand in for it.
pub(crate) fn said(video: VideoDto) -> String {
    format!("Video, {}", total(length(video)))
}

/// What a screen reader calls a video among other words.
pub(crate) fn spoken(video: VideoDto) -> String {
    format!("video, {}", in_words(length(video)))
}

fn length(video: VideoDto) -> Duration {
    Duration::from_millis(video.duration_ms.into())
}

/// Whether videos like this one play on this system.
fn plays_here(video: VideoDto) -> bool {
    (decoder::plays() || cfg!(test)) && video.codec != VideoCodec::Unknown
}

/// A video in a message as one of the panes shows it.
#[derive(Debug)]
struct Seen {
    file: AttachmentDto,
    video: VideoDto,
    /// Who sent it.
    who: String,
    pane: ComposeTarget,
    channel: ChannelId,
    local_id: i64,
    id: Option<MessageId>,
}

impl Seen {
    fn length(&self) -> Duration {
        length(self.video)
    }

    /// The same file, in the same pane.
    fn is(&self, other: &Seen) -> bool {
        self.file.id == other.file.id && self.pane == other.pane
    }
}

/// The video you began to watch: what plays, or stands still where you paused it.
struct On {
    seen: Rc<Seen>,
    state: State,
    /// Once it's here.
    source: Option<Arc<Source>>,
    picture: Option<Entity<Video>>,
    /// Brings its pictures.
    pictures: Option<Task<()>>,
    /// That it plays without its sound was said.
    told_no_sound: bool,
    /// Whether the last draw of its pane showed it.
    drawn: Rc<Cell<bool>>,
}

enum State {
    /// Being downloaded, to play `from` there.
    Fetching {
        from: Duration,
        since: Instant,
        _job: (Job, Task<()>),
    },
    Playing(Playing),
    Paused {
        at: Duration,
        /// Gets the picture there, after a jump.
        look: Option<Playing>,
    },
}

impl On {
    fn position(&self) -> Duration {
        match &self.state {
            State::Fetching { from, .. } => *from,
            State::Playing(playing) => playing.position(),
            State::Paused { at, .. } => *at,
        }
    }

    fn is(&self, seen: &Seen) -> bool {
        self.seen.is(seen)
    }
}

/// How a video stands, for drawing it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standing {
    Stopped,
    /// `slow` once it takes noticeably long.
    Fetching {
        slow: bool,
    },
    Playing,
    Paused,
}

/// What a tick can change on screen, but for the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shown {
    seconds: u64,
    /// How far along its line it is, in steps too small to see.
    step: u64,
    standing: Standing,
    sounds: bool,
}

/// The video that's watched, and what goes with watching.
#[derive(Default)]
pub(crate) struct VideoPlayer {
    on: Option<On>,
    /// What others stopped at.
    stills: Stills,
    /// Where you were in the others, until you quit.
    left_at: HashMap<AttachmentId, Duration>,
    refused: HashMap<AttachmentId, CantShow>,
    /// For all of them, until you quit.
    muted: bool,
    turns: Arc<Turns>,
    ticker: Option<Task<()>>,
    shown: Option<Shown>,
}

impl VideoPlayer {
    /// Its sound comes out of the speakers, or is about to.
    pub(crate) fn sounds(&self) -> bool {
        matches!(&self.on, Some(On { state: State::Playing(playing), .. }) if playing.sounds())
    }

    /// Something goes on by itself, and is to be looked at.
    fn is_busy(&self) -> bool {
        match self.on.as_ref().map(|on| &on.state) {
            None | Some(State::Paused { look: None, .. }) => false,
            Some(_) => true,
        }
    }

    fn standing(&self, seen: &Seen) -> Standing {
        match self
            .on
            .as_ref()
            .filter(|on| on.is(seen))
            .map(|on| &on.state)
        {
            None => Standing::Stopped,
            Some(State::Fetching { since, .. }) => Standing::Fetching {
                slow: since.elapsed() >= SLOW,
            },
            Some(State::Playing(_)) => Standing::Playing,
            Some(State::Paused { .. }) => Standing::Paused,
        }
    }

    /// How far into it you are.
    fn position(&self, seen: &Seen) -> Duration {
        match &self.on {
            Some(on) if on.is(seen) => on.position(),
            _ => self.left_at.get(&seen.file.id).copied().unwrap_or_default(),
        }
    }

    /// The picture `seen` stands still at, or shows now.
    fn picture(&self, seen: &Seen) -> Option<&Entity<Video>> {
        match &self.on {
            Some(on) if on.is(seen) => on.picture.as_ref(),
            _ => self.stills.of(seen),
        }
    }

    /// Stop it where it is, its picture staying. Whether something was on.
    pub(crate) fn pause(&mut self, cx: &mut App) -> bool {
        match self.on.as_mut() {
            Some(on) if matches!(on.state, State::Playing(_)) => {
                on.state = State::Paused {
                    at: on.position(),
                    look: None,
                };
                // Not another picture.
                on.pictures = None;
                true
            }
            Some(on) if matches!(on.state, State::Fetching { .. }) => {
                self.leave(cx);
                true
            }
            _ => false,
        }
    }

    /// Be done with what's on, keeping where you were and its last picture.
    fn leave(&mut self, cx: &mut App) {
        self.shown = None;
        let Some(on) = self.on.take() else {
            return;
        };
        self.keep_place(on.seen.file.id, on.position(), on.seen.length());
        if let Some(picture) = on.picture {
            self.stills.keep(on.seen, picture, cx);
        }
    }

    /// Forget all of them, as when you sign out.
    pub(crate) fn end(&mut self, cx: &mut App) {
        self.leave(cx);
        self.stills.keep_only(|_| false, cx);
        *self = VideoPlayer::default();
    }

    fn keep_place(&mut self, file: AttachmentId, at: Duration, length: Duration) {
        if at.is_zero() || at + NEAR_END >= length {
            self.left_at.remove(&file);
        } else {
            self.left_at.insert(file, at);
        }
    }

    /// Call before drawing `pane`'s messages: where it was drawn is past.
    pub(crate) fn begin_drawing(&self, pane: ComposeTarget) {
        if let Some(on) = self.on.as_ref().filter(|on| on.seen.pane == pane) {
            on.drawn.set(false);
        }
    }

    /// Whether something else is to be drawn than last time.
    fn looks_different(&mut self) -> bool {
        let shown = self.on.as_ref().map(|on| {
            let at = on.position();
            let length = on.seen.length().as_millis().max(1);
            Shown {
                seconds: at.as_secs(),
                step: (at.as_millis() * 200 / length) as u64,
                standing: self.standing(&on.seen),
                sounds: self.sounds(),
            }
        });
        std::mem::replace(&mut self.shown, shown) != shown
    }
}

impl Shell {
    /// `file`, a video, as `pane` shows it in `row`; `None` if it isn't one that plays here.
    fn video_in(
        &self,
        row: &MessageView,
        pane: ComposeTarget,
        file: &AttachmentDto,
    ) -> Option<Rc<Seen>> {
        let video = file.video.filter(|video| plays_here(*video))?;
        Some(Rc::new(Seen {
            file: file.clone(),
            video,
            who: shown_name(&row.author).to_owned(),
            pane,
            channel: self.timeline_of(pane)?.channel(),
            local_id: row.local_id,
            id: row.id,
        }))
    }

    /// Space on a message: play its video, or pause it. Whether it has one.
    pub(crate) fn play_video_row(
        &mut self,
        row: &MessageView,
        pane: ComposeTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if row.deleted || self.is_collapsed(row) {
            return false;
        }
        let video = (row.attachments.iter()).find_map(|file| self.video_in(row, pane, file));
        if let Some(seen) = &video {
            self.press_watch(seen, window, cx);
        }
        video.is_some()
    }

    /// Play `file` in `row`, a video, or pause it, as its button does.
    pub(crate) fn watch_or_pause(
        &mut self,
        row: &MessageView,
        pane: ComposeTarget,
        file: &AttachmentDto,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(seen) = self.video_in(row, pane, file) {
            self.press_watch(&seen, window, cx);
        }
    }

    /// Play it from where you were, or pause it.
    fn press_watch(&mut self, seen: &Rc<Seen>, window: &mut Window, cx: &mut Context<Self>) {
        match self.video_player.standing(seen) {
            Standing::Playing | Standing::Fetching { .. } => self.pause_video(cx),
            Standing::Paused | Standing::Stopped => {
                let at = self.video_player.position(seen);
                let is_over = at + NEAR_END >= seen.length();
                let from = if is_over { Duration::ZERO } else { at };
                self.watch(seen, from, window, cx)
            }
        }
    }

    /// Play it `from` there.
    fn watch(
        &mut self,
        seen: &Rc<Seen>,
        from: Duration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_recording() {
            return self.show_toast("Stop recording first, then watch", None, cx);
        }
        if self.video_player.refused.get(&seen.file.id) == Some(&CantShow::Damaged) {
            return;
        }
        self.video_player.refused.remove(&seen.file.id);
        self.stop_listening(cx);
        let here = (self.video_player.on.as_ref())
            .filter(|on| on.is(seen))
            .is_some_and(|on| on.source.is_some());
        if here {
            self.start_video(from, false, cx);
        } else {
            self.fetch_video(seen, from, window, cx);
        }
        self.look_at_video(window, cx);
    }

    fn fetch_video(
        &mut self,
        seen: &Rc<Seen>,
        from: Duration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leave_video(cx);
        let picture = self.video_player.stills.take(seen);
        let (client, file) = (self.client.clone(), seen.file.clone());
        let job = (self.rt).spawn(async move { client.video_file(&file).await });
        let stops = Job(job.abort_handle());
        // Dropped, with the download, as soon as something else is on.
        let task = cx.spawn_in(window, async move |this, cx| {
            let fetched = match job.await {
                Ok(fetched) => fetched.map_err(|e: ClientError| {
                    crate::errors::user_message(&e, "the server").to_string()
                }),
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.video_fetched(fetched, window, cx)
            });
        });
        self.video_player.on = Some(On {
            seen: seen.clone(),
            state: State::Fetching {
                from,
                since: Instant::now(),
                _job: (stops, task),
            },
            source: None,
            picture,
            pictures: None,
            told_no_sound: false,
            // You pressed it: it's there until a draw says otherwise.
            drawn: Rc::new(Cell::new(true)),
        });
    }

    fn video_fetched(
        &mut self,
        fetched: Result<PathBuf, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(on) = &mut self.video_player.on else {
            return;
        };
        match fetched {
            Ok(file) => {
                let from = on.position();
                on.source = Some(Arc::new(Source::new(file)));
                if self.video_in_sight(window, cx) {
                    self.start_video(from, false, cx);
                } else {
                    self.pause_video(cx);
                }
            }
            Err(why) => {
                self.leave_video(cx);
                self.show_toast(format!("Couldn't load the video. {why}"), None, cx);
            }
        }
        self.look_at_video(window, cx);
    }

    /// Have the video that's here play `from` there, or if `still` show only its picture.
    fn start_video(&mut self, from: Duration, still: bool, cx: &mut Context<Self>) {
        let muted = self.video_player.muted;
        let devices = Devices::chosen(&self.client);
        let turns = self.video_player.turns.clone();
        let Some(on) = &mut self.video_player.on else {
            return;
        };
        let Some(source) = on.source.clone() else {
            return;
        };
        let start = Start { from, muted, still };
        let (playing, pictures) = Playing::new(devices, source, start, turns);
        // The last one it stopped at stays until these come.
        on.pictures = Some(show_pictures(pictures, cx));
        on.state = match still {
            true => State::Paused {
                at: from,
                look: Some(playing),
            },
            false => State::Playing(playing),
        };
        self.let_video_go(cx);
    }

    /// Have what plays do what it was told, once a call can't hear what comes of it.
    fn let_video_go(&mut self, cx: &mut Context<Self>) {
        self.keep_call_quiet(cx);
        if let Some(On {
            state:
                State::Playing(playing)
                | State::Paused {
                    look: Some(playing),
                    ..
                },
            ..
        }) = &mut self.video_player.on
        {
            playing.go();
        }
    }

    /// Go `to` this far in, playing it if `play` or if it already is.
    fn go_to_video_place(
        &mut self,
        seen: &Rc<Seen>,
        to: Duration,
        play: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let Some(on) = self.video_player.on.as_mut().filter(|on| on.is(seen)) else {
            if play {
                return self.watch(seen, to, window, cx);
            }
            return (self.video_player).keep_place(seen.file.id, to, seen.length());
        };
        match &mut on.state {
            State::Fetching { from, .. } => *from = to,
            State::Playing(playing) => {
                playing.seek(to);
                self.let_video_go(cx);
            }
            State::Paused { .. } if play => self.watch(seen, to, window, cx),
            State::Paused { .. } => {
                self.start_video(to, true, cx);
                self.look_at_video(window, cx);
            }
        }
    }

    /// Sound off, or on again, for this video and those after it.
    pub(crate) fn mute_videos(&mut self, cx: &mut Context<Self>) {
        let player = &mut self.video_player;
        player.muted = !player.muted;
        if let Some(On {
            state: State::Playing(playing),
            ..
        }) = &mut player.on
        {
            playing.mute(player.muted);
        }
        self.let_video_go(cx);
        cx.notify();
    }

    /// Stop it where it is.
    pub(crate) fn pause_video(&mut self, cx: &mut Context<Self>) {
        if self.video_player.pause(cx) {
            self.keep_call_quiet(cx);
            cx.notify();
        }
    }

    /// Be done with the video that's on.
    fn leave_video(&mut self, cx: &mut Context<Self>) {
        self.video_player.leave(cx);
        self.keep_call_quiet(cx);
        cx.notify();
    }

    /// The window shows, or doesn't: hidden, minimized or behind another app's.
    pub(crate) fn mind_video_sight(&mut self, window: &Window, cx: &mut Context<Self>) {
        let plays =
            matches!(&self.video_player.on, Some(on) if matches!(on.state, State::Playing(_)));
        if plays && !self.video_in_sight(window, cx) {
            self.pause_video(cx);
        }
    }

    fn video_in_sight(&self, window: &Window, cx: &gpui::App) -> bool {
        self.video_player.on.as_ref().is_some_and(|on| {
            let covered = match on.seen.pane {
                ComposeTarget::Channel => self.channel_covered(cx),
                ComposeTarget::Thread => {
                    self.thread.is_none() || self.page_open() || self.window_covered()
                }
            };
            window.is_visible() && !covered && on.drawn.get()
        })
    }

    /// Messages changed: a video that's gone, or whose author you blocked, isn't shown.
    pub(crate) fn mind_what_is_watched(&mut self, cx: &mut Context<Self>) {
        let is_there = |this: &Self, seen: &Seen| {
            this.file_is_there(seen.channel, seen.id, seen.local_id, seen.file.id)
        };
        if (self.video_player.on.as_ref()).is_some_and(|on| !is_there(self, &on.seen)) {
            self.leave_video(cx);
        }
        let mut stills = std::mem::take(&mut self.video_player.stills);
        stills.keep_only(|seen| is_there(self, seen), cx);
        self.video_player.stills = stills;
    }

    /// While it plays or loads: draw how far it is, and act when it ends.
    fn look_at_video(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_call_quiet(cx);
        cx.notify();
        self.video_player.ticker = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                let busy = this.update_in(cx, |this, window, cx| {
                    this.video_ticked(window, cx);
                    this.video_player.is_busy()
                });
                if !busy.unwrap_or(false) {
                    return;
                }
                cx.background_executor().timer(TICK).await;
            }
        }));
    }

    fn video_ticked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.mind_video_sight(window, cx);
        self.mind_how_video_went(cx);
        if self.video_player.looks_different() {
            cx.notify();
        }
        self.keep_call_quiet(cx);
    }

    /// Whether it has ended, or plays without its sound.
    fn mind_how_video_went(&mut self, cx: &mut Context<Self>) {
        let Some(on) = &mut self.video_player.on else {
            return;
        };
        let (playing, plays) = match &mut on.state {
            State::Playing(playing) => (playing, true),
            State::Paused {
                look: Some(playing),
                ..
            } => (playing, false),
            _ => return,
        };
        playing.mind(Instant::now());
        let end = playing.end().cloned();
        let no_sound = playing.no_speakers().filter(|_| !on.told_no_sound);
        let no_sound = no_sound.map(|why| format!("It plays without sound: {why}"));
        if let Some(says) = no_sound {
            on.told_no_sound = true;
            self.show_toast(says, None, cx);
        }
        let Some(end) = end else {
            return;
        };
        let Some(on) = &mut self.video_player.on else {
            return;
        };
        let (at, length) = (on.position(), on.seen.length());
        let at = if plays && end.is_ok() { length } else { at };
        // The last picture may be on its way still: `pictures` brings it.
        on.state = State::Paused { at, look: None };
        cx.notify();
        match end {
            Ok(()) => {}
            Err(CantShow::Failed(why)) => {
                self.show_toast(format!("Couldn't play the video: {why}"), None, cx)
            }
            Err(why) => {
                let file = on.seen.file.id;
                self.leave_video(cx);
                let player = &mut self.video_player;
                player.stills.keep_only(|seen| seen.file.id != file, cx);
                player.left_at.remove(&file);
                player.refused.insert(file, why);
            }
        }
    }

    /// The newest picture of what's on.
    fn show_video_picture(
        &mut self,
        frame: yapp_client_core::call::ShareFrame,
        cx: &mut Context<Self>,
    ) {
        let Some(on) = &mut self.video_player.on else {
            return;
        };
        match &on.picture {
            Some(video) => Video::show(video, frame, cx),
            None => {
                on.picture = Video::showing(frame, cx);
                cx.notify();
            }
        }
    }
}

/// Shows each picture as it comes, until it's dropped or there are no more.
fn show_pictures(mut pictures: Pictures, cx: &mut Context<Shell>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        while pictures.changed().await.is_ok() {
            let newest = pictures.borrow_and_update().clone();
            let Some(frame) = newest else { continue };
            if (this.update(cx, |this, cx| this.show_video_picture(frame, cx))).is_err() {
                return;
            }
        }
    })
}
