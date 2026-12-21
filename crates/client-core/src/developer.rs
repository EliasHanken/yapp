//! The Developer page's calls (`apps.dev.v1`, docs/plans/2026-12-20-connect.md, part 2):
//! for the apps you made, pausing or resuming one, sharing it or making it private,
//! where it's installed, its delivery log, a test event, and a new webhook secret with
//! the old one's overlap ended early.
//!
//! A new webhook secret comes back once, in [`WebhookSecretResponse`], whose `Debug`
//! never shows it; nothing here logs or keeps it.

use std::sync::atomic::Ordering;

use yapp_domain::{AppId, InstallationId};
use yapp_protocol::apps::{
    AppDto, AppLogResponse, DeveloperInstallationDto, DeveloperInstallationsResponse,
    UpdateAppRequest, WebhookSecretResponse,
};

use crate::api::ApiError;
use crate::client::ClientHandle;
use crate::error::{ClientError, Result};

impl ClientHandle {
    /// Whether the server has the Developer page's routes (`apps.dev.v1`), as of the
    /// last connection: offer the page only then; false until connected once.
    pub fn server_has_apps_dev(&self) -> bool {
        self.shared.server_apps_dev.load(Ordering::Relaxed)
    }

    /// Act as if the server lacked `apps.dev.v1` until the next `ready`, to test that
    /// the calls are refused here, before anything is sent.
    #[cfg(feature = "testing")]
    pub fn pretend_server_lacks_apps_dev_for_tests(&self) {
        self.shared.server_apps_dev.store(false, Ordering::Relaxed);
    }

    /// Asked of a server without them, nothing is sent.
    fn need_apps_dev(&self) -> Result<()> {
        match self.server_has_apps_dev() {
            true => Ok(()),
            false => Err(ClientError::ServerOutdated),
        }
    }

    /// The app `app` as the server has it: for its developer and those who may install
    /// it; to anyone else it isn't there. Not gated on `apps.dev.v1`: the route is
    /// M3's, older than the Developer page, so every server with apps has it.
    pub async fn app(&self, app: AppId) -> Result<AppDto> {
        Ok(self.shared.api.get_json(&format!("/v1/apps/{app}")).await?)
    }

    /// Pause your app `app` (every installation behaves as disabled and no events are
    /// queued), or resume it. The server allows a few changes an hour.
    pub async fn set_app_paused(&self, app: AppId, paused: bool) -> Result<AppDto> {
        self.update_app(
            app,
            UpdateAppRequest {
                paused: Some(paused),
                ..UpdateAppRequest::default()
            },
        )
        .await
    }

    /// Share your app `app` (admins of other workspaces may find and install it, and see
    /// that you made it), or make it private again; installs already made stay.
    pub async fn set_app_shared(&self, app: AppId, shared: bool) -> Result<AppDto> {
        self.update_app(
            app,
            UpdateAppRequest {
                shared: Some(shared),
                ..UpdateAppRequest::default()
            },
        )
        .await
    }

    async fn update_app(&self, app: AppId, change: UpdateAppRequest) -> Result<AppDto> {
        self.need_apps_dev()?;
        let path = format!("/v1/apps/{app}");
        let resp = self
            .shared
            .api
            .send_json(reqwest::Method::PATCH, &path, &change)
            .await?;
        decode(resp).await
    }

    /// Where your app `app` is installed, oldest first: how it's doing there, and a
    /// workspace's name only where you're a member.
    pub async fn app_installations(&self, app: AppId) -> Result<Vec<DeveloperInstallationDto>> {
        self.need_apps_dev()?;
        let path = format!("/v1/apps/{app}/installations");
        let r: DeveloperInstallationsResponse = self.shared.api.get_json(&path).await?;
        Ok(r.installations)
    }

    /// A page of your app `app`'s log, newest first: from the newest, or before the row
    /// `before` (a page's `next_before`), and only what went wrong with `errors_only`.
    pub async fn app_log(
        &self,
        app: AppId,
        before: Option<i64>,
        errors_only: bool,
    ) -> Result<AppLogResponse> {
        self.need_apps_dev()?;
        let path = format!("/v1/apps/{app}/log");
        Ok(self
            .shared
            .api
            .get_json_query(&path, &log_query(before, errors_only))
            .await?)
    }

    /// Send `installation`'s bot a harmless `app.ping` through the real pipeline (its
    /// app's developer, or the workspace's owner and admins). Refused while it's
    /// disabled, paused or switched off, and past a few a minute.
    pub async fn send_test_event(&self, installation: InstallationId) -> Result<()> {
        self.need_apps_dev()?;
        let path = format!("/v1/installations/{installation}/test-event");
        self.shared
            .api
            .send_json(reqwest::Method::POST, &path, &serde_json::json!({}))
            .await?;
        Ok(())
    }

    /// A new webhook secret for your app `app`, shown this once. The old one keeps
    /// signing beside it until the answer's `previous_until` (a day), or until
    /// [`Self::end_webhook_secret_overlap`].
    pub async fn rotate_webhook_secret(&self, app: AppId) -> Result<WebhookSecretResponse> {
        self.need_apps_dev()?;
        let path = format!("/v1/apps/{app}/webhook-secret");
        let resp = self
            .shared
            .api
            .send_json(reqwest::Method::POST, &path, &serde_json::json!({}))
            .await?;
        decode(resp).await
    }

    /// Stop signing with your app `app`'s previous webhook secret now, rather than when
    /// its day is up.
    pub async fn end_webhook_secret_overlap(&self, app: AppId) -> Result<()> {
        self.need_apps_dev()?;
        let path = format!("/v1/apps/{app}/webhook-secret/previous");
        Ok(self.shared.api.send(reqwest::Method::DELETE, &path).await?)
    }
}

/// The log's query: `errors` always, `before` when paging on.
fn log_query(before: Option<i64>, errors_only: bool) -> Vec<(&'static str, String)> {
    let mut query = vec![("errors", errors_only.to_string())];
    if let Some(before) = before {
        query.push(("before", before.to_string()));
    }
    query
}

async fn decode<T: serde::de::DeserializeOwned>(resp: reqwest::Response) -> Result<T> {
    Ok(resp
        .json()
        .await
        .map_err(|e| ApiError::Transport(e.to_string()))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_query_asks_for_errors_and_pages_on_only_when_asked() {
        assert_eq!(log_query(None, false), [("errors", "false".to_owned())]);
        assert_eq!(
            log_query(Some(42), true),
            [("errors", "true".to_owned()), ("before", "42".to_owned())]
        );
    }

    #[test]
    fn a_new_webhook_secret_never_shows_in_debug() {
        let fresh = WebhookSecretResponse {
            webhook_secret: "yapp_whsec_not-a-real-secret".into(),
            previous_until: time::OffsetDateTime::UNIX_EPOCH,
        };
        let shown = format!("{fresh:?}");
        assert!(!shown.contains("yapp_whsec_"), "{shown}");
        assert!(shown.contains("previous_until"));
    }
}
