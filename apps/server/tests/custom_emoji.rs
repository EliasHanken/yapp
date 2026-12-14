//! Workspace custom emoji (M1.5 slice 3): owners and admins add and remove them; members
//! list them, fetch their images, hear of changes live and react with them; nobody else
//! sees them, and they work only in their own workspace.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::collections::BTreeMap;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::{Ctx, error_code};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use yapp_domain::{
    ChannelId, CustomEmojiId, MAX_CUSTOM_EMOJI_PER_WORKSPACE, MessageId, WorkspaceId,
};
use yapp_protocol::gateway::{ClientFrame, Hello, ServerFrame};
use yapp_protocol::http::{
    AuditAction, AuditLogResponse, CustomEmojiDto, CustomEmojiListResponse, MessageDto,
};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// A valid 1×1 PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

impl Ctx {
    async fn add_emoji(
        &self,
        token: &str,
        ws: WorkspaceId,
        name: &str,
        image: &[u8],
    ) -> reqwest::Response {
        self.http
            .put(self.url(&format!("/v1/workspaces/{ws}/emoji/{name}")))
            .bearer_auth(token)
            .body(image.to_vec())
            .send()
            .await
            .unwrap()
    }

    async fn remove_emoji(
        &self,
        token: &str,
        ws: WorkspaceId,
        id: CustomEmojiId,
    ) -> reqwest::Response {
        self.http
            .delete(self.url(&format!("/v1/workspaces/{ws}/emoji/{id}")))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }

    async fn emoji_of(&self, token: &str, ws: WorkspaceId) -> reqwest::Response {
        self.get(token, &format!("/v1/workspaces/{ws}/emoji")).await
    }

    async fn emoji_image(&self, token: &str, id: CustomEmojiId) -> reqwest::Response {
        self.get(token, &format!("/v1/custom-emoji/{id}")).await
    }

    async fn say(&self, token: &str, channel: ChannelId, text: &str) -> MessageDto {
        let body = json!({"client_message_id": uuid::Uuid::now_v7(), "body": text});
        let resp = self.post(token, channel, body).await;
        assert!(resp.status().is_success(), "{}", resp.status());
        resp.json().await.unwrap()
    }

    async fn react(
        &self,
        token: &str,
        channel: ChannelId,
        message: MessageId,
        emoji: &str,
    ) -> reqwest::Response {
        let path = format!("/v1/channels/{channel}/messages/{message}/reactions/{emoji}");
        self.http
            .put(self.url(&path))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }
}

async fn added(resp: reqwest::Response) -> CustomEmojiDto {
    let status = resp.status();
    if status != StatusCode::OK {
        panic!("{status}: {}", resp.text().await.unwrap());
    }
    resp.json().await.unwrap()
}

async fn names(resp: reqwest::Response) -> Vec<String> {
    assert_eq!(resp.status(), StatusCode::OK);
    let list: CustomEmojiListResponse = resp.json().await.unwrap();
    list.emoji.into_iter().map(|e| e.name.to_string()).collect()
}

async fn connect(c: &Ctx, token: &str) -> Ws {
    let url = format!("ws://{}/v1/gateway", c.srv.addr);
    let mut ws = tokio_tungstenite::connect_async(url).await.unwrap().0;
    let hello = ClientFrame::Hello(Hello {
        protocol: 1,
        token: token.into(),
        features: vec!["resume.v1".into()],
        resume: BTreeMap::new(),
        revisions: BTreeMap::new(),
    });
    ws.send(Message::text(serde_json::to_string(&hello).unwrap()))
        .await
        .unwrap();
    // Connected once `ready` comes: from then on, frames for us are sent.
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .expect("ready in time");
        if let Some(Ok(Message::Text(t))) = frame
            && let Ok(Some(ServerFrame::Ready(_))) = ServerFrame::decode(&t)
        {
            return ws;
        }
    }
}

