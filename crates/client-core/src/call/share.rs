//! Screen sharing in a call (M2b slice 2): what you share, the shares you watch, and
//! the frames of those shares on their way to the UI.
//!
//! The engine captures and publishes; client-core decides when. A share lives with the
//! call: it ends when you stop it, when the call ends (leaving, the seat moving to
//! another channel or device, the connection lost for good), and when the engine says
//! the source went away (the window closed). It is never started again by itself: after
//! the call comes back you share again yourself (AGENT.md §15.1). What the server shows
//! others follows it ([`super::announce`]).
//!
//! Watching is on demand (M2b decision 1): a share is received only once you ask to
//! watch it, and only while its sharer is in your call and sharing. Frames are many (up
//! to 60 a second), so they don't travel as events: each watched share keeps only its
//! newest frame, and [`ClientEvent::ShareFrame`] says one is waiting. It is said again
//! only once the UI has taken that one, so a UI that draws slower than frames arrive
//! gets one event per frame it draws and never a backlog. If that event is lost (a
//! lagging receiver drops the oldest), it is said again after [`RETELL_AFTER`] frames,
//! so a watch never freezes.
//!
//! Your own share is shown to you from what is captured, never received back: the
//! engine hands its frames the same way, under your own id, at the size and rate the
//! app draws it ([`PreviewSize`]), and only while the app shows it.

use std::any::Any;
use std::collections::HashMap;
use std::fmt;
use std::hash::Hash;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use time::OffsetDateTime;
use yapp_domain::UserId;
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::{ShareKind, ShareSlot};

use super::{Calls, SoundOf, TileSize};
use crate::engine::Shared;

/// How long an engine waits for the person in the system's picker before giving up.
/// client-core waits this and the time a start takes, so a late choice still starts.
pub const PICK_WAIT: Duration = Duration::from_secs(175);

/// One of the shares someone has on ([`ShareSlot`]). A person alone means their first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ShareId {
    pub user: UserId,
    pub slot: ShareSlot,
}

impl ShareId {
    pub fn new(user: UserId, slot: ShareSlot) -> Self {
        ShareId { user, slot }
    }

    /// Both a person may have on.
    pub fn both(user: UserId) -> [ShareId; 2] {
        ShareSlot::BOTH.map(|slot| ShareId { user, slot })
    }
}

impl From<UserId> for ShareId {
    fn from(user: UserId) -> Self {
        ShareId::new(user, ShareSlot::First)
    }
}

/// What to share: one window, or a whole screen, by the platform's own id for it (the
/// `CGWindowID` or `CGDirectDisplayID` on macOS; the engine's source list on Windows and
/// Linux).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShareTarget {
    Window(u64),
    Screen(u64),
    /// Whatever the person picks in the system's own picker, which opens now: the only
    /// way to share on Linux under Wayland (the desktop portal).
    SystemPicker,
}

impl ShareTarget {
    /// What others are told you share.
    /// `None` for the system picker: the person may pick either.
    pub fn kind(self) -> Option<ShareKind> {
        match self {
            ShareTarget::Window(_) => Some(ShareKind::Window),
            ShareTarget::Screen(_) => Some(ShareKind::Screen),
            ShareTarget::SystemPicker => None,
        }
    }
}

/// A window or screen this device can share, as its engine lists them for the app's
/// own picker (where there is no system picker: Windows, and Linux without Wayland).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareSource {
    /// [`ShareTarget::Window`] or [`ShareTarget::Screen`].
    pub target: ShareTarget,
    /// The window's title, or the screen's name.
    pub title: String,
}

/// How a person picks what to share on this device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SharePicking {
    /// In the system's own picker ([`ShareTarget::SystemPicker`]): macOS, and Linux
    /// under Wayland. It offers windows and whole screens, and needs no permission to
    /// list them.
    System,
    /// In the app's own list of windows and screens
    /// ([`crate::ClientHandle::share_sources`]).
    List,
    /// This device can't share, and why, in words for the person.
    Unavailable(String),
}

/// What this device can share, from its engine (Settings shows it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareSupport {
    pub picking: SharePicking,
    /// Whether the sound of what is shared can go with it, when the person turns it on.
    pub system_audio: bool,
    /// Whether the app can close the system's picker ([`SharePicking::System`]) when a
    /// share is called off while it is open. macOS's can't be: the person picks or
    /// cancels there.
    pub picker_closes: bool,
    /// Whether a whole screen can be shared without this app's own windows on it
    /// ([`crate::ClientHandle::hides_app_in_shares`]).
    pub leaves_app_out: bool,
}

