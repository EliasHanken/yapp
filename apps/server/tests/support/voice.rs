//! Voice rooms over HTTP and the gateway, for tests of what happens in them. Included
//! with `#[path]`.
#![allow(dead_code)]

use std::time::Duration;

use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use yapp_domain::{ChannelId, UserId, WorkspaceId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{CreateChannelResponse, JoinVoiceResponse, VoiceStateDto};

use super::support::{Ctx, Ws, next_matching};

/// What an app from before `voice.host.v1` says it speaks.
pub const VOICE_APP: &[&str] = &["resume.v1", "voice.v1", "moderation.v1"];

impl Ctx {
    /// A voice room called `name` in `ws`: `kind` is "public" or "private".
    pub async fn room(&self, token: &str, ws: WorkspaceId, name: &str, kind: &str) -> ChannelId {
        let body = json!({ "name": name, "kind": kind, "medium": "voice" });
        let path = format!("/v1/workspaces/{ws}/channels");
        let r = self.post_json(token, &path, &body).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<CreateChannelResponse>().await.unwrap().channel.id
    }

    /// Start `asking`, and give up on the answer once the change is saved but before the
    /// call could be looked at: what's read for that waits meanwhile.
    pub async fn hang_up_on<T>(&self, asking: impl Future<Output = T>) {
        let mut held = self.pool.begin().await.unwrap();
        sqlx::query("LOCK TABLE channels IN ACCESS EXCLUSIVE MODE")
            .execute(&mut *held)
            .await
            .unwrap();
        let answer = tokio::time::timeout(Duration::from_millis(700), asking).await;
        assert!(answer.is_err(), "it should have had to wait");
        // Time for the server to notice nobody is waiting any more.
        tokio::time::sleep(Duration::from_millis(200)).await;
        held.rollback().await.unwrap();
    }

    /// `method` on `path`, as an app that speaks everything there is.
    pub async fn ask(&self, token: &str, method: Method, path: &str, body: &Value) -> Response {
        self.http
            .request(method, self.url(path))
            .bearer_auth(token)
            .header("yapp-features", yapp_protocol::version::FEATURES.join(","))
            .json(body)
            .send()
            .await
            .unwrap()
    }

    pub async fn sit(&self, token: &str, room: ChannelId) -> JoinVoiceResponse {
        let path = format!("/v1/channels/{room}/voice");
        let r = self.ask(token, Method::PUT, &path, &json!({})).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    /// `PATCH /v1/voice`: change mute or deafen.
    pub async fn sound(&self, token: &str, body: Value) -> Response {
        self.ask(token, Method::PATCH, "/v1/voice", &body).await
    }

    pub async fn share(&self, token: &str) -> Response {
        let body = json!({ "kind": "window" });
        self.ask(token, Method::PUT, "/v1/voice/share", &body).await
    }

    pub async fn camera_on(&self, token: &str) -> Response {
        self.ask(token, Method::PUT, "/v1/voice/camera", &json!({}))
            .await
    }

    pub async fn media_pass(&self, token: &str) -> Response {
        self.ask(token, Method::POST, "/v1/voice/media-token", &json!({}))
            .await
    }

    /// How `user` shows in voice now, as the server holds it.
    pub fn seat(&self, room: ChannelId, user: UserId) -> Option<VoiceStateDto> {
        let states = self.srv.state().hub.voice_states(&[room]);
        states.into_iter().find(|s| s.user_id == user)
    }
}

/// The next voice state of `user` that `is` takes.
pub async fn state_where(
    ws: &mut Ws,
    user: UserId,
    what: &str,
    is: impl Fn(&VoiceStateDto) -> bool,
) -> VoiceStateDto {
    next_matching(ws, what, |f| match f {
        ServerFrame::VoiceJoined(state) if state.user_id == user && is(&state) => Some(state),
        _ => None,
    })
    .await
}
