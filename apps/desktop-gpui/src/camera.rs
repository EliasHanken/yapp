//! Cameras in your call (camera plan slice 6), first as plain decisions: what the
//! stage's camera button does, what your camera tells you when it stops or can't start,
//! whose tile draws a camera, and how big the app says it draws them. The views are
//! `camera_view.rs`.
//!
//! Others' cameras show by themselves in their tiles, in place of their face, at the
//! size the tile is drawn (client-core receives the layer that fits). Your own tile is
//! drawn from what you send, after effects, mirrored on your screen only.

use std::collections::HashSet;

use yapp_client_core::call::{
    CameraEffectFallback, CameraError, CameraSettings, CameraStop, CameraView, TileSize, YourCamera,
};
use yapp_domain::UserId;
use yapp_protocol::http::VoiceStateDto;

use crate::icons::Icon;
use crate::lifecycle::PutAway;
use crate::watching::SHARE_TILE_WIDTH;

/// Whether this app offers a camera of yours: the button, the preview, the effects and
/// Settings › Video. Shipped apps do where [`shipped_on`] says; dev builds only with the
/// test camera (`dev_camera.rs`), so walking one never opens a real camera.
pub(crate) fn camera_shown() -> bool {
    #[cfg(debug_assertions)]
    {
        crate::dev_camera::wanted()
    }
    #[cfg(not(debug_assertions))]
    {
        shipped_on(std::env::consts::OS)
    }
}

/// The systems whose shipped apps offer the camera (`std::env::consts::OS`). Linux has no
/// way to open one yet.
#[cfg(any(test, not(debug_assertions)))]
fn shipped_on(os: &str) -> bool {
    matches!(os, "macos" | "windows")
}

/// What to say when your camera turned off because the app went `away`: nothing would
/// have shown that it's on.
fn put_away_note(away: PutAway) -> &'static str {
    match away {
        PutAway::WindowClosed => "Your camera turned off when you closed the window.",
        PutAway::ScreenLocked => "Your camera turned off when the screen locked.",
        PutAway::Asleep => "Your camera turned off when the computer or its screen went to sleep.",
        PutAway::SwitchedUser => "Your camera turned off when you switched users or disconnected.",
    }
}

/// A camera tile's width on the stage, as a share's; it keeps a 16:9 shape.
pub(crate) const CAMERA_TILE_WIDTH: f32 = SHARE_TILE_WIDTH;
pub(crate) const CAMERA_TILE_HEIGHT: f32 = CAMERA_TILE_WIDTH * 9.0 / 16.0;

/// What pressing the camera button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CameraAction {
    TurnOn,
    /// Turn it off, or call off one that is starting.
    TurnOff,
}

/// The stage's camera button. Like mute and deafen it keeps its name, its icon is crossed
/// out while people don't see you, and it's pressed while the camera is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CameraButton {
    pub action: CameraAction,
    pub icon: Icon,
    pub pressed: bool,
    pub label: &'static str,
}

/// The camera button, if there is one: in builds that show it (`shown`), where this app
/// and server carry a camera (`available`), and while the call is `connected` or there
/// is a camera to turn off.
pub(crate) fn camera_button(
    shown: bool,
    available: bool,
    connected: bool,
    camera: &YourCamera,
) -> Option<CameraButton> {
    if !(shown && available) {
        return None;
    }
    let (action, icon, pressed, label) = match camera {
        YourCamera::On => (CameraAction::TurnOff, Icon::Camera, true, "Camera"),
        YourCamera::Starting => (
            CameraAction::TurnOff,
            Icon::Camera,
            true,
            "Camera (starting…)",
        ),
        // Others don't see you any more, but its light may still be on.
        YourCamera::Stopping => (
            CameraAction::TurnOff,
            Icon::CameraOff,
            false,
            "Camera (turning off…)",
        ),
        YourCamera::Off | YourCamera::Stopped(_) if connected => {
            (CameraAction::TurnOn, Icon::CameraOff, false, "Camera")
        }
        YourCamera::Off | YourCamera::Stopped(_) => return None,
    };
    Some(CameraButton {
        action,
        icon,
        pressed,
        label,
    })
}

