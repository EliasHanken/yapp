//! The settings that belong to the whole app, in one file in the data folder: however many
//! servers and accounts are used here, they share these. Everything else that's kept on this
//! device is the account's, in its own data ([`crate::cache`]).
//!
//! **What may go in there is [`FOR_THE_APP`], and nothing else**: nothing that tells of a
//! server, a person or a channel. Signing out doesn't delete it.
//!
//! **Until 0.0.16 these were the account's too.** The first start with this file copies them
//! from the server used last, and deletes nothing. From then on the file counts: what an older
//! YAPP changes afterwards stays in the account's data, for that one.
//!
//! **The second writing ends with 0.0.18.** In 0.0.16 and 0.0.17 each change is also written
//! where it was before ([`Cache::set_pref`]), so that an older YAPP finds it. With a file that's
//! damaged or can't be read, the account's own values count meanwhile.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use crate::cache::Cache;
use crate::error::{ClientError, Result};

const FILE: &str = "settings.json";

/// The settings of the whole app, by the names they have as preferences. In doubt, a setting
/// is the account's and isn't here: so is what hides YAPP, your share or your terminal, as a copy
/// could turn that off for another account without a word, and Focus, Mixed or Play, which goes
/// with a community's tone. One that's added is copied at the next start, as the first
/// ones were.
const FOR_THE_APP: &[&str] = &[
    // Looks.
    "appearance",
    // The microphone.
    "voice.input_device",
    "voice.input",
    "voice.input_sensitivity",
    "voice.noise_suppression",
    // The speakers, and how others sound there.
    "voice.output_device",
    "voice.even_voices",
    "voice.quieter_shares",
    // The camera and its effects.
    "video.camera_settings",
    CAMERA_EFFECT,
    "video.effect_settings",
    // What encodes your shares: it's the computer's graphics chip.
    "share.chip",
    // Keys.
    "voice.push_to_talk_key",
    "voice.aside_key",
    "voice.ask_key",
    "quick_capture",
    // Sounds, and whether notifications show.
    "sounds",
    "notifications",
    // Staying in the background.
    "stay",
    "undo_send",
    // Calls: when you leave by yourself, and how one sits in the window.
    "voice.leave_when_alone",
    "voice.keep_call_in_view",
    "stage.share_of_window",
    "stage.chat_place",
    // Where a popped-out tile floats: a corner, its size and the display. Never whose it was.
    "pop_out",
    // What you speak when you ask a bot aloud.
    "voice.ask_language",
    "voice_speed",
    "emoji.skin_tone",
    // Where games open.
    "games.own_window",
    "games.try_inside",
    "docs.tree_hidden",
];

const CAMERA_EFFECT: &str = "video.camera_effect";
/// How the effect begins that is a picture of your own. The picture is the account's and goes
/// with it, so choosing it is the account's too. The app's is unset then, which is strong blur:
/// never what was chosen before, which may show the room.
const OWN_PICTURE: &str = "your_image";

/// Whether the setting `key` is the whole app's.
pub(crate) fn is_for_the_app(key: &str) -> bool {
    FOR_THE_APP.contains(&key)
}

/// Whether the file may hold `value` for it.
pub(crate) fn may_hold(key: &str, value: &str) -> bool {
    is_for_the_app(key) && !(key == CAMERA_EFFECT && value.starts_with(OWN_PICTURE))
}

/// Each setting as it's stored; `None` for one that was never set.
type Settings = BTreeMap<String, Option<String>>;

/// As it's written.
#[derive(Default, Serialize, Deserialize)]
struct Written {
    /// A name that isn't there wasn't copied yet.
    settings: Settings,
    /// What a newer YAPP wrote besides: kept for that one.
    #[serde(flatten)]
    more: serde_json::Map<String, serde_json::Value>,
}

/// The settings of the whole app. Cheap to clone: all clones are one, and so should be all
/// clients of one app.
#[derive(Clone)]
pub struct AppSettings(Arc<Inner>);

struct Inner {
    file: PathBuf,
    /// Read once, when first asked for.
    held: Mutex<Option<Held>>,
    /// One save at a time. Nobody who reads a setting waits for it.
    saving: Mutex<()>,
    /// Changes on their way.
    coming: AtomicUsize,
}

#[derive(Default)]
struct Held {
    settings: Settings,
    /// What the file doesn't have yet.
    unsaved: Settings,
    /// There's a file that can't be read, or that a newer YAPP keeps another way.
    unreadable: bool,
}

/// It may say which devices you have: nothing for a log.
impl fmt::Debug for AppSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AppSettings")
    }
}

impl AppSettings {
    pub fn in_dir(data_dir: &Path) -> AppSettings {
        AppSettings(Arc::new(Inner {
            file: data_dir.join(FILE),
            held: Mutex::default(),
            saving: Mutex::default(),
            coming: AtomicUsize::new(0),
        }))
    }