impl ShareSupport {
    /// No sharing here, because `why`.
    pub fn unavailable(why: impl Into<String>) -> Self {
        ShareSupport {
            picking: SharePicking::Unavailable(why.into()),
            system_audio: false,
            picker_closes: true,
            leaves_app_out: false,
        }
    }
}

/// Your own share, as this device carries it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ScreenShare {
    /// Not sharing; and why the last share stopped, if one did since the client started.
    #[default]
    Off,
    Stopped(ShareStop),
    /// Capture is starting; nothing is sent yet.
    Starting(ShareTarget),
    /// Captured and sent to the call.
    On(ShareTarget),
    /// Being stopped: perhaps still captured, or the server hasn't taken it back yet, which
    /// is waited for at most 5 seconds. [`Self::Stopped`] follows.
    Stopping,
}

impl ScreenShare {
    /// What is captured or about to be, if anything.
    pub fn target(&self) -> Option<ShareTarget> {
        match self {
            ScreenShare::Starting(target) | ScreenShare::On(target) => Some(*target),
            ScreenShare::Off | ScreenShare::Stopped(_) | ScreenShare::Stopping => None,
        }
    }
}

/// Why your share stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShareStop {
    /// You stopped it.
    You,
    /// The seat left this device's call: you left, or moved to another channel or
    /// another of your devices.
    Left,
    /// The call dropped. Sharing doesn't resume by itself when it comes back.
    CallLost,
    /// What you shared went away: the window closed, or the screen was unplugged.
    SourceClosed,
    /// The server says you may not share here.
    NotAllowed,
    /// Capture failed partway.
    Failed(String),
}

/// Starting a share didn't work.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ShareError {
    /// There's no call up on this device to share into.
    #[error("you're not in a call on this device")]
    NotInCall,
    /// Another share is still starting, or the last one stopping.
    #[error("a share is still starting or stopping")]
    Busy,
    /// Nothing was picked: the person closed the system's picker. Not a failure.
    #[error("nothing was picked to share")]
    Cancelled,
    /// The share stopped before it started (the call ended, or you stopped it).
    #[error("the share stopped before it started")]
    Stopped,
    /// You're trying out a role ([`crate::ClientHandle::try_out`]): nothing was captured.
    #[error("{}", crate::trying_out::REFUSAL)]
    TryingOut,
    /// Only some roles may share in this room: nothing was captured.
    #[error("only some roles may share here")]
    NotAllowed,
    /// It was meant for another call than the one you're in by now: nothing was captured.
    #[error("you're in another call now, so nothing was shared")]
    OtherCall,
    /// The server is too old for a second share: nothing was captured.
    #[error("this server takes one shared screen from each person")]
    OneOnly,
    /// Your other share shows that already: nothing was captured.
    #[error("you already share that")]
    AlreadyShared,
    /// Capturing or sending didn't work: the window is gone, permission is missing, or
    /// this app can't share on this platform.
    #[error("couldn't share: {0}")]
    Failed(String),
}

/// Why an engine ended a capture (a share, later a camera) by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureEnd {
    /// The window closed, or the screen went away.
    SourceClosed,
    /// The person stopped it outside the app (macOS's own sharing control in the menu
    /// bar).
    Stopped,
    /// Capture failed and stopped.
    Failed(String),
}

impl From<CaptureEnd> for ShareStop {
    fn from(end: CaptureEnd) -> Self {
        match end {
            CaptureEnd::SourceClosed => ShareStop::SourceClosed,
            CaptureEnd::Stopped => ShareStop::You,
            CaptureEnd::Failed(why) => ShareStop::Failed(why),
        }
    }
}

/// How big, and how often, the app draws your own share: the engine scales its frames
/// down to fit and sends no more than `fps` a second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PreviewSize {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