/// The voice bar's camera button, there throughout your call so that it's found again where
/// it was left: what it does, its icon and its name. `stage` is the stage's button. A camera
/// that isn't off can be turned off here even while the stage has none.
pub(crate) fn bar_camera_button(
    stage: Option<CameraButton>,
    camera: &YourCamera,
) -> Option<(CameraAction, Icon, &'static str)> {
    let (action, icon, label) = match camera {
        YourCamera::On | YourCamera::Starting => {
            (CameraAction::TurnOff, Icon::Camera, "Turn off camera")
        }
        YourCamera::Stopping => (
            CameraAction::TurnOff,
            Icon::CameraOff,
            "Your camera is turning off…",
        ),
        YourCamera::Off | YourCamera::Stopped(_) => {
            stage?;
            (CameraAction::TurnOn, Icon::CameraOff, "Turn on camera")
        }
    };
    Some((action, icon, label))
}

/// What to tell you when your camera went from `before` to `now`: why it stopped, or why
/// it couldn't start. Nothing when you turned it off yourself, or left the call.
pub(crate) fn camera_note(before: &YourCamera, now: &YourCamera) -> Option<String> {
    let YourCamera::Stopped(stop) = now else {
        return None;
    };
    let note = match stop {
        CameraStop::You | CameraStop::Left => return None,
        CameraStop::Failed(why) if *before == YourCamera::Starting => {
            format!("Couldn't turn your camera on: {why}")
        }
        CameraStop::Failed(why) => format!("Your camera stopped: {why}"),
        CameraStop::SourceClosed => {
            "Your camera turned off: it was unplugged, or another app took it.".to_owned()
        }
        CameraStop::CallLost => "Your camera turned off when the call dropped. Turn it on \
                                 again when you're ready."
            .to_owned(),
        CameraStop::Denied => denied(std::env::consts::OS).to_owned(),
        CameraStop::NotAllowed => crate::call_refusals::NO_CAMERA.to_owned(),
        CameraStop::Full => "This call has as many cameras on as it can take; someone has to \
                             turn theirs off first."
            .to_owned(),
    };
    Some(note)
}

/// What to say when the system doesn't let the app use the camera on `os`
/// (`std::env::consts::OS`), and where that is changed.
pub(crate) fn denied(os: &str) -> &'static str {
    match os {
        "macos" => {
            "YAPP may not use your camera. Allow it in System Settings › Privacy & Security › \
             Camera."
        }
        "windows" => {
            "Windows doesn't let desktop apps use your camera. Turn it on in Settings › \
             Privacy & security › Camera."
        }
        _ => "YAPP may not use your camera. Allow it in your system's privacy settings.",
    }
}

/// The system's own page where that is changed, if `os` has one that opens by address.
pub(crate) fn privacy_page(os: &str) -> Option<&'static str> {
    match os {
        "macos" => Some("x-apple.systempreferences:com.apple.preference.security?Privacy_Camera"),
        "windows" => Some("ms-settings:privacy-webcam"),
        _ => None,
    }
}

/// What to say while your effect isn't running as chosen: what others get instead, which
/// is never your room.
pub(crate) fn effect_note(fallback: CameraEffectFallback) -> &'static str {
    match fallback {
        CameraEffectFallback::Reduced => {
            "This computer is slow for your camera effect, so your picture may be smaller and \
             its edges may follow you less closely."
        }
        CameraEffectFallback::TooSlow => {
            "This computer can't keep up with your camera effect: for now it covers the whole \
             picture, you too. Turn the camera off, or pick No effect to be seen."
        }
        CameraEffectFallback::Unavailable => {
            "Your camera effect stopped working: for now it covers the whole picture, you too. \
             Turn the camera off, or pick No effect to be seen."
        }
    }
}

