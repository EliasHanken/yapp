//! Where the client comes from, and the tokio runtime client-core runs on.
//!
//! - `YAPP_FIXTURE=<cache.sqlite3>`: open a fixture cache with no network
//!   (`ClientHandle::open_offline`). Benchmarks always use this mode.
//!   `YAPP_FIXTURE_USER=<uuid>` picks the viewer (default: a placeholder user).
//! - Otherwise restore the session saved in the OS keychain at the last sign-in, using
//!   the CLI's defaults: `YAPP_SERVER` (default `http://127.0.0.1:7171`) and
//!   `YAPP_DATA_DIR` (default `<platform data dir>/yapp`). `YAPP_TOKEN_STORE=file` keeps
//!   the session in a user-only file instead, as the CLI does (development builds,
//!   which macOS asks keychain permission for again after every rebuild).

use std::path::PathBuf;
use std::sync::Arc;

use uuid::Uuid;
use yapp_client_core::{ClientConfig, ClientHandle, TokenStore, server_address};
use yapp_domain::UserId;
use yapp_media_livekit::LiveKitEngine;

pub enum Source {
    Fixture { path: PathBuf, user: UserId },
    Live { config: ClientConfig },
}

pub enum Opened {
    Ready(ClientHandle),
    /// No saved session for this server and data dir.
    SignedOut,
}

pub fn source_from_env() -> Result<Source, String> {
    if let Some(path) = std::env::var_os("YAPP_FIXTURE") {
        let user = match std::env::var("YAPP_FIXTURE_USER") {
            Ok(s) => Uuid::parse_str(&s).map_err(|e| format!("YAPP_FIXTURE_USER: {e}"))?,
            Err(_) => Uuid::nil(),
        };
        return Ok(Source::Fixture {
            path: path.into(),
            user: UserId::from_uuid(user),
        });
    }
    let server = std::env::var("YAPP_SERVER").unwrap_or_else(|_| "http://127.0.0.1:7171".into());
    let server = server_address::read(&server).map_err(|e| format!("YAPP_SERVER: {e}"))?;
    let mut config = ClientConfig::new(server, data_dir()?);
    config.client_name = "YAPP desktop".into();
    config.token_store = token_store();
    // Voice audio through the microphone and speakers (M2a slice 3a): client-core
    // connects it while this device holds a voice seat.
    config.call_engine = Some(Arc::new(call_engine(|name| std::env::var(name).ok())?));
    Ok(Source::Live { config })
}

/// Calls through this machine's devices and screens. A dev build reads two variables with
/// `var`, so the app can be walked without either: `YAPP_TEST_CAMERA` for the test camera
/// (`dev_camera.rs`), and `YAPP_TEST_SCREEN` for drawn screens to share (`dev_screen.rs`).
/// Those have a sound: with `YAPP_SOUNDS=off` it's measured, never played. With
/// `YAPP_SHARE_SOUND` the sound of this machine's own can go along too.
fn call_engine(var: impl Fn(&str) -> Option<String>) -> Result<LiveKitEngine, String> {
    #[cfg(debug_assertions)]
    {
        let camera = test_camera_engine(&var)?;
        let wanted = var(crate::dev_screen::VAR);
        let Some(mode) = crate::dev_screen::mode(wanted.as_deref())? else {
            return Ok(camera.unwrap_or_else(|| real_engine(&var)));
        };
        let engine = match camera {
            Some(engine) => engine,
            None if var("YAPP_SOUNDS").as_deref() == Some("off") => silent_engine(),
            None => real_engine(&var),
        };
        let engine = engine.with_screens(mode.screens());
        Ok(match engine.has_devices() {
            true => engine,
            false => engine.with_share_ear(crate::dev_screen::meter()),
        })
    }
    #[cfg(not(debug_assertions))]
    {
        // Nothing to ask for.
        drop(var);
        Ok(LiveKitEngine::devices())
    }
}

/// `YAPP_SHARE_SOUND=1`: what you share can have its sound along (macOS), once you turn that
/// on in the bar. For dev builds alone until a release that only listens to the shares you
/// open is out, for those before it play any sound in a call
/// (`docs/plans/2026-12-22-share-sound.md`).
#[cfg(debug_assertions)]
const SHARE_SOUND: &str = "YAPP_SHARE_SOUND";

/// Calls through this machine's devices and screens, with their sound if that's asked for.
#[cfg(debug_assertions)]
fn real_engine(var: impl Fn(&str) -> Option<String>) -> LiveKitEngine {
    let engine = LiveKitEngine::devices();
    match var(SHARE_SOUND).as_deref() {
        Some("1") => engine.with_screens(yapp_media_livekit::capture::platform_with_sound()),
        _ => engine,
    }
}

/// Calls with the test camera, if that's asked for.
#[cfg(debug_assertions)]
fn test_camera_engine(
    var: impl Fn(&str) -> Option<String>,
) -> Result<Option<LiveKitEngine>, String> {
    let wanted = var(crate::dev_camera::VAR);
    let Some(mode) = crate::dev_camera::mode(wanted.as_deref())? else {
        return Ok(None);
    };
    let camera = crate::dev_camera::DevCamera::new(mode);
    Ok(Some(silent_engine().with_cameras(Arc::new(camera))))
}

