//! Blur and backgrounds for your camera (camera plan, slice 5): the effect you choose,
//! kept on this device, applied on the device before any frame is sent, and changed
//! during a call without turning the camera off.
//!
//! **Strong blur until you choose** (the founder's pick). The engine starts every camera
//! with an effect, and only [`CameraEffect::None`], chosen by you, sends the picture as
//! the camera took it. When the engine can't keep up, it sends you fully blurred (an
//! image background alone) rather than your room, and says why
//! ([`CameraEffectFallback`]); it never falls back to no effect.
//!
//! Backgrounds: four built in, drawn by code ([`super::backgrounds`]), or one of your own
//! pictures ([`super::own_pictures`]), prepared once and kept as our own copies in the
//! app's data folder.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::backgrounds;
use super::own_pictures::{self, PictureId};
use super::went_on_with;
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

/// What is done to your camera's picture before it's sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CameraEffect {
    /// The picture as the camera took it. Only ever by your choice.
    None,
    /// The room behind you blurred, this strongly.
    Blur(BlurStrength),
    /// One of the backgrounds that come with the app.
    Background(BuiltinBackground),
    /// One of your own pictures ([`ClientHandle::add_camera_picture`]).
    YourPicture(PictureId),
}

impl Default for CameraEffect {
    fn default() -> Self {
        CameraEffect::Blur(BlurStrength::STRONG)
    }
}

/// The backgrounds that come with the app: soft gradients and shapes in its palette,
/// drawn by code, so they cost no bytes and raise no licence question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuiltinBackground {
    /// Night blue rising into the app's accent, with soft lights.
    Dusk,
    /// Pale greys with a hint of the accent: a calm, light room.
    Mist,
    /// Deep greens, rolling.
    Meadow,
    /// Warm amber into red, low sun.
    Ember,
}

impl BuiltinBackground {
    pub const ALL: [BuiltinBackground; 4] = [Self::Dusk, Self::Mist, Self::Meadow, Self::Ember];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Dusk => "dusk",
            Self::Mist => "mist",
            Self::Meadow => "meadow",
            Self::Ember => "ember",
        }
    }
}

/// Why your camera's effect isn't running as chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CameraEffectFallback {
    /// This computer is slow for it: the person's outline is found less often, or the
    /// picture sent is smaller. The effect still runs.
    Reduced,
    /// This computer can't keep up: you're sent fully blurred (with an image background,
    /// the image alone) until the engine tries again by itself, after 30 s at first.
    TooSlow,
    /// The effect failed: sent fully blurred, as for [`Self::TooSlow`], and tried again
    /// the same way.
    Unavailable,
}

/// Who finds you in your camera's picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CameraFinder {
    /// The system's own way, Apple's on a Mac: a picture waits a moment for its outline.
    System,
    /// The same, too slow for that: each picture goes out with the outline of one before.
    SystemBeside,
    /// Our own model.
    Yapp,
}

/// How your camera's effect goes, since it went on. Numbers only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CameraFinding {
    pub finder: CameraFinder,
    /// Pictures sent, and those of them whose own outline was there in time.
    pub pictures: u64,
    pub in_time: u64,
    /// How often it went over to each of these.
    pub to_beside: u32,
    pub to_yapp: u32,
    /// How long pictures waited for their outline: half of them no longer than this, and 95
    /// of 100.
    pub median_wait: Duration,
    pub most_wait: Duration,
    /// How strong the blur is ([`BlurStrength::get`]); `None`: a picture behind you.
    pub strength: Option<u8>,
    /// The size of the pictures sent, and how many a second.
    pub size: (u32, u32),
    pub rate: u32,
}

/// How much a blur blurs, from [`Self::LIGHT`] to [`Self::MOST`]. There's nothing below
/// light: someone who chose a blur isn't to be shown nearly as the camera sees them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(from = "u8", into = "u8")]
pub struct BlurStrength(u8);

impl BlurStrength {
    /// The room softened, still recognisable.
    pub const LIGHT: Self = Self(15);
    /// The room blurred past recognising.
    pub const STRONG: Self = Self(50);
    pub const MOST: Self = Self(100);

    /// `strength`, or the nearest there is.
    pub fn new(strength: u8) -> Self {
        Self(strength.clamp(Self::LIGHT.0, Self::MOST.0))
    }

    pub const fn get(self) -> u8 {
        self.0
    }
}