/// A share that started.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShareStarted {
    /// What it captures includes this app's own windows: a whole screen where they
    /// aren't left out, or a window of this app. Drawn in the app, it would show
    /// itself, smaller and smaller. [`super::CallEvent::ShareShowsThisApp`] says when that
    /// changes.
    pub shows_this_app: bool,
    /// It's of a whole screen that this app's own windows were asked to be left out of.
    /// While [`Self::shows_this_app`] says otherwise, they aren't.
    pub leaves_app_out: bool,
    /// A window this app opens during it may be in it.
    pub may_show_new_windows: bool,
    /// What its sound would be of, if it can go with it. It doesn't until it's asked for
    /// ([`super::Call::share_sound`]).
    pub sound: Option<SoundOf>,
}

/// One picture of a share.
#[derive(Clone)]
pub struct ShareFrame {
    pub width: u32,
    pub height: u32,
    pub picture: Picture,
}

impl fmt::Debug for ShareFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let picture = match self.picture {
            Picture::Bgra(_) => "bgra",
            Picture::Native(_) => "native",
        };
        f.debug_struct("ShareFrame")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("picture", &picture)
            .finish()
    }
}

/// A frame's pixels.
#[derive(Clone)]
pub enum Picture {
    /// 8 bits each of blue, green, red and alpha; rows of `width * 4` bytes, top first.
    /// Converted by the engine, off the UI thread; whoever holds the only reference can
    /// take the bytes without a copy (`Arc::try_unwrap`).
    Bgra(Arc<Vec<u8>>),
    /// The engine's own image: what it is depends on the engine (LiveKit hands the
    /// decoder's `CVPixelBuffer` on macOS, see `yapp_media_livekit::pixel_buffer`).
    Native(Arc<dyn Any + Send + Sync>),
}

/// Where an engine hands the frames of a share being watched. Cheap to clone; frames
/// sent after the watch ended go nowhere.
#[derive(Clone)]
pub struct ShareFrames {
    receive: Arc<dyn Fn(ShareFrame) + Send + Sync>,
    stopped: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl ShareFrames {
    /// Frames go to `receive` (for tests of an engine).
    pub fn new(receive: impl Fn(ShareFrame) + Send + Sync + 'static) -> Self {
        ShareFrames {
            receive: Arc::new(receive),
            stopped: None,
        }
    }

    /// `stopped` hears each time [the picture stopped](Self::stopped).
    pub(crate) fn heard_stopping(self, stopped: impl Fn() + Send + Sync + 'static) -> Self {
        let stopped = Some(Arc::new(stopped) as _);
        ShareFrames { stopped, ..self }
    }

    pub fn send(&self, frame: ShareFrame) {
        (self.receive)(frame);
    }

    /// No picture comes though the share goes on, as too much of it is lost on the way or takes
    /// too long, and the engine asked for a whole new one. Said again while that lasts.
    pub fn stopped(&self) {
        if let Some(stopped) = &self.stopped {
            stopped();
        }
    }
}

impl fmt::Debug for ShareFrames {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ShareFrames")
    }
}

/// The newest frame of each picture received, until the UI takes it: shares by [`ShareId`],
/// cameras by whose they are.
#[derive(Debug)]
pub(crate) struct FrameSlots<K> {
    slots: Mutex<HashMap<K, Slot>>,
    /// Numbers watches, so a frame from one that ended doesn't land in the next.
    watches: AtomicU64,
}

/// Frames replacing one the UI was told of but didn't take, before it is told again:
/// the event may have been lost (a lagging event receiver drops the oldest). Half a
/// second at 60 frames a second; a UI that is only slow takes sooner.
pub(crate) const RETELL_AFTER: u32 = 30;

#[derive(Debug)]
struct Slot {
    watch: u64,
    frame: Option<ShareFrame>,
    /// Frames since the UI was last told, none of them taken.
    untaken: u32,
}

impl<K> Default for FrameSlots<K> {
    fn default() -> Self {
        FrameSlots {
            slots: Mutex::default(),
            watches: AtomicU64::default(),
        }
    }
}

impl<K: Copy + Eq + Hash> FrameSlots<K> {
    /// Start keeping the frames of `of`; returns the watch's number for [`Self::put`].
    pub(crate) fn open(&self, of: K) -> u64 {
        let watch = self.watches.fetch_add(1, Ordering::Relaxed) + 1;
        let slot = Slot {
            watch,
            frame: None,
            untaken: 0,
        };
        self.lock().insert(of, slot);
        watch
    }

    /// Stop keeping the frames of `of`, and drop the one waiting.
    pub(crate) fn close(&self, of: K) {
        self.lock().remove(&of);
    }

