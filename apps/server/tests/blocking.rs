//! Blocking people and limits on new conversations (M1 slice 9).
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::{Ctx, PW};
use yapp_domain::{ChannelId, ClientMessageId, UserId};
use yapp_protocol::http::{ListBlocksResponse, MessageDto, OpenDirectResponse};
use yapp_server::app::Config;
use yapp_server::auth::hash_password;
use yapp_server::testing::{add_member, insert_user};

impl Ctx {
    async fn block(&self, token: &str, user: UserId, on: bool) -> StatusCode {
        let url = self.url(&format!("/v1/account/blocks/{user}"));
        let req = if on {
            self.http.put(url)
        } else {
            self.http.delete(url)
        };
        req.bearer_auth(token).send().await.unwrap().status()
    }

    async fn dm(&self, token: &str, with: &[UserId]) -> reqwest::Response {
        self.post_json(token, "/v1/dms", &json!({ "user_ids": with }))
            .await
    }

    async fn say(&self, token: &str, ch: ChannelId, text: &str) -> StatusCode {
        let body = json!({"client_message_id": ClientMessageId::new(), "body": text});
        self.post_json(token, &format!("/v1/channels/{ch}/messages"), &body)
            .await
            .status()
    }

    async fn blocked(&self, token: &str) -> Vec<UserId> {
        let l: ListBlocksResponse = self
            .get(token, "/v1/account/blocks")
            .await
            .json()
            .await
            .unwrap();
        l.users.into_iter().map(|u| u.id).collect()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn blocking_someone_stops_direct_messages_both_ways(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let dm: OpenDirectResponse = c.dm(&alice, &[c.s.bob]).await.json().await.unwrap();
    let ch = dm.direct.id;
    let body = json!({"client_message_id": ClientMessageId::new(), "body": "hi"});
    let r = c
        .post_json(&bob, &format!("/v1/channels/{ch}/messages"), &body)
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let bob_msg = r.json::<MessageDto>().await.unwrap().id;

    assert_eq!(c.block(&alice, c.s.bob, true).await, StatusCode::NO_CONTENT);
    assert_eq!(
        c.say(&bob, ch, "hello?").await,
        StatusCode::FORBIDDEN,
        "bob can't reach alice"
    );
    assert_eq!(
        c.say(&alice, ch, "one more thing").await,
        StatusCode::FORBIDDEN,
        "unblock first"
    );
    assert_eq!(
        c.dm(&bob, &[c.s.alice]).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        c.say(&bob, c.s.a_general, "workspace channels are shared space")
            .await,
        StatusCode::CREATED
    );

    let r = c
        .http
        .patch(c.url(&format!("/v1/channels/{ch}/messages/{bob_msg}")))
        .bearer_auth(&bob)
        .json(&json!({"body": "something worse"}))
        .send()
        .await
        .unwrap();
    assert_eq!(
        r.status(),
        StatusCode::FORBIDDEN,
        "nor rewrite what's there"
    );

    assert_eq!(
        c.block(&alice, c.s.bob, false).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(c.say(&bob, ch, "friends again").await, StatusCode::CREATED);
}

#[sqlx::test(migrations = "./migrations")]
async fn your_blocks_are_yours_alone(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    assert_eq!(c.block(&alice, c.s.bob, true).await, StatusCode::NO_CONTENT);
    assert_eq!(
        c.block(&alice, c.s.bob, true).await,
        StatusCode::NO_CONTENT,
        "again is fine"
    );
    assert_eq!(c.blocked(&alice).await, vec![c.s.bob]);
    assert!(
        c.blocked(&bob).await.is_empty(),
        "bob's list says nothing of alice's"
    );
    assert_eq!(
        c.block(&alice, c.s.alice, true).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        c.block(&alice, UserId::new(), true).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.block(&alice, c.s.carol, true).await,
        StatusCode::NOT_FOUND,
        "someone you share nothing with looks the same as no one"
    );
    assert_eq!(
        c.block(&alice, c.s.carol, false).await,
        StatusCode::NO_CONTENT,
        "not blocked"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn new_conversations_are_limited_but_reopening_is_free(pool: PgPool) {
    let config = Config {
        new_conversations_per_user: (2, Duration::from_secs(3600)),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let hash = hash_password(PW).unwrap();
    let mut others = vec![c.s.bob];
    for name in ["dave", "erin"] {
        let id = insert_user(&c.pool, name, &hash).await;
        add_member(&c.pool, c.s.ws_a, id, "member").await;
        others.push(id);
    }
    let alice = c.login("alice").await;
    assert_eq!(c.dm(&alice, &[others[0]]).await.status(), StatusCode::OK);
    assert_eq!(
        c.dm(&alice, &[others[0]]).await.status(),
        StatusCode::OK,
        "reopening"
    );
    assert_eq!(c.dm(&alice, &[others[1]]).await.status(), StatusCode::OK);
    assert_eq!(
        c.dm(&alice, &[others[2]]).await.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "a third new one within the hour"
    );
    assert_eq!(
        c.dm(&alice, &[others[1]]).await.status(),
        StatusCode::OK,
        "old ones still open"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_block_takes_away_what_you_may_send_in_a_one_to_one_call(pool: PgPool) {
    use yapp_server::authz::{MediaRights, media_rights};
    let c = Ctx::new(pool.clone()).await;
    let (alice, _bob) = (c.login("alice").await, c.login("bob").await);
    let dm: OpenDirectResponse = c.dm(&alice, &[c.s.bob]).await.json().await.unwrap();
    let ch = dm.direct.id;
    let mut conn = pool.acquire().await.unwrap();
    let all = MediaRights {
        join: true,
        speak: true,
        share_screen: true,
    };
    let none = MediaRights {
        join: false,
        speak: false,
        share_screen: false,
    };
    let rights = async |who| {
        media_rights(&mut pool.acquire().await.unwrap(), who, ch)
            .await
            .unwrap()
    };
    assert_eq!(rights(c.s.bob).await, all);

    assert_eq!(c.block(&alice, c.s.bob, true).await, StatusCode::NO_CONTENT);
    assert_eq!(rights(c.s.bob).await, none, "blocked: nothing, either way");
    assert_eq!(rights(c.s.alice).await, none);
    let general = media_rights(&mut conn, c.s.bob, c.s.a_general)
        .await
        .unwrap();
    assert_eq!(
        general, all,
        "a block doesn't reach shared workspace channels"
    );
    let outsider = media_rights(&mut conn, c.s.carol, c.s.a_general)
        .await
        .unwrap();
    assert_eq!(outsider, none, "nor rights where you can't read");
    assert_eq!(
        c.block(&alice, c.s.bob, false).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(rights(c.s.bob).await, all);
}
