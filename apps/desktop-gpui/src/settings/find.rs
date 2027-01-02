//! The settings there are, by their names and the words people would really use, for
//! finding one by typing ([`crate::paged::find`]).
//!
//! A new page doesn't compile until [`settings_on`] and [`page_words`] know it, and a
//! new setting on a page fails a test until it's listed and marked with
//! [`Findable::findable`] (`every_setting_can_be_found` in `tests.rs`).

use gpui::App;
use yapp_client_core::ClientHandle;

use super::SettingsTab;
use super::appearance::{SHOW_BANNERS, SHOW_COLOURS};
use super::still_sign_in;
use crate::paged::Tab;
use crate::paged::find::Setting;
pub(crate) use crate::paged::find::{Findable, fit};
#[cfg(test)]
pub(crate) use crate::paged::find::{MARKED_FOR, marked};

#[cfg(test)]
pub(super) mod tests;

/// A setting that was found.
pub(crate) type Found = crate::paged::find::Found<SettingsTab>;

/// Under Voice's Advanced, which opens for it.
pub(crate) const SENSITIVITY: &str = "Input sensitivity";
/// As the menu of a share you watch says it too.
pub(super) const QUIETER: &str = crate::share_volume::QUIETER;
pub(super) const ASK_HOW_IT_WAS: &str = "Ask how a call was";
pub(super) const KEEP_CALL_IN_VIEW: &str = "Keep the call in view";
pub(super) const LEAVE_WHEN_ALONE: &str = "Leave when I'm alone";
/// On Sharing, where the system can leave YAPP out.
pub(super) const HIDE_YAPP: &str = "Hide YAPP when I share a whole screen";
/// On Sharing, where the graphics chip may encode what you share.
pub(super) const CHIP: &str = "Graphics chip";
/// On Sharing, where there is quick capture.
pub(super) const QUICK_CAPTURE: &str = "Send part of your screen";
/// Whether YAPP stays by the clock, where it can.
pub(crate) const STAYS: &str = "Keep running when I close the window";
/// Whether YAPP starts with Windows, where it can.
pub(crate) const STARTS: &str = "Start YAPP when I sign in to Windows";
/// On Sounds, where the server has one.
pub(super) const SOUNDBOARD: &str = "Soundboard";
/// On Notifications, for a screen reader.
pub(super) const SAY_MESSAGES: &str = "Say new messages";
/// On Notifications, while you have any.
pub(super) const ROOM_BELLS: &str = "Bells on voice rooms";

/// The settings pages there are for you before Settings opens and asks the server, for
/// ⌘K. The rest (invites, rate limits, AI tools) are found once it's open.
pub(crate) fn known_pages(client: &ClientHandle) -> Vec<SettingsTab> {
    let camera = crate::camera::camera_shown();
    let groups = SettingsTab::groups(false, false, client.server_has_apps_dev(), camera);
    groups.into_iter().flat_map(|group| group.tabs).collect()
}

