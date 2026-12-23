//! Helpers for keeping the peace (beta slice 5b): slow mode, time-outs and lockdowns
//! over HTTP. Included by those tests with `#[path]`.
#![allow(dead_code)]

use reqwest::{Response, StatusCode};
use serde_json::{Value, json};
use yapp_domain::{ChannelId, ClientMessageId, UserId, WorkspaceId};
use yapp_server::auth::hash_password;
use yapp_server::testing::{add_member, insert_user};

use super::support::{Ctx, PW};

impl Ctx {
    /// Stop this server and start another on the same database: what's kept in memory
    /// is gone, what's in the database stays.
    pub async fn restart(&mut self) {
        let srv = yapp_server::app::spawn(
            yapp_server::app::AppState::with_config(
                self.pool.clone(),
                yapp_server::app::Config::default(),
            ),
            "127.0.0.1:0".parse().unwrap(),
        )
        .await
        .unwrap();
        self.srv = srv;
    }

    /// Wait until a query waits for a row another holds.
    pub async fn someone_waits(&self) {
        self.so_many_wait(1).await;
    }

    /// [`Self::someone_waits`], for `many` queries at once.
    pub async fn so_many_wait(&self, many: i64) {
        for _ in 0..200 {
            let waiting: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_stat_activity \
                 WHERE datname = current_database() AND wait_event_type = 'Lock'",
            )
            .fetch_one(&self.pool)
            .await
            .unwrap();
            if waiting >= many {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("too few wait for a row");
    }

    /// A new user in `ws` with `role`, and their token.
    pub async fn joined(&self, name: &str, ws: WorkspaceId, role: &str) -> (UserId, String) {
        let id = insert_user(&self.pool, name, &hash_password(PW).unwrap()).await;
        add_member(&self.pool, ws, id, role).await;
        (id, self.login(name).await)
    }

    pub async fn put_json(&self, token: &str, path: &str, body: &Value) -> Response {
        self.http
            .put(self.url(path))
            .bearer_auth(token)
            .json(body)
            .send()
            .await
            .unwrap()
    }

    /// Edit `message` in `ch` to `text`, as `token`.
    pub async fn edit(
        &self,
        token: &str,
        ch: ChannelId,
        message: yapp_domain::MessageId,
        text: &str,
    ) -> Response {
        self.http
            .patch(self.url(&format!("/v1/channels/{ch}/messages/{message}")))
            .bearer_auth(token)
            .json(&json!({ "body": text }))
            .send()
            .await
            .unwrap()
    }

    /// Post `text` in `ch` as `token`, and its id.
    pub async fn said(&self, token: &str, ch: ChannelId, text: &str) -> yapp_domain::MessageId {
        let r = self.say(token, ch, text).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json::<yapp_protocol::http::MessageDto>()
            .await
            .unwrap()
            .id
    }

    pub async fn delete(&self, token: &str, path: &str) -> Response {
        self.http
            .delete(self.url(path))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }

    /// Post `text` in `ch` as `token`.
    pub async fn say(&self, token: &str, ch: ChannelId, text: &str) -> Response {
        let body = json!({ "client_message_id": ClientMessageId::new(), "body": text });
        self.post(token, ch, body).await
    }

    pub async fn set_slow_mode(&self, token: &str, ch: ChannelId, seconds: u32) -> StatusCode {
        self.put_json(
            token,
            &format!("/v1/channels/{ch}/slow-mode"),
            &json!({ "seconds": seconds }),
        )
        .await
        .status()
    }

    pub async fn time_out(
        &self,
        token: &str,
        ws: WorkspaceId,
        user: UserId,
        minutes: u32,
    ) -> StatusCode {
        self.put_json(
            token,
            &format!("/v1/workspaces/{ws}/timeouts/{user}"),
            &json!({ "minutes": minutes, "reason": "cool down" }),
        )
        .await
        .status()
    }

    pub async fn lift_timeout(&self, token: &str, ws: WorkspaceId, user: UserId) -> StatusCode {
        self.delete(token, &format!("/v1/workspaces/{ws}/timeouts/{user}"))
            .await
            .status()
    }

    pub async fn lock_down(&self, token: &str, ws: WorkspaceId) -> Response {
        self.put_json(
            token,
            &format!("/v1/workspaces/{ws}/lockdown"),
            &json!({ "reason": "raid" }),
        )
        .await
    }

    pub async fn lift_lockdown(&self, token: &str, ws: WorkspaceId) -> Response {
        self.delete(token, &format!("/v1/workspaces/{ws}/lockdown"))
            .await
    }
}
