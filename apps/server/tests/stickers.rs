//! Stickers (M1.5 slice 5): a workspace's, kept by its owner and admins and usable by its
//! members in its channels; your own, seen and used only by you, anywhere you can post.
//! Sending one makes it an attachment of yours, sent like any file.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use yapp_domain::{ChannelId, StickerId, WorkspaceId};
use yapp_picture_notes::Kind;
use yapp_picture_notes::samples::{cut_off, plain};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{
    AttachmentDto, AuditAction, AuditLogResponse, ErrorBody, HistoryResponse, MessageDto,
    RateLimitKind, StickerDto, StickerListResponse,
};
use yapp_server::app::Config;
use yapp_server::storage::ObjectStore;
use yapp_server::testing::add_member;

/// A valid 1×1 PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

/// Where a sticker lives.
#[derive(Clone, Copy)]
enum Home {
    Workspace(WorkspaceId),
    Mine,
}

impl Home {
    fn path(self) -> String {
        match self {
            Home::Workspace(ws) => format!("/v1/workspaces/{ws}/stickers"),
            Home::Mine => "/v1/account/stickers".into(),
        }
    }
}

impl Ctx {
    async fn add_sticker(
        &self,
        token: &str,
        home: Home,
        name: &str,
        image: &[u8],
    ) -> reqwest::Response {
        self.http
            .post(self.url(&home.path()))
            .query(&[("name", name)])
            .bearer_auth(token)
            .body(image.to_vec())
            .send()
            .await
            .unwrap()
    }

    async fn stickers(&self, token: &str, home: Home) -> reqwest::Response {
        self.get(token, &home.path()).await
    }

    async fn remove_sticker(&self, token: &str, home: Home, id: StickerId) -> reqwest::Response {
        self.http
            .delete(self.url(&format!("{}/{id}", home.path())))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }

    async fn sticker_image(&self, token: &str, id: StickerId) -> reqwest::Response {
        self.get(token, &format!("/v1/stickers/{id}")).await
    }

    async fn use_sticker(
        &self,
        token: &str,
        channel: ChannelId,
        id: StickerId,
    ) -> reqwest::Response {
        self.http
            .post(self.url(&format!("/v1/channels/{channel}/stickers/{id}")))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }
}

async fn added(resp: reqwest::Response) -> StickerDto {
    let status = resp.status();
    if status != StatusCode::OK {
        panic!("{status}: {}", resp.text().await.unwrap());
    }
    resp.json().await.unwrap()
}

