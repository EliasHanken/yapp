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
//! Backgrounds: four built in, drawn by code ([`super::backgrounds`]), or your own
//! picture, prepared once on import and kept as our own copy in the app's data folder.

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use super::backgrounds::{self, BackgroundError};
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

/// What is done to your camera's picture before it's sent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum CameraEffect {
    /// The picture as the camera took it. Only ever by your choice.
    None,
    /// The room behind you softened; still recognisable.
    LightBlur,
    /// The room behind you blurred past recognising.
    #[default]
    StrongBlur,
    /// One of the backgrounds that come with the app.
    Background(BuiltinBackground),
    /// Your own picture ([`ClientHandle::import_camera_background`]).
    YourImage,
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

/// How much a blur blurs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlurStrength {
    Light,
    Strong,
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
        CameraLook::Blur(BlurStrength::Strong)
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
            Self::Blur(strength) => write!(f, "Blur({strength:?})"),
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

/// The preference that keeps the choice.
const PREF: &str = "video.camera_effect";

impl CameraEffect {
    fn name(self) -> String {
        match self {
            Self::None => "none".into(),
            Self::LightBlur => "light_blur".into(),
            Self::StrongBlur => "strong_blur".into(),
            Self::Background(b) => format!("background:{}", b.name()),
            Self::YourImage => "your_image".into(),
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        match name {
            "none" => Some(Self::None),
            "light_blur" => Some(Self::LightBlur),
            "strong_blur" => Some(Self::StrongBlur),
            "your_image" => Some(Self::YourImage),
            _ => {
                let builtin = name.strip_prefix("background:")?;
                BuiltinBackground::ALL
                    .into_iter()
                    .find(|b| b.name() == builtin)
                    .map(Self::Background)
            }
        }
    }
}

impl ClientHandle {
    /// Your camera effect on this device ([`CameraEffect::StrongBlur`] until you choose).
    pub fn camera_effect(&self) -> CameraEffect {
        chosen(&self.shared)
    }

    /// Choose the camera effect: kept on this device, and applied at once to a camera
    /// that is on, which stays on. [`ClientEvent::CameraEffectChanged`] follows.
    /// [`CameraEffect::YourImage`] without an imported picture sends strong blur.
    pub fn set_camera_effect(&self, effect: CameraEffect) {
        let sh = &self.shared;
        {
            let mut inner = sh.calls.lock();
            inner.effect_choice = Some(effect);
            inner.effect_rev += 1;
        }
        if let Err(e) = sh.cache.queue_pref(PREF, &effect.name()) {
            tracing::warn!(error = %e, "couldn't keep the camera effect");
        }
        let _ = sh.events.send(ClientEvent::CameraEffectChanged);
    }

    /// Make the picture at `path` your camera's background and choose it: decoded here,
    /// cropped to fill 1280×720, kept as our own copy in the app's data folder (the
    /// original isn't kept or watched; its name, path and metadata go nowhere), in place
    /// of the last one. At most
    /// 20 MB and 8192 pixels a side. On an error your choice stays as it was.
    pub async fn import_camera_background(&self, path: &Path) -> Result<(), BackgroundError> {
        let from = path.to_owned();
        let picture = tokio::task::spawn_blocking(move || backgrounds::import(&from))
            .await
            .map_err(|e| BackgroundError::Unreadable(format!("importing stopped: {e}")))??;
        let to = backgrounds::yours_path(&self.shared.cache_path);
        let keep = move || Ok(backgrounds::keep(&to, &picture)?);
        (self.shared.kept_files.unless_ended(keep).await)
            .map_err(|e| BackgroundError::NotKept(e.to_string()))?;
        self.set_camera_effect(CameraEffect::YourImage);
        Ok(())
    }

    /// Your own background as kept on this device, if you imported one, small: cropped to
    /// fill `width`×`height`, for choosing it by.
    pub async fn your_background_thumbnail(
        &self,
        width: u32,
        height: u32,
    ) -> Option<BackgroundPicture> {
        let kept = backgrounds::yours_path(&self.shared.cache_path);
        let small = move || backgrounds::thumbnail(&kept, (width.max(1), height.max(1)));
        tokio::task::spawn_blocking(small).await.ok().flatten()
    }

    /// Why your camera's effect isn't running as chosen, while it isn't; `None` while it
    /// is, or without a camera on. Changes come with [`ClientEvent::CameraEffectChanged`].
    pub fn camera_effect_fallback(&self) -> Option<CameraEffectFallback> {
        self.shared.calls.lock().effect_fallback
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
        CameraEffect::LightBlur => CameraLook::Blur(BlurStrength::Light),
        CameraEffect::StrongBlur => CameraLook::Blur(BlurStrength::Strong),
        CameraEffect::Background(builtin) => {
            CameraLook::Image(Arc::new(backgrounds::draw(builtin)))
        }
        CameraEffect::YourImage => {
            match backgrounds::load(&backgrounds::yours_path(&sh.cache_path)) {
                Ok(picture) => CameraLook::Image(Arc::new(picture)),
                Err(e) => {
                    tracing::warn!(error = %e, "your background can't be read: strong blur instead");
                    CameraLook::Blur(BlurStrength::Strong)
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
            CameraEffect::LightBlur,
            CameraEffect::StrongBlur,
            CameraEffect::YourImage,
        ];
        all.extend(BuiltinBackground::ALL.map(CameraEffect::Background));
        for effect in all {
            assert_eq!(CameraEffect::from_name(&effect.name()), Some(effect));
        }
        for unknown in ["sepia", "background:space", "background:", ""] {
            assert_eq!(CameraEffect::from_name(unknown), None, "{unknown}");
        }
    }

    #[test]
    fn strong_blur_until_chosen_and_never_no_effect_by_default() {
        assert_eq!(CameraEffect::default(), CameraEffect::StrongBlur);
        assert_eq!(
            CameraLook::default(),
            CameraLook::Blur(BlurStrength::Strong)
        );
    }
}