/// Whether turning the camera on opens the preview first: until you turned it on from
/// there once, or always, if you chose that.
pub(crate) fn previews_first(settings: &CameraSettings) -> bool {
    settings.preview_first || !settings.previewed
}

/// What to tell you when turning the camera on was turned down before it began. A
/// refusal that also stops the camera (the call is full, not allowed, a failure) says
/// so through [`camera_note`], once.
pub(crate) fn start_error(e: &CameraError) -> Option<String> {
    let said = match e {
        CameraError::NotInCall => "You can turn your camera on once the call is connected.",
        CameraError::Busy => "Your camera is still turning on or off. Try again in a moment.",
        CameraError::Unavailable => "Cameras aren't available on this server or device.",
        CameraError::TryingOut => return Some(crate::errors::sentence(&e.to_string())),
        CameraError::Full
        | CameraError::Denied
        | CameraError::NotAllowed
        | CameraError::Stopped
        | CameraError::Failed(_) => return None,
    };
    Some(said.to_owned())
}

/// Your camera as the app follows it.
#[derive(Debug, Default)]
pub(crate) struct YourCameraNote {
    /// As last seen, to tell what changed.
    seen: YourCamera,
    /// Why it stopped or couldn't start, until you close it or turn it on again.
    pub note: Option<String>,
    /// Turned off as the app went so from your sight, which is said once it's off.
    put_away: Option<PutAway>,
    /// Why your effect isn't running as chosen, as last seen.
    effect: Option<CameraEffectFallback>,
    /// The same, until you close it.
    pub effect_note: Option<&'static str>,
}

impl YourCameraNote {
    /// Your camera is `now`: say why if it stopped by itself or couldn't start.
    pub(crate) fn changed(&mut self, now: YourCamera) {
        // Off, or why, is said only once it's closed; and by what it was before this.
        if now == self.seen || now == YourCamera::Stopping {
            return;
        }
        let put_away = match now {
            YourCamera::Stopped(_) => self.put_away.take().map(|a| put_away_note(a).to_owned()),
            // It never got to be on its way.
            YourCamera::Off => {
                self.put_away = None;
                None
            }
            _ => None,
        };
        match put_away.or_else(|| camera_note(&self.seen, &now)) {
            Some(note) => self.note = Some(note),
            None if matches!(now, YourCamera::Starting | YourCamera::On) => self.note = None,
            None => {}
        }
        self.seen = now;
    }

    /// Your camera, which is `now` on or on its way, is being turned off because the app
    /// went `away`.
    pub(crate) fn put_away(&mut self, away: PutAway, now: YourCamera) {
        self.put_away = Some(away);
        // The news of it may not have been here yet.
        self.seen = now;
    }

    /// Your effect falls back as `now` says. Slightly slower is no news in a call: the
    /// picture is still what you chose.
    pub(crate) fn effect_changed(&mut self, now: Option<CameraEffectFallback>) {
        if now != self.effect {
            self.effect = now;
            self.effect_note = now
                .filter(|why| *why != CameraEffectFallback::Reduced)
                .map(effect_note);
        }
    }
}

/// Whether `seat`'s tile draws a camera: your own while it's on (from what you send,
/// `yours_on`), someone else's while their seat says it's on and it's `received`.
pub(crate) fn draws_camera(
    seat: &VoiceStateDto,
    me: UserId,
    yours_on: bool,
    received: &HashSet<UserId>,
) -> bool {
    match seat.user_id == me {
        true => yours_on,
        false => seat.camera && received.contains(&seat.user_id),
    }
}

/// How the app draws others' cameras now, for client-core: `enlarged` alone (who, and
/// the area it fills in points), else in tiles while the stage of your call is on screen
/// (`in_view`), else hidden. `scale` is the screen's pixels a point.
pub(crate) fn camera_view(
    in_view: bool,
    enlarged: Option<(UserId, f32, f32)>,
    scale: f32,
) -> CameraView {
    match enlarged {
        Some((user, width, height)) => CameraView::Enlarged(user, pixels(width, height, scale)),
        None if in_view => CameraView::Tiles(pixels(CAMERA_TILE_WIDTH, CAMERA_TILE_HEIGHT, scale)),
        None => CameraView::Hidden,
    }
}