/// The settings on `tab`'s page. Empty where the page is one thing, found by its name.
pub(crate) fn settings_on(tab: SettingsTab) -> &'static [Setting] {
    match tab {
        SettingsTab::Profile => &[
            (
                "Your card",
                "display name nickname username picture avatar photo banner bio about me",
            ),
            ("Status", "away busy message emoji what you're up to clear"),
            ("Your colour", "color accent"),
            ("Show my local time", "timezone zone clock"),
        ],
        SettingsTab::Account => &[
            ("Change password", "new current login"),
            (
                "Two-step sign-in",
                "2fa mfa two factor authenticator code otp login security",
            ),
            (
                "Passkeys",
                "touch id face fingerprint windows hello security key yubikey passwordless login",
            ),
            (
                still_sign_in::NAME,
                "webhook agent token end unlink computer apps",
            ),
            ("Recovery codes", "backup lost phone 2fa locked out"),
            ("Your data", "export download copy archive gdpr"),
            ("Delete account", "remove close erase leave messages"),
        ],
        SettingsTab::Devices => &[(
            "Signed-in devices",
            "sessions log out sign out computer phone",
        )],
        SettingsTab::Appearance => &[
            ("Theme", "dark light mode night system colours colors look"),
            (
                "Tone",
                "focus play mixed calm lively fun gif gifs autoplay animation stickers emoji",
            ),
            (SHOW_BANNERS, "picture under the name workspace look hide"),
            (SHOW_COLOURS, "colors tint workspace look open channel hide"),
        ],
        SettingsTab::Messages => &[(
            "Undo Send",
            "unsend delay wait take back seconds sending cancel",
        )],
        SettingsTab::Voice => &[
            (
                "Microphone",
                "mic input device headset test my level meter bluetooth",
            ),
            (
                "Speakers",
                "output device headphones headset audio sound bluetooth",
            ),
            (
                "Make everyone equally loud",
                "volume quiet even normalise normalize level",
            ),
            (
                QUIETER,
                "share screen sound duck ducking lower volume film music game voice",
            ),
            (
                "Noise suppression",
                "background cancelling reduction keyboard fan krisp",
            ),
            ("Mode", "push to talk ptt open mic key hotkey shortcut"),
            (
                LEAVE_WHEN_ALONE,
                "call empty room hang up disconnect automatic idle afk forgotten nobody stay",
            ),
            (
                KEEP_CALL_IN_VIEW,
                "picture corner share screen watch small window pip mini player elsewhere",
            ),
            (
                ASK_HOW_IT_WAS,
                "question feedback rating survey quality bad sound after telemetry",
            ),
            (
                SENSITIVITY,
                "threshold gate cut off automatic manual activity mic",
            ),
        ],
        SettingsTab::Video => &[
            (
                "Camera",
                "webcam video device picture preview test my flip mirror reversed",
            ),
            ("Effect", "blur background face track tracking filter"),
            ("Quality", "resolution hd 720p data saver bandwidth"),
            ("In calls", ""),
            ("Show others' cameras", "hide video turn off webcams data"),
            ("Always show the preview first", "camera before call check"),
        ],
        SettingsTab::Sharing => &[
            (
                "Screen sharing",
                "stream window screenshare present sound quality",
            ),
            (
                HIDE_YAPP,
                "privacy private confidential own windows show visible invisible seen leave out",
            ),
            (
                CHIP,
                "gpu card hardware encoder acceleration processor cpu nvidia geforce intel nvenc slow fps",
            ),
            (
                QUICK_CAPTURE,
                "quick capture screenshot snip region shortcut hotkey keys",
            ),
        ],
        SettingsTab::Sounds => &[
            ("Play sounds", "mute silence off effects"),
            ("Volume", "louder quieter loud quiet"),
            (
                SOUNDBOARD,
                "effects memes funny people play call turn off mute",
            ),
            ("Calls", "ring ringtone ringing sound"),
            ("People in your call", "join leave sound"),
            ("Your voice", "mute unmute deafen join leave sound"),
            ("Messages", "ping mention dm sound"),
        ],
        SettingsTab::Notifications => &[
            (
                "Show notifications",
                "alerts pop up popup banner desktop turn off mentions",
            ),
            (
                "Show message text in notifications",
                "preview hide content private",
            ),
            ("Calls", "ring ringing incoming notifications alerts"),
            (
                ROOM_BELLS,
                "tell me when someone's here is in channel joins empty turn off",
            ),
            (
                STAYS,
                "background tray taskbar icon clock minimize quit exit",
            ),
            (STARTS, "startup autostart launch boot login automatically"),
            (
                SAY_MESSAGES,
                "screen reader narrator voiceover nvda orca speak speech read aloud \
                 announce accessibility blind",
            ),
        ],
        SettingsTab::Privacy => &[
            (
                "Who can message me",
                "dm direct messages strangers requests block",
            ),
            ("Who can send me friend requests", "add strangers"),
            (
                super::direct_calls::NAME,
                "peer to peer p2p ip address calls voice network location",
            ),
            (
                super::aside::NAME,
                "side talk whisper private call voice reach few",
            ),
            (
                super::game_programs::NAME,
                "play guest number forget me chess program bot remember",
            ),
            ("Crash reports", "telemetry diagnostics send errors bugs"),
        ],
        SettingsTab::About => &[
            (
                "Updates",
                "upgrade version check new download restart beta stable channel",
            ),
            ("Version", "yapp app this what's new changelog release"),
            ("Server", "address url host"),
            ("Server version", ""),
            (
                super::licences::NAME,
                "license open source software libraries third party credits copyright ffmpeg",
            ),
        ],
        SettingsTab::Blocked
        | SettingsTab::AiTools
        | SettingsTab::Developer
        | SettingsTab::Invites
        | SettingsTab::RateLimits => &[],
    }
}

