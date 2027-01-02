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
use yapp_client_core::{ClientError, ClientHandle, TokenStore, server_address};
use yapp_domain::UserId;
use yapp_media_livekit::LiveKitEngine;

use crate::servers::Servers;

pub enum Source {
    Fixture { path: PathBuf, user: UserId },
    Live { servers: Box<Servers> },
}

pub enum Opened {
    Ready(ClientHandle),
    /// No server yet, or no saved session for it in this data dir.
    SignedOut,
    /// A newer YAPP was used here, and this one can't read what it saved.
    TooOld,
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
    // Of nobody's speech where the microphone is made up.
    let speech = (engine
        .has_devices()
        .then(yapp_media_livekit::speech::speech))
    .flatten();
    let servers = Servers::new(told, data_dir()?)
        .keeping_sessions_in(token_store())
        .calling_with(Arc::new(engine))
        .hearing_with(speech);
    let servers = as_tried(servers, |name| std::env::var(name).ok())?;
    Ok(Source::Live {
        servers: Box::new(servers),
    })
}

/// `servers`, with what a dev build is asked by `var` to try: shorter times alone in a call
/// (`dev_alone.rs`), and calls straight between two computers (`dev_direct.rs`).
pub(crate) fn as_tried(
    servers: Servers,
    var: impl Fn(&str) -> Option<String>,
) -> Result<Servers, String> {
    #[cfg(debug_assertions)]
    {
        let alone = crate::dev_alone::times(var(crate::dev_alone::VAR).as_deref())?;
        let direct = crate::dev_direct::asked(var(crate::dev_direct::VAR).as_deref())?;
        Ok(servers.staying_alone_for(alone).trying_direct(direct))
    }
    #[cfg(not(debug_assertions))]
    {
        // Nothing to ask for.
        drop(var);
        Ok(servers)
    }
}