/// Wait for `emoji.changed`, skipping anything else.
async fn emoji_changed(ws: &mut Ws) -> WorkspaceId {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        let frame = tokio::time::timeout_at(deadline, ws.next())
            .await
            .expect("emoji.changed in time");
        if let Some(Ok(Message::Text(t))) = frame
            && let Ok(Some(ServerFrame::EmojiChanged { workspace_id })) = ServerFrame::decode(&t)
        {
            return workspace_id;
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn owners_add_emoji_members_see_them_and_others_dont(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let ws = c.s.ws_a;
    let mut bobs = connect(&c, &bob).await;

    let parrot = added(c.add_emoji(&alice, ws, "party_parrot", PNG).await).await;
    assert_eq!(parrot.created_by, Some(c.s.alice));
    assert_eq!(emoji_changed(&mut bobs).await, ws, "told live");
    assert_eq!(
        names(c.emoji_of(&bob, ws).await).await,
        vec!["party_parrot"]
    );
    let image = c.emoji_image(&bob, parrot.id).await;
    assert_eq!(image.status(), StatusCode::OK);
    assert_eq!(image.headers()["content-type"], "image/png");
    assert_eq!(image.bytes().await.unwrap().as_ref(), PNG);

    assert_eq!(c.emoji_of(&carol, ws).await.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        c.emoji_image(&carol, parrot.id).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.add_emoji(&bob, ws, "mine", PNG).await.status(),
        StatusCode::FORBIDDEN,
        "members don't add emoji"
    );
    assert_eq!(
        c.add_emoji(&carol, ws, "mine", PNG).await.status(),
        StatusCode::NOT_FOUND
    );

    let log: AuditLogResponse = c
        .get(&alice, &format!("/v1/workspaces/{ws}/audit"))
        .await
        .json()
        .await
        .unwrap();
    let entry = &log.entries[0];
    assert_eq!(
        (entry.action, entry.detail.as_str()),
        (AuditAction::EmojiAdded, ":party_parrot:")
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn names_must_be_free_and_images_small(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let ws = c.s.ws_a;
    added(c.add_emoji(&alice, ws, "blob_wave", PNG).await).await;

    let taken = c.add_emoji(&alice, ws, "blob_wave", PNG).await;
    assert_eq!(taken.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(taken).await, "name_taken");
    for bad in ["smile", "Parrot", "x"] {
        assert_eq!(
            c.add_emoji(&alice, ws, bad, PNG).await.status(),
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
    assert_eq!(
        c.add_emoji(&alice, ws, "text", b"not an image")
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    let huge = vec![0u8; 300 * 1024];
    assert_eq!(
        c.add_emoji(&alice, ws, "huge", &huge).await.status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    // The same name is free in another workspace.
    let carol = c.login("carol").await;
    added(c.add_emoji(&carol, c.s.ws_b, "blob_wave", PNG).await).await;
    assert_eq!(names(c.emoji_of(&alice, ws).await).await, vec!["blob_wave"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_workspace_has_at_most_so_many(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let ws = c.s.ws_a;
    sqlx::query(
        "INSERT INTO custom_emoji (id, workspace_id, name, content_type, size)
         SELECT gen_random_uuid(), $1, 'e' || n, 'image/png', 1 FROM generate_series(1, $2) n",
    )
    .bind(ws.as_uuid())
    .bind(MAX_CUSTOM_EMOJI_PER_WORKSPACE as i32)
    .execute(&c.pool)
    .await
    .unwrap();
    assert_eq!(
        c.add_emoji(&alice, ws, "one_more", PNG).await.status(),
        StatusCode::BAD_REQUEST
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn custom_emoji_react_only_in_their_own_workspace(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    added(c.add_emoji(&alice, c.s.ws_a, "blob_wave", PNG).await).await;

    let m = c.say(&alice, c.s.a_general, "it works").await;
    assert_eq!(
        c.react(&alice, c.s.a_general, m.id, ":blob_wave:")
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        c.react(&alice, c.s.a_general, m.id, ":nope:")
            .await
            .status(),
        StatusCode::BAD_REQUEST,
        "unknown here"
    );
    let theirs = c.say(&carol, c.s.b_general, "hi").await;
    assert_eq!(
        c.react(&carol, c.s.b_general, theirs.id, ":blob_wave:")
            .await
            .status(),
        StatusCode::BAD_REQUEST,
        "another workspace's emoji"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn removing_one_tells_members_and_its_image_goes(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ws = c.s.ws_a;
    let parrot = added(c.add_emoji(&alice, ws, "blob_wave", PNG).await).await;
    let m = c.say(&alice, c.s.a_general, "before").await;
    c.react(&alice, c.s.a_general, m.id, ":blob_wave:").await;
    let mut bobs = connect(&c, &bob).await;

    assert_eq!(
        c.remove_emoji(&bob, ws, parrot.id).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        c.remove_emoji(&alice, ws, parrot.id).await.status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(emoji_changed(&mut bobs).await, ws);
    assert!(names(c.emoji_of(&bob, ws).await).await.is_empty());
    assert_eq!(
        c.emoji_image(&bob, parrot.id).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.react(&bob, c.s.a_general, m.id, ":blob_wave:")
            .await
            .status(),
        StatusCode::BAD_REQUEST,
        "no new reactions with it"
    );
    assert_eq!(
        c.remove_emoji(&alice, ws, parrot.id).await.status(),
        StatusCode::NOT_FOUND
    );
}
