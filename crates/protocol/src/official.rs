//! YAPP's official bots (docs/plans/2026-12-22-official-bots.md, ADR-0016's 2026-12-22
//! amendment): what the app asks about them, and what the server and the bots' process
//! beside it (`yapp-server bots`) say to each other. The second is on a loopback address
//! of its own, under the start key; none of it is on the server's public address.

use std::net::SocketAddr;

use serde::{Deserialize, Serialize};
use yapp_domain::InstallationId;

use crate::apps::AppDto;
use crate::http::Redacted;

/// What an official app's id starts with. Refused to every other app, whoever registers
/// it.
pub const ID_PREFIX: &str = "yapp.";

/// `GET /v1/apps/official` (`official_apps.v1`): the official apps you may add.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OfficialAppsResponse {
    /// Whether the bots' process is connected: adding one does nothing until it is.
    pub running: bool,
    pub apps: Vec<AppDto>,
}

/// The file the server writes at each start for the bots' process: where to reach it, and
/// a key made for this start. Whoever holds the key can act as every installation of an
/// official app, so only the two processes' users may read the file.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartKey {
    /// Always a loopback address.
    pub server: SocketAddr,
    pub key: String,
}

impl std::fmt::Debug for StartKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StartKey")
            .field("server", &self.server)
            .field("key", &Redacted)
            .finish()
    }
}

/// `GET /v1/app/installations?rev=…`, with the start key: the installations of official
/// apps whose bots should be running now. With the `rev` of the last answer, the server
/// answers once the list differs, or after a while anyway.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfficialInstallationsResponse {
    pub rev: String,
    pub installations: Vec<OfficialInstallationDto>,
}

/// One of them. `POST /v1/app/installations/{id}/token` makes its bot a new token, in
/// place of the one before ([`crate::apps::BotTokenResponse`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfficialInstallationDto {
    pub id: InstallationId,
    /// The app's manifest id (`yapp.whos-in`).
    pub app: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_key_never_prints_itself() {
        let key = StartKey {
            server: ([127, 0, 0, 1], 40123).into(),
            key: "yapp_k_secret".into(),
        };
        let shown = format!("{key:?}");
        assert!(!shown.contains("secret"), "{shown}");
        assert!(shown.contains("127.0.0.1:40123"), "{shown}");
        let written = serde_json::to_string(&key).unwrap();
        assert_eq!(
            written,
            r#"{"server":"127.0.0.1:40123","key":"yapp_k_secret"}"#
        );
    }
}
