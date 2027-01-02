//! Helpers for tests of apps and their bots (M3): registering, installing, approving,
//! and switching apps off. Included by the tests that need them (`#[path]`), so their
//! names don't clash with other tests' own helpers.
#![allow(dead_code)]

use reqwest::StatusCode;
use serde_json::{Value, json};
use yapp_app_manifest::Manifest;
use yapp_domain::{AppId, InstallationId, MessageId, UserId, WorkspaceId};
use yapp_protocol::apps::{
    InstallAppResponse, InstallationDto, ListInstallationsResponse, RegisterAppResponse,
};
use yapp_protocol::http::{AccountDto, AuditAction, AuditLogResponse};

use super::support::Ctx;

/// A manifest for `com.example.poll` at `version`, asking for `scopes`.
pub fn manifest(version: &str, scopes: &[&str]) -> String {
    manifest_for("com.example.poll", version, scopes, "")
}

/// A manifest for the app `id` at `version`, asking for `scopes`, with `more` (TOML
/// tables such as `[limits]`) at the end.
pub fn manifest_for(id: &str, version: &str, scopes: &[&str], more: &str) -> String {
    let scopes: Vec<String> = scopes.iter().map(|s| format!("{s:?}")).collect();
    format!(
        "manifest = 1\nid = \"{id}\"\nname = \"Poll\"\nversion = \"{version}\"\n\
         host_api = \"^1\"\nscopes = [{}]\n{more}",
        scopes.join(", ")
    )
}

pub const SCOPES: [&str; 2] = ["messages:read", "messages:write"];

impl Ctx {
    /// Register the app `id` as `token`'s person, asking for `scopes` (and `more`), and
    /// install it into `ws_a` with all of them approved. One that asks people for a yes isn't
    /// taken yet: it's registered without, and what it asks is stored directly.
    pub async fn bot_app(
        &self,
        token: &str,
        id: &str,
        scopes: &[&str],
        more: &str,
    ) -> InstallAppResponse {
        let whole = manifest_for(id, "1.0.0", scopes, more);
        let without: Vec<&str> = scopes.iter().copied().filter(|s| *s != "asks").collect();
        let asks = without.len() < scopes.len();
        let taken = match asks {
            true => manifest_for(id, "1.0.0", &without, ""),
            false => whole.clone(),
        };
        let r = self.register(token, &taken).await;
        assert_eq!(r.status(), StatusCode::OK, "register {id}");
        let app: RegisterAppResponse = r.json().await.unwrap();
        if asks {
            let whole = Manifest::from_toml(&whole).unwrap();
            let sql = "UPDATE app_versions SET manifest = $2, scopes = $3, events = $4 \
                       WHERE app_id = $1";
            let stored = sqlx::query(sql)
                .bind(app.app.id.as_uuid())
                .bind(whole.to_canonical_json())
                .bind(scopes)
                .bind(Vec::from_iter(whole.events().iter().map(|e| e.as_str())));
            stored.execute(&self.pool).await.unwrap();
        }
        let r = self
            .install(token, self.s.ws_a, app.app.id, "1.0.0", scopes)
            .await;
        assert_eq!(r.status(), StatusCode::OK, "install {id}");
        r.json().await.unwrap()
    }

    /// Its developer's new version of `app`, past the check that takes none yet that asks people
    /// for a yes.
    pub async fn offers(&self, app: AppId, toml: &str) {
        let sql = "SELECT developer_id FROM apps WHERE id = $1";
        let developer: uuid::Uuid = sqlx::query_scalar(sql)
            .bind(app.as_uuid())
            .fetch_one(&self.pool)
            .await
            .unwrap();
        let (developer, official) = (UserId::from_uuid(developer), Default::default());
        let manifest = Manifest::from_toml(toml).unwrap();
        yapp_server::apps::registry::upload_read(&self.pool, developer, app, &official, &manifest)
            .await
            .unwrap();
    }

    /// Register an app from `toml` as `token`'s person, made an instance admin first, so
    /// the rules for other developers (ids under their username, reserved words, lower
    /// limits) don't apply. [`Self::register_as_is`] registers as they are.
    pub async fn register(&self, token: &str, toml: &str) -> reqwest::Response {
        self.make_developer(token).await;
        self.register_as_is(token, toml).await
    }

    /// Register an app from `toml` as `token`'s person, as they are.
    pub async fn register_as_is(&self, token: &str, toml: &str) -> reqwest::Response {
        self.post_json(token, "/v1/apps", &json!({ "manifest": toml }))
            .await
    }