    /// Keep `frame` as the newest of `of`, if `watch` is still the one open.
    /// Returns whether to tell the UI: when it had taken the frame before, or when it
    /// hasn't for [`RETELL_AFTER`] frames (the event may have been lost).
    pub(crate) fn put(&self, of: K, watch: u64, frame: ShareFrame) -> bool {
        let mut slots = self.lock();
        let Some(slot) = slots.get_mut(&of).filter(|s| s.watch == watch) else {
            return false;
        };
        let news = slot.frame.replace(frame).is_none() || slot.untaken >= RETELL_AFTER;
        slot.untaken = if news { 1 } else { slot.untaken + 1 };
        news
    }

    /// The newest frame of `of`, if one came since the last taken.
    pub(crate) fn take(&self, of: K) -> Option<ShareFrame> {
        self.lock().get_mut(&of)?.frame.take()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<K, Slot>> {
        self.slots.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// One time you asked to share. Between your press and the driver getting round to it, you
/// may have taken that back: then nothing is captured, not even for a moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ShareAsk {
    pub(crate) slot: ShareSlot,
    pub(crate) target: ShareTarget,
    pub(crate) asks: Asks,
    /// What was taken back by then.
    taken_back: u64,
}

/// What is asked of a slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Asks {
    /// Start a share there.
    Start,
    /// Show something else in the one that is on.
    Switch,
}

impl Calls {
    pub(super) fn share_ask(&self, slot: ShareSlot, target: ShareTarget, asks: Asks) -> ShareAsk {
        let taken_back = self.lock().yours(slot).taken_back;
        ShareAsk {
            slot,
            target,
            asks,
            taken_back,
        }
    }

    /// Take back whatever was asked of `slot` until now. The driver, told next, stops what
    /// came of it.
    pub(super) fn take_back_share(&self, slot: ShareSlot) {
        self.lock().yours_mut(slot).taken_back += 1;
    }