impl From<u8> for BlurStrength {
    fn from(strength: u8) -> Self {
        Self::new(strength)
    }
}

impl From<BlurStrength> for u8 {
    fn from(strength: BlurStrength) -> Self {
        strength.0
    }
}

/// What else is done to your camera's picture, and what the window of effects goes back
/// to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EffectSettings {
    /// The blur you last had, for choosing it again after a background.
    pub blur: BlurStrength,
    /// All of you brighter, evenly, where the room is dark. Not done yet: only kept.
    pub better_light: bool,
    /// The picture follows you, so you stay in its middle. Not done yet: only kept.
    pub keep_in_middle: bool,
}

impl Default for EffectSettings {
    fn default() -> Self {
        EffectSettings {
            blur: BlurStrength::STRONG,
            better_light: false,
            keep_in_middle: false,
        }
    }
}

/// What the engine does to your camera's frames: [`CameraEffect`] with its picture
/// ready. Strong blur until the engine is told otherwise.
#[derive(Clone)]
pub enum CameraLook {
    /// Frames as captured.
    None,
    Blur(BlurStrength),
    /// The background replaced by this picture.
    Image(Arc<BackgroundPicture>),
}

impl Default for CameraLook {
    fn default() -> Self {
        CameraLook::Blur(BlurStrength::STRONG)
    }
}

impl PartialEq for CameraLook {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::None, Self::None) => true,
            (Self::Blur(a), Self::Blur(b)) => a == b,
            (Self::Image(a), Self::Image(b)) => Arc::ptr_eq(a, b) || a == b,
            _ => false,
        }
    }
}

impl fmt::Debug for CameraLook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => write!(f, "None"),
            Self::Blur(strength) => write!(f, "Blur({})", strength.get()),
            Self::Image(picture) => write!(f, "Image({}x{})", picture.width, picture.height),
        }
    }
}

/// A background ready to use: 8-bit RGB, packed rows, [`BACKGROUND_SIZE`] unless made
/// otherwise.
#[derive(Clone, PartialEq, Eq)]
pub struct BackgroundPicture {
    width: u32,
    height: u32,
    rgb: Vec<u8>,
}

impl fmt::Debug for BackgroundPicture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BackgroundPicture {}x{}", self.width, self.height)
    }
}

/// The size backgrounds are prepared at: the camera's picture.
pub const BACKGROUND_SIZE: (u32, u32) = (1280, 720);

impl BackgroundPicture {
    /// `None` unless `rgb` holds exactly `width`×`height` pixels, neither side zero.
    pub fn new(width: u32, height: u32, rgb: Vec<u8>) -> Option<Self> {
        let fits = width > 0 && height > 0 && rgb.len() == width as usize * height as usize * 3;
        fits.then_some(BackgroundPicture { width, height, rgb })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn rgb(&self) -> &[u8] {
        &self.rgb
    }
}

/// The preference that keeps the choice. A name an older YAPP doesn't know is strong blur
/// there, and stays as it is until something is chosen in that one.
const PREF: &str = "video.camera_effect";
/// The one that keeps [`EffectSettings`]: its own, as an older YAPP that writes the
/// camera's settings leaves out what it doesn't know.
const SETTINGS_PREF: &str = "video.effect_settings";

impl CameraEffect {
    /// As it's kept.
    pub(super) fn name(self) -> String {
        match self {
            Self::None => "none".into(),
            Self::Blur(BlurStrength::LIGHT) => "light_blur".into(),
            Self::Blur(BlurStrength::STRONG) => "strong_blur".into(),
            Self::Blur(strength) => format!("blur:{}", strength.get()),
            Self::Background(b) => format!("background:{}", b.name()),
            // The one picture there could be before there were more.
            Self::YourPicture(PictureId::FIRST) => "your_image".into(),
            Self::YourPicture(id) => format!("your_image:{id}"),
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        match name {
            "none" => Some(Self::None),
            "light_blur" => Some(Self::Blur(BlurStrength::LIGHT)),
            "strong_blur" => Some(Self::Blur(BlurStrength::STRONG)),
            "your_image" => Some(Self::YourPicture(PictureId::FIRST)),
            _ => match name.split_once(':')? {
                ("blur", strength) => {
                    let strength = strength.parse().ok()?;
                    Some(Self::Blur(BlurStrength::new(strength)))
                }
                ("your_image", id) => PictureId::from_name(id).map(Self::YourPicture),
                ("background", builtin) => BuiltinBackground::ALL
                    .into_iter()
                    .find(|b| b.name() == builtin)
                    .map(Self::Background),
                _ => None,
            },
        }
    }
}

impl ClientHandle {
    /// Your camera effect on this device (strong blur until you choose).
    pub fn camera_effect(&self) -> CameraEffect {
        chosen(&self.shared)
    }