    /// Change `app` as `token`'s person (`PATCH /v1/apps/{id}`: `paused`, `shared`).
    pub async fn patch_app(&self, token: &str, app: AppId, body: Value) -> reqwest::Response {
        self.http
            .patch(self.url(&format!("/v1/apps/{app}")))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    /// Make `token`'s person an instance admin, who may register apps under any id.
    pub async fn make_developer(&self, token: &str) {
        let account: AccountDto = self.get(token, "/v1/account").await.json().await.unwrap();
        self.make_instance_admin(account.user.username.as_str())
            .await;
    }

    /// Register the poll app as `token`'s person, at 1.0.0 with [`SCOPES`], and share it,
    /// so other workspaces' admins may install it.
    pub async fn registered(&self, token: &str) -> RegisterAppResponse {
        let r = self.register(token, &manifest("1.0.0", &SCOPES)).await;
        assert_eq!(r.status(), StatusCode::OK);
        let mut registered: RegisterAppResponse = r.json().await.unwrap();
        let r = self
            .patch_app(token, registered.app.id, json!({ "shared": true }))
            .await;
        assert_eq!(r.status(), StatusCode::OK, "share");
        registered.app.shared = true;
        registered
    }

    pub async fn upload(&self, token: &str, app: AppId, toml: &str) -> reqwest::Response {
        self.post_json(
            token,
            &format!("/v1/apps/{app}/versions"),
            &json!({ "manifest": toml }),
        )
        .await
    }

    pub async fn install(
        &self,
        token: &str,
        ws: WorkspaceId,
        app: AppId,
        version: &str,
        scopes: &[&str],
    ) -> reqwest::Response {
        self.post_json(
            token,
            &format!("/v1/workspaces/{ws}/apps"),
            &json!({ "app_id": app, "version": version, "scopes": scopes, "proof": { "password": super::support::PW } }),
        )
        .await
    }

    /// Install `app` at 1.0.0 with [`SCOPES`] into `ws` as `token`'s person.
    pub async fn installed(&self, token: &str, ws: WorkspaceId, app: AppId) -> InstallAppResponse {
        let r = self.install(token, ws, app, "1.0.0", &SCOPES).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    pub async fn installation(&self, token: &str, id: InstallationId) -> InstallationDto {
        let list: ListInstallationsResponse = self
            .get(token, &format!("/v1/workspaces/{}/apps", self.s.ws_a))
            .await
            .json()
            .await
            .unwrap();
        list.installations
            .into_iter()
            .find(|i| i.id == id)
            .expect("installed")
    }

    pub async fn act(&self, token: &str, id: InstallationId, what: &str) -> reqwest::Response {
        let body = match what {
            "token" | "link" => json!({ "proof": { "password": super::support::PW } }),
            _ => json!({}),
        };
        self.post_json(token, &format!("/v1/installations/{id}/{what}"), &body)
            .await
    }

    pub async fn approve(
        &self,
        token: &str,
        id: InstallationId,
        version: &str,
        scopes: &[&str],
    ) -> reqwest::Response {
        self.post_json(
            token,
            &format!("/v1/installations/{id}/approve"),
            &json!({ "version": version, "scopes": scopes }),
        )
        .await
    }

    /// Make `message` one of a bot that asks for a yes, answered by `person` with the line "Go on".
    pub async fn answered_ask(&self, message: MessageId, person: UserId) {
        let sql = "INSERT INTO app_asks (id, message_id, channel_id, workspace_id, app_id, \
             installation_id, client_ask_id, action, action_title, asked, fingerprint, card, state, \
             until, answer, answered_by, answered_at, answer_says) \
             SELECT m.id, m.id, m.channel_id, c.workspace_id, m.id, m.id, m.id, 'order', \
             'Send an order', '', '', '{\"title\": \"forty blue mugs\"}', 'no', now(), 'no', $2, \
             now(), 'Go on' FROM messages m JOIN channels c ON c.id = m.channel_id WHERE m.id = $1";
        let made = sqlx::query(sql)
            .bind(message.as_uuid())
            .bind(person.as_uuid());
        let made = made.execute(&self.pool).await.unwrap();
        assert_eq!(made.rows_affected(), 1);
    }

    pub async fn bot_me(&self, bot_token: &str) -> reqwest::Response {
        self.get(bot_token, "/v1/bot/me").await
    }

    pub async fn audit(&self, token: &str, ws: WorkspaceId) -> Vec<(AuditAction, String)> {
        let log: AuditLogResponse = self
            .get(token, &format!("/v1/workspaces/{ws}/audit"))
            .await
            .json()
            .await
            .unwrap();
        log.entries
            .into_iter()
            .map(|e| (e.action, e.detail))
            .collect()
    }

    pub async fn make_instance_admin(&self, name: &str) {
        self.set_instance_admin(name, true).await;
    }

    pub async fn set_instance_admin(&self, name: &str, admin: bool) {
        let name = yapp_domain::Username::parse(name).unwrap();
        assert!(
            yapp_server::invites::set_instance_admin(&self.pool, &name, admin)
                .await
                .unwrap()
        );
    }

    pub async fn set_killed(&self, token: &str, app: AppId, killed: bool) -> reqwest::Response {
        self.http
            .put(self.url(&format!("/v1/apps/{app}/killed")))
            .bearer_auth(token)
            .json(&json!({ "killed": killed }))
            .send()
            .await
            .unwrap()
    }
}
