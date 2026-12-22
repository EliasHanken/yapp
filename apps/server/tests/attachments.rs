//! Attachments over HTTP (M1 slice 7): upload, attach to a message, download.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use yapp_domain::{AttachmentId, ChannelId, ClientMessageId};
use yapp_protocol::http::{
    AttachmentDto, HistoryResponse, ImageInfo, MessageDto, OpenDirectResponse,
};
use yapp_server::app::Config;

/// A valid 1×1 PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

impl Ctx {
    async fn upload(
        &self,
        token: &str,
        ch: ChannelId,
        name: &str,
        bytes: &[u8],
    ) -> reqwest::Response {
        self.http
            .post(self.url(&format!("/v1/channels/{ch}/attachments")))
            .query(&[("name", name)])
            .bearer_auth(token)
            .body(bytes.to_vec())
            .send()
            .await
            .unwrap()
    }

    async fn uploaded(
        &self,
        token: &str,
        ch: ChannelId,
        name: &str,
        bytes: &[u8],
    ) -> AttachmentDto {
        let r = self.upload(token, ch, name, bytes).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn download(&self, token: &str, id: AttachmentId) -> reqwest::Response {
        self.http
            .get(self.url(&format!("/v1/attachments/{id}")))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }

    async fn say_with(
        &self,
        token: &str,
        ch: ChannelId,
        text: &str,
        files: &[AttachmentId],
    ) -> reqwest::Response {
        let body = json!({
            "client_message_id": ClientMessageId::new(),
            "body": text,
            "attachment_ids": files,
        });
        self.post_json(token, &format!("/v1/channels/{ch}/messages"), &body)
            .await
    }
}

fn header(r: &reqwest::Response, name: &str) -> String {
    r.headers()
        .get(name)
        .map(|v| v.to_str().unwrap().to_owned())
        .unwrap_or_default()
}

#[sqlx::test(migrations = "./migrations")]
async fn an_image_sent_with_a_message_reaches_the_channel(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let cat = c.uploaded(&alice, ch, "cat.png", PNG).await;
    assert_eq!(cat.name, "cat.png");
    assert_eq!(cat.size, PNG.len() as u64);
    assert_eq!(cat.content_type, "image/png");
    assert_eq!(
        cat.image,
        Some(ImageInfo {
            width: 1,
            height: 1
        })
    );

    let r = c.say_with(&alice, ch, "look", &[cat.id]).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let sent: MessageDto = r.json().await.unwrap();
    assert_eq!(sent.attachments, vec![cat.clone()]);

    let h: HistoryResponse = c
        .get(&bob, &format!("/v1/channels/{ch}/messages"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(h.messages.last().unwrap().attachments, vec![cat.clone()]);
    let r = c.download(&bob, cat.id).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(header(&r, "content-type"), "image/png");
    assert!(header(&r, "content-disposition").starts_with("inline"));
    assert_eq!(header(&r, "x-content-type-options"), "nosniff");
    assert_eq!(r.bytes().await.unwrap().as_ref(), PNG);
}

#[sqlx::test(migrations = "./migrations")]
async fn anything_but_a_real_image_downloads_as_a_file(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let page = b"<html><script>alert(1)</script></html>";
    let fake = c.uploaded(&alice, c.s.a_general, "évil.png", page).await;
    assert_eq!(
        fake.content_type, "application/octet-stream",
        "the bytes decide, not the name"
    );
    assert_eq!(fake.image, None);
    c.say_with(&alice, c.s.a_general, "", &[fake.id]).await;

    let r = c.download(&alice, fake.id).await;
    assert_eq!(header(&r, "content-type"), "application/octet-stream");
    assert_eq!(
        header(&r, "content-disposition"),
        "attachment; filename=\"_vil.png\"; filename*=UTF-8''%C3%A9vil.png"
    );
    assert!(header(&r, "content-security-policy").contains("sandbox"));
}

#[sqlx::test(migrations = "./migrations")]
async fn only_people_who_can_read_the_channel_get_its_files(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let ch = c.s.a_general;
    let file = c.uploaded(&alice, ch, "notes.txt", b"secret plans").await;
    assert_eq!(
        c.download(&bob, file.id).await.status(),
        StatusCode::NOT_FOUND,
        "not sent yet: only the uploader sees it"
    );
    assert_eq!(c.download(&alice, file.id).await.status(), StatusCode::OK);
    c.say_with(&alice, ch, "plans", &[file.id]).await;
    assert_eq!(c.download(&bob, file.id).await.status(), StatusCode::OK);
    assert_eq!(
        c.download(&carol, file.id).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.upload(&carol, ch, "x.txt", b"x").await.status(),
        StatusCode::NOT_FOUND,
        "no uploads where you can't post"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn an_upload_goes_once_into_its_own_channel_by_its_uploader(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let file = c.uploaded(&alice, ch, "a.txt", b"a").await;
    assert_eq!(
        c.say_with(&bob, ch, "mine now", &[file.id]).await.status(),
        StatusCode::BAD_REQUEST
    );
    let dm: OpenDirectResponse = c
        .post_json(&alice, "/v1/dms", &json!({ "user_ids": [c.s.bob] }))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        c.say_with(&alice, dm.direct.id, "elsewhere", &[file.id])
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        c.say_with(&alice, ch, "", &[file.id]).await.status(),
        StatusCode::CREATED,
        "a file alone is a message"
    );
    assert_eq!(
        c.say_with(&alice, ch, "again", &[file.id]).await.status(),
        StatusCode::BAD_REQUEST,
        "used once"
    );
    let mut many = Vec::new();
    for i in 0..11 {
        many.push(c.uploaded(&alice, ch, &format!("{i}.txt"), b"x").await.id);
    }
    assert_eq!(
        c.say_with(&alice, ch, "lots", &many).await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        c.say_with(&alice, ch, "  ", &[]).await.status(),
        StatusCode::BAD_REQUEST,
        "no text and no files is nothing"
    );
}

/// A GIF with a `w`×`h` canvas and `frames` tiny frames: small on disk, but clients
/// decode every frame at the canvas size.
fn gif(w: u16, h: u16, frames: usize) -> Vec<u8> {
    let mut b = b"GIF89a".to_vec();
    b.extend(w.to_le_bytes());
    b.extend(h.to_le_bytes());
    b.extend([0x80, 0, 0, 0, 0, 0, 255, 255, 255]);
    for _ in 0..frames {
        b.extend([0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x4C, 0x01, 0]);
    }
    b.push(0x3B);
    b
}

#[sqlx::test(migrations = "./migrations")]
async fn animations_too_big_to_decode_download_as_files(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let ok = c
        .uploaded(&alice, c.s.a_general, "ok.gif", &gif(2000, 2000, 2))
        .await;
    assert_eq!(ok.content_type, "image/gif", "8 MP of frames is fine");
    let bomb = c
        .uploaded(&alice, c.s.a_general, "bomb.gif", &gif(2000, 2000, 20))
        .await;
    assert_eq!(
        bomb.content_type, "application/octet-stream",
        "80 MP of frames is not"
    );
    assert_eq!(bomb.image, None);
}

#[sqlx::test(migrations = "./migrations")]
async fn too_big_uploads_are_refused_and_not_kept(pool: PgPool) {
    let config = Config {
        max_attachment_bytes: 1000,
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let r = c
        .upload(&alice, c.s.a_general, "big.bin", &[7u8; 2000])
        .await;
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM attachments")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(kept, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn deleting_a_message_deletes_its_files(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    let file = c.uploaded(&alice, ch, "oops.png", PNG).await;
    let sent: MessageDto = c
        .say_with(&alice, ch, "", &[file.id])
        .await
        .json()
        .await
        .unwrap();
    let r = c
        .http
        .delete(c.url(&format!("/v1/channels/{ch}/messages/{}", sent.id)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    let tombstone: MessageDto = r.json().await.unwrap();
    assert!(tombstone.attachments.is_empty());
    assert_eq!(
        c.download(&alice, file.id).await.status(),
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn uploads_never_sent_are_swept_after_a_day(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    let stale = c.uploaded(&alice, ch, "draft.txt", b"draft").await;
    let fresh = c.uploaded(&alice, ch, "new.txt", b"new").await;
    sqlx::query("UPDATE attachments SET created_at = now() - interval '25 hours' WHERE id = $1")
        .bind(stale.id.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let swept = yapp_server::attachments::sweep_unsent(c.srv.state())
        .await
        .unwrap();
    assert_eq!(swept, 1);
    assert_eq!(
        c.download(&alice, stale.id).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(c.download(&alice, fresh.id).await.status(), StatusCode::OK);
}

/// Files sent with a reply in a thread (threads slice 4) are on the reply, there for
/// whoever can read the channel, and refused to whoever can't.
#[sqlx::test(migrations = "./migrations")]
async fn files_attach_to_a_thread_reply(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let ch = c.s.a_general;
    let root: MessageDto = c
        .say_with(&bob, ch, "the slides?", &[])
        .await
        .json()
        .await
        .unwrap();
    let cat = c.uploaded(&alice, ch, "cat.png", PNG).await;
    let body = json!({
        "client_message_id": ClientMessageId::new(),
        "body": "here",
        "attachment_ids": [cat.id],
        "thread_root": root.id,
    });
    let r = c
        .post_json(&alice, &format!("/v1/channels/{ch}/messages"), &body)
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let sent: MessageDto = r.json().await.unwrap();
    assert_eq!(sent.thread_root, Some(root.id));
    assert_eq!(sent.attachments, vec![cat.clone()]);

    let page: yapp_protocol::http::ThreadPageResponse = c
        .get(
            &bob,
            &format!("/v1/channels/{ch}/threads/{}/messages", root.id),
        )
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].attachments, vec![cat.clone()]);
    let got = c.download(&bob, cat.id).await;
    assert_eq!(got.status(), StatusCode::OK);
    assert_eq!(got.bytes().await.unwrap().as_ref(), PNG);

    // Carol isn't in workspace A, so the channel and its threads aren't hers to read.
    let refused = c.download(&carol, cat.id).await;
    assert_eq!(refused.status(), StatusCode::NOT_FOUND);
}