/// Calls that open no device at all: silence is said, nothing is played, and shares send a
/// test pattern.
#[cfg(debug_assertions)]
fn silent_engine() -> LiveKitEngine {
    LiveKitEngine::headless(yapp_media_livekit::Headless {
        say: Arc::new(|_, frame: &mut [i16]| frame.fill(0)),
        hear: None,
        pace: Default::default(),
    })
}

/// Where this device keeps the app's data: `YAPP_DATA_DIR`, else the platform's.
pub fn data_dir() -> Result<PathBuf, String> {
    match std::env::var_os("YAPP_DATA_DIR") {
        Some(d) => Ok(PathBuf::from(d)),
        None => dirs::data_dir()
            .map(|d| d.join("yapp"))
            .ok_or_else(|| "no platform data directory; set YAPP_DATA_DIR".to_owned()),
    }
}

/// The OS keychain unless `YAPP_TOKEN_STORE=file`. Without a usable keychain (e.g. no
/// Secret Service on Linux) the session falls back to a user-only file, like the CLI's.
fn token_store() -> TokenStore {
    if std::env::var("YAPP_TOKEN_STORE").as_deref() == Ok("file") {
        return TokenStore::File;
    }
    TokenStore::os_keychain().unwrap_or_else(|e| {
        eprintln!("yapp-gpui: no keychain ({e}); keeping the session in a user-only file");
        TokenStore::File
    })
}

pub async fn open(source: Source) -> Result<Opened, String> {
    match source {
        Source::Fixture { path, user } => {
            if !path.exists() {
                return Err(format!("fixture not found: {}", path.display()));
            }
            ClientHandle::open_offline(&path, user)
                .await
                .map(Opened::Ready)
                .map_err(|e| e.to_string())
        }
        Source::Live { config } => match ClientHandle::restore(config).await {
            Ok(Some(c)) => Ok(Opened::Ready(c)),
            Ok(None) => Ok(Opened::SignedOut),
            Err(e) => Err(e.to_string()),
        },
    }
}

/// The folder one copy of the app has to itself: its server's, within the data folder
/// (`data_dir/instances/<hash>`). Copies for different servers run side by side; a
/// second for the same server hands over to the first.
pub fn instance_folder(config: &ClientConfig) -> PathBuf {
    yapp_client_core::paths::instance_dir(&config.data_dir, &config.server_origin)
}

#[cfg(test)]
mod tests {
    use url::Url;

    use super::*;

    fn config(server: &str) -> ClientConfig {
        ClientConfig::new(Url::parse(server).unwrap(), PathBuf::from("/data/yapp"))
    }

    /// Making an engine opens nothing: what it would open is read off what it says it is.
    #[test]
    fn only_a_debug_build_takes_the_test_screen_and_camera_and_shares_sound() {
        let made = |set: &'static [&'static str]| {
            let var = move |name: &str| {
                let value = if name == "YAPP_SOUNDS" { "off" } else { "1" };
                set.contains(&name).then(|| value.to_owned())
            };
            format!("{:?}", call_engine(var).unwrap())
        };
        let real = made(&[]);
        assert!(!real.contains("Test"), "{real}");
        let screen = made(&["YAPP_TEST_SCREEN"]);
        let both = made(&["YAPP_TEST_SCREEN", "YAPP_TEST_CAMERA"]);
        let no_sounds = made(&["YAPP_SOUNDS"]);
        assert_eq!(no_sounds, real, "calls sound as ever");
        let quiet = made(&["YAPP_TEST_SCREEN", "YAPP_SOUNDS"]);
        let with_sound = made(&["YAPP_SHARE_SOUND"]);
        assert!(!real.contains("sound: true"), "{real}");
        if cfg!(debug_assertions) {
            assert!(screen.contains("TestScreens"), "{screen}");
            assert!(screen.contains("devices"), "only the screen: {screen}");
            assert!(both.contains("TestScreens"), "{both}");
            assert!(both.contains("headless"), "{both}");
            assert!(quiet.contains("TestScreens"), "{quiet}");
            assert!(quiet.contains("headless"), "nothing is played: {quiet}");
            let has_sound = with_sound.contains("sound: true");
            assert_eq!(has_sound, cfg!(target_os = "macos"), "{with_sound}");
        } else {
            assert_eq!([&screen, &both, &quiet, &with_sound], [&real; 4]);
        }
    }

    #[test]
    fn each_server_has_its_own_instance_folder() {
        let a = instance_folder(&config("https://chat.example.org"));
        let b = instance_folder(&config("http://127.0.0.1:7292"));
        assert_ne!(a, b);
        assert!(a.starts_with("/data/yapp/instances"), "{}", a.display());
        assert_eq!(a, instance_folder(&config("https://chat.example.org/")));
    }
}