/// Whether the setting called `name` is on `tab`'s page with this server and on this
/// computer. The page asks before it draws one that may be missing and the search before
/// it offers it, so the two agree (`only_settings_that_are_there_are_offered`).
pub(crate) fn available(client: &ClientHandle, tab: SettingsTab, name: &str) -> bool {
    match (tab, name) {
        (SettingsTab::Profile, "Status" | "Your colour" | "Show my local time") => {
            client.server_has_profile_extras()
        }
        (SettingsTab::Account, "Two-step sign-in") => client.server_has_two_factor(),
        (SettingsTab::Account, "Passkeys") => client.server_has_passkeys(),
        (SettingsTab::Account, still_sign_in::NAME) => client.server_has_keys(),
        (
            SettingsTab::Voice,
            "Microphone" | "Speakers" | "Make everyone equally loud" | QUIETER,
        ) => client.has_audio_devices(),
        // Without a camera of yours, others' still show.
        (SettingsTab::Video, "In calls" | "Show others' cameras") => true,
        (SettingsTab::Video, _) => client.has_camera(),
        (SettingsTab::Sharing, HIDE_YAPP) => client.share_support().leaves_app_out,
        (SettingsTab::Sharing, CHIP) => client.can_share_on_chip(),
        (SettingsTab::Sounds, SOUNDBOARD) => client.server_has_soundboard(),
        (SettingsTab::Notifications, ROOM_BELLS) => {
            !super::notifications::room_bells(client).is_empty()
        }
        (SettingsTab::Privacy, "Who can message me") => client.server_has_dm_requests(),
        (SettingsTab::Privacy, "Who can send me friend requests") => client.server_has_friends(),
        (SettingsTab::Privacy, super::direct_calls::NAME) => client.server_has_direct_calls(),
        (SettingsTab::Privacy, super::aside::NAME) => client.server_has_asides(),
        (SettingsTab::Privacy, super::game_programs::NAME) => client.server_has_game_programs(),
        _ => true,
    }
}

/// Whether the search offers it: it's there ([`available`]), in the app as it runs now too.
pub(crate) fn offered(client: &ClientHandle, tab: SettingsTab, name: &str, cx: &App) -> bool {
    let running = match name {
        QUICK_CAPTURE => crate::quick_capture::available(cx),
        STAYS => crate::staying::offered(cx),
        STARTS => crate::startup::starts(cx).is_some(),
        _ => true,
    };
    running && available(client, tab, name)
}

/// Other words to find `tab`'s page by.
fn page_words(tab: SettingsTab) -> &'static str {
    match tab {
        SettingsTab::Profile => "me card",
        SettingsTab::Account => "security login",
        SettingsTab::Devices => "sessions",
        SettingsTab::Blocked => "block unblock ignore people",
        SettingsTab::AiTools => "mcp token claude assistant agent",
        SettingsTab::Developer => "bot api app token",
        SettingsTab::Appearance => "display",
        SettingsTab::Messages => "chat sending",
        SettingsTab::Voice => "audio call",
        SettingsTab::Video => "camera webcam",
        SettingsTab::Sharing => "screen",
        SettingsTab::Sounds => "audio",
        SettingsTab::Notifications => "alerts",
        SettingsTab::Privacy => "safety",
        SettingsTab::Invites => "invite link code join people",
        SettingsTab::RateLimits => "spam slow limit blocked requests",
        SettingsTab::About => "version help",
    }
}

impl Tab for SettingsTab {
    fn label(self) -> &'static str {
        SettingsTab::label(self)
    }

    fn icon(self) -> crate::icons::Icon {
        SettingsTab::icon(self)
    }

    fn description(self) -> &'static str {
        SettingsTab::description(self)
    }

    fn settings(self) -> &'static [Setting] {
        settings_on(self)
    }

    fn words(self) -> &'static str {
        page_words(self)
    }
}