async fn names(resp: reqwest::Response) -> Vec<String> {
    assert_eq!(resp.status(), StatusCode::OK);
    let list: StickerListResponse = resp.json().await.unwrap();
    list.stickers
        .into_iter()
        .map(|s| s.name.to_string())
        .collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn workspace_stickers_are_kept_by_admins_and_seen_by_members(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let ws = Home::Workspace(c.s.ws_a);
    let thumbs = added(c.add_sticker(&alice, ws, "Thumbs up", PNG).await).await;
    assert_eq!(thumbs.workspace_id, Some(c.s.ws_a));
    assert_eq!((thumbs.image.width, thumbs.image.height), (1, 1));

    assert_eq!(names(c.stickers(&bob, ws).await).await, vec!["Thumbs up"]);
    assert_eq!(
        c.sticker_image(&bob, thumbs.id).await.status(),
        StatusCode::OK
    );
    assert_eq!(c.stickers(&carol, ws).await.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        c.sticker_image(&carol, thumbs.id).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.add_sticker(&bob, ws, "Mine", PNG).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        c.remove_sticker(&bob, ws, thumbs.id).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        c.add_sticker(&alice, ws, "   ", PNG).await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        c.add_sticker(&alice, ws, "Text", b"not an image")
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    let huge = vec![0u8; 600 * 1024];
    assert_eq!(
        c.add_sticker(&alice, ws, "Huge", &huge).await.status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );

    assert_eq!(
        c.remove_sticker(&alice, ws, thumbs.id).await.status(),
        StatusCode::NO_CONTENT
    );
    assert!(names(c.stickers(&bob, ws).await).await.is_empty());
    let log: AuditLogResponse = c
        .get(&alice, &format!("/v1/workspaces/{}/audit", c.s.ws_a))
        .await
        .json()
        .await
        .unwrap();
    let actions: Vec<_> = log.entries.iter().map(|e| e.action).collect();
    assert_eq!(
        actions[..2],
        [AuditAction::StickerRemoved, AuditAction::StickerAdded]
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn your_own_stickers_are_only_yours(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mine = added(c.add_sticker(&alice, Home::Mine, "Wave", PNG).await).await;
    assert_eq!(mine.workspace_id, None);
    assert_eq!(
        names(c.stickers(&alice, Home::Mine).await).await,
        vec!["Wave"]
    );
    assert!(names(c.stickers(&bob, Home::Mine).await).await.is_empty());
    assert_eq!(
        c.remove_sticker(&bob, Home::Mine, mine.id).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.sticker_image(&bob, mine.id).await.status(),
        StatusCode::NOT_FOUND,
        "the sticker itself stays yours; what you send is an attachment"
    );
    assert_eq!(
        c.use_sticker(&bob, c.s.a_general, mine.id).await.status(),
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_sent_sticker_is_an_attachment_readers_see(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let mine = added(c.add_sticker(&alice, Home::Mine, "Wave", PNG).await).await;
    let team = added(
        c.add_sticker(&alice, Home::Workspace(c.s.ws_a), "Team", PNG)
            .await,
    )
    .await;

    let resp = c.use_sticker(&alice, c.s.a_general, mine.id).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let file: AttachmentDto = resp.json().await.unwrap();
    assert!(file.sticker);
    assert_eq!(file.content_type, "image/png");
    let body = json!({
        "client_message_id": uuid::Uuid::now_v7(),
        "body": "",
        "attachment_ids": [file.id],
    });
    assert!(
        c.post(&alice, c.s.a_general, body)
            .await
            .status()
            .is_success()
    );
    let page: HistoryResponse = c
        .get(&bob, &format!("/v1/channels/{}/messages", c.s.a_general))
        .await
        .json()
        .await
        .unwrap();
    let sent = &page.messages.last().unwrap().attachments[0];
    assert!(sent.sticker, "readers see it as a sticker");
    let bytes = c
        .get(&bob, &format!("/v1/attachments/{}", sent.id))
        .await
        .bytes()
        .await
        .unwrap();
    assert_eq!(bytes.as_ref(), PNG);

    // A workspace's stickers only in its own channels, and only for its members.
    assert_eq!(
        c.use_sticker(&carol, c.s.b_general, team.id).await.status(),
        StatusCode::NOT_FOUND
    );
    let carols = added(
        c.add_sticker(&carol, Home::Workspace(c.s.ws_b), "B", PNG)
            .await,
    )
    .await;
    assert_eq!(
        c.use_sticker(&alice, c.s.a_general, carols.id)
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    add_member(&c.pool, c.s.ws_a, c.s.carol, "member").await;
    assert_eq!(
        c.use_sticker(&carol, c.s.a_general, carols.id)
            .await
            .status(),
        StatusCode::NOT_FOUND,
        "a member of both can't take one workspace's sticker into the other"
    );
    // Not where you can't post, even your own.
    let bobs = added(c.add_sticker(&bob, Home::Mine, "Bob", PNG).await).await;
    assert_eq!(
        c.use_sticker(&bob, c.s.a_private, bobs.id).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.use_sticker(&bob, c.s.a_general, team.id).await.status(),
        StatusCode::OK
    );
}

/// Wait for `stickers.changed`, skipping anything else.
async fn stickers_changed(ws: &mut support::Ws) -> Option<WorkspaceId> {
    support::next_matching(ws, "stickers.changed", |f| match f {
        ServerFrame::StickersChanged { workspace_id } => Some(workspace_id),
        _ => None,
    })
    .await
}

#[sqlx::test(migrations = "./migrations")]
async fn changes_are_told_live_to_whoever_sees_the_stickers(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ws = c.s.ws_a;
    let mut bobs = c.gateway(&bob).await;
    let mut alices = c.gateway(&alice).await;

    let wave = added(
        c.add_sticker(&alice, Home::Workspace(ws), "wave", PNG)
            .await,
    )
    .await;
    assert_eq!(stickers_changed(&mut bobs).await, Some(ws), "a member");
    assert_eq!(stickers_changed(&mut alices).await, Some(ws));
    let removed = c.remove_sticker(&alice, Home::Workspace(ws), wave.id).await;
    assert_eq!(removed.status(), StatusCode::NO_CONTENT);
    assert_eq!(stickers_changed(&mut bobs).await, Some(ws), "removed too");
    assert_eq!(stickers_changed(&mut alices).await, Some(ws));

    // Your own stickers concern only your devices.
    let mine = added(c.add_sticker(&alice, Home::Mine, "me", PNG).await).await;
    assert_eq!(stickers_changed(&mut alices).await, None, "yours");
    let removed = c.remove_sticker(&alice, Home::Mine, mine.id).await;
    assert_eq!(removed.status(), StatusCode::NO_CONTENT);
    assert_eq!(stickers_changed(&mut alices).await, None);
    let quiet = tokio::time::timeout(
        std::time::Duration::from_millis(300),
        stickers_changed(&mut bobs),
    )
    .await;
    assert!(quiet.is_err(), "nothing of alice's own reaches bob");
}

/// One stored by an earlier version, which looked at pictures by other rules, isn't sent on.
#[sqlx::test(migrations = "./migrations")]
async fn a_damaged_sticker_stays_where_it_is(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        objects_dir: dir.path().to_owned(),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    let replace = |id: String, bytes: Vec<u8>| {
        std::fs::write(ObjectStore::local(dir.path()).path(&id), bytes).unwrap();
    };
    let is_damaged = async |r: reqwest::Response, needed: &str| {
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        let said = r.text().await.unwrap();
        let expected = format!("{needed} must be a whole image: this one is damaged");
        assert!(said.contains(&expected), "{said}");
    };
    let sticker = added(c.add_sticker(&alice, Home::Mine, "Cat", PNG).await).await;
    replace(sticker.id.to_string(), cut_off(Kind::Gif));
    let refused = c.use_sticker(&alice, ch, sticker.id).await;
    is_damaged(refused, "a sticker").await;

    // Nor is one that was sent, with a message that's forwarded.
    let sticker = added(c.add_sticker(&alice, Home::Mine, "Dog", PNG).await).await;
    let sent = c.use_sticker(&alice, ch, sticker.id).await;
    let file: AttachmentDto = sent.json().await.unwrap();
    let body = json!({
        "client_message_id": uuid::Uuid::now_v7(),
        "body": "",
        "attachment_ids": [file.id],
    });
    let message: MessageDto = c.post(&alice, ch, body).await.json().await.unwrap();
    let forward = async |message| {
        let body = json!({
            "client_message_id": uuid::Uuid::now_v7(),
            "channel_id": ch,
            "message_id": message,
        });
        let path = format!("/v1/channels/{ch}/forwards");
        c.post_json(&alice, &path, &body).await
    };
    // The server knows what it copied, and doesn't look at the copy again.
    replace(file.id.to_string(), cut_off(Kind::Gif));
    let copy = forward(message.id).await;
    assert!(copy.status().is_success(), "{}", copy.status());

    // Under another name it's one that was there before the server started.
    let before = uuid::Uuid::now_v7();
    let renamed = sqlx::query("UPDATE attachments SET id = $1 WHERE id = $2")
        .bind(before)
        .bind(file.id.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    assert_eq!(renamed.rows_affected(), 1);
    replace(before.to_string(), cut_off(Kind::WebP));
    let needed = "a sticker in that message";
    is_damaged(forward(message.id).await, needed).await;
    replace(before.to_string(), PNG.to_vec());
    is_damaged(forward(message.id).await, needed).await;
}

/// A sticker that takes much to look at waits for its sender's turn, and says so if that
/// doesn't come.
#[sqlx::test(migrations = "./migrations")]
async fn a_busy_server_says_so_and_the_sticker_goes_later(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    let gif = plain(Kind::Gif);
    let sticker = added(c.add_sticker(&alice, Home::Mine, "Cat", gif).await).await;
    let turn = yapp_server::testing::hold_picture_turn(c.s.alice).await;
    let busy = c.use_sticker(&alice, ch, sticker.id).await;
    assert_eq!(busy.status(), StatusCode::TOO_MANY_REQUESTS);
    let said: ErrorBody = busy.json().await.unwrap();
    assert_eq!(said.error.limit, Some(RateLimitKind::ServerBusy));
    drop(turn);
    let sent = c.use_sticker(&alice, ch, sticker.id).await;
    assert!(sent.status().is_success(), "{}", sent.status());
}
