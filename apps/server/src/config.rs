use std::net::SocketAddr;

use crate::gifs::klipy::{AppKey, KlipyConfig};
use crate::media::livekit::{ApiSecret, LiveKitConfig};

/// Refuse to serve plain HTTP on a non-loopback address unless explicitly allowed
/// (ADR-0006): beyond this machine the server speaks TLS, either its own (`tls`) or a
/// reverse proxy's on the same host (which reaches it over loopback).
pub fn check_bind(addr: SocketAddr, tls: bool, allow_insecure: bool) -> anyhow::Result<()> {
    if addr.ip().is_loopback() || tls || allow_insecure {
        Ok(())
    } else {
        anyhow::bail!(
            "refusing to serve plain HTTP on {addr}: pass --tls-cert and --tls-key, or bind \
             127.0.0.1 behind a reverse proxy that does TLS. \
             (--insecure-dev-allow-nonlocal serves plain HTTP for testing on a trusted LAN.)"
        )
    }
}

/// The media service's settings, from `serve`'s flags and the secret from the
/// environment: all of them, or none (no media service).
pub fn media_config(
    public_url: Option<String>,
    api_url: Option<String>,
    api_key: Option<String>,
    api_secret: Option<String>,
) -> anyhow::Result<Option<LiveKitConfig>> {
    match (public_url, api_url, api_key, api_secret) {
        (None, None, None, None) => Ok(None),
        (Some(public_url), Some(api_url), Some(api_key), Some(secret)) if !secret.is_empty() => {
            Ok(Some(LiveKitConfig {
                public_url,
                api_url,
                api_key,
                api_secret: ApiSecret::new(secret),
            }))
        }
        _ => anyhow::bail!(
            "a media service needs --media-url, --media-api-url and --media-api-key, \
             and its secret in YAPP_MEDIA_API_SECRET"
        ),
    }
}

#[cfg(test)]
mod media_tests {
    use super::*;

    fn s(v: &str) -> Option<String> {
        Some(v.to_owned())
    }

    #[test]
    fn a_media_service_is_configured_whole_or_not_at_all() {
        assert!(media_config(None, None, None, None).unwrap().is_none());
        let whole = media_config(s("wss://m"), s("http://m"), s("k"), s("secret")).unwrap();
        assert_eq!(whole.unwrap().api_key, "k");
        assert!(media_config(s("wss://m"), s("http://m"), s("k"), None).is_err());
        assert!(media_config(s("wss://m"), None, None, None).is_err());
        assert!(media_config(s("wss://m"), s("http://m"), s("k"), s("")).is_err());
    }
}

/// The GIF provider's settings: Klipy, with its app key from `YAPP_KLIPY_API_KEY` or a
/// file (`--klipy-key-file`), never a flag, so it stays out of process lists. Neither
/// means no GIF search.
pub fn gif_config(
    key_file: Option<&std::path::Path>,
    env_key: Option<String>,
    content_filter: String,
) -> anyhow::Result<Option<KlipyConfig>> {
    let key = match (key_file, env_key) {
        (None, None) => return Ok(None),
        (Some(_), Some(_)) => {
            anyhow::bail!("give Klipy's key in YAPP_KLIPY_API_KEY or --klipy-key-file, not both")
        }
        (Some(path), None) => std::fs::read_to_string(path)
            .map_err(|e| anyhow::anyhow!("reading the Klipy key from {}: {e}", path.display()))?,
        (None, Some(key)) => key,
    };
    let key = key.trim();
    anyhow::ensure!(!key.is_empty(), "the Klipy key is empty");
    Ok(Some(KlipyConfig {
        api_url: crate::gifs::klipy::API_URL.to_owned(),
        app_key: AppKey::new(key.to_owned()),
        content_filter,
    }))
}

#[cfg(test)]
mod gif_tests {
    use super::*;

    #[test]
    fn the_klipy_key_comes_from_the_environment_or_a_file() {
        let medium = || "medium".to_owned();
        assert!(gif_config(None, None, medium()).unwrap().is_none());
        let from_env = gif_config(None, Some("env-key".into()), medium()).unwrap();
        assert!(from_env.is_some());

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("klipy.key");
        std::fs::write(&file, "file-key\n").unwrap();
        let from_file = gif_config(Some(&file), None, medium()).unwrap().unwrap();
        assert_eq!(from_file.content_filter, "medium");

        assert!(
            gif_config(Some(&file), Some("k".into()), medium()).is_err(),
            "not both"
        );
        assert!(
            gif_config(None, Some("  ".into()), medium()).is_err(),
            "not empty"
        );
        assert!(gif_config(Some(&dir.path().join("missing")), None, medium()).is_err());
    }
}
