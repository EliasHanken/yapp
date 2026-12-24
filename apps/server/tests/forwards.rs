//! Forwarding (beta slice 9): a copy of a message's text, GIF and stickers, posted by you
//! where you can post, marked "Forwarded". It needs read access to the original and post
//! access where it goes; and the copy reveals nothing a reader of it couldn't see
//! anyway: no link, no id, and the source's name only if they can all read it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, error_code};
use yapp_domain::{ChannelId, ClientMessageId, MessageId, UserId};
use yapp_protocol::forward::ForwardedDto;
use yapp_protocol::http::{AttachmentDto, HistoryResponse, MessageDto, OpenDirectResponse};
use yapp_server::testing::{add_member, insert_channel};

/// A valid 1×1 PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

impl Ctx {
    async fn say(&self, token: &str, ch: ChannelId, body: Value) -> MessageDto {
        let mut body = body;
        body["client_message_id"] = json!(ClientMessageId::new());
        let r = self.post(token, ch, body).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn forward_with_key(
        &self,
        token: &str,
        key: ClientMessageId,
        original: &MessageDto,
        to: ChannelId,
    ) -> reqwest::Response {
        let body = json!({
            "client_message_id": key,
            "channel_id": original.channel_id,
            "message_id": original.id,
        });
        self.post_json(token, &format!("/v1/channels/{to}/forwards"), &body)
            .await
    }

    async fn forward(
        &self,
        token: &str,
        original: &MessageDto,
        to: ChannelId,
    ) -> reqwest::Response {
        self.forward_with_key(token, ClientMessageId::new(), original, to)
            .await
    }

    async fn direct(&self, token: &str, with: UserId) -> ChannelId {
        let r = self
            .post_json(token, "/v1/dms", &json!({ "user_ids": [with] }))
            .await;
        assert!(r.status().is_success(), "{}", r.status());
        r.json::<OpenDirectResponse>().await.unwrap().direct.id
    }

    async fn latest(&self, token: &str, ch: ChannelId) -> MessageDto {
        let r = self
            .get(token, &format!("/v1/channels/{ch}/messages"))
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        let page: HistoryResponse = r.json().await.unwrap();
        page.messages.last().cloned().expect("a message")
    }
}

async fn created(r: reqwest::Response) -> MessageDto {
    assert_eq!(r.status(), StatusCode::CREATED);
    r.json().await.unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn forwarding_needs_post_access_at_the_target(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let original = c
        .say(&alice, c.s.a_general, json!({"body": "lunch?"}))
        .await;

    // Bob reads #general but can't post in #private, nor anywhere in workspace B.
    let r = c.forward(&bob, &original, c.s.a_private).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = c.forward(&bob, &original, c.s.b_general).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    let dm = c.direct(&bob, c.s.alice).await;
    let copy = created(c.forward(&bob, &original, dm).await).await;
    assert_eq!((copy.channel_id, copy.author.id), (dm, c.s.bob));
    assert_eq!(copy.body, "lunch?");
    assert_ne!(copy.id, original.id);
}

#[sqlx::test(migrations = "./migrations")]
async fn forwarding_needs_read_access_at_the_source(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let secret = c
        .say(&alice, c.s.a_private, json!({"body": "secret"}))
        .await;
    let r = c.forward(&bob, &secret, c.s.a_general).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // Nor by naming a channel Bob can read that the message isn't in.
    let r = c
        .post_json(
            &bob,
            &format!("/v1/channels/{}/forwards", c.s.a_general),
            &json!({
                "client_message_id": ClientMessageId::new(),
                "channel_id": c.s.a_general,
                "message_id": secret.id,
            }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let none: Vec<MessageId> = sqlx::query_scalar("SELECT id FROM messages WHERE body = 'secret'")
        .fetch_all(&c.pool)
        .await
        .unwrap()
        .into_iter()
        .map(MessageId::from_uuid)
        .collect();
    assert_eq!(none, vec![secret.id], "no copy made");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_forward_reveals_nothing_a_reader_of_the_target_could_not_see(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let secret = c.say(&alice, c.s.a_private, json!({"body": "plans"})).await;

    // From #private (Bob can't read it) to #general (Bob can): marked, but not named.
    let r = c.forward(&alice, &secret, c.s.a_general).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let raw = r.text().await.unwrap();
    for hidden in [
        c.s.a_private.to_string(),
        secret.id.to_string(),
        secret.client_message_id.to_string(),
        "private".to_owned(),
    ] {
        assert!(!raw.contains(&hidden), "{hidden} in {raw}");
    }
    let copy: MessageDto = serde_json::from_str(&raw).unwrap();
    assert_eq!(copy.forwarded, Some(ForwardedDto { from: None }));
    // Bob sees the same.
    let seen = c.latest(&bob, c.s.a_general).await;
    assert_eq!(
        (seen.id, seen.forwarded),
        (copy.id, Some(ForwardedDto { from: None }))
    );

    // From #general to a conversation whose people can all read it: named.
    let public = c.say(&alice, c.s.a_general, json!({"body": "news"})).await;
    let with_bob = c.direct(&alice, c.s.bob).await;
    let copy = created(c.forward(&alice, &public, with_bob).await).await;
    assert_eq!(
        copy.forwarded,
        Some(ForwardedDto {
            from: Some("general".into())
        })
    );
    // To one with someone who can't (Carol shares workspace B with Alice, not A): not
    // named.
    add_member(&c.pool, c.s.ws_b, c.s.alice, "member").await;
    let with_carol = c.direct(&alice, c.s.carol).await;
    let copy = created(c.forward(&alice, &public, with_carol).await).await;
    assert_eq!(copy.forwarded, Some(ForwardedDto { from: None }));
    // From a conversation: never named, as it has no name.
    let copy = created(c.forward(&alice, &copy, with_bob).await).await;
    assert_eq!(copy.forwarded, Some(ForwardedDto { from: None }));
}

/// Someone kept out of a channel knows of it (they're told where), so one of them doesn't
/// take its name off everyone's forwards.
#[sqlx::test(migrations = "./migrations")]
async fn a_forward_is_named_though_someone_is_kept_out_of_where_it_came_from(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let random = insert_channel(&c.pool, c.s.ws_a, "random", "public").await;
    let news = c.say(&alice, c.s.a_general, json!({"body": "news"})).await;
    sqlx::query("INSERT INTO channel_bans (channel_id, user_id) VALUES ($1, $2)")
        .bind(c.s.a_general.as_uuid())
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let copy = created(c.forward(&alice, &news, random).await).await;
    let from = Some("general".into());
    assert_eq!(copy.forwarded, Some(ForwardedDto { from }));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_forward_copies_text_gifs_and_stickers(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    // A sticker of Alice's own, sent in #private with words.
    let r = c
        .http
        .post(c.url("/v1/account/stickers"))
        .query(&[("name", "wave")])
        .bearer_auth(&alice)
        .body(PNG.to_vec())
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{}", r.status());
    let sticker: Value = r.json().await.unwrap();
    let r = c
        .post_json(
            &alice,
            &format!(
                "/v1/channels/{}/stickers/{}",
                c.s.a_private,
                sticker["id"].as_str().unwrap()
            ),
            &json!({}),
        )
        .await;
    let file: AttachmentDto = r.json().await.unwrap();
    let original = c
        .say(
            &alice,
            c.s.a_private,
            json!({"body": "hello", "attachment_ids": [file.id]}),
        )
        .await;
    // And a GIF on another (as the provider would have found it).
    let gif = json!({
        "id": "g1", "title": "a gif",
        "preview": {"url": "https://media.example.test/p", "width": 1, "height": 1, "size": 1},
        "full": {"url": "https://media.example.test/f", "width": 1, "height": 1, "size": 1},
        "still": {"url": "https://media.example.test/s", "width": 1, "height": 1, "size": 1},
    });
    let with_gif = c.say(&alice, c.s.a_private, json!({"body": "see"})).await;
    sqlx::query("UPDATE messages SET gif = $2 WHERE id = $1")
        .bind(with_gif.id.as_uuid())
        .bind(&gif)
        .execute(&c.pool)
        .await
        .unwrap();

    let copy = created(c.forward(&alice, &original, c.s.a_general).await).await;
    assert_eq!(copy.body, "hello");
    let [copied] = copy.attachments.as_slice() else {
        panic!("one sticker: {:?}", copy.attachments)
    };
    assert!(copied.sticker);
    assert_eq!(copied.content_type, "image/png");
    assert_eq!(copied.image.map(|i| (i.width, i.height)), Some((1, 1)));
    assert_ne!(copied.id, file.id, "a copy of its own, in the new place");
    let r = c.get(&bob, &format!("/v1/attachments/{}", copied.id)).await;
    assert_eq!(r.status(), StatusCode::OK, "readers there can see it");
    assert_eq!(r.bytes().await.unwrap().as_ref(), PNG);
    let r = c.get(&bob, &format!("/v1/attachments/{}", file.id)).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "but not the original");

    let copy = created(c.forward(&alice, &with_gif, c.s.a_general).await).await;
    assert_eq!(serde_json::to_value(copy.gif).unwrap(), gif);
}

#[sqlx::test(migrations = "./migrations")]
async fn only_text_gifs_and_stickers_are_forwarded(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    let r = c
        .http
        .post(c.url(&format!("/v1/channels/{ch}/attachments")))
        .query(&[("name", "notes.txt")])
        .bearer_auth(&alice)
        .body(b"plain text".to_vec())
        .send()
        .await
        .unwrap();
    let file: AttachmentDto = r.json().await.unwrap();
    let with_file = c
        .say(&alice, ch, json!({"body": "", "attachment_ids": [file.id]}))
        .await;
    let r = c.forward(&alice, &with_file, ch).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(r).await, "invalid_request");

    let poll = c
        .say(
            &alice,
            ch,
            json!({"body": "", "poll": {"question": "Tea?", "options": ["yes", "no"]}}),
        )
        .await;
    let r = c.forward(&alice, &poll, ch).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);

    let gone = c.say(&alice, ch, json!({"body": "oops"})).await;
    let r = c
        .http
        .delete(c.url(&format!("/v1/channels/{ch}/messages/{}", gone.id)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());
    let r = c.forward(&alice, &gone, ch).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_forward_sent_twice_is_one_copy_and_isnt_edited(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let original = c.say(&alice, c.s.a_general, json!({"body": "once"})).await;
    let key = ClientMessageId::new();
    let copy = created(
        c.forward_with_key(&alice, key, &original, c.s.a_private)
            .await,
    )
    .await;
    let r = c
        .forward_with_key(&alice, key, &original, c.s.a_private)
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(r.json::<MessageDto>().await.unwrap().id, copy.id);

    // Its words are someone else's: they stay as they were.
    let r = c
        .http
        .patch(c.url(&format!(
            "/v1/channels/{}/messages/{}",
            c.s.a_private, copy.id
        )))
        .bearer_auth(&alice)
        .json(&json!({"body": "twice"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    // A key used for a plain message isn't a forward's.
    let r = c
        .forward_with_key(&alice, original.client_message_id, &original, c.s.a_general)
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}
