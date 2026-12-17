//! The update check (beta slice 3, step 3; ADR-0018 decision 6, T57): fetch
//! `<channel>/<platform>.json` and its `.json.sig` from the update source, and read the
//! manifest only if our key signed it ([`yapp_updater::verify`]).
//!
//! The requests say nothing about who asks: a plain GET with no cookie, token, feature
//! list or device id, and a User-Agent with the version only. Like every request here,
//! they go over the client's TLS configuration, never through a proxy, and never follow
//! a redirect. Bodies are capped, and a check that fails returns at once or at its
//! timeout; when to try again is [`yapp_updater::Schedule`]'s.

use std::time::Duration;

use yapp_updater::{
    Channel, Manifest, ManifestError, Platform, TrustedKeys, UpdateSource, Version, verify,
};

use crate::error::ClientError;

/// The largest manifest read: a few hundred bytes in practice.
const MAX_MANIFEST_BYTES: usize = 16 * 1024;
/// The largest signature file read: 88 base64 characters and a newline.
const MAX_SIGNATURE_BYTES: usize = 1024;

/// What an [`UpdateCheck`] needs.
#[derive(Debug, Clone)]
pub struct UpdateCheckConfig {
    pub source: UpdateSource,
    /// The keys compiled into the app.
    pub keys: TrustedKeys,
    /// The running app's version: the only thing the requests say about it.
    pub app_version: Version,
    /// For each request, connecting included.
    pub timeout: Duration,
    /// Certificate authorities (DER) to trust besides the system's (tests).
    pub extra_root_certs: Vec<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CheckError {
    /// Offline, refused, timed out, or TLS failed: try again later.
    #[error("the update host can't be reached: {0}")]
    Unreachable(String),
    #[error("the update host answered {0}")]
    Status(u16),
    #[error("the update host sent more than a manifest")]
    TooLarge,
    #[error(transparent)]
    Manifest(#[from] ManifestError),
}

/// Fetches and verifies manifests.
#[derive(Clone)]
pub struct UpdateCheck {
    client: reqwest::Client,
    source: UpdateSource,
    keys: TrustedKeys,
}

impl UpdateCheck {
    pub fn new(config: UpdateCheckConfig) -> Result<UpdateCheck, ClientError> {
        let tls = crate::tls::client_config(&config.extra_root_certs)?;
        let client = reqwest::Client::builder()
            .tls_backend_preconfigured(rustls::ClientConfig::clone(&tls))
            .user_agent(format!("YAPP/{}", config.app_version))
            .timeout(config.timeout)
            .connect_timeout(config.timeout)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| ClientError::Tls(e.to_string()))?;
        Ok(UpdateCheck {
            client,
            source: config.source,
            keys: config.keys,
        })
    }

    /// The manifest for `channel` and `platform`, if our key signed it. What it means
    /// for this app is [`yapp_updater::decide`]'s.
    pub async fn fetch(
        &self,
        channel: Channel,
        platform: Platform,
    ) -> Result<Manifest, CheckError> {
        let manifest = self
            .get(
                self.source.manifest_url(channel, platform),
                MAX_MANIFEST_BYTES,
            )
            .await?;
        let signature = self
            .get(
                self.source.signature_url(channel, platform),
                MAX_SIGNATURE_BYTES,
            )
            .await?;
        let signature = String::from_utf8(signature).map_err(|_| ManifestError::BadSignature)?;
        Ok(verify(&manifest, &signature, &self.keys)?)
    }

    /// `url`'s body, if it's a 200 of at most `limit` bytes.
    async fn get(&self, url: url::Url, limit: usize) -> Result<Vec<u8>, CheckError> {
        let unreachable = |e: reqwest::Error| CheckError::Unreachable(e.to_string());
        let mut resp = self.client.get(url).send().await.map_err(unreachable)?;
        if resp.status() != reqwest::StatusCode::OK {
            return Err(CheckError::Status(resp.status().as_u16()));
        }
        if resp
            .content_length()
            .is_some_and(|n| n > u64::try_from(limit).unwrap_or(u64::MAX))
        {
            return Err(CheckError::TooLarge);
        }
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(unreachable)? {
            if body.len() + chunk.len() > limit {
                return Err(CheckError::TooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }
}
