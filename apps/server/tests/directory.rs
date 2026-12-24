//! A change that only adds to what someone can read (a new channel, a new conversation,
//! being added to a private channel, a role change) tells their connections that ask
//! for `directory.v1` to refetch their channel list, and subscribes those connections
//! to the new channel, instead of closing them. Losing access still closes them.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use futures_util::StreamExt;
use serde_json::json;
use sqlx::PgPool;
use support::{Ctx, Ws};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, ClientMessageId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{CreateChannelResponse, CreateWorkspaceResponse, OpenDirectResponse};

const FEATURES: [&str; 2] = ["resume.v1", "directory.v1"];
const WAIT: Duration = Duration::from_secs(2);

/// What `ws` gets next of interest within `wait`: `directory.changed`, a message in
/// some channel (its id), or the connection closing.
#[derive(Debug, PartialEq)]
enum Next {
    Directory,
    Message(ChannelId),
    Closed,
    Nothing,
}

async fn next(ws: &mut Ws, wait: Duration) -> Next {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let Ok(frame) = tokio::time::timeout_at(deadline, ws.next()).await else {
            return Next::Nothing;
        };
        match frame {
            None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return Next::Closed,
            Some(Ok(Message::Text(t))) => match ServerFrame::decode(&t) {
                Ok(Some(ServerFrame::DirectoryChanged)) => return Next::Directory,
                Ok(Some(ServerFrame::MessageCreated { message })) => {
                    return Next::Message(message.channel_id);
                }
                _ => {}
            },
            Some(Ok(_)) => {}
        }
    }
}

impl Ctx {
    async fn create_channel(&self, token: &str, name: &str, kind: &str) -> ChannelId {
        let path = format!("/v1/workspaces/{}/channels", self.s.ws_a);
        let r = self
            .post_json(token, &path, &json!({ "name": name, "kind": kind }))
            .await;
        r.json::<CreateChannelResponse>().await.unwrap().channel.id
    }

    async fn say(&self, token: &str, ch: ChannelId) {
        let body = json!({ "client_message_id": ClientMessageId::new(), "body": "hi" });
        assert!(self.post(token, ch, body).await.status().is_success());
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_new_channel_reaches_open_connections_without_closing_them(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut bobs = c.gateway_with(&bob, &FEATURES).await;
    let mut old = c.gateway(&bob).await;

    let ch = c.create_channel(&alice, "news", "public").await;
    assert_eq!(next(&mut bobs, WAIT).await, Next::Directory);
    assert_eq!(
        next(&mut old, WAIT).await,
        Next::Closed,
        "without directory.v1"
    );
    c.say(&alice, ch).await;
    assert_eq!(
        next(&mut bobs, WAIT).await,
        Next::Message(ch),
        "subscribed to it"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_new_conversation_and_being_added_too(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut bobs = c.gateway_with(&bob, &FEATURES).await;
    let mut alices = c.gateway_with(&alice, &FEATURES).await;

    let r = c
        .post_json(&alice, "/v1/dms", &json!({ "user_ids": [c.s.bob] }))
        .await;
    let dm = r.json::<OpenDirectResponse>().await.unwrap().direct.id;
    assert_eq!(next(&mut bobs, WAIT).await, Next::Directory);
    assert_eq!(next(&mut alices, WAIT).await, Next::Directory);
    c.say(&alice, dm).await;
    assert_eq!(next(&mut bobs, WAIT).await, Next::Message(dm));

    let secret = c.s.a_private;
    let added = c
        .http
        .put(c.url(&format!("/v1/channels/{secret}/members/{}", c.s.bob)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(added.status().is_success());
    assert_eq!(next(&mut bobs, WAIT).await, Next::Directory);
    c.say(&alice, secret).await;
    assert_eq!(next(&mut bobs, WAIT).await, Next::Message(secret));
}

#[sqlx::test(migrations = "./migrations")]
async fn losing_access_still_closes(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let secret = c.s.a_private;
    let url = c.url(&format!("/v1/channels/{secret}/members/{}", c.s.bob));
    c.http.put(&url).bearer_auth(&alice).send().await.unwrap();
    let mut bobs = c.gateway_with(&bob, &FEATURES).await;
    c.http
        .delete(&url)
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert_eq!(next(&mut bobs, WAIT).await, Next::Closed);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_workspace_you_make_needs_no_new_connection(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let mut alices = c.gateway_with(&alice, &FEATURES).await;
    let made = c
        .post_json(&alice, "/v1/workspaces", &json!({ "name": "Board Games" }))
        .await;
    let made: CreateWorkspaceResponse = made.json().await.unwrap();
    assert_eq!(next(&mut alices, WAIT).await, Next::Directory);
    let general = made.workspace.channels[0].id;
    c.say(&alice, general).await;
    assert_eq!(next(&mut alices, WAIT).await, Next::Message(general));
}
