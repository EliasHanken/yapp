//! The domain this server's passkeys belong to (`--passkey-domain`), and the one address
//! their answers may come from. A passkey works only with the domain it was made for, for
//! good, so there's no default: the operator names it.

use anyhow::Context as _;
use reqwest::Url;
use webauthn_rs::{Webauthn, WebauthnBuilder};

/// Where passkeys work here.
#[derive(Debug, Clone)]
pub struct Site {
    pub(super) webauthn: Webauthn,
    domain: String,
    /// The server's public address, as an origin.
    origin: String,
    host: String,
}

impl Site {
    /// `domain` must be the host of `public_origin` or a parent of it, and the origin
    /// https (or this computer's `localhost`, for trying it out): browsers refuse others.
    pub fn new(domain: &str, public_origin: Option<&str>) -> anyhow::Result<Site> {
        let origin = public_origin.context("it needs --public-origin too: the page's address")?;
        let url = Url::parse(origin).context("the public origin isn't an address")?;
        let local = domain == "localhost";
        anyhow::ensure!(
            url.scheme() == "https" || local,
            "passkeys need https: {origin} isn't"
        );
        anyhow::ensure!(
            local
                || (domain.contains('.')
                    && domain
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "-.".contains(c))),
            "{domain:?} isn't a plain lower-case domain, like example.org"
        );
        let webauthn = WebauthnBuilder::new(domain, &url)
            .and_then(|b| b.rp_name("YAPP").build())
            .map_err(|_| {
                anyhow::anyhow!("{domain:?} must be the name in {origin}, or a parent of it")
            })?;
        let host = url.host_str().unwrap_or(domain);
        Ok(Site {
            webauthn,
            domain: domain.to_owned(),
            origin: url.origin().ascii_serialization(),
            host: match url.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_owned(),
            },
        })
    }

    /// Passkeys as the operator's settings have them; none without a domain. A domain that
    /// doesn't fit is logged as an error and turns passkeys off, no more: they never are
    /// the only way in, and a server that doesn't start locks out everyone.
    pub fn from_settings(domain: Option<&str>, public_origin: Option<&str>) -> Option<Site> {
        let domain = domain.map(str::trim).filter(|domain| !domain.is_empty())?;
        match Site::new(domain, public_origin) {
            Ok(site) => {
                tracing::info!(domain, "passkeys are on");
                Some(site)
            }
            Err(why) => {
                tracing::error!(
                    domain,
                    "PASSKEYS ARE OFF, and people sign in with their password: \
                     --passkey-domain / YAPP_PASSKEY_DOMAIN doesn't fit: {why:#}"
                );
                None
            }
        }
    }

    pub fn domain(&self) -> &str {
        &self.domain
    }

    /// Where its pages are, and what they tell the app they're from.
    pub(super) fn origin(&self) -> &str {
        &self.origin
    }

    /// The same as people read it: the host, and the port if it isn't the usual one.
    pub(super) fn host(&self) -> &str {
        &self.host
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_domain_is_the_servers_own_or_a_parent_of_it() {
        let origin = Some("https://chat.example.org");
        for good in ["example.org", "chat.example.org"] {
            assert_eq!(Site::new(good, origin).unwrap().domain(), good);
        }
        // The whole name, whatever it looks like.
        for host in ["yapp.example.dev", "chat.203-0-113-7.sslip.io"] {
            let origin = format!("https://{host}");
            assert_eq!(Site::new(host, Some(&origin)).unwrap().domain(), host);
        }
        for bad in [
            "example.com",
            "ample.org",
            "org",
            "x.chat.example.org",
            "Example.org",
            "https://example.org",
            "example.org.",
            "",
        ] {
            assert!(Site::new(bad, origin).is_err(), "{bad:?}");
        }
        assert!(Site::new("example.org", None).is_err());
        assert!(Site::new("example.org", Some("http://chat.example.org")).is_err());
        assert!(Site::new("127.0.0.1", Some("https://127.0.0.1")).is_err());
        assert!(Site::new("localhost", Some("http://localhost:7171")).is_ok());
    }

    #[test]
    fn its_address_is_written_one_way() {
        for written in [
            "https://chat.example.org",
            "https://Chat.Example.org:443/",
            " https://chat.example.org ",
        ] {
            let site = Site::new("example.org", Some(written)).unwrap();
            assert_eq!(site.origin(), "https://chat.example.org", "{written}");
            assert_eq!(site.host(), "chat.example.org");
        }
        let local = Site::new("localhost", Some("http://localhost:7171")).unwrap();
        assert_eq!(local.host(), "localhost:7171");
    }

    #[test]
    fn a_domain_that_doesnt_fit_only_turns_passkeys_off() {
        let origin = Some("https://chat.example.org");
        let on = |domain| Site::from_settings(domain, origin).map(|s| s.domain().to_owned());
        assert_eq!(on(Some(" example.org ")).as_deref(), Some("example.org"));
        for off in [
            None,
            Some(" "),
            Some("chat.example.com"),
            Some("Example.org"),
        ] {
            assert_eq!(on(off), None, "{off:?}");
        }
        assert!(Site::from_settings(Some("example.org"), None).is_none());
    }
}
