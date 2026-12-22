//! Profiles (M1 slice 7b): display name, bio, picture and banner.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, error_code};
use yapp_domain::{ProfileImageId, UserId};
use yapp_protocol::http::{HistoryResponse, ProfileDto};

/// A valid 1×1 PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

impl Ctx {
    async fn update_profile(&self, token: &str, body: Value) -> reqwest::Response {
        self.http
            .patch(self.url("/v1/account/profile"))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    async fn put_image(&self, token: &str, kind: &str, bytes: &[u8]) -> reqwest::Response {
        self.http
            .put(self.url(&format!("/v1/account/{kind}")))
            .bearer_auth(token)
            .body(bytes.to_vec())
            .send()
            .await
            .unwrap()
    }

    async fn delete_image(&self, token: &str, kind: &str) -> reqwest::Response {
        self.http
            .delete(self.url(&format!("/v1/account/{kind}")))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }

    async fn profile(&self, token: &str, user: UserId) -> reqwest::Response {
        self.get(token, &format!("/v1/users/{user}/profile")).await
    }

    async fn image(&self, token: &str, id: ProfileImageId) -> reqwest::Response {
        self.get(token, &format!("/v1/profile-images/{id}")).await
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn people_who_share_a_workspace_see_your_name_and_bio(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let r = c
        .update_profile(
            &alice,
            json!({ "display_name": " Alice L. ", "bio": "Builds things.\r\nLikes trains." }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let mine: ProfileDto = r.json().await.unwrap();
    assert_eq!(mine.user.display_name, "Alice L.");
    assert_eq!(mine.bio, "Builds things.\nLikes trains.");

    let bob = c.login("bob").await;
    let seen: ProfileDto = c.profile(&bob, c.s.alice).await.json().await.unwrap();
    assert_eq!(seen, mine);
    let carol = c.login("carol").await;
    let r = c.profile(&carol, c.s.alice).await;
    assert_eq!(
        r.status(),
        StatusCode::NOT_FOUND,
        "carol shares nothing with alice"
    );

    // Only what is given changes.
    let r = c.update_profile(&alice, json!({ "bio": "" })).await;
    let after: ProfileDto = r.json().await.unwrap();
    assert_eq!(
        (after.user.display_name.as_str(), after.bio.as_str()),
        ("Alice L.", "")
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn bad_names_and_bios_are_refused(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let r = c
        .update_profile(&alice, json!({ "display_name": "  " }))
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let r = c
        .update_profile(&alice, json!({ "bio": "x".repeat(301) }))
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(r).await, "invalid_request");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_picture_shows_on_your_messages_and_to_people_who_see_you(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let r = c.put_image(&alice, "avatar", PNG).await;
    assert_eq!(r.status(), StatusCode::OK);
    let mine: ProfileDto = r.json().await.unwrap();
    let avatar = mine.user.avatar.expect("a picture");

    let body = json!({ "client_message_id": yapp_domain::ClientMessageId::new(), "body": "hello" });
    c.post(&alice, c.s.a_general, body).await;
    let bob = c.login("bob").await;
    let history: HistoryResponse = c
        .get(&bob, &format!("/v1/channels/{}/messages", c.s.a_general))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(history.messages[0].author.avatar, Some(avatar));

    let r = c.image(&bob, avatar).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(r.headers()["content-type"], "image/png");
    assert_eq!(r.headers()["x-content-type-options"], "nosniff");
    assert_eq!(r.bytes().await.unwrap().as_ref(), PNG);
    let carol = c.login("carol").await;
    assert_eq!(
        c.image(&carol, avatar).await.status(),
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn pictures_must_be_images_and_old_ones_are_deleted(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let r = c
        .put_image(&alice, "banner", b"<html>not an image</html>")
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);

    let first: ProfileDto = c
        .put_image(&alice, "banner", PNG)
        .await
        .json()
        .await
        .unwrap();
    let old = first.banner.unwrap();
    let second: ProfileDto = c
        .put_image(&alice, "banner", PNG)
        .await
        .json()
        .await
        .unwrap();
    assert_ne!(second.banner, Some(old));
    assert_eq!(
        c.image(&alice, old).await.status(),
        StatusCode::NOT_FOUND,
        "replaced"
    );

    let r = c.delete_image(&alice, "banner").await;
    let cleared: ProfileDto = r.json().await.unwrap();
    assert_eq!(cleared.banner, None);
    assert_eq!(
        c.image(&alice, second.banner.unwrap()).await.status(),
        StatusCode::NOT_FOUND
    );
    let objects: i64 = sqlx::query_scalar("SELECT count(*) FROM users WHERE banner_id IS NOT NULL")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(objects, 0);
}
