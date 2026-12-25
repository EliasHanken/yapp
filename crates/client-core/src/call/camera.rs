//! Camera in a call (camera plan, docs/plans/2026-12-21-camera.md, slice 3): your own
//! camera, and others' cameras on their way to the UI.
//!
//! **Yours.** It starts only when you turn it on, and lives with the call: it ends when
//! you turn it off, when the call ends (leaving, the seat moving, the connection lost
//! for good) and when the engine says the camera went away. It never comes back by
//! itself, after a reconnect included. The server is told it's on *before* anything is
//! published, since that's where the room's cap is counted (`cameras_full`), and told
//! it's off once it's unpublished ([`super::announce`]); the server takes out anyone
//! publishing a camera their seat says is off.
//!
//! **Others'.** Cameras show by themselves, with no click (the founder's choice; shares
//! stay on demand), and what they cost is bounded instead:
//! - only from people in your call whose voice state says their camera is on, and never
//!   from someone you blocked;
//! - only while the app draws them ([`CameraView`]): the stage folded, another channel
//!   open or the window hidden, every camera is paused, so the media server sends none;
//! - at the size each is drawn, so the media server sends the layer that fits it
//!   ([`asked`]): the small one up to 320 pixels wide, the middle one up to 960, stretched
//!   a little, and the large one above that, for at most [`MAX_LARGE`] at once;
//! - one alone while it's enlarged, as nothing else is drawn then; in tiles at most
//!   [`MAX_CAMERAS`] at once: the most recent speakers first, then in the order the room
//!   lists them.
//!
//! Frames travel as a share's do ([`super::share`]): the newest waits for the UI, and
//! [`crate::ClientEvent::CameraFrame`] says one is there.

use std::collections::HashMap;

use yapp_domain::UserId;
use yapp_protocol::http::VoiceStateDto;

use super::{CaptureEnd, PreviewSize};

/// The most cameras received at once.
pub const MAX_CAMERAS: usize = 9;
/// The most of them received in the large layer at once: the biggest tiles first, then
/// whoever spoke last.
pub const MAX_LARGE: usize = 3;

/// A camera's small and middle layers, as they're sent (`yapp-media-livekit`).
const SMALL: TileSize = TileSize {
    width: 320,
    height: 180,
};
const MIDDLE: TileSize = TileSize {
    width: 640,
    height: 360,
};
/// How wide a picture the middle layer still does for.
const MIDDLE_UP_TO: u32 = 960;

/// Your own camera, as this device carries it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum YourCamera {
    /// Off; and why the last one stopped, if one did since the client started.
    #[default]
    Off,
    Stopped(CameraStop),
    /// Being turned on: the system asks you if it hasn't before, the server is told,
    /// then the camera opens and is published.
    Starting,
    /// Captured and sent to the call.
    On,
    /// Being turned off: nothing more is sent, and nobody is shown it any more, but the
    /// camera may still be closing (or a start called off still opening it), so its light
    /// may be on. [`Self::Stopped`] follows once it's closed.
    Stopping,
}

/// Why your camera went off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CameraStop {
    /// You turned it off.
    You,
    /// The seat left this device's call: you left, or moved.
    Left,
    /// The call dropped. The camera doesn't come back by itself.
    CallLost,
    /// The camera went away (unplugged, or taken by the system).
    SourceClosed,
    /// The system doesn't let this app use the camera: you said no, or a setting does.
    Denied,
    /// The server says you may not show a camera here.
    NotAllowed,
    /// The call has as many cameras on as it may.
    Full,
    /// Capture failed partway.
    Failed(String),
}

impl From<CaptureEnd> for CameraStop {
    fn from(end: CaptureEnd) -> Self {
        match end {
            CaptureEnd::SourceClosed => CameraStop::SourceClosed,
            CaptureEnd::Stopped => CameraStop::You,
            CaptureEnd::Failed(why) => CameraStop::Failed(why),
        }
    }
}

