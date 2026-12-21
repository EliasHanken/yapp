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

use url::Url;
use uuid::Uuid;
use yapp_client_core::{ClientConfig, ClientHandle, TokenStore};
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
    let server = Url::parse(&server).map_err(|e| format!("YAPP_SERVER: {e}"))?;
    let mut config = ClientConfig::new(server, data_dir()?);
    config.client_name = "YAPP desktop".into();
    config.token_store = token_store();
    // Voice audio through the microphone and speakers (M2a slice 3a): client-core
    // connects it while this device holds a voice seat.
    config.call_engine = Some(Arc::new(call_engine()?));
    Ok(Source::Live { config })
}

/// Calls through this machine's devices. A dev build with `YAPP_TEST_CAMERA` set opens
/// the test camera instead of a real one (`dev_camera.rs`), so the app can be walked
/// without any camera opening.
fn call_engine() -> Result<LiveKitEngine, String> {
    #[cfg(debug_assertions)]
    {
        let wanted = std::env::var(crate::dev_camera::VAR).ok();
        if let Some(mode) = crate::dev_camera::mode(wanted.as_deref())? {
            // A walk with the test camera opens no device at all: silence is said, nothing
            // is played, and shares send a test pattern.
            let silent = yapp_media_livekit::Headless {
                say: Arc::new(|_, frame: &mut [i16]| frame.fill(0)),
                hear: None,
                pace: Default::default(),
            };
            let camera = crate::dev_camera::DevCamera::new(mode);
            return Ok(LiveKitEngine::headless(silent).with_cameras(Arc::new(camera)));
        }
    }
    Ok(LiveKitEngine::devices())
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
    use super::*;

    fn config(server: &str) -> ClientConfig {
        ClientConfig::new(Url::parse(server).unwrap(), PathBuf::from("/data/yapp"))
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
