//! Where the client comes from, and the tokio runtime client-core runs on.
//!
//! - `YAPP_FIXTURE=<cache.sqlite3>`: open a fixture cache with no network
//!   (`ClientHandle::open_offline`). Benchmarks always use this mode.
//!   `YAPP_FIXTURE_USER=<uuid>` picks the viewer (default: a placeholder user).
//! - Otherwise restore the session saved in the OS keychain at the last sign-in, on the
//!   server `YAPP_SERVER` names or else the last one used here (`servers.rs`), with its
//!   data in `YAPP_DATA_DIR` (default `<platform data dir>/yapp`, the CLI's too).
//!   `YAPP_TOKEN_STORE=file` keeps
//!   the session in a user-only file instead, as the CLI does (development builds,
//!   which macOS asks keychain permission for again after every rebuild).

use std::path::PathBuf;
use std::sync::Arc;

use url::Url;
use uuid::Uuid;
use yapp_client_core::{ClientHandle, TokenStore, server_address};
use yapp_domain::UserId;
use yapp_media_livekit::LiveKitEngine;

use crate::servers::Servers;

pub enum Source {
    Fixture { path: PathBuf, user: UserId },
    Live { servers: Servers },
}

pub enum Opened {
    Ready(ClientHandle),
    /// No server yet, or no saved session for it in this data dir.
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
    let told = (std::env::var("YAPP_SERVER").ok())
        .map(|server| server_address::read(&server).map_err(|e| format!("YAPP_SERVER: {e}")))
        .transpose()?;
    // Voice audio through the microphone and speakers (M2a slice 3a): client-core
    // connects it while this device holds a voice seat.
    let engine = call_engine(|name| std::env::var(name).ok())?;
    let servers = Servers::new(told, data_dir()?)
        .keeping_sessions_in(token_store())
        .calling_with(Arc::new(engine));
    Ok(Source::Live { servers })
}

/// Calls through this machine's devices and screens. A dev build reads two variables with
/// `var` (and some that say no device may be touched, `real_devices.rs`), so the app can be
/// walked without either: `YAPP_TEST_CAMERA` for the test camera
/// (`dev_camera.rs`), and `YAPP_TEST_SCREEN` for drawn screens to share (`dev_screen.rs`).
/// Those have a sound. With `YAPP_SHARE_SOUND` that of this machine's own can go along too.
/// With `YAPP_SOUNDS=off` no share is played, whoever sends it: its sound is only measured.
fn call_engine(var: impl Fn(&str) -> Option<String>) -> Result<LiveKitEngine, String> {
    #[cfg(debug_assertions)]
    {
        let quiet = var("YAPP_SOUNDS").as_deref() == Some("off");
        let screen = crate::dev_screen::mode(var(crate::dev_screen::VAR).as_deref())?;
        let engine = match test_camera_engine(&var)? {
            Some(engine) => engine,
            None if !crate::real_devices::allowed_by(&var) => engine_without_devices(&var),
            None => real_engine(&var),
        };
        let engine = match screen {
            Some(mode) => engine.with_screens(mode.screens()),
            None => engine,
        };
        Ok(match quiet || !engine.has_devices() {
            true => engine.with_share_ear(crate::dev_screen::meter()),
            false => engine,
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
/// on in the bar. For dev builds alone until a release that can listen to a share is out
/// (`docs/plans/2026-12-22-share-sound.md`): a release doesn't even have this in it.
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
    Ok(Some(
        engine_without_devices(var).with_cameras(Arc::new(camera)),
    ))
}

/// Calls that open no device at all: nothing is played, and shares send a test pattern.
/// The made-up microphone is heard if it's asked for by name, else silence is said: people
/// in the call may be real.
#[cfg(debug_assertions)]
fn engine_without_devices(var: impl Fn(&str) -> Option<String>) -> LiveKitEngine {
    use crate::mic_test::pretend::{self, Pretend};
    let microphone = var(pretend::VAR).and_then(|value| Pretend::named(&value));
    LiveKitEngine::headless(yapp_media_livekit::Headless {
        say: microphone.unwrap_or(Pretend::Silent).says(),
        hear: None,
        pace: Default::default(),
    })
    .saying_as_a_microphone()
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
        Source::Live { servers } => {
            let Some(server) = servers.usual() else {
                return Ok(Opened::SignedOut);
            };
            match ClientHandle::restore(servers.config(server)).await {
                Ok(Some(c)) => Ok(Opened::Ready(c)),
                Ok(None) => Ok(Opened::SignedOut),
                Err(e) => Err(e.to_string()),
            }
        }
    }
}

/// Whose folder an ordinary start holds, whichever server it's at: which one that is
/// changes while it runs. The address every version before 0.0.5 started with, so an
/// update and the version it replaces still know of each other.
const ORDINARY: &str = "http://127.0.0.1:7171";

/// The folder one copy of the app has to itself, within the data folder
/// (`data_dir/instances/<hash>`): the server's that `YAPP_SERVER` names, or the one all
/// ordinary starts share. So copies told different servers run side by side, and a second
/// ordinary start hands over to the first.
pub fn instance_folder(servers: &Servers) -> PathBuf {
    let ordinary = || Url::parse(ORDINARY).expect("an address");
    let whose = servers.told().cloned().unwrap_or_else(ordinary);
    yapp_client_core::paths::instance_dir(servers.data_dir(), &whose)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(server: &str) -> Servers {
        Servers::new(Some(Url::parse(server).unwrap()), "/data/yapp".into())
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
        assert!(!real.contains("share_ear: true"), "played: {real}");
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
            assert!(made(&["YAPP_TEST_CAMERA"]).contains("headless"));
            assert!(made(&["YAPP_TEST_MICROPHONE"]).contains("headless"));
            assert!(no_sounds.contains("devices"), "voices are: {no_sounds}");
            assert!(no_sounds.contains("share_ear: true"), "{no_sounds}");
            let has_sound = with_sound.contains("sound: true");
            assert_eq!(has_sound, cfg!(target_os = "macos"), "{with_sound}");
        } else {
            let all = [&screen, &both, &no_sounds, &quiet, &with_sound];
            assert_eq!(all, [&real; 5]);
        }
    }

    #[test]
    fn each_server_has_its_own_instance_folder() {
        let a = instance_folder(&told("https://chat.example.org"));
        let b = instance_folder(&told("http://127.0.0.1:7292"));
        assert_ne!(a, b);
        assert!(a.starts_with("/data/yapp/instances"), "{}", a.display());
        assert_eq!(a, instance_folder(&told("https://chat.example.org/")));
    }

    /// Wherever it signs in, a second ordinary start finds the first, also an older one.
    #[test]
    fn ordinary_starts_share_one_folder_whatever_server_they_use() {
        let dir = tempfile::tempdir().unwrap();
        let ordinary = || instance_folder(&Servers::new(None, dir.path().into()));
        let first = ordinary();
        let known = yapp_client_core::known_servers::KnownServers::in_dir(dir.path());
        known
            .used(&"https://chat.example.org".parse().unwrap())
            .unwrap();
        assert_eq!(ordinary(), first);
        let before = Url::parse("http://127.0.0.1:7171").unwrap();
        let before = yapp_client_core::paths::instance_dir(dir.path(), &before);
        assert_eq!(first, before);
    }
}
