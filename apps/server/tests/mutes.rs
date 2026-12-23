//! Muting a channel or conversation: your own setting, kept on the server so all your
//! devices show it. It changes nothing for anyone else. With `mute.timed.v1`, a mute can
//! last a while and end by itself.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use futures_util::StreamExt;
use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use time::OffsetDateTime;
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::ChannelId;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{ListWorkspacesResponse, MUTE_FOR_MAX_SECONDS, OpenDirectResponse};

impl Ctx {
    async fn set_muted(&self, token: &str, ch: ChannelId, on: bool) -> StatusCode {
        let url = self.url(&format!("/v1/channels/{ch}/mute"));
        let req = if on {
            self.http.put(url)
        } else {
            self.http.delete(url)
        };
        req.bearer_auth(token).send().await.unwrap().status()
    }

    /// Whether `ch` shows as muted in the listing (workspace channels and conversations).
    async fn muted(&self, token: &str, ch: ChannelId) -> Option<bool> {
        let r: ListWorkspacesResponse = self
            .get(token, "/v1/workspaces")
            .await
            .json()
            .await
            .unwrap();
        let channels = r.workspaces.into_iter().flat_map(|w| w.channels);
        channels
            .map(|c| (c.id, c.muted))
            .chain(r.direct.into_iter().map(|d| (d.id, d.muted)))
            .find(|(id, _)| *id == ch)
            .map(|(_, m)| m)
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn muting_is_yours_and_reaches_your_other_devices(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let mut bobs = c.gateway_with(&bob, &["resume.v1", "directory.v1"]).await;
    let mut alices = c.gateway_with(&alice, &["resume.v1", "directory.v1"]).await;

    assert_eq!(c.set_muted(&bob, ch, true).await, StatusCode::NO_CONTENT);
    assert_eq!(
        c.set_muted(&bob, ch, true).await,
        StatusCode::NO_CONTENT,
        "again"
    );
    assert_eq!(c.muted(&bob, ch).await, Some(true));
    assert_eq!(c.muted(&alice, ch).await, Some(false), "only for bob");
    support::next_matching(&mut bobs, "directory.changed", |f| {
        matches!(f, ServerFrame::DirectoryChanged).then_some(())
    })
    .await;
    let quiet = tokio::time::timeout(Duration::from_millis(300), async {
        while let Some(Ok(m)) = alices.next().await {
            if let Message::Text(t) = m
                && t.contains("directory.changed")
            {
                return;
            }
        }
    })
    .await;
    assert!(quiet.is_err(), "alice isn't told");

    assert_eq!(c.set_muted(&bob, ch, false).await, StatusCode::NO_CONTENT);
    assert_eq!(c.muted(&bob, ch).await, Some(false));
}

#[sqlx::test(migrations = "./migrations")]
async fn you_mute_only_what_you_can_read(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (bob, carol) = (c.login("bob").await, c.login("carol").await);
    assert_eq!(
        c.set_muted(&carol, c.s.a_general, true).await,
        StatusCode::NOT_FOUND,
        "not in it"
    );
    assert_eq!(
        c.set_muted(&bob, c.s.a_private, true).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.set_muted(&bob, ChannelId::new(), true).await,
        StatusCode::NOT_FOUND
    );

    let r = c
        .post_json(&bob, "/v1/dms", &json!({ "user_ids": [c.s.alice] }))
        .await;
    let dm = r.json::<OpenDirectResponse>().await.unwrap().direct.id;
    assert_eq!(c.set_muted(&bob, dm, true).await, StatusCode::NO_CONTENT);
    assert_eq!(c.muted(&bob, dm).await, Some(true), "conversations too");
}

impl Ctx {
    /// Mute `ch` for `for_seconds` (`mute.timed.v1`).
    async fn mute_for(&self, token: &str, ch: ChannelId, for_seconds: u32) -> StatusCode {
        self.http
            .put(self.url(&format!("/v1/channels/{ch}/mute")))
            .bearer_auth(token)
            .json(&json!({ "for_seconds": for_seconds }))
            .send()
            .await
            .unwrap()
            .status()
    }

    /// When the mute of `ch` ends by itself, as listed (workspace channels and
    /// conversations); `None` for no mute or one until unmuted.
    async fn muted_until(&self, token: &str, ch: ChannelId) -> Option<OffsetDateTime> {
        let r: ListWorkspacesResponse = self
            .get(token, "/v1/workspaces")
            .await
            .json()
            .await
            .unwrap();
        let channels = r.workspaces.into_iter().flat_map(|w| w.channels);
        channels
            .map(|c| (c.id, c.muted_until))
            .chain(r.direct.into_iter().map(|d| (d.id, d.muted_until)))
            .find(|(id, _)| *id == ch)
            .and_then(|(_, until)| until)
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_mute_for_a_while_says_when_it_ends_and_then_ends(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let ch = c.s.a_general;
    let before = OffsetDateTime::now_utc();
    assert_eq!(c.mute_for(&bob, ch, 3600).await, StatusCode::NO_CONTENT);
    let after = OffsetDateTime::now_utc();
    assert_eq!(c.muted(&bob, ch).await, Some(true));
    let until = c.muted_until(&bob, ch).await.expect("says when");
    let hour = time::Duration::hours(1);
    assert!(
        until >= before + hour - time::Duration::seconds(1) && until <= after + hour,
        "an hour from when the server took it: {until}"
    );

    // The hour passes.
    sqlx::query("UPDATE channel_mutes SET until = now() - interval '1 second'")
        .execute(&c.pool)
        .await
        .unwrap();
    assert_eq!(c.muted(&bob, ch).await, Some(false), "it ended by itself");
    assert_eq!(c.muted_until(&bob, ch).await, None);
}

#[sqlx::test(migrations = "./migrations")]
async fn muting_again_replaces_how_long(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let ch = c.s.a_general;
    assert_eq!(c.mute_for(&bob, ch, 60).await, StatusCode::NO_CONTENT);
    assert_eq!(c.set_muted(&bob, ch, true).await, StatusCode::NO_CONTENT);
    assert_eq!(c.muted(&bob, ch).await, Some(true));
    assert_eq!(
        c.muted_until(&bob, ch).await,
        None,
        "a mute without a time lasts until unmuted, as from an older app"
    );
    assert_eq!(c.mute_for(&bob, ch, 60).await, StatusCode::NO_CONTENT);
    assert!(c.muted_until(&bob, ch).await.is_some());
    assert_eq!(c.set_muted(&bob, ch, false).await, StatusCode::NO_CONTENT);
    assert_eq!(c.muted(&bob, ch).await, Some(false));
    assert_eq!(c.muted_until(&bob, ch).await, None);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_mute_for_no_time_or_over_a_week_is_refused(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let ch = c.s.a_general;
    for bad in [0, MUTE_FOR_MAX_SECONDS + 1, u32::MAX] {
        assert_eq!(
            c.mute_for(&bob, ch, bad).await,
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
    assert_eq!(c.muted(&bob, ch).await, Some(false), "nothing was muted");
    assert_eq!(
        c.mute_for(&bob, ch, MUTE_FOR_MAX_SECONDS).await,
        StatusCode::NO_CONTENT
    );
    let r = c
        .http
        .put(c.url(&format!("/v1/channels/{ch}/mute")))
        .bearer_auth(&bob)
        .header("content-type", "application/json")
        .body("{\"for_seconds\": \"soon\"}")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST, "not a number");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_conversation_mutes_for_a_while_too(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let r = c
        .post_json(&bob, "/v1/dms", &json!({ "user_ids": [c.s.alice] }))
        .await;
    let dm = r.json::<OpenDirectResponse>().await.unwrap().direct.id;
    assert_eq!(c.mute_for(&bob, dm, 3600).await, StatusCode::NO_CONTENT);
    assert_eq!(c.muted(&bob, dm).await, Some(true));
    assert!(c.muted_until(&bob, dm).await.is_some());
}