    /// Choose the camera effect: kept on this device, and applied at once to a camera
    /// that is on, which stays on. [`ClientEvent::CameraEffectChanged`] follows.
    /// A picture of yours that isn't there sends strong blur. A blur is remembered in
    /// [`EffectSettings::blur`] as well.
    pub fn set_camera_effect(&self, effect: CameraEffect) {
        let sh = &self.shared;
        // Read before the choice changes: at first they come from it.
        let mut settings = effect_settings(sh);
        if let CameraEffect::Blur(strength) = effect {
            settings.blur = strength;
        }
        keep_settings(sh, settings);
        {
            let mut inner = sh.calls.lock();
            inner.effect_choice = Some(effect);
            inner.effect_rev += 1;
        }
        if let Err(e) = sh.cache.queue_pref(PREF, &effect.name()) {
            tracing::warn!(error = %e, "couldn't keep the camera effect");
        }
        went_on_with::chose(sh, effect);
        let _ = sh.events.send(ClientEvent::CameraEffectChanged);
    }

    /// What else is done to your camera's picture on this device.
    pub fn effect_settings(&self) -> EffectSettings {
        effect_settings(&self.shared)
    }

    /// Change them with `change`, kept on this device.
    /// [`ClientEvent::CameraEffectChanged`] follows a change.
    pub fn change_effect_settings(&self, change: impl FnOnce(&mut EffectSettings)) {
        let before = effect_settings(&self.shared);
        let mut after = before;
        change(&mut after);
        if after != before {
            keep_settings(&self.shared, after);
            let _ = (self.shared.events).send(ClientEvent::CameraEffectChanged);
        }
    }

    /// Why your camera's effect isn't running as chosen, while it isn't; `None` while it
    /// is, or without a camera on. Changes come with [`ClientEvent::CameraEffectChanged`].
    pub fn camera_effect_fallback(&self) -> Option<CameraEffectFallback> {
        self.shared.calls.lock().effect_fallback
    }

