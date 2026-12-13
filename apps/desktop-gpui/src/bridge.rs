//! Where the client comes from, and the tokio runtime client-core runs on.
//!
//! - `YAPP_FIXTURE=<cache.sqlite3>`: open a fixture cache with no network
//!   (`ClientHandle::open_offline`). Benchmarks always use this mode.
//!   `YAPP_FIXTURE_USER=<uuid>` picks the viewer (default: a placeholder user).
//! - Otherwise restore the session that `yapp-cli login` saved, using the same defaults
//!   as the CLI: `YAPP_SERVER` (default `http://127.0.0.1:7171`) and `YAPP_DATA_DIR`
//!   (default `<platform data dir>/yapp`).

use std::path::PathBuf;

use url::Url;
use uuid::Uuid;
use yapp_client_core::{ClientConfig, ClientHandle};
use yapp_domain::UserId;

pub enum Source {
    Fixture { path: PathBuf, user: UserId },
    Live { config: ClientConfig },
}

pub enum Opened {
    Ready(ClientHandle),
    /// No saved session for this server and data dir.
    SignedOut {
        server: String,
    },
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
    let data_dir = match std::env::var_os("YAPP_DATA_DIR") {
        Some(d) => PathBuf::from(d),
        None => dirs::data_dir()
            .ok_or("no platform data directory; set YAPP_DATA_DIR")?
            .join("yapp"),
    };
    Ok(Source::Live {
        config: ClientConfig::new(server, data_dir),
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
        Source::Live { config } => {
            let server = config.server_origin.to_string();
            match ClientHandle::restore(config).await {
                Ok(Some(c)) => Ok(Opened::Ready(c)),
                Ok(None) => Ok(Opened::SignedOut { server }),
                Err(e) => Err(e.to_string()),
            }
        }
    }
}