/// Turning your camera on didn't work.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CameraError {
    /// There's no call up on this device.
    #[error("you're not in a call on this device")]
    NotInCall,
    /// This app, or this server, can't carry a camera.
    #[error("cameras aren't available here")]
    Unavailable,
    /// It's already being turned on.
    #[error("your camera is already turning on")]
    Busy,
    /// The call has as many cameras on as it may.
    #[error(
        "this call has as many cameras on as it can take; someone has to turn theirs off first"
    )]
    Full,
    /// The system doesn't let this app use the camera.
    #[error("YAPP may not use the camera")]
    Denied,
    /// You may not show a camera here (timed out, or no right to).
    #[error("you can't turn your camera on here")]
    NotAllowed,
    /// It went off before it was on (the call ended, or you turned it off).
    #[error("your camera went off before it came on")]
    Stopped,
    /// You're trying out a role ([`crate::ClientHandle::try_out`]): it wasn't opened.
    #[error("{}", crate::trying_out::REFUSAL)]
    TryingOut,
    /// Opening, sending or telling the server didn't work.
    #[error("couldn't turn your camera on: {0}")]
    Failed(String),
}

/// A size others' cameras are drawn at, in pixels; the media server sends the smallest
/// layer that fills it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileSize {
    pub width: u32,
    pub height: u32,
}

/// How you see your own camera: how big, and as in a mirror or as others see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SelfView {
    pub size: PreviewSize,
    /// Flipped left to right, by the engine, off the UI thread. Only what you see: what
    /// is sent never is.
    pub mirrored: bool,
}

/// How big each person's tile is drawn: one size for all, and their own for those who
/// have another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TileSizes {
    all: TileSize,
    own: HashMap<UserId, TileSize>,
}

impl TileSizes {
    /// Every tile is `size`.
    pub fn all(size: TileSize) -> Self {
        TileSizes {
            all: size,
            own: HashMap::new(),
        }
    }

    /// And `user`'s is `size`.
    #[must_use]
    pub fn with(mut self, user: UserId, size: TileSize) -> Self {
        self.own.insert(user, size);
        self
    }

    fn of(&self, user: UserId) -> TileSize {
        self.own.get(&user).copied().unwrap_or(self.all)
    }
}

/// How the app draws others' cameras now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CameraView {
    /// Not drawn at all (the stage folded, another channel open, the window hidden or
    /// minimised): every camera is paused, and nothing is sent to this device.
    #[default]
    Hidden,
    /// Drawn in tiles, each of its own size.
    Tiles(TileSizes),
    /// This person's alone, enlarged to this size over the tiles.
    Enlarged(UserId, TileSize),
}

/// Which of a camera's layers a picture gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layer {
    Small,
    Middle,
    Large,
}

/// A camera's picture where it fills a tile of `tile`: a tile may be higher for its width
/// than the picture is.
fn picture_in(tile: TileSize) -> TileSize {
    match tile.width * 9 >= tile.height * 16 {
        true => TileSize {
            width: tile.width,
            height: (tile.width * 9).div_ceil(16),
        },
        false => TileSize {
            width: (tile.height * 16).div_ceil(9),
            height: tile.height,
        },
    }
}

fn layer_of(picture: TileSize) -> Layer {
    match picture.width {
        width if width <= SMALL.width => Layer::Small,
        width if width <= MIDDLE_UP_TO => Layer::Middle,
        _ => Layer::Large,
    }
}

/// The size to ask the media server for, for a picture of `picture`: its own while that
/// names the layer it gets, and the middle layer's for one that has to do with that
/// (`large` says whether it may have the large one).
fn asked(picture: TileSize, large: bool) -> TileSize {
    match layer_of(picture) {
        Layer::Small => picture,
        Layer::Large if large => picture,
        Layer::Middle | Layer::Large => TileSize {
            width: picture.width.min(MIDDLE.width),
            height: picture.height.min(MIDDLE.height),
        },
    }
}

/// The cameras to receive, and at what size: see the top for which.
pub(crate) fn to_receive(
    room: &[VoiceStateDto],
    me: UserId,
    view: CameraView,
    recent_speakers: &[UserId],
    blocked: impl Fn(UserId) -> bool,
) -> HashMap<UserId, TileSize> {
    let on: Vec<UserId> = room
        .iter()
        .filter(|s| s.camera && s.user_id != me && !blocked(s.user_id))
        .map(|s| s.user_id)
        .collect();
    let tiles = match view {
        CameraView::Hidden => return HashMap::new(),
        CameraView::Enlarged(user, size) => {
            return on
                .contains(&user)
                .then_some((user, size))
                .into_iter()
                .collect();
        }
        CameraView::Tiles(tiles) => tiles,
    };
    let speakers = recent_speakers.iter().copied().filter(|u| on.contains(u));
    let mut picked: Vec<UserId> = Vec::with_capacity(MAX_CAMERAS);
    for user in speakers.chain(on.iter().copied()) {
        if picked.len() == MAX_CAMERAS {
            break;
        }
        if !picked.contains(&user) {
            picked.push(user);
        }
    }
    sizes_asked(&tiles, &picked)
}