    /// Whether you still want what `ask` asked for.
    pub(super) fn wants_share(&self, ask: &ShareAsk) -> bool {
        self.lock().yours(ask.slot).taken_back == ask.taken_back
    }
}

/// One of your shares, as the call and the app have it.
#[derive(Debug, Default)]
pub(super) struct YourShare {
    pub(super) share: ScreenShare,
    /// What it's about to show instead, while it's on.
    pub(super) switching: Option<ShareTarget>,
    /// Counts what came of that.
    pub(super) switches: u64,
    /// Since when others last saw it on, as of the last lost connection.
    pub(super) since: Option<OffsetDateTime>,
    /// Since when others saw the last one on that stopped.
    pub(super) over: Option<OffsetDateTime>,
    /// Counts taking back what was asked of it ([`ShareAsk`]).
    pub(super) taken_back: u64,
    /// How the app shows it now; `None` while it doesn't.
    pub(super) preview: Option<PreviewSize>,
    /// What it captures of this app, while it's on.
    pub(super) started: ShareStarted,
}

/// The lines there are of a share's picture, by its size; the smallest is always sent.
const LINES: [u32; 3] = [USUAL_LINES, 1440, 2160];
pub(crate) const USUAL_LINES: u32 = 1080;

/// The most of them this computer asks for. Windows decodes on the processor, and what 4K costs
/// it there isn't measured yet (#1064).
const MOST_LINES: u32 = if cfg!(target_os = "windows") {
    1440
} else {
    2160
};

/// How many lines a share needs to be sharp where it's drawn at `size`, if more than the usual.
pub(super) fn lines_of_use(size: TileSize) -> Option<u32> {
    let high = size.height.min(size.width * 9 / 16);
    let enough = LINES.into_iter().find(|lines| *lines >= high);
    let lines = enough.unwrap_or(MOST_LINES).min(MOST_LINES);
    (lines > USUAL_LINES).then_some(lines)
}

/// The shares you asked to watch: which, and since when it has been on (`None`: that
/// wasn't known yet as you opened it).
pub(crate) type Watching = HashMap<ShareId, Option<OffsetDateTime>>;

/// Whether a share on since `known` is the one that is on since `now`: it is unless both are
/// known and differ.
pub(super) fn same(known: Option<OffsetDateTime>, now: Option<OffsetDateTime>) -> bool {
    known.is_none() || now.is_none() || known == now
}

/// Of the shares you asked to watch, those still there to watch: the sharer is in your
/// call's `room` (everyone in it), sharing the same share, and not someone you `blocked`, as
/// with cameras. The rest are forgotten, so a share that ends isn't received again when its
/// sharer shares next, not even if you weren't told of the end (you were offline), nor one
/// of someone you unblock; you open that one yourself.
/// While others are `coming_back` after a restart of the server, one whose sharer isn't back
/// in their seat may go on; they take it back with their share.
pub(crate) fn still_watchable(
    wanted: &Watching,
    room: &[VoiceStateDto],
    me: UserId,
    blocked: impl Fn(UserId) -> bool,
    coming_back: bool,
) -> Watching {
    let still = |(of, opened): (&ShareId, &Option<OffsetDateTime>)| {
        if of.user == me || blocked(of.user) {
            return None;
        }
        let Some(seat) = room.iter().find(|seat| seat.user_id == of.user) else {
            return coming_back.then_some((*of, *opened));
        };
        let since = Some(seat.share(of.slot)?.since);
        same(*opened, since).then_some((*of, since))
    };
    wanted.iter().filter_map(still).collect()
}

/// Whom you've blocked changed: their shares close. Before
/// [`ClientEvent::BlocksChanged`](crate::client::ClientEvent::BlocksChanged), so that an app
/// drawing itself again sees them closed; a call that is up looks again then too.
pub(crate) fn blocks_changed(sh: &Shared) {
    sh.calls.update_watching(sh.voice.stay(), |watching| {
        watching.retain(|of, _| !sh.blocks.contains(of.user))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::ChannelId;
    use yapp_protocol::share::ShareDto;

    #[test]
    fn a_share_shown_larger_than_1080_lines_can_use_more() {
        let lines = |width, height| lines_of_use(TileSize { width, height });
        assert_eq!(lines(640, 360), None);
        assert_eq!(lines(1920, 1080), None);
        assert_eq!(lines(2400, 1350), Some(1440));
        assert_eq!(lines(1800, 1400), None, "high, but not wide");
        for (width, height) in [(3200, 1800), (7680, 4320)] {
            assert_eq!(lines(width, height), Some(MOST_LINES));
        }
    }

    fn frame(width: u32) -> ShareFrame {
        ShareFrame {
            width,
            height: 10,
            picture: Picture::Bgra(Arc::from(vec![0u8; width as usize * 40])),
        }
    }

    #[test]
    fn the_ui_hears_of_a_frame_only_once_it_took_the_last() {
        let (slots, ada) = (FrameSlots::default(), UserId::new());
        let watch = slots.open(ada);
        assert!(slots.put(ada, watch, frame(1)), "the first is news");
        assert!(!slots.put(ada, watch, frame(2)), "not taken yet: no news");
        assert_eq!(slots.take(ada).map(|f| f.width), Some(2), "the newest");
        assert!(slots.take(ada).is_none(), "taken");
        assert!(
            slots.put(ada, watch, frame(3)),
            "taken, so the next is news"
        );
    }

    #[test]
    fn a_lost_event_doesnt_freeze_the_watch() {
        let (slots, ada) = (FrameSlots::default(), UserId::new());
        let watch = slots.open(ada);
        assert!(
            slots.put(ada, watch, frame(1)),
            "told, but the event is lost"
        );
        let quiet = (2..RETELL_AFTER + 1)
            .filter(|n| slots.put(ada, watch, frame(*n)))
            .count();
        assert_eq!(quiet, 0, "a UI that is just slow isn't flooded");
        assert!(
            slots.put(ada, watch, frame(RETELL_AFTER + 1)),
            "untaken for this many frames: told again"
        );
        assert_eq!(slots.take(ada).map(|f| f.width), Some(RETELL_AFTER + 1));
        assert!(slots.put(ada, watch, frame(1)), "and on as before");
        assert!(!slots.put(ada, watch, frame(2)));
    }

    #[test]
    fn the_system_picker_says_what_was_picked_only_later() {
        assert_eq!(ShareTarget::Window(1).kind(), Some(ShareKind::Window));
        assert_eq!(ShareTarget::Screen(1).kind(), Some(ShareKind::Screen));
        assert_eq!(ShareTarget::SystemPicker.kind(), None);
    }

    #[test]
    fn frames_of_an_ended_watch_go_nowhere() {
        let (slots, ada) = (FrameSlots::default(), UserId::new());
        let old = slots.open(ada);
        slots.close(ada);
        assert!(!slots.put(ada, old, frame(1)), "closed");
        assert!(slots.take(ada).is_none());
        let new = slots.open(ada);
        assert!(
            !slots.put(ada, old, frame(1)),
            "a late frame of the old watch"
        );
        assert!(slots.take(ada).is_none());
        assert!(slots.put(ada, new, frame(2)));
    }

    #[test]
    fn a_share_is_watched_only_while_its_sharer_is_in_your_call_and_sharing() {
        let [me, ada, bob, cy] = [(); 4].map(|()| UserId::new());
        let room = ChannelId::new();
        let seat = |user, sharing: bool| VoiceStateDto {
            user_id: user,
            channel_id: room,
            self_mute: false,
            self_deaf: false,
            sharing: sharing.then_some(ShareDto {
                kind: Some(ShareKind::Window),
                since: OffsetDateTime::UNIX_EPOCH,
                sound: false,
            }),
            camera: false,
            muted_by_staff: false,
            terminal: None,
            aside: None,
            second_share: None,
            asking: None,
        };
        let nobody = |_| false;
        let on = Some(OffsetDateTime::UNIX_EPOCH);
        let wanted = Watching::from([
            (ada.into(), on),
            (bob.into(), on),
            (cy.into(), on),
            (me.into(), on),
        ]);
        let watchable = still_watchable(
            &wanted,
            &[seat(me, true), seat(ada, true), seat(bob, false)],
            me,
            nobody,
            false,
        );
        assert_eq!(
            watchable,
            Watching::from([(ada.into(), on)]),
            "bob stopped, cy isn't in the call, and you don't watch yourself"
        );

        let earlier = Some(OffsetDateTime::UNIX_EPOCH - Duration::from_secs(60));
        let of_ada = |opened| {
            let wanted = Watching::from([(ada.into(), opened)]);
            still_watchable(&wanted, &[seat(ada, true)], me, nobody, false)
        };
        assert!(
            of_ada(earlier).is_empty(),
            "ada's next share isn't the one you opened"
        );
        assert_eq!(
            of_ada(None),
            Watching::from([(ada.into(), on)]),
            "opened before that was known"
        );
        let blocked = |user| user == ada;
        assert!(
            still_watchable(&wanted, &[seat(ada, true)], me, blocked, false).is_empty(),
            "you blocked ada"
        );

        let restarted = |room: &[VoiceStateDto], blocked: &dyn Fn(UserId) -> bool| {
            still_watchable(&wanted, room, me, blocked, true)
        };
        assert_eq!(
            restarted(&[seat(ada, true)], &nobody),
            Watching::from([(ada.into(), on), (bob.into(), on), (cy.into(), on)]),
            "bob and cy may still be on their way back"
        );
        assert_eq!(
            restarted(&[seat(ada, true), seat(bob, false)], &nobody),
            Watching::from([(ada.into(), on), (cy.into(), on)]),
            "bob is back, and stopped"
        );
        assert_eq!(
            restarted(&[], &blocked),
            Watching::from([(bob.into(), on), (cy.into(), on)]),
            "nor may someone you blocked come back"
        );
    }

    #[test]
    fn of_two_shares_only_the_one_opened_is_watched_and_ends_by_itself() {
        let (me, ada) = (UserId::new(), UserId::new());
        let on = |minute: u64| ShareDto {
            kind: Some(ShareKind::Screen),
            since: OffsetDateTime::UNIX_EPOCH + Duration::from_secs(minute * 60),
            sound: false,
        };
        let seat = |first, second| VoiceStateDto {
            user_id: ada,
            channel_id: ChannelId::new(),
            self_mute: false,
            self_deaf: false,
            sharing: first,
            camera: false,
            muted_by_staff: false,
            terminal: None,
            aside: None,
            second_share: second,
            asking: None,
        };
        let second = ShareId::new(ada, ShareSlot::Second);
        let wanted = Watching::from([(second, Some(on(2).since))]);
        let still = |seat| still_watchable(&wanted, &[seat], me, |_| false, false);
        assert_eq!(
            still(seat(Some(on(1)), Some(on(2)))),
            wanted,
            "not the first"
        );
        assert_eq!(still(seat(None, Some(on(2)))), wanted, "the first stopped");
        assert!(
            still(seat(Some(on(1)), None)).is_empty(),
            "nor instead of it"
        );
    }
}