/// A tile `width` × `height` points big, in pixels on a screen of `scale`.
fn pixels(width: f32, height: f32, scale: f32) -> TileSize {
    let px = |points: f32| (points * scale).round().max(2.0) as u32;
    TileSize {
        width: px(width),
        height: px(height),
    }
}

/// Someone's camera, as its tile or enlarged view is named: "Ada's camera", "Your
/// camera".
pub(crate) fn camera_name(name: &str, yours: bool) -> String {
    match yours {
        true => "Your camera".to_owned(),
        false => format!("{name}'s camera"),
    }
}

#[cfg(test)]
mod tests {
    use yapp_domain::ChannelId;

    use super::*;

    const ON: YourCamera = YourCamera::On;

    #[test]
    fn shipped_apps_offer_the_camera_on_macos_and_windows_only() {
        assert!(shipped_on("macos") && shipped_on("windows"));
        assert!(!shipped_on("linux") && !shipped_on("freebsd"));
        if cfg!(not(debug_assertions)) {
            assert_eq!(camera_shown(), shipped_on(std::env::consts::OS));
        }
    }

    #[test]
    fn the_button_turns_the_camera_on_and_off_and_keeps_its_name() {
        let off = camera_button(true, true, true, &YourCamera::Off).expect("a button");
        assert_eq!(
            off,
            CameraButton {
                action: CameraAction::TurnOn,
                icon: Icon::CameraOff,
                pressed: false,
                label: "Camera",
            }
        );
        let on = camera_button(true, true, true, &ON).expect("a button");
        assert_eq!(
            (on.action, on.icon, on.pressed, on.label),
            (CameraAction::TurnOff, Icon::Camera, true, "Camera")
        );
        let starting = camera_button(true, true, true, &YourCamera::Starting).expect("a button");
        assert_eq!(
            (starting.action, starting.pressed, starting.label),
            (CameraAction::TurnOff, true, "Camera (starting…)"),
            "pressing it again calls it off"
        );
        let stopped = YourCamera::Stopped(CameraStop::Full);
        assert_eq!(
            camera_button(true, true, true, &stopped).map(|b| b.action),
            Some(CameraAction::TurnOn),
            "stopped is off"
        );
    }

    #[test]
    fn the_voice_bars_button_stays_when_the_camera_goes_off() {
        let bar = |connected, camera: &YourCamera| {
            bar_camera_button(camera_button(true, true, connected, camera), camera)
        };
        let off = Some((CameraAction::TurnOn, Icon::CameraOff, "Turn on camera"));
        assert_eq!(bar(true, &YourCamera::Off), off);
        assert_eq!(bar(true, &YourCamera::Stopped(CameraStop::You)), off);
        assert_eq!(
            bar(true, &ON),
            Some((CameraAction::TurnOff, Icon::Camera, "Turn off camera"))
        );
        assert_eq!(
            bar(true, &YourCamera::Stopping).map(|b| b.1),
            Some(Icon::CameraOff),
            "others don't see you any more"
        );
        assert_eq!(bar(false, &YourCamera::Off), None, "not connected yet");
        assert_eq!(
            bar_camera_button(None, &ON).map(|b| b.0),
            Some(CameraAction::TurnOff),
            "a camera that's on can always be turned off"
        );
    }

    #[test]
    fn the_button_shows_only_where_a_camera_can_go() {
        assert_eq!(
            camera_button(false, true, true, &YourCamera::Off),
            None,
            "not in this build"
        );
        assert_eq!(
            camera_button(true, false, true, &YourCamera::Off),
            None,
            "this server or app can't carry one"
        );
        assert_eq!(
            camera_button(true, true, false, &YourCamera::Off),
            None,
            "not connected yet"
        );
        assert_eq!(
            camera_button(true, true, false, &ON).map(|b| b.action),
            Some(CameraAction::TurnOff),
            "a camera that's on can always be turned off"
        );
    }