/// The size to ask the media server for, for each of `cameras` in `tiles`: at most
/// [`MAX_LARGE`] of them the large layer, the biggest tiles first and then as they're
/// listed.
pub fn sizes_asked(tiles: &TileSizes, cameras: &[UserId]) -> HashMap<UserId, TileSize> {
    let pictures: Vec<(UserId, TileSize)> = (cameras.iter())
        .map(|user| (*user, picture_in(tiles.of(*user))))
        .collect();
    // The biggest first; among tiles of one size, as listed: whoever spoke last.
    let mut wanting: Vec<(UserId, u32)> = (pictures.iter())
        .filter(|(_, picture)| layer_of(*picture) == Layer::Large)
        .map(|(user, picture)| (*user, picture.width))
        .collect();
    wanting.sort_by_key(|(_, width)| std::cmp::Reverse(*width));
    let large: Vec<UserId> = (wanting.into_iter().take(MAX_LARGE))
        .map(|(user, _)| user)
        .collect();
    (pictures.into_iter())
        .map(|(user, picture)| (user, asked(picture, large.contains(&user))))
        .collect()
}

/// Who spoke last, most recent first; as long as the most there may be cameras.
#[derive(Debug, Default)]
pub(crate) struct RecentSpeakers(Vec<UserId>);

impl RecentSpeakers {
    /// `speaking` speak now. Returns whether the order changed.
    pub(crate) fn heard(&mut self, speaking: impl IntoIterator<Item = UserId>) -> bool {
        let before = self.0.clone();
        for user in speaking {
            self.0.retain(|u| *u != user);
            self.0.insert(0, user);
        }
        self.0.truncate(MAX_CAMERAS * 2);
        self.0 != before
    }

    pub(crate) fn list(&self) -> &[UserId] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::ChannelId;

    const TILE: TileSize = TileSize {
        width: 320,
        height: 180,
    };
    const BIG: TileSize = TileSize {
        width: 1280,
        height: 720,
    };

    fn seat(user: UserId, room: ChannelId, camera: bool) -> VoiceStateDto {
        VoiceStateDto {
            user_id: user,
            channel_id: room,
            self_mute: false,
            self_deaf: false,
            sharing: None,
            camera,
            muted_by_staff: false,
            terminal: None,
            aside: None,
        }
    }

    fn tiles() -> CameraView {
        CameraView::Tiles(TileSizes::all(TILE))
    }

    fn sized(width: u32, height: u32) -> TileSize {
        TileSize { width, height }
    }

    /// Everyone in a room of `count` with their camera on, and you.
    fn cameras(count: usize) -> (UserId, Vec<UserId>, Vec<VoiceStateDto>) {
        let (me, room) = (UserId::new(), ChannelId::new());
        let people: Vec<UserId> = (0..count).map(|_| UserId::new()).collect();
        let seats = people.iter().map(|u| seat(*u, room, true)).collect();
        (me, people, seats)
    }

    #[test]
    fn only_cameras_that_are_on_drawn_and_not_blocked_are_received() {
        let (me, ada, bob, cy) = (UserId::new(), UserId::new(), UserId::new(), UserId::new());
        let room = ChannelId::new();
        let seats = [
            seat(me, room, true),
            seat(ada, room, true),
            seat(bob, room, false),
            seat(cy, room, true),
        ];
        let got = to_receive(&seats, me, tiles(), &[], |u| u == cy);
        assert_eq!(
            got,
            HashMap::from([(ada, TILE)]),
            "not mine, bob's off, cy blocked"
        );
        assert!(
            to_receive(&seats, me, CameraView::Hidden, &[], |_| false).is_empty(),
            "not drawn: all paused"
        );
    }

