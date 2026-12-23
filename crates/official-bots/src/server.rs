//! The server beside this process, as it lets an official bots' process in: by the key it
//! wrote for this start.

use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::Context as _;
use yapp_bot::{BotToken, Client};
use yapp_domain::InstallationId;
use yapp_protocol::apps::BotTokenResponse;
use yapp_protocol::official::{OfficialInstallationsResponse, StartKey};

/// Longer than the server waits for a change before it answers anyway.
const LIST_TIMEOUT: Duration = Duration::from_secs(45);
const TOKEN_TIMEOUT: Duration = Duration::from_secs(10);

/// The server, and the key to it. Its `Debug` shows nothing of the key.
#[derive(Debug)]
pub(crate) struct Server {
    http: reqwest::Client,
    start: StartKey,
    /// The first bot's client: the others share its connections and TLS setup.
    client: OnceLock<Client>,
}

impl Server {
    /// The server that wrote `key_file`.
    pub(crate) fn from_file(key_file: &Path) -> anyhow::Result<Server> {
        let start = read(key_file)?;
        let http = reqwest::Client::builder()
            .tls_backend_preconfigured((*yapp_bot::tls::client_config()?).clone())
            // The key goes to the server on this machine and nowhere else.
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Server {
            http,
            start,
            client: OnceLock::new(),
        })
    }

    /// The installations to run: at once, or, when `rev` is the last answer's, once they
    /// change (or the server tires of waiting).
    pub(crate) async fn installations(
        &self,
        rev: Option<&str>,
    ) -> anyhow::Result<OfficialInstallationsResponse> {
        let url = format!("http://{}/v1/app/installations", self.start.server);
        let mut request = self.http.get(url).timeout(LIST_TIMEOUT);
        if let Some(rev) = rev {
            request = request.query(&[("rev", rev)]);
        }
        self.send(request).await
    }

    /// A client for `installation`'s bot, with a token made now; the one before stops
    /// working.
    pub(crate) async fn client(&self, installation: InstallationId) -> anyhow::Result<Client> {
        let url = format!(
            "http://{}/v1/app/installations/{installation}/token",
            self.start.server
        );
        let request = self.http.post(url).timeout(TOKEN_TIMEOUT);
        let made: BotTokenResponse = self.send(request).await?;
        let token = BotToken::new(made.token)?;
        let first = match self.client.get() {
            Some(first) => first,
            None => {
                let new = Client::new(&format!("http://{}", self.start.server), token.clone())?;
                self.client.get_or_init(|| new)
            }
        };
        Ok(first.with_token(token))
    }

    async fn send<T: serde::de::DeserializeOwned>(
        &self,
        request: reqwest::RequestBuilder,
    ) -> anyhow::Result<T> {
        let answer = request
            .bearer_auth(&self.start.key)
            .send()
            .await
            .map_err(reqwest::Error::without_url)?;
        anyhow::ensure!(
            answer.status() != reqwest::StatusCode::CONFLICT,
            "another process runs the official bots here"
        );
        anyhow::ensure!(
            answer.status().is_success(),
            "the server answered {}",
            answer.status()
        );
        Ok(answer.json().await.map_err(reqwest::Error::without_url)?)
    }
}

/// The key in `path`. Refused if just anyone on the machine may read it, or if it names a
/// server somewhere else.
fn read(path: &Path) -> anyhow::Result<StartKey> {
    let shown = path.display();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(path)
            .with_context(|| format!("reading {shown}"))?
            .permissions()
            .mode();
        anyhow::ensure!(
            mode & 0o007 == 0,
            "{shown} may be read by everyone on this machine (mode {:o})",
            mode & 0o777
        );
    }
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {shown}"))?;
    // Never the parser's own words: they could quote the file.
    let start: StartKey = serde_json::from_str(&text)
        .map_err(|_| anyhow::anyhow!("{shown} isn't a key file this version can read"))?;
    anyhow::ensure!(
        start.server.ip().is_loopback(),
        "{shown} names a server that isn't on this machine"
    );
    Ok(start)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn file(text: &str, mode: u32) -> tempfile::NamedTempFile {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), text).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(file.path(), std::fs::Permissions::from_mode(mode)).unwrap();
        }
        let _ = mode;
        file
    }

    const GOOD: &str = r#"{"server":"127.0.0.1:40123","key":"yapp_k_secret"}"#;

    #[test]
    fn a_key_file_for_this_machines_server_is_read() {
        let start = read(file(GOOD, 0o640).path()).unwrap();
        assert_eq!(start.server.port(), 40123);
        assert_eq!(start.key, "yapp_k_secret");
    }

    #[cfg(unix)]
    #[test]
    fn a_key_everyone_may_read_is_refused() {
        assert!(read(file(GOOD, 0o644).path()).is_err());
    }

    #[test]
    fn a_key_for_another_machine_is_never_sent_there() {
        let elsewhere = r#"{"server":"192.0.2.7:443","key":"yapp_k_secret"}"#;
        assert!(read(file(elsewhere, 0o600).path()).is_err());
    }

    #[test]
    fn what_goes_wrong_never_quotes_the_key() {
        let odd = r#"{"server":"127.0.0.1:1","key":["yapp_k_secret"]}"#;
        let e = read(file(odd, 0o600).path()).unwrap_err();
        assert!(!format!("{e:?}").contains("secret"), "{e:?}");
        let server = Server::from_file(file(GOOD, 0o600).path()).unwrap();
        assert!(!format!("{server:?}").contains("secret"));
    }
}