    #[test]
    fn a_camera_that_stops_by_itself_says_why_and_one_you_stop_says_nothing() {
        let stopped = |why| YourCamera::Stopped(why);
        assert_eq!(camera_note(&ON, &stopped(CameraStop::You)), None);
        assert_eq!(camera_note(&ON, &stopped(CameraStop::Left)), None);
        assert_eq!(camera_note(&ON, &ON), None);
        assert_eq!(
            camera_note(&ON, &stopped(CameraStop::SourceClosed)).as_deref(),
            Some("Your camera turned off: it was unplugged, or another app took it.")
        );
        assert_eq!(
            camera_note(&ON, &stopped(CameraStop::CallLost)).as_deref(),
            Some(
                "Your camera turned off when the call dropped. Turn it on again when you're ready."
            )
        );
        assert_eq!(
            camera_note(&YourCamera::Starting, &stopped(CameraStop::Full)).as_deref(),
            Some(
                "This call has as many cameras on as it can take; someone has to turn theirs \
                 off first."
            )
        );
        assert_eq!(
            camera_note(&YourCamera::Starting, &stopped(CameraStop::NotAllowed)).as_deref(),
            Some("You can't turn your camera on in this call.")
        );
        let failed = || {
            stopped(CameraStop::Failed(
                "another app is using that camera".into(),
            ))
        };
        assert_eq!(
            camera_note(&YourCamera::Starting, &failed()).as_deref(),
            Some("Couldn't turn your camera on: another app is using that camera")
        );
        assert_eq!(
            camera_note(&ON, &failed()).as_deref(),
            Some("Your camera stopped: another app is using that camera")
        );
        assert!(
            camera_note(&YourCamera::Starting, &stopped(CameraStop::Denied))
                .is_some_and(|note| note.contains("may not use") || note.contains("doesn't let")),
            "a no from the system"
        );
    }

    #[test]
    fn a_camera_the_system_refuses_says_where_to_allow_it() {
        assert!(denied("macos").contains("System Settings › Privacy & Security › Camera"));
        assert!(denied("windows").contains("Privacy & security › Camera"));
        assert!(denied("linux").contains("privacy settings"));
    }

    #[test]
    fn a_note_stays_until_the_camera_turns_on_again() {
        let mut yours = YourCameraNote::default();
        yours.changed(YourCamera::Starting);
        yours.changed(YourCamera::Stopped(CameraStop::Full));
        assert!(yours.note.is_some());
        yours.changed(YourCamera::Stopped(CameraStop::Full));
        assert!(yours.note.is_some(), "the same news again keeps it");
        yours.changed(YourCamera::Starting);
        assert_eq!(yours.note, None, "trying again clears it");
    }

    #[test]
    fn a_camera_is_said_to_be_off_only_once_its_closed() {
        let stopping = camera_button(true, true, false, &YourCamera::Stopping).expect("a button");
        assert_eq!(stopping.label, "Camera (turning off…)");

        let mut yours = YourCameraNote::default();
        yours.changed(ON);
        yours.put_away(PutAway::ScreenLocked, ON);
        yours.changed(YourCamera::Stopping);
        assert_eq!(yours.note, None, "its light may still be on");
        yours.changed(YourCamera::Stopped(CameraStop::You));
        assert!(yours.note.as_deref().unwrap().contains("screen locked"));

        let mut yours = YourCameraNote::default();
        yours.changed(YourCamera::Starting);
        yours.changed(YourCamera::Stopping);
        yours.changed(YourCamera::Stopped(CameraStop::Failed("in use".into())));
        let note = yours.note.expect("why");
        assert!(note.starts_with("Couldn't turn your camera on"), "{note}");
    }