    fn with_held<T>(&self, act: impl FnOnce(&mut Held) -> T) -> T {
        let mut held: MutexGuard<'_, Option<Held>> =
            (self.0.held.lock()).unwrap_or_else(PoisonError::into_inner);
        act(held.get_or_insert_with(|| match read(&self.0.file) {
            Ok(written) => Held {
                settings: written.settings,
                ..Held::default()
            },
            Err(e) => {
                tracing::warn!(error = %e, "the app's settings can't be read: the account's count");
                Held {
                    unreadable: true,
                    ..Held::default()
                }
            }
        }))
    }

    /// What `key` is set to, `Some(None)` if it's known to be unset. `None` if it isn't in the
    /// file: then the account's own counts.
    pub(crate) fn get(&self, key: &str) -> Option<Option<String>> {
        self.with_held(|held| held.settings.get(key).cloned())
    }

    /// Copy what the file doesn't have yet from the account's data in `cache`, which stays as
    /// it is.
    pub(crate) fn copy_from(&self, cache: &Cache) {
        let missing: Vec<&str> = self.with_held(|held| {
            let missing = |key: &&str| !held.unreadable && !held.settings.contains_key(*key);
            FOR_THE_APP.iter().copied().filter(missing).collect()
        });
        let value = |key: &str| Ok((key.to_owned(), cache.pref(key)?));
        let copied: Result<Settings> = missing.into_iter().map(value).collect();
        match copied {
            Ok(copied) => self.hold(copied),
            Err(e) => tracing::warn!(error = %e, "the settings are copied at the next start"),
        }
        self.save();
    }

    /// Say that a change comes, before it's queued: of several, only the last one saves.
    pub(crate) fn change(&self) -> Change {
        self.0.coming.fetch_add(1, Ordering::AcqRel);
        Change(self.clone())
    }

    /// All that goes into the file comes by here.
    fn hold(&self, mut new: Settings) {
        new.retain(|key, _| is_for_the_app(key));
        for (key, value) in &mut new {
            value.take_if(|value| !may_hold(key, value));
        }
        self.with_held(|held| {
            held.settings.extend(new.clone());
            held.unsaved.extend(new);
        });
    }

    /// Write what isn't saved yet. If that fails it still counts while the app runs, and is
    /// tried again with the next change and as a client closes.
    pub(crate) fn save(&self) {
        let _turn = (self.0.saving.lock()).unwrap_or_else(PoisonError::into_inner);
        let (held, unsaved) = self.with_held(|held| (held.settings.clone(), held.unsaved.clone()));
        if unsaved.is_empty() {
            return;
        }
        match write(&self.0.file, held, unsaved.clone()) {
            // One that changed meanwhile isn't saved yet.
            Ok(()) => self.with_held(|held| {
                (held.unsaved).retain(|key, value| unsaved.get(key) != Some(value));
            }),
            Err(e) => tracing::warn!(error = %e, "couldn't save the app's settings"),
        }
    }
}

/// A change on its way. Saved as it goes, if none comes after it: a slider that's dragged
/// changes a setting many times over.
pub(crate) struct Change(AppSettings);

impl Change {
    /// It's made: `key` is `value` now, or unset.
    pub(crate) fn made(self, key: String, value: Option<String>) {
        self.0.hold(BTreeMap::from([(key, value)]));
    }
}

impl Drop for Change {
    fn drop(&mut self) {
        if (self.0.0.coming).fetch_sub(1, Ordering::AcqRel) == 1 {
            self.0.save();
        }
    }
}

/// What's in `file`: nothing before there's one, and when it's damaged. One that can't be read
/// now, or that a newer YAPP keeps another way, is an error.
fn read(file: &Path) -> Result<Written> {
    let json = match std::fs::read(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Written::default()),
        json => json?,
    };
    serde_json::from_slice(&json).or_else(|e| {
        if serde_json::from_slice::<serde::de::IgnoredAny>(&json).is_ok() {
            return Err(ClientError::Corrupt(format!("the app's settings: {e}")));
        }
        tracing::warn!(error = %e, "the file of the app's settings is damaged");
        Ok(Written::default())
    })
}

/// Put `unsaved` into `file`, over what it has now. What it lost, by damage, is as `held`.
fn write(file: &Path, held: Settings, unsaved: Settings) -> Result<()> {
    let mut written = read(file)?;
    let there = std::mem::replace(&mut written.settings, held);
    written.settings.extend(there);
    written.settings.extend(unsaved);
    let json =
        serde_json::to_vec_pretty(&written).map_err(|e| ClientError::Corrupt(e.to_string()))?;
    // A name of its own: another copy of the app may be saving too.
    let tmp = format!("settings-{:016x}.tmp", fastrand::u64(..));
    crate::session::save_file_by_way_of(&file.with_file_name(tmp), file, &json)
}

#[cfg(test)]
mod tests;