    /// How your camera's effect goes, or went with the last camera that had one; `None`
    /// before the first. At most some seconds old, and nobody is told when it changes.
    pub fn camera_finding(&self) -> Option<CameraFinding> {
        self.shared.calls.lock().camera_finding
    }
}

/// Your choice, as set this run or kept from an earlier one.
pub(crate) fn chosen(sh: &Shared) -> CameraEffect {
    if let Some(effect) = sh.calls.lock().effect_choice {
        return effect;
    }
    let stored = sh.cache.pref(PREF).ok().flatten();
    let effect = match stored.as_deref().map(CameraEffect::from_name) {
        Some(Some(effect)) => effect,
        Some(None) => {
            // Written by a newer app: the default until chosen again.
            tracing::warn!(pref = PREF, "ignoring an unreadable camera effect");
            CameraEffect::default()
        }
        None => CameraEffect::default(),
    };
    sh.calls.lock().effect_choice.get_or_insert(effect);
    effect
}

/// The name of the effect in the account's own data, whatever the whole app's is.
pub(super) fn account_name(sh: &Shared) -> String {
    let own = sh.cache.account_pref(PREF).ok().flatten();
    own.unwrap_or_else(|| CameraEffect::default().name())
}

/// The settings, as set this run or kept from an earlier one.
fn effect_settings(sh: &Shared) -> EffectSettings {
    if let Some(settings) = sh.calls.lock().effect_settings {
        return settings;
    }
    let stored = sh.cache.pref(SETTINGS_PREF).ok().flatten();
    let read = stored
        .as_deref()
        .map(serde_json::from_str::<EffectSettings>);
    let mut settings = match read {
        Some(Ok(settings)) => settings,
        Some(Err(e)) => {
            tracing::warn!(error = %e, pref = SETTINGS_PREF, "ignoring unreadable effect settings");
            EffectSettings::default()
        }
        None => EffectSettings::default(),
    };
    // Chosen before there were settings, or in an older YAPP since.
    if let CameraEffect::Blur(blur) = chosen(sh) {
        settings.blur = blur;
    }
    *(sh.calls.lock().effect_settings).get_or_insert(settings)
}

fn keep_settings(sh: &Shared, settings: EffectSettings) {
    sh.calls.lock().effect_settings = Some(settings);
    let kept = serde_json::to_string(&settings).map_err(|e| e.to_string());
    let kept = kept
        .and_then(|kept| (sh.cache.queue_pref(SETTINGS_PREF, &kept)).map_err(|e| e.to_string()));
    if let Err(error) = kept {
        tracing::warn!(error, "couldn't keep the effect settings");
    }
}

/// The choice's revision, which moves with every choice and import: the driver hands
/// the engine a new look when it does.
pub(crate) fn revision(sh: &Shared) -> u64 {
    sh.calls.lock().effect_rev
}

/// The look for your choice, its picture loaded or drawn. A picture of yours that can't
/// be read gives strong blur, never no effect.
pub(crate) fn look(sh: &Shared) -> CameraLook {
    match chosen(sh) {
        CameraEffect::None => CameraLook::None,
        CameraEffect::Blur(strength) => CameraLook::Blur(strength),
        CameraEffect::Background(builtin) => {
            CameraLook::Image(Arc::new(backgrounds::draw(builtin)))
        }
        CameraEffect::YourPicture(id) => {
            match backgrounds::load(&own_pictures::path(&sh.cache_path, id)) {
                Ok(picture) => CameraLook::Image(Arc::new(picture)),
                Err(e) => {
                    tracing::warn!(error = %e, "your background can't be read: strong blur instead");
                    CameraLook::default()
                }
            }
        }
    }
}

/// Note why the engine's effect isn't running as chosen (`None`: it is, or no camera);
/// say so if that's news.
pub(crate) fn set_fallback(sh: &Shared, fallback: Option<CameraEffectFallback>) {
    let changed = std::mem::replace(&mut sh.calls.lock().effect_fallback, fallback) != fallback;
    if changed {
        let _ = sh.events.send(ClientEvent::CameraEffectChanged);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_effect_is_kept_under_a_name_it_is_read_back_from() {
        let mut all = vec![
            CameraEffect::None,
            CameraEffect::YourPicture(PictureId::FIRST),
            CameraEffect::YourPicture(PictureId::new()),
        ];
        all.extend((15..=100).map(|n| CameraEffect::Blur(BlurStrength::new(n))));
        all.extend(BuiltinBackground::ALL.map(CameraEffect::Background));
        for effect in all {
            assert_eq!(CameraEffect::from_name(&effect.name()), Some(effect));
        }
        for unknown in [
            "sepia",
            "background:space",
            "background:",
            "blur:",
            "blur:much",
            "your_image:beach",
            "",
        ] {
            assert_eq!(CameraEffect::from_name(unknown), None, "{unknown}");
        }
    }

    /// What was kept before there were strengths and more pictures, and what an older YAPP
    /// still reads.
    #[test]
    fn the_names_from_before_mean_what_they_did() {
        for (name, effect) in [
            ("none", CameraEffect::None),
            ("light_blur", CameraEffect::Blur(BlurStrength::LIGHT)),
            ("strong_blur", CameraEffect::Blur(BlurStrength::STRONG)),
            ("your_image", CameraEffect::YourPicture(PictureId::FIRST)),
        ] {
            assert_eq!(CameraEffect::from_name(name), Some(effect));
            assert_eq!(effect.name(), name);
        }
    }

    #[test]
    fn a_blur_is_never_less_than_light_nor_more_than_the_most() {
        assert_eq!(BlurStrength::new(0), BlurStrength::LIGHT);
        assert_eq!(BlurStrength::new(255), BlurStrength::MOST);
        let kept = CameraEffect::from_name("blur:1");
        assert_eq!(kept, Some(CameraEffect::Blur(BlurStrength::LIGHT)));
        let read: EffectSettings = serde_json::from_str(r#"{"blur":3,"later":true}"#).unwrap();
        assert_eq!(read.blur, BlurStrength::LIGHT);
    }

    #[test]
    fn strong_blur_until_chosen_and_never_no_effect_by_default() {
        let strong = BlurStrength::STRONG;
        assert_eq!(CameraEffect::default(), CameraEffect::Blur(strong));
        assert_eq!(CameraLook::default(), CameraLook::Blur(strong));
    }
}