    #[test]
    fn an_effect_that_stops_working_in_a_call_says_so_until_it_works_or_you_close_it() {
        let mut yours = YourCameraNote::default();
        yours.effect_changed(Some(CameraEffectFallback::Reduced));
        assert_eq!(yours.effect_note, None, "still what you chose");
        assert!(effect_note(CameraEffectFallback::Reduced).contains("smaller"));
        yours.effect_changed(Some(CameraEffectFallback::TooSlow));
        assert!(yours.effect_note.unwrap().contains("can't keep up"));
        yours.effect_note = None;
        yours.effect_changed(Some(CameraEffectFallback::TooSlow));
        assert_eq!(yours.effect_note, None, "closed");
        yours.effect_changed(Some(CameraEffectFallback::Unavailable));
        assert!(yours.effect_note.is_some());
        yours.effect_changed(None);
        assert_eq!(yours.effect_note, None, "it works again");
    }

    #[test]
    fn the_preview_comes_first_until_you_turned_the_camera_on_from_it() {
        let mut settings = CameraSettings::default();
        assert!(previews_first(&settings), "the first time");
        settings.previewed = true;
        assert!(!previews_first(&settings));
        settings.preview_first = true;
        assert!(previews_first(&settings), "as you chose");
    }

    #[test]
    fn a_refusal_before_it_began_says_why_once() {
        assert_eq!(
            start_error(&CameraError::NotInCall).as_deref(),
            Some("You can turn your camera on once the call is connected.")
        );
        assert_eq!(
            start_error(&CameraError::Busy).as_deref(),
            Some("Your camera is still turning on or off. Try again in a moment.")
        );
        assert_eq!(
            start_error(&CameraError::Unavailable).as_deref(),
            Some("Cameras aren't available on this server or device.")
        );
        for said_by_the_note in [
            CameraError::Denied,
            CameraError::Full,
            CameraError::NotAllowed,
            CameraError::Stopped,
            CameraError::Failed("busy".into()),
        ] {
            assert_eq!(start_error(&said_by_the_note), None, "{said_by_the_note:?}");
        }
    }

    fn seat(user: UserId, camera: bool) -> VoiceStateDto {
        VoiceStateDto {
            user_id: user,
            channel_id: ChannelId::new(),
            self_mute: false,
            self_deaf: false,
            sharing: None,
            camera,
            muted_by_staff: false,
            terminal: None,
        }
    }

    #[test]
    fn a_tile_draws_a_camera_that_is_on_and_received_and_yours_from_what_you_send() {
        let (me, ada, bob) = (UserId::new(), UserId::new(), UserId::new());
        let received = HashSet::from([ada]);
        assert!(draws_camera(&seat(ada, true), me, false, &received));
        assert!(
            !draws_camera(&seat(bob, true), me, false, &received),
            "on, but not received (past the cap): their face"
        );
        assert!(
            !draws_camera(&seat(ada, false), me, false, &received),
            "turned off, before the received set caught up"
        );
        assert!(draws_camera(&seat(me, true), me, true, &received));
        assert!(
            draws_camera(&seat(me, false), me, true, &received),
            "yours goes by this device, before the seat says so"
        );
        assert!(!draws_camera(&seat(me, true), me, false, &received));
    }

    #[test]
    fn cameras_are_received_at_the_size_they_are_drawn_and_not_off_screen() {
        assert_eq!(camera_view(false, None, 2.0), CameraView::Hidden);
        assert_eq!(
            camera_view(true, None, 2.0),
            CameraView::Tiles(TileSize {
                width: 512,
                height: 288,
            }),
            "a tile on a Retina screen"
        );
        let ada = UserId::new();
        assert_eq!(
            camera_view(false, Some((ada, 1200.0, 700.0)), 1.5),
            CameraView::Enlarged(
                ada,
                TileSize {
                    width: 1800,
                    height: 1050,
                }
            ),
            "enlarged, it fills the main area"
        );
    }

    #[test]
    fn a_camera_is_named_by_whose_it_is() {
        assert_eq!(camera_name("Ada", false), "Ada's camera");
        assert_eq!(camera_name("Ada", true), "Your camera");
    }
}