    #[test]
    fn an_enlarged_camera_is_received_alone() {
        let (me, ada, bob) = (UserId::new(), UserId::new(), UserId::new());
        let room = ChannelId::new();
        let seats = [
            seat(me, room, true),
            seat(ada, room, true),
            seat(bob, room, true),
        ];
        let enlarged = |user| CameraView::Enlarged(user, BIG);
        assert_eq!(
            to_receive(&seats, me, enlarged(ada), &[bob], |_| false),
            HashMap::from([(ada, BIG)]),
            "nobody else is on screen"
        );
        assert!(to_receive(&seats, me, enlarged(me), &[], |_| false).is_empty());
        assert!(to_receive(&seats, me, enlarged(ada), &[], |u| u == ada).is_empty());
    }

    #[test]
    fn at_most_nine_recent_speakers_first() {
        let (me, room) = (UserId::new(), ChannelId::new());
        let people: Vec<UserId> = (0..12).map(|_| UserId::new()).collect();
        let seats: Vec<_> = people.iter().map(|u| seat(*u, room, true)).collect();
        let spoke = [people[11], people[10]];
        let got = to_receive(&seats, me, tiles(), &spoke, |_| false);
        assert_eq!(got.len(), MAX_CAMERAS);
        assert_eq!((got[&people[11]], got[&people[10]]), (TILE, TILE));
        assert!(got.contains_key(&people[6]), "then in the room's order");
        assert!(!got.contains_key(&people[7]), "the rest show their avatar");
    }

    #[test]
    fn each_camera_is_asked_for_at_the_size_its_tile_shows() {
        let (me, people, seats) = cameras(4);
        let got = |tile: TileSize| {
            let view = CameraView::Tiles(TileSizes::all(tile));
            to_receive(&seats, me, view, &[], |_| false)[&people[0]]
        };
        assert_eq!(got(sized(192, 108)), sized(192, 108), "small: as it is");
        assert_eq!(got(TILE), TILE, "the small layer just fills it");
        assert_eq!(got(sized(400, 225)), sized(400, 225), "the middle one");
        assert_eq!(got(sized(624, 351)), sized(624, 351));
        assert_eq!(
            got(sized(912, 513)),
            MIDDLE,
            "still the middle one, stretched a little"
        );
        assert_eq!(got(sized(1920, 1080)), sized(1920, 1080), "the large one");
        // A tile higher for its width than a camera's picture: the picture fills it.
        assert_eq!(
            got(sized(320, 240)),
            sized(427, 240),
            "so not the small one"
        );
        assert_eq!(got(sized(1104, 720)), sized(1280, 720));
    }

    #[test]
    fn at_most_three_are_large_whoever_spoke_last_first() {
        let (me, people, seats) = cameras(9);
        let big = sized(1104, 621);
        let view = CameraView::Tiles(TileSizes::all(big));
        let spoke = [people[7], people[4]];
        let got = to_receive(&seats, me, view, &spoke, |_| false);
        let large: Vec<usize> = (0..9).filter(|i| got[&people[*i]] == big).collect();
        assert_eq!(
            large,
            [0, 4, 7],
            "the two who spoke, then as the room lists them"
        );
        let middle = (0..9).filter(|i| got[&people[*i]] == MIDDLE).count();
        assert_eq!(middle, 6, "the others still look good");
    }

    #[test]
    fn the_biggest_tiles_are_large_before_whoever_spoke() {
        let (me, people, seats) = cameras(5);
        let (cell, bigger) = (sized(1008, 567), sized(2016, 1134));
        let sizes = TileSizes::all(cell).with(people[4], bigger);
        let spoke = [people[1], people[2], people[3]];
        let got = to_receive(&seats, me, CameraView::Tiles(sizes), &spoke, |_| false);
        assert_eq!(got[&people[4]], bigger, "whoever spoke or not");
        assert_eq!((got[&people[1]], got[&people[2]]), (cell, cell));
        assert_eq!((got[&people[3]], got[&people[0]]), (MIDDLE, MIDDLE));
    }

    #[test]
    fn the_most_recent_speaker_comes_first() {
        let (ada, bob) = (UserId::new(), UserId::new());
        let mut recent = RecentSpeakers::default();
        assert!(recent.heard([ada]));
        assert!(recent.heard([bob]));
        assert_eq!(recent.list(), [bob, ada]);
        assert!(!recent.heard([bob]), "no change");
        assert!(recent.heard([ada]));
        assert_eq!(recent.list(), [ada, bob]);
    }
}