/// Calls through this machine's devices and screens. A dev build reads two variables with
/// `var`, so the app can be walked without either: `YAPP_TEST_CAMERA` for the test camera
/// (`dev_camera.rs`), and `YAPP_TEST_SCREEN` for drawn screens to share (`dev_screen.rs`).
/// Those have a sound, as this machine's own can.
/// With `YAPP_SOUNDS=off` no share is played, whoever sends it: its sound is only measured.
fn call_engine(var: impl Fn(&str) -> Option<String>) -> Result<LiveKitEngine, String> {
    #[cfg(debug_assertions)]
    {
        let quiet = var("YAPP_SOUNDS").as_deref() == Some("off");
        let screen = crate::dev_screen::mode(var(crate::dev_screen::VAR).as_deref())?;
        let engine = match test_camera_engine(&var)? {
            Some(engine) => engine,
            None if quiet && screen.is_some() => silent_engine(),
            None => LiveKitEngine::devices(),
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
#[cfg(any(debug_assertions, feature = "drawing-bench"))]
pub(crate) fn silent_engine() -> LiveKitEngine {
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
        Source::Live { servers } => {
            let Some(server) = servers.usual() else {
                return Ok(Opened::SignedOut);
            };
            let host = crate::root::host_of(&server);
            match ClientHandle::restore(servers.config(server)).await {
                Ok(Some(c)) => Ok(Opened::Ready(c)),
                Ok(None) => Ok(Opened::SignedOut),
                Err(ClientError::IncompatibleCache { .. }) => Ok(Opened::TooOld),
                Err(e) => Err(crate::errors::user_message(&e, &host)),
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

    /// What an older copy finds after a newer one is no failure to put in a sentence: there's a
    /// screen for it. What's damaged, or can't be read, keeps its own words.
    #[test]
    fn only_what_a_newer_yapp_saved_makes_this_one_too_old() {
        use yapp_client_core::cache::Cache;
        use yapp_client_core::paths::{cache_path, instance_dir};

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let server = Url::parse("http://127.0.0.1:1").unwrap();
        let ada = UserId::new();
        let session = serde_json::json!({
            "token": "not a real one",
            "user": { "id": ada, "username": "ada", "display_name": "Ada" },
            "expires_at": "2099-01-01T00:00:00Z",
        });
        let session = session.to_string();
        // Opens it with `session` saved, and a cache that says it has `version`.
        let opens = |session: &str, version: i32| {
            let dir = tempfile::tempdir().unwrap();
            let folder = instance_dir(dir.path(), &server);
            std::fs::create_dir_all(&folder).unwrap();
            let file = cache_path(dir.path(), &server, ada);
            rt.block_on(Cache::open(&file).unwrap().close());
            // SQLite keeps `user_version` in these four bytes of the file.
            let mut saved = std::fs::read(&file).unwrap();
            saved[60..64].copy_from_slice(&version.to_be_bytes());
            std::fs::write(&file, saved).unwrap();
            std::fs::write(folder.join("session.token"), session).unwrap();
            let servers = Servers::new(Some(server.clone()), dir.path().into());
            rt.block_on(open(Source::Live {
                servers: Box::new(servers),
            }))
        };
        assert!(matches!(opens(&session, 99), Ok(Opened::TooOld)));
        let damaged = opens(&session, -3).err();
        assert_eq!(
            damaged.as_deref(),
            Some("Corrupt local data: the cache says it has version -3.")
        );
        let unreadable = opens("{", 99).err();
        assert_eq!(
            unreadable.as_deref(),
            Some("Corrupt local data: unreadable saved session.")
        );
    }

    /// Making an engine opens nothing: what it would open is read off what it says it is.
    #[test]
    fn only_a_debug_build_takes_the_test_screen_and_camera() {
        let made = |set: &'static [&'static str]| {
            let var = move |name: &str| {
                let value = if name == "YAPP_SOUNDS" { "off" } else { "1" };
                set.contains(&name).then(|| value.to_owned())
            };
            format!("{:?}", call_engine(var).unwrap())
        };
        let real = made(&[]);
        assert!(!real.contains("Test"), "{real}");
        // Somebody at the machine tries its own screens: still nothing says or hears anything.
        let own_screens = call_engine(|name| match name {
            "YAPP_TEST_SCREEN" => Some("real".to_owned()),
            "YAPP_SOUNDS" => Some("off".to_owned()),
            _ => None,
        });
        let own_screens = format!("{:?}", own_screens.unwrap());
        assert!(!own_screens.contains("TestScreens"), "{own_screens}");
        assert_eq!(
            own_screens.contains("headless"),
            cfg!(debug_assertions),
            "{own_screens}"
        );
        let screen = made(&["YAPP_TEST_SCREEN"]);
        let both = made(&["YAPP_TEST_SCREEN", "YAPP_TEST_CAMERA"]);
        let no_sounds = made(&["YAPP_SOUNDS"]);
        assert!(!real.contains("share_ear: true"), "played: {real}");
        let quiet = made(&["YAPP_TEST_SCREEN", "YAPP_SOUNDS"]);
        if cfg!(debug_assertions) {
            assert!(screen.contains("TestScreens"), "{screen}");
            assert!(screen.contains("devices"), "only the screen: {screen}");
            assert!(both.contains("TestScreens"), "{both}");
            assert!(both.contains("headless"), "{both}");
            assert!(quiet.contains("TestScreens"), "{quiet}");
            assert!(quiet.contains("headless"), "nothing is played: {quiet}");
            assert!(no_sounds.contains("devices"), "voices are: {no_sounds}");
            assert!(no_sounds.contains("share_ear: true"), "{no_sounds}");
        } else {
            let all = [&screen, &both, &no_sounds, &quiet];
            assert_eq!(all, [&real; 4]);
        }
    }

    /// What we ship goes direct for nobody, whatever is set; nor does a dev build that isn't
    /// asked to.
    #[test]
    fn only_a_debug_build_that_is_asked_to_speaks_direct_calls() {
        use yapp_protocol::version::{CALLS_DIRECT, app_features};
        let speaks = |value: Option<&'static str>| {
            let var = move |name: &str| {
                value
                    .filter(|_| name == "YAPP_TEST_DIRECT")
                    .map(str::to_owned)
            };
            let server = Url::parse("https://chat.example.org").unwrap();
            let servers = as_tried(Servers::new(None, PathBuf::from("/data/yapp")), var)?;
            Ok::<_, String>(servers.config(server).features)
        };
        assert!(!app_features().contains(&CALLS_DIRECT), "switched off");
        for not_asked in [None, Some(""), Some("off")] {
            assert_eq!(speaks(not_asked), Ok(app_features()), "{not_asked:?}");
        }
        if cfg!(debug_assertions) {
            let asked = speaks(Some("on")).unwrap();
            let (last, usual) = asked.split_last().unwrap();
            assert_eq!((*last, usual), (CALLS_DIRECT, &app_features()[..]));
            assert!(speaks(Some("yes")).is_err(), "said, not guessed");
        } else {
            for asked in ["on", "1", "true", "yes", CALLS_DIRECT] {
                assert_eq!(speaks(Some(asked)), Ok(app_features()), "{asked}");
            }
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
