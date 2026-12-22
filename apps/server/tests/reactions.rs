//! Reactions (M1.5 slice 1): counts the same for everyone, `me` only in answers to you;
//! live as `reaction.changed`; caught up through the revision cursor on reconnecting.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::collections::BTreeMap;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use yapp_domain::{ChannelId, MessageId, ReactionEmoji, Seq};
use yapp_protocol::gateway::{ClientFrame, Hello, ReactionChange, ServerFrame};
use yapp_protocol::http::{HistoryResponse, MessageDto, ReactionDto, ReactionsResponse};
use yapp_server::app::Config;

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

const WAIT: Duration = Duration::from_secs(2);
const QUIET: Duration = Duration::from_millis(300);

fn emoji(s: &str) -> ReactionEmoji {
    ReactionEmoji::parse(s).unwrap()
}

fn r(e: &str, count: u32, me: bool) -> ReactionDto {
    ReactionDto {
        emoji: emoji(e),
        count,
        me,
    }
}

async fn connect(
    c: &Ctx,
    token: &str,
    resume: BTreeMap<ChannelId, Seq>,
    revisions: BTreeMap<ChannelId, u64>,
) -> Ws {
    let url = format!("ws://{}/v1/gateway", c.srv.addr);
    let mut ws = tokio_tungstenite::connect_async(url).await.unwrap().0;
    let hello = ClientFrame::Hello(Hello {
        protocol: 1,
        token: token.into(),
        features: vec!["resume.v1".into()],
        resume,
        revisions,
    });
    ws.send(Message::text(serde_json::to_string(&hello).unwrap()))
        .await
        .unwrap();
    assert!(matches!(
        next(&mut ws, WAIT).await,
        Some(ServerFrame::Ready(_))
    ));
    ws
}

async fn next(ws: &mut Ws, wait: Duration) -> Option<ServerFrame> {
    loop {
        match tokio::time::timeout(wait, ws.next()).await {
            Ok(Some(Ok(Message::Text(t)))) => return ServerFrame::decode(&t).unwrap(),
            Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => continue,
            _ => return None,
        }
    }
}

async fn next_change(ws: &mut Ws) -> ReactionChange {
    loop {
        match next(ws, WAIT).await {
            Some(ServerFrame::ReactionChanged(change)) => return change,
            Some(ServerFrame::MessageCreated { .. } | ServerFrame::ChannelRevised { .. }) => {}
            other => panic!("expected reaction.changed, got {other:?}"),
        }
    }
}

impl Ctx {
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
        on: bool,
    ) -> reqwest::Response {
        let path = format!(
            "/v1/channels/{channel}/messages/{message}/reactions/{}",
            urlencode(emoji)
        );
        let req = if on {
            self.http.put(self.url(&path))
        } else {
            self.http.delete(self.url(&path))
        };
        req.bearer_auth(token).send().await.unwrap()
    }

    async fn reactions_seen_by(&self, token: &str, channel: ChannelId) -> Vec<ReactionDto> {
        let page: HistoryResponse = self
            .get(token, &format!("/v1/channels/{channel}/messages"))
            .await
            .json()
            .await
            .unwrap();
        page.messages
            .last()
            .unwrap()
            .reactions
            .clone()
            .unwrap_or_default()
    }
}

fn urlencode(s: &str) -> String {
    s.bytes().map(|b| format!("%{b:02X}")).collect()
}

async fn mine(resp: reqwest::Response) -> Vec<ReactionDto> {
    assert_eq!(resp.status(), StatusCode::OK);
    resp.json::<ReactionsResponse>().await.unwrap().reactions
}

