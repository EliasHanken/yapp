//! Forums from an app that doesn't show them yet (forum slice 1, #228): it doesn't claim
//! `forum.v1`, so it leaves a forum channel out and skips its messages, live and in
//! search, while the rest goes on as before.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Env, PW, eventually, http};
use yapp_client_core::{ClientHandle, ConnectionState, SearchScope};
use yapp_domain::{ChannelId, ClientMessageId};

const T: Duration = Duration::from_secs(5);

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

async fn post(http: &reqwest::Client, env: &Env, token: &str, path: &str, body: Value) -> Value {
    let r = http
        .post(format!("http://{}{path}", env.addr))
        .bearer_auth(token)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{path}: {}", r.status());
    r.json().await.unwrap()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_app_without_forums_hides_the_channel_and_its_messages(pool: PgPool) {
    let env = Env::new(pool).await;
    let bob = env.client("bob").await;
    online(&bob).await;
    // alice, on a newer app, makes a forum and starts a post in it.
    let http = http();
    let login = json!({ "username": "alice", "password": PW });
    let alice = post(&http, &env, "", "/v1/sessions", login).await["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let ws = env.s.ws_a;
    let made = json!({ "name": "help", "kind": "public", "medium": "forum" });
    let made = post(
        &http,
        &env,
        &alice,
        &format!("/v1/workspaces/{ws}/channels"),
        made,
    )
    .await;
    let forum: ChannelId = serde_json::from_value(made["channel"]["id"].clone()).unwrap();
    let new_post = json!({
        "client_message_id": ClientMessageId::new(),
        "title": "Zebra crossing",
        "body": "zebra stripes",
    });
    post(
        &http,
        &env,
        &alice,
        &format!("/v1/channels/{forum}/posts"),
        new_post,
    )
    .await;
    // Then a message in #general: once bob has it, he had every frame before it.
    let general = env.s.a_general;
    let hello = json!({ "client_message_id": ClientMessageId::new(), "body": "after" });
    post(
        &http,
        &env,
        &alice,
        &format!("/v1/channels/{general}/messages"),
        hello,
    )
    .await;
    let arrived = || bob.open_channel(general).map(|v| v.len()).unwrap_or(0) == 1;
    assert!(eventually(T, || async { arrived() }).await, "the barrier");

    let listed = bob
        .workspaces()
        .unwrap()
        .iter()
        .flat_map(|w| w.channels.iter().map(|c| c.id).collect::<Vec<_>>())
        .collect::<Vec<_>>();
    assert!(listed.contains(&general));
    assert!(!listed.contains(&forum), "no forum in the sidebar");
    assert!(bob.search("zebra", 10).unwrap().is_empty(), "nothing kept");
    let found = bob
        .search_messages("zebra", SearchScope::default(), None)
        .await
        .unwrap();
    assert!(
        found.messages.is_empty(),
        "and none from the server's search"
    );
}
