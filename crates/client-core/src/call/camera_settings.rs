//! How your camera is used on this device (camera plan, "Settings › Video"): which one,
//! how big a picture is sent, how you see yourself, and whether others' cameras show.
//! Kept as one preference. The effect is kept apart, as it changes in a call too
//! ([`super::effects`]).
//!
//! A camera you picked is used or nothing is: if it isn't there, turning your camera on
//! says so, and no other camera opens in its place (another may show another room).

use serde::{Deserialize, Serialize};

use super::{CallError, CameraError};
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

/// A camera there is, as the engine lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Camera {
    /// The engine's own name for it.
    pub id: String,
    pub name: String,
    /// The system's default now.
    pub is_default: bool,
}

/// A camera you picked, as it was when you did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChosenCamera {
    pub id: String,
    pub name: String,
}

impl ChosenCamera {
    /// It among the cameras `present`, by its id alone. Another of the same name may be its
    /// twin, showing another room; so one the system numbers afresh when it's plugged in
    /// elsewhere has to be picked again.
    pub fn find<'a>(&self, present: &'a [Camera]) -> Option<&'a Camera> {
        present.iter().find(|c| c.id == self.id)
    }
}

/// How big a picture your camera sends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraQuality {
    /// 1280 × 720.
    #[default]
    Standard,
    /// 640 × 360, for slow or metered connections.
    DataSaver,
}

/// What the engine opens: a camera (`None`: the system's default) and how it's sent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CameraSetup {
    pub camera: Option<ChosenCamera>,
    pub quality: CameraQuality,
}

/// Your choices about cameras on this device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CameraSettings {
    /// The camera you picked; `None` follows the system's default.
    pub camera: Option<ChosenCamera>,
    pub quality: CameraQuality,
    /// You see yourself as in a mirror. Never what others see.
    pub mirror: bool,
    /// Others' cameras show; off, none is received.
    pub show_others: bool,
    /// Turning your camera on always opens the preview first.
    pub preview_first: bool,
    /// You turned your camera on from the preview once. Only an older YAPP goes by it: this one
    /// asks [`ClientHandle::camera_previews_first`].
    pub previewed: bool,
}

impl Default for CameraSettings {
    fn default() -> Self {
        CameraSettings {
            camera: None,
            quality: CameraQuality::default(),
            mirror: true,
            show_others: true,
            preview_first: false,
            previewed: false,
        }
    }
}

impl CameraSettings {
    pub(crate) fn setup(&self) -> CameraSetup {
        CameraSetup {
            camera: self.camera.clone(),
            quality: self.quality,
        }
    }
}

/// The preference that keeps them.
const PREF: &str = "video.camera_settings";

impl ClientHandle {
    /// Your choices about cameras on this device.
    pub fn camera_settings(&self) -> CameraSettings {
        settings(&self.shared)
    }

    /// Change them with `change`, kept on this device. How you see yourself and whether
    /// others' cameras show change at once; another camera or quality is used the next
    /// time yours is turned on, in a preview at once.
    /// [`ClientEvent::CameraSettingsChanged`] follows a change.
    pub fn change_camera_settings(&self, change: impl FnOnce(&mut CameraSettings)) {
        let sh = &self.shared;
        let before = settings(sh);
        let mut after = before.clone();
        change(&mut after);
        if after == before {
            return;
        }
        match serde_json::to_string(&after) {
            Ok(kept) => {
                if let Err(e) = sh.cache.queue_pref(PREF, &kept) {
                    tracing::warn!(error = %e, "couldn't keep the camera settings");
                }
            }
            Err(e) => tracing::warn!(error = %e, "couldn't write the camera settings"),
        }
        sh.calls.lock().camera_settings = Some(after);
        let _ = sh.events.send(ClientEvent::CameraSettingsChanged);
    }

    /// The cameras there are now. Opens none and asks for no permission.
    pub async fn cameras(&self) -> Result<Vec<Camera>, CameraError> {
        let Some(engine) = self.shared.calls.engine().cloned() else {
            return Ok(Vec::new());
        };
        engine.cameras().await.map_err(|e| match e {
            CallError::CameraDenied => CameraError::Denied,
            e => CameraError::Failed(e.to_string()),
        })
    }
}

/// Your choices, as set this run or kept from an earlier one.
pub(crate) fn settings(sh: &Shared) -> CameraSettings {
    if let Some(settings) = &sh.calls.lock().camera_settings {
        return settings.clone();
    }
    let stored = sh.cache.pref(PREF).ok().flatten();
    let settings = match stored.as_deref().map(serde_json::from_str) {
        Some(Ok(settings)) => settings,
        Some(Err(e)) => {
            // Written by a newer app: the defaults until chosen again.
            tracing::warn!(error = %e, pref = PREF, "ignoring unreadable camera settings");
            CameraSettings::default()
        }
        None => CameraSettings::default(),
    };
    let mut calls = sh.calls.lock();
    calls.camera_settings.get_or_insert(settings).clone()
}

/// Whether the account's own data says that it had its preview, whatever the whole app's does.
pub(super) fn account_previewed(sh: &Shared) -> bool {
    let own = sh.cache.account_pref(PREF).ok().flatten();
    let own = own.and_then(|own| serde_json::from_str::<CameraSettings>(&own).ok());
    own.is_some_and(|own| own.previewed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera(id: &str, name: &str) -> Camera {
        Camera {
            id: id.into(),
            name: name.into(),
            is_default: false,
        }
    }

    #[test]
    fn a_picked_camera_is_found_by_its_id_and_never_swapped_for_its_twin() {
        let chosen = ChosenCamera {
            id: "2".into(),
            name: "Desk".into(),
        };
        let found = |present: &[Camera]| chosen.find(present).map(|c| c.id.clone());
        let same = [camera("1", "Desk"), camera("2", "Desk")];
        assert_eq!(found(&same).as_deref(), Some("2"));
        let twin = [camera("1", "Desk"), camera("3", "Built-in")];
        assert_eq!(found(&twin), None, "unplugged: its twin isn't it");
    }

    #[test]
    fn settings_kept_by_an_older_app_take_the_defaults_for_what_is_new() {
        let kept: CameraSettings = serde_json::from_str(r#"{"mirror":false}"#).unwrap();
        assert_eq!(
            kept,
            CameraSettings {
                mirror: false,
                ..CameraSettings::default()
            }
        );
        let d = CameraSettings::default();
        assert!(d.mirror && d.show_others && !d.preview_first && !d.previewed);
    }
}
