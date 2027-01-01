//! Screen sharing (M2b, feature `share.v1`): what a media pass lets you send into a
//! call's room, and who in a call is sharing. Sharing shows in each person's voice
//! state ([`crate::http::VoiceStateDto::sharing`]) the way muting does; the app that
//! shares says when it starts and stops (`PUT` and `DELETE /v1/voice/share`), and the
//! media server only carries a share the pass allows.
//!
//! The app says it rather than the server watching the media server's track events: the
//! server takes no events from the media server, only the app knows whether it shares a
//! window or a screen, and people in the call see the share's track itself.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

/// Something a media pass lets you send into a call's room
/// ([`crate::http::MediaGrantDto::sources`]). The media server refuses the rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaSource {
    Microphone,
    /// A window or a whole screen, as video.
    ScreenShare,
    /// The sound of what is shared.
    ScreenShareAudio,
    Camera,
    /// Your second window or screen, as video (`share.second.v1`).
    SecondScreen,
    /// A source a newer server allows that this build doesn't know.
    #[serde(other)]
    Unknown,
}

/// What someone shares, when their app knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShareKind {
    /// One window.
    Window,
    /// A whole display.
    Screen,
    /// A kind this build doesn't know.
    #[serde(other)]
    Other,
}

/// Someone in a call is sharing: what, if known, and since when.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ShareKind>,
    #[serde(with = "time::serde::rfc3339")]
    pub since: OffsetDateTime,
    /// Sound goes along with it now (`share.sound.v1`). Off also means that nobody said: an
    /// app or a server from before that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sound: bool,
}

impl ShareDto {
    /// As it's shown in `slot`: the second of two has no sound, whatever is said of it.
    pub fn in_slot(self, slot: ShareSlot) -> Self {
        let sound = self.sound && !slot.is_second();
        ShareDto { sound, ..self }
    }
}

/// Which of the two shares one person may have on at once (`share.second.v1`,
/// docs/plans/2026-12-27-two-screens.md). Each starts and stops without the other. An app
/// without the feature knows the first only, and only the first can have sound.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ShareSlot {
    #[default]
    First,
    Second,
}

impl ShareSlot {
    pub const BOTH: [ShareSlot; 2] = [ShareSlot::First, ShareSlot::Second];

    /// As a request says it.
    pub fn of(second: bool) -> Self {
        match second {
            true => ShareSlot::Second,
            false => ShareSlot::First,
        }
    }

    pub fn is_second(self) -> bool {
        self == ShareSlot::Second
    }

    /// Its place in a list of both.
    pub fn index(self) -> usize {
        usize::from(self.is_second())
    }
}

/// `PUT /v1/voice/share`: you started sharing from the device that holds your seat (or
/// switched to another window or screen: `since` stays). Forbidden where you may not
/// share; not found without a seat on this device. `DELETE /v1/voice/share` stops it.
/// `/v1/voice/second-share` does the same for a second one (`share.second.v1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StartShareRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ShareKind>,
    /// Sound goes along with it ([`ShareDto::sound`]). Turned on or off, it's the same request
    /// again. Only the first of two can have any.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sound: bool,
}

/// What a pass from a server older than `share.v1` allows, which doesn't say.
pub fn sources_before_sharing() -> Vec<MediaSource> {
    vec![MediaSource::Microphone]
}