#[sqlx::test(migrations = "./migrations")]
async fn reactions_are_counted_live_and_yours_are_marked_only_for_you(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let m = c.say(&alice, ch, "board games tonight?").await;
    let page: HistoryResponse = c
        .get(&bob, &format!("/v1/channels/{ch}/messages"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        page.messages.last().unwrap().reactions,
        Some(Vec::new()),
        "history says none outright"
    );
    let mut watcher = connect(&c, &bob, BTreeMap::new(), BTreeMap::new()).await;

    let after = mine(c.react(&alice, ch, m.id, "👍", true).await).await;
    assert_eq!(after, vec![r("👍", 1, true)]);
    let change = next_change(&mut watcher).await;
    assert_eq!(
        change.reactions,
        vec![r("👍", 1, false)],
        "a shared frame has no me"
    );
    assert_eq!((change.user_id, change.added), (c.s.alice, true));
    assert_eq!(change.emoji, emoji("👍"));
    assert!(change.rev > m.rev);

    let after = mine(c.react(&bob, ch, m.id, "👍", true).await).await;
    assert_eq!(after, vec![r("👍", 2, true)]);
    mine(c.react(&bob, ch, m.id, "🎲", true).await).await;
    assert_eq!(
        c.reactions_seen_by(&alice, ch).await,
        vec![r("👍", 2, true), r("🎲", 1, false)],
        "first added first"
    );

    next_change(&mut watcher).await;
    next_change(&mut watcher).await;
    let after = mine(c.react(&alice, ch, m.id, "👍", false).await).await;
    assert_eq!(after, vec![r("👍", 1, false), r("🎲", 1, false)]);
    let change = next_change(&mut watcher).await;
    assert!(!change.added);
    // Again changes nothing and tells no one.
    mine(c.react(&alice, ch, m.id, "👍", false).await).await;
    mine(c.react(&bob, ch, m.id, "🎲", true).await).await;
    let frame = next(&mut watcher, QUIET).await;
    assert!(frame.is_none(), "no-op changes are silent: {frame:?}");
}

#[sqlx::test(migrations = "./migrations")]
async fn who_may_react_and_with_what(pool: PgPool) {
    // Room under the per-user limit for 21 reactions in a row.
    let config = Config {
        sends_per_user: (100, Duration::from_secs(10)),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    let ch = c.s.a_general;
    let m = c.say(&alice, ch, "hi").await;
    assert_eq!(
        c.react(&carol, ch, m.id, "👍", true).await.status(),
        StatusCode::NOT_FOUND,
        "carol can't read it"
    );
    assert_eq!(
        c.react(&alice, ch, m.id, "hello", true).await.status(),
        StatusCode::BAD_REQUEST
    );
    let all = [
        "😀", "😃", "😄", "😁", "😆", "😅", "😂", "🤣", "😊", "😇", "🙂", "🙃", "😉", "😌", "😍",
        "🥰", "😘", "😗", "😙", "😚",
    ];
    for e in all {
        mine(c.react(&alice, ch, m.id, e, true).await).await;
    }
    assert_eq!(
        c.react(&alice, ch, m.id, "😋", true).await.status(),
        StatusCode::BAD_REQUEST,
        "at most 20 different emoji"
    );
    mine(c.react(&alice, ch, m.id, "😀", true).await).await;
    let deleted = c
        .http
        .delete(c.url(&format!("/v1/channels/{ch}/messages/{}", m.id)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(deleted.status().is_success());
    assert_eq!(
        c.react(&alice, ch, m.id, "👍", true).await.status(),
        StatusCode::NOT_FOUND,
        "deleted messages take no reactions"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn reconnecting_catches_up_with_your_own_marks(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let m = c.say(&alice, ch, "who's in?").await;
    mine(c.react(&bob, ch, m.id, "🙋", true).await).await;
    let page: HistoryResponse = c
        .get(&bob, &format!("/v1/channels/{ch}/messages"))
        .await
        .json()
        .await
        .unwrap();
    let held = page.messages.last().unwrap();
    // bob was offline while alice reacted too.
    mine(c.react(&alice, ch, m.id, "🙋", true).await).await;

    let mut ws = connect(
        &c,
        &bob,
        BTreeMap::from([(ch, held.seq.unwrap())]),
        BTreeMap::from([(ch, held.rev)]),
    )
    .await;
    loop {
        match next(&mut ws, WAIT).await {
            Some(ServerFrame::MessageUpdated { message }) if message.id == m.id => {
                assert_eq!(message.reactions, Some(vec![r("🙋", 2, true)]));
                break;
            }
            Some(_) => {}
            None => panic!("no catch-up"),
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn an_edit_leaves_reactions_as_they_are(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let m = c.say(&alice, ch, "tonihgt").await;
    mine(c.react(&bob, ch, m.id, "👀", true).await).await;
    let mut watcher = connect(&c, &bob, BTreeMap::new(), BTreeMap::new()).await;
    let edited = c
        .http
        .patch(c.url(&format!("/v1/channels/{ch}/messages/{}", m.id)))
        .bearer_auth(&alice)
        .json(&json!({"body": "tonight"}))
        .send()
        .await
        .unwrap();
    assert_eq!(edited.status(), StatusCode::OK);
    let answer: MessageDto = edited.json().await.unwrap();
    assert_eq!(
        answer.reactions,
        Some(vec![r("👀", 1, false)]),
        "the editor's answer says"
    );
    loop {
        match next(&mut watcher, WAIT).await {
            Some(ServerFrame::MessageUpdated { message }) => {
                assert_eq!(message.reactions, None, "the shared frame doesn't");
                break;
            }
            Some(_) => {}
            None => panic!("no update"),
        }
    }
}
