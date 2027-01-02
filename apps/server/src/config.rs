use std::net::SocketAddr;

use crate::gifs::klipy::{AppKey, KlipyConfig};
use crate::link_cards::LinkCardsConfig;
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

/// The address people outside reach this server at (`--public-origin`), such as
/// `https://chat.example.org`: what invite links start with. Only a scheme (http or
/// https), host and port; a trailing `/` is dropped and the rest is normalized the way
/// clients write origins. Empty or missing means not set.
pub fn public_origin(value: Option<&str>) -> anyhow::Result<Option<String>> {
    let Some(value) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let url = reqwest::Url::parse(value)
        .map_err(|e| anyhow::anyhow!("{value:?} isn't an address ({e})"))?;
    anyhow::ensure!(
        matches!(url.scheme(), "https" | "http"),
        "{value:?} must start with https:// (or http://)"
    );
    anyhow::ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none(),
        "{value:?} must be only the address, like https://chat.example.org: \
         no path, query or user"
    );
    Ok(Some(url.origin().ascii_serialization()))
}

/// Where the invite page sends people to download the app (`--downloads-url`), such as
/// the releases page: an https address (http only on this computer), with no query or
/// fragment, since the page adds `#macos`, `#windows` and `#linux`. Empty or missing
/// means not set: the page then has no download links.
pub fn downloads_url(value: Option<&str>) -> anyhow::Result<Option<String>> {
    let Some(value) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let mut url = reqwest::Url::parse(value)
        .map_err(|e| anyhow::anyhow!("{value:?} isn't an address ({e})"))?;
    let loopback = url
        .host_str()
        .is_some_and(|h| yapp_protocol::invite::is_loopback(&format!("http://{h}")));
    anyhow::ensure!(
        url.scheme() == "https" || (url.scheme() == "http" && loopback),
        "{value:?} must start with https://"
    );
    anyhow::ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "{value:?} must be a plain address: no user, query or #"
    );
    // Our releases are the server's too, and whoever is invited wants the app's.
    let path: Vec<_> = url.path().trim_end_matches('/').split('/').collect();
    if let (Some("github.com"), ["", _, _, "releases"]) = (url.host_str(), &path[..]) {
        url.set_path(&path.join("/"));
        url.set_query(Some("q=desktop"));
    }
    Ok(Some(url.as_str().to_owned()))
}

#[cfg(test)]
mod downloads_url_tests {
    use super::*;

    #[test]
    fn a_downloads_url_is_a_plain_https_address() {
        let ok = |v: &str| downloads_url(Some(v)).unwrap().unwrap();
        assert_eq!(
            ok("https://github.com/o/yapp/releases/latest"),
            "https://github.com/o/yapp/releases/latest"
        );
        assert_eq!(ok("http://127.0.0.1:8000/"), "http://127.0.0.1:8000/");
        assert_eq!(downloads_url(Some(" ")).unwrap(), None);
        assert_eq!(downloads_url(None).unwrap(), None);
        for bad in [
            "http://example.org/",
            "ftp://example.org/",
            "https://example.org/?a=1",
            "https://example.org/#macos",
            "https://u:p@example.org/",
            "javascript:alert(1)",
            "nope",
        ] {
            assert!(downloads_url(Some(bad)).is_err(), "{bad}");
        }
    }

    /// The server's are in the same list, and newer now and then.
    #[test]
    fn a_list_of_releases_on_github_shows_the_apps_alone() {
        let ok = |v: &str| downloads_url(Some(v)).unwrap().unwrap();
        for list in [
            "https://github.com/o/yapp/releases",
            "https://github.com/o/yapp/releases/",
        ] {
            assert_eq!(ok(list), "https://github.com/o/yapp/releases?q=desktop");
        }
        for other in [
            "https://github.com/o/yapp/releases/tag/desktop-v0.0.14",
            "https://github.com/o/yapp",
            "https://example.org/o/yapp/releases",
        ] {
            assert_eq!(ok(other), other);
        }
    }
}

#[cfg(test)]
mod public_origin_tests {
    use super::*;

    #[test]
    fn a_public_origin_is_a_bare_http_address() {
        let ok = |v: &str| public_origin(Some(v)).unwrap().unwrap();
        assert_eq!(ok("https://chat.example.org"), "https://chat.example.org");
        assert_eq!(ok("https://chat.example.org/"), "https://chat.example.org");
        assert_eq!(
            ok(" HTTPS://Chat.Example.org:443 "),
            "https://chat.example.org"
        );
        assert_eq!(
            ok("https://host.tail1.ts.net:8443"),
            "https://host.tail1.ts.net:8443"
        );
        assert_eq!(ok("http://10.0.0.5:7171"), "http://10.0.0.5:7171");
        assert!(public_origin(None).unwrap().is_none());
        assert!(public_origin(Some("  ")).unwrap().is_none());
        for bad in [
            "chat.example.org",
            "ftp://chat.example.org",
            "https://chat.example.org/yapp",
            "https://chat.example.org/?x=1",
            "https://chat.example.org/#top",
            "https://me@chat.example.org",
        ] {
            assert!(public_origin(Some(bad)).is_err(), "{bad} should be refused");
        }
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

/// How links to GitHub get their cards: none when `off`; `stand_in`, for development,
/// answers in GitHub's place and must be on this machine, by its number.
pub fn link_cards_config(
    off: bool,
    stand_in: Option<&str>,
) -> anyhow::Result<Option<LinkCardsConfig>> {
    if off {
        return Ok(None);
    }
    let Some(stand_in) = stand_in else {
        return Ok(Some(LinkCardsConfig::default()));
    };
    let address = stand_in
        .strip_prefix("http://")
        .and_then(|a| a.parse::<std::net::SocketAddr>().ok())
        .filter(|a| a.ip().is_loopback());
    anyhow::ensure!(
        address.is_some(),
        "a stand-in for GitHub is on this machine: http://127.0.0.1:<port>"
    );
    Ok(Some(LinkCardsConfig {
        api_url: stand_in.to_owned(),
        ..Default::default()
    }))
}

#[cfg(test)]
mod link_cards_tests {
    use super::*;

    #[test]
    fn only_a_stand_in_on_this_machine_takes_githubs_place() {
        let asked = |stand_in| link_cards_config(false, stand_in).map(|c| c.unwrap().api_url);
        assert_eq!(asked(None).unwrap(), crate::link_cards::API_URL);
        let here = "http://127.0.0.1:7399";
        assert_eq!(asked(Some(here)).unwrap(), here);
        for elsewhere in [
            "http://10.0.0.1:80",
            "http://169.254.169.254:80",
            "http://localhost:80",
            "https://127.0.0.1:80",
            "http://127.0.0.1:80/x",
            "http://127.0.0.1:80@evil.example",
            "",
        ] {
            assert!(asked(Some(elsewhere)).is_err(), "{elsewhere}");
        }
        assert!(link_cards_config(true, None).unwrap().is_none());
    }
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
