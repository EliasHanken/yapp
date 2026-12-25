//! The public HTTP API, as one signed-in person uses it. Only a server on this machine:
//! the lab's people have passwords anyone can read in this repository.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, ensure};
use reqwest::header::RETRY_AFTER;
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use url::Url;
use yapp_domain::UserId;
use yapp_protocol::gateway::{ClientFrame, Hello};
use yapp_protocol::http::{ErrorBody, LoginRequest, LoginResponse, RegisterRequest};
use yapp_protocol::invite::is_loopback;
use yapp_protocol::version::{FEATURES_HEADER, PROTOCOL_VERSION, app_features};

/// How often one request waits out a limit before giving up. People's limits are the
/// ones everyone has: the lab doesn't lift them, it takes its time.
const TRIES: u32 = 20;

/// The server, without anyone signed in.
#[derive(Clone)]
pub struct Api {
    http: reqwest::Client,
    base: Url,
}

/// Someone signed in.
#[derive(Clone)]
pub struct Session {
    api: Api,
    pub user: UserId,
    token: String,
}

impl Api {
    pub fn new(server: &str) -> Result<Api> {
        ensure!(
            is_loopback(server),
            "the lab only seeds a server on this machine, not {server}"
        );
        let base = Url::parse(server).with_context(|| format!("bad address {server:?}"))?;
        let http = reqwest::Client::builder()
            .tls_backend_preconfigured(no_tls_trusted()?)
            .timeout(Duration::from_secs(30))
            .no_proxy()
            .build()?;
        Ok(Api { http, base })
    }

    pub async fn login(&self, username: &str, password: &str) -> Result<Session> {
        let req = LoginRequest {
            username: username.to_owned(),
            password: password.to_owned(),
            code: None,
        };
        let sent = self.send(None, Method::POST, &["v1", "sessions"], Some(&req));
        let answer = sent
            .await
            .with_context(|| format!("signing {username} in"))?;
        self.session(answer).await
    }

    pub async fn register(&self, req: &RegisterRequest) -> Result<Session> {
        let sent = self.send(None, Method::POST, &["v1", "accounts"], Some(req));
        let answer = sent
            .await
            .with_context(|| format!("signing {} up", req.username))?;
        self.session(answer).await
    }

    /// The bot `user`, whose token an app's owner was given.
    pub(crate) fn as_bot(&self, user: UserId, token: String) -> Session {
        Session {
            api: self.clone(),
            user,
            token,
        }
    }

    async fn session(&self, answer: Response) -> Result<Session> {
        let answer: LoginResponse = answer.json().await?;
        Ok(Session {
            api: self.clone(),
            user: answer.user.id,
            token: answer.token,
        })
    }

    /// Send it, waiting whenever the server says it's too much.
    async fn send(
        &self,
        token: Option<&str>,
        method: Method,
        path: &[&str],
        body: Option<&(impl Serialize + ?Sized)>,
    ) -> Result<Response> {
        let url = self.url(path)?;
        let with_body = |req: RequestBuilder| match body {
            Some(body) => req.json(body),
            None => req,
        };
        self.send_with(token, method, url, with_body).await
    }

    fn url(&self, path: &[&str]) -> Result<Url> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|()| anyhow!("{} has no paths", self.base))?
            .pop_if_empty()
            .extend(path);
        Ok(url)
    }

    async fn send_with(
        &self,
        token: Option<&str>,
        method: Method,
        url: Url,
        with_body: impl Fn(RequestBuilder) -> RequestBuilder,
    ) -> Result<Response> {
        for _ in 0..TRIES {
            let mut req = self
                .http
                .request(method.clone(), url.clone())
                .header(FEATURES_HEADER, app_features().join(", "));
            if let Some(token) = token {
                req = req.bearer_auth(token);
            }
            req = with_body(req);
            let answer = req.send().await?;
            if answer.status() != StatusCode::TOO_MANY_REQUESTS {
                return refused(answer, &method, &url).await;
            }
            let wait = answer.headers().get(RETRY_AFTER);
            let wait = wait.and_then(|v| v.to_str().ok()?.parse().ok());
            tokio::time::sleep(Duration::from_secs(wait.unwrap_or(1).max(1))).await;
        }
        Err(anyhow!(
            "{method} {}: over a limit for too long",
            url.path()
        ))
    }
}

impl Session {
    pub async fn get<T: DeserializeOwned>(&self, path: &[&str]) -> Result<T> {
        let sent = self.send(Method::GET, path, None::<&()>).await?;
        Ok(sent.json().await?)
    }

    pub async fn post<T: DeserializeOwned>(
        &self,
        path: &[&str],
        body: &impl Serialize,
    ) -> Result<T> {
        Ok(self
            .send(Method::POST, path, Some(body))
            .await?
            .json()
            .await?)
    }

    /// Change something, whatever the server answers about it.
    pub async fn put(&self, path: &[&str], body: &impl Serialize) -> Result<()> {
        self.send(Method::PUT, path, Some(body)).await.map(drop)
    }

    /// [`Self::put`] where the path says it all.
    pub async fn set(&self, path: &[&str]) -> Result<()> {
        self.send(Method::PUT, path, None::<&()>).await.map(drop)
    }

    pub async fn send(
        &self,
        method: Method,
        path: &[&str],
        body: Option<&(impl Serialize + ?Sized)>,
    ) -> Result<Response> {
        self.api.send(Some(&self.token), method, path, body).await
    }
}

impl Session {
    /// Send `file` as it is, with `query` in the address.
    pub(crate) async fn upload(
        &self,
        path: &[&str],
        query: &[(&str, &String)],
        file: &'static [u8],
    ) -> Result<()> {
        let mut url = self.api.url(path)?;
        url.query_pairs_mut().extend_pairs(query);
        let token = Some(self.token.as_str());
        let sent = self
            .api
            .send_with(token, Method::POST, url, |req| req.body(file));
        sent.await.map(drop)
    }

    /// Where a gateway connection of this person goes, and what it says first: that it
    /// understands `features`.
    pub fn hello(&self, features: &[&str]) -> Result<(String, String)> {
        let base = self.api.base.as_str().trim_end_matches('/');
        let gateway = format!("{}/v1/gateway", base.replacen("http", "ws", 1));
        let hello = ClientFrame::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            token: self.token.clone(),
            features: features.iter().map(|f| (*f).to_owned()).collect(),
            resume: Default::default(),
            revisions: Default::default(),
        });
        Ok((gateway, serde_json::to_string(&hello)?))
    }
}

/// The answer if it's a yes; what the server said if not.
async fn refused(answer: Response, method: &Method, url: &Url) -> Result<Response> {
    let status = answer.status();
    if status.is_success() {
        return Ok(answer);
    }
    let why = match answer.json::<ErrorBody>().await {
        Ok(body) => body.error.message,
        Err(_) => "no reason given".to_owned(),
    };
    Err(anyhow!("{method} {}: {status}: {why}", url.path()))
}

/// Plain HTTP to this machine needs no TLS, but reqwest (built with rustls and no default
/// provider) needs a configuration: one that trusts nobody.
fn no_tls_trusted() -> Result<rustls::ClientConfig> {
    #[allow(deprecated)] // ring's provider; see threat model T17.
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    Ok(rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(rustls::RootCertStore::empty())
        .with_no_client_auth())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_server_on_this_machine_is_seeded() {
        assert!(Api::new("http://127.0.0.1:7295").is_ok());
        assert!(Api::new("https://chat.example.org").is_err());
        assert!(Api::new("http://192.168.1.10:7295").is_err());
    }
}
