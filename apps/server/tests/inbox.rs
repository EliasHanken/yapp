//! Activity (`inbox.v1`): the messages that need you. Mentions and replies come to it when
//! they're written, for people who can read them; it lists each only while they still can,
//! and it is theirs alone. Finishing one, by hand or by answering, holds on every device,
//! and in time old ones are tidied away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use futures_util::StreamExt;
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, PW, Ws, error_code, next_matching};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, ClientMessageId, MAX_MENTIONED, MessageId, UserId, WorkspaceId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{MessageDto, OpenDirectResponse};
use yapp_protocol::inbox::{
    InboxItemDto, InboxKind, InboxResponse, MAX_INBOX_DONE, MAX_INBOX_PAGE,
};
use yapp_server::app::Config;
use yapp_server::auth::hash_password;
use yapp_server::inbox::{DONE_DAYS, MAX_OPEN, OPEN_DAYS, PUT_BACK_DAYS, sweep};
use yapp_server::testing::{add_channel_member, add_member, insert_user};

const APP: &str = "threads.v1, forum.v1, inbox.v1";
const FEATURES: &[&str] = &["resume.v1", "threads.v1", "inbox.v1"];

/// Room to send more than a person would.
fn busy() -> Config {
    Config {
        sends_per_user: (10_000, Duration::from_secs(1)),
        changes: (10_000, Duration::from_secs(1)),
        scheduled_every: Duration::from_millis(50),
        ..Config::default()
    }
}

impl Ctx {
    async fn write(&self, token: &str, ch: ChannelId, body: Value) -> MessageDto {
        let mut body = body;
        body["client_message_id"] = json!(ClientMessageId::new());
        let r = self
            .http
            .post(self.url(&format!("/v1/channels/{ch}/messages")))
            .bearer_auth(token)
            .header("yapp-features", APP)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn says(&self, token: &str, ch: ChannelId, text: &str) -> MessageDto {
        self.write(token, ch, json!({ "body": text })).await
    }

    async fn quotes(&self, token: &str, of: &MessageDto, text: &str) -> MessageDto {
        let body = json!({ "body": text, "reply_to": of.id });
        self.write(token, of.channel_id, body).await
    }

    async fn in_thread(&self, token: &str, root: &MessageDto, text: &str) -> MessageDto {
        let body = json!({ "body": text, "thread_root": root.id });
        self.write(token, root.channel_id, body).await
    }

    async fn edits(&self, token: &str, of: &MessageDto, text: &str) {
        let r = self
            .http
            .patch(self.url(&format!(
                "/v1/channels/{}/messages/{}",
                of.channel_id, of.id
            )))
            .bearer_auth(token)
            .json(&json!({ "body": text }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
    }

    async fn deletes(&self, token: &str, of: &MessageDto) {
        let r = self
            .http
            .delete(self.url(&format!(
                "/v1/channels/{}/messages/{}",
                of.channel_id, of.id
            )))
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success());
    }

    async fn inbox_as(&self, token: &str, features: &str, query: &str) -> reqwest::Response {
        self.http
            .get(self.url(&format!("/v1/inbox{query}")))
            .bearer_auth(token)
            .header("yapp-features", features)
            .send()
            .await
            .unwrap()
    }

    async fn page(&self, token: &str, query: &str) -> InboxResponse {
        let r = self.inbox_as(token, APP, query).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    /// The first page of what needs them.
    async fn needs(&self, token: &str) -> Vec<InboxItemDto> {
        self.page(token, "").await.items
    }

    /// What needs them, as message ids and why.
    async fn listed(&self, token: &str) -> Vec<(MessageId, InboxKind)> {
        let items = self.needs(token).await;
        items.iter().map(|i| (i.message.id, i.kind)).collect()
    }

    async fn set_done(&self, token: &str, body: Value) -> reqwest::Response {
        self.http
            .put(self.url("/v1/inbox/done"))
            .bearer_auth(token)
            .header("yapp-features", APP)
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    async fn finish(&self, token: &str, ids: &[MessageId]) {
        let body = json!({ "message_ids": ids, "done": true });
        let r = self.set_done(token, body).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    async fn put_back(&self, token: &str, ids: &[MessageId]) {
        let body = json!({ "message_ids": ids, "done": false });
        let r = self.set_done(token, body).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    /// The first page of what they finished.
    async fn finished(&self, token: &str) -> Vec<MessageId> {
        let items = self.page(token, "?done=true").await.items;
        assert!(items.iter().all(|i| i.done_at.is_some()));
        items.iter().map(|i| i.message.id).collect()
    }

    /// Make every item `days` older: when it came, and when it was finished.
    async fn days_pass(&self, days: i32) {
        sqlx::query(
            "UPDATE inbox_items SET since = since - make_interval(days => $1), \
             done_at = done_at - make_interval(days => $1)",
        )
        .bind(days)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// Someone new in `ws`, signed in.
    async fn joins(&self, name: &str, ws: WorkspaceId) -> (UserId, String) {
        let id = insert_user(&self.pool, name, &hash_password(PW).unwrap()).await;
        add_member(&self.pool, ws, id, "member").await;
        (id, self.login(name).await)
    }

    async fn talks(&self, token: &str, with: &[UserId]) -> ChannelId {
        let r = self
            .post_json(token, "/v1/dms", &json!({ "user_ids": with }))
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<OpenDirectResponse>().await.unwrap().direct.id
    }

    async fn blocks(&self, token: &str, who: UserId, on: bool) {
        let url = self.url(&format!("/v1/account/blocks/{who}"));
        let request = match on {
            true => self.http.put(url),
            false => self.http.delete(url),
        };
        let r = request.bearer_auth(token).send().await.unwrap();
        assert!(r.status().is_success());
    }

    /// Run `sql` with a channel's or workspace's id and a person's.
    async fn change(&self, sql: &'static str, place: uuid::Uuid, who: UserId) {
        sqlx::query(sql)
            .bind(place)
            .bind(who.as_uuid())
            .execute(&self.pool)
            .await
            .unwrap();
    }

    /// `count` messages of `by`'s that need `owner`, named `tag` and a number, the last
    /// one the newest and `minutes` old: more than a person writes in a test. In the
    /// thread under `root`, if given.
    async fn piles_up(
        &self,
        owner: UserId,
        by: UserId,
        (tag, count, minutes): (&str, i64, i32),
        root: Option<&MessageDto>,
    ) {
        sqlx::query(
            "WITH last AS (SELECT coalesce(max(seq), 0) AS seq FROM messages WHERE channel_id = $1), \
             said AS (INSERT INTO messages \
                 (id, channel_id, seq, author_id, client_message_id, body, thread_root, thread_seq) \
                 SELECT gen_random_uuid(), $1, CASE WHEN $7::uuid IS NULL THEN last.seq + n END, $2, \
                     gen_random_uuid(), $4 || n, $7, CASE WHEN $7 IS NOT NULL THEN n END \
                 FROM last, generate_series(1, $5) n RETURNING id, body, thread_root, thread_seq) \
             INSERT INTO inbox_items (user_id, message_id, kind, since, thread_root, thread_seq) \
             SELECT $3, id, 'mention', now() - make_interval(mins => $6, \
                 secs => $5 - substr(body, length($4) + 1)::int), thread_root, thread_seq FROM said",
        )
        .bind(self.s.a_general.as_uuid())
        .bind(by.as_uuid())
        .bind(owner.as_uuid())
        .bind(tag)
        .bind(count)
        .bind(minutes)
        .bind(root.map(|r| r.id.as_uuid()))
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// The names of `owner`'s open items, or their finished ones, that start with `tag`.
    async fn piled(&self, owner: UserId, tag: &str, done: bool) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT m.body FROM inbox_items i JOIN messages m ON m.id = i.message_id \
             WHERE i.user_id = $1 AND (i.done_at IS NOT NULL) = $3 AND starts_with(m.body, $2) \
             ORDER BY i.since DESC, m.body",
        )
        .bind(owner.as_uuid())
        .bind(tag)
        .bind(done)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn rows(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM inbox_items")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_mention_and_a_reply_come_to_the_person_they_are_for_alone(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let asked = c.says(&bob, ch, "who picks the cover?").await;
    let named = c.says(&alice, ch, "@bob, can you before six?").await;
    let answered = c.quotes(&alice, &asked, "Mira does").await;
    c.says(&alice, ch, "just talking").await;

    let needs = c.needs(&bob).await;
    assert_eq!(
        needs
            .iter()
            .map(|i| (i.message.id, i.kind))
            .collect::<Vec<_>>(),
        [
            (answered.id, InboxKind::Reply),
            (named.id, InboxKind::Mention)
        ],
        "newest first, and no ordinary talk"
    );
    assert_eq!(needs[1].message.body, "@bob, can you before six?");
    assert_eq!(needs[1].message.author.username, "alice");
    assert!(!needs[0].seen && needs[1].since == named.created_at);
    assert!(c.needs(&alice).await.is_empty(), "nothing needs its author");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_message_is_one_item_and_your_own_are_none(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let asked = c.says(&bob, c.s.a_general, "note to @bob").await;
    c.quotes(&bob, &asked, "and again, @bob").await;
    assert!(c.needs(&bob).await.is_empty(), "naming or quoting yourself");
    let both = c.quotes(&alice, &asked, "yes @bob @Bob").await;
    assert_eq!(c.listed(&bob).await, [(both.id, InboxKind::Reply)]);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_name_only_reaches_someone_who_can_read_the_channel(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    c.says(&alice, c.s.a_private, "don't tell @bob").await;
    c.says(&alice, c.s.a_general, "nor @carol, nor @nobody")
        .await;
    assert_eq!(c.rows().await, 0, "nothing is even written");
}

#[sqlx::test(migrations = "./migrations")]
async fn losing_access_hides_an_item_until_it_comes_back(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    add_channel_member(&c.pool, c.s.a_private, c.s.bob).await;
    let private = c.says(&alice, c.s.a_private, "@bob the salary list").await;
    let public = c.says(&alice, c.s.a_general, "@bob hello").await;
    let (private, public) = (
        (private.id, InboxKind::Mention),
        (public.id, InboxKind::Mention),
    );
    assert_eq!(c.listed(&bob).await, [public, private]);

    c.change(
        "DELETE FROM channel_members WHERE channel_id = $1 AND user_id = $2",
        c.s.a_private.as_uuid(),
        c.s.bob,
    )
    .await;
    assert_eq!(c.listed(&bob).await, [public], "out of the private channel");
    c.change(
        "DELETE FROM memberships WHERE workspace_id = $1 AND user_id = $2",
        c.s.ws_a.as_uuid(),
        c.s.bob,
    )
    .await;
    let nothing = InboxResponse {
        items: Vec::new(),
        next_cursor: None,
        done: Vec::new(),
    };
    assert_eq!(c.page(&bob, "").await, nothing, "out of the workspace");

    add_member(&c.pool, c.s.ws_a, c.s.bob, "member").await;
    add_channel_member(&c.pool, c.s.a_private, c.s.bob).await;
    assert_eq!(c.listed(&bob).await, [public, private], "back in");
}

#[sqlx::test(migrations = "./migrations")]
async fn blocking_someone_hides_their_items_and_being_blocked_shows_nothing(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let named = c.says(&alice, c.s.a_general, "@bob hi").await;
    let listed = [(named.id, InboxKind::Mention)];
    c.blocks(&bob, c.s.alice, true).await;
    assert!(c.needs(&bob).await.is_empty());
    let meanwhile = c.says(&alice, c.s.a_general, "@bob still there?").await;
    assert!(c.needs(&bob).await.is_empty());
    c.blocks(&bob, c.s.alice, false).await;
    assert_eq!(
        c.listed(&bob).await,
        [(meanwhile.id, InboxKind::Mention), listed[0]],
        "unblocking shows them again"
    );
    // The other way round nothing changes: a gap would tell bob he's blocked.
    c.blocks(&alice, c.s.bob, true).await;
    assert_eq!(c.listed(&bob).await.len(), 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_deleted_message_leaves_for_good(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let named = c.says(&alice, c.s.a_general, "@bob oops").await;
    c.deletes(&alice, &named).await;
    assert!(c.needs(&bob).await.is_empty());
    assert_eq!(c.rows().await, 0, "not only hidden");

    let named = c.says(&alice, c.s.a_general, "@bob again").await;
    c.finish(&bob, &[named.id]).await;
    c.deletes(&alice, &named).await;
    assert!(c.finished(&bob).await.is_empty(), "nor among the finished");
}

#[sqlx::test(migrations = "./migrations")]
async fn an_edit_brings_who_it_names_and_takes_back_who_it_no_longer_does(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (_, eve) = c.joins("eve", c.s.ws_a).await;
    let asked = c.says(&bob, c.s.a_general, "anyone?").await;
    let m = c.says(&alice, c.s.a_general, "hey @bob").await;

    c.edits(&alice, &m, "hey @eve").await;
    assert!(c.needs(&bob).await.is_empty(), "no longer named");
    let now = c.needs(&eve).await;
    assert_eq!((now[0].message.id, now[0].kind), (m.id, InboxKind::Mention));
    assert!(now[0].since > m.created_at, "it needs her since the edit");

    // A reply stays a reply, whoever it names.
    let reply = c.quotes(&alice, &asked, "@bob me").await;
    c.edits(&alice, &reply, "me").await;
    assert_eq!(c.listed(&bob).await, [(reply.id, InboxKind::Reply)]);
}

/// Fixing a typo in a message from before Activity, or one tidied away since, isn't news
/// to someone it named all along.
#[sqlx::test(migrations = "./migrations")]
async fn an_edit_brings_nothing_to_someone_it_already_named(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let m = c.says(&alice, c.s.a_general, "hey @bob, teh plan").await;
    sqlx::query("DELETE FROM inbox_items")
        .execute(&c.pool)
        .await
        .unwrap();
    c.edits(&alice, &m, "hey @bob, the plan").await;
    assert!(c.needs(&bob).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn a_one_to_one_conversation_has_no_items_and_a_group_has_them(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (eve, _) = c.joins("eve", c.s.ws_a).await;
    let two = c.talks(&alice, &[c.s.bob]).await;
    let asked = c.says(&bob, two, "lunch?").await;
    c.quotes(&alice, &asked, "@bob yes").await;
    c.edits(&alice, &c.says(&alice, two, "or not").await, "@bob or not")
        .await;
    assert_eq!(c.rows().await, 0, "its unread mark says it");

    let three = c.talks(&alice, &[c.s.bob, eve]).await;
    let named = c.says(&alice, three, "@bob lunch?").await;
    assert_eq!(c.listed(&bob).await, [(named.id, InboxKind::Mention)]);
}

#[sqlx::test(migrations = "./migrations")]
async fn replies_in_threads_come_too_and_only_to_apps_that_show_them(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let root = c.says(&alice, c.s.a_general, "release plan").await;
    let named = c.in_thread(&alice, &root, "@bob your part").await;
    assert_eq!(c.listed(&bob).await, [(named.id, InboxKind::Mention)]);

    let r = c.inbox_as(&bob, "inbox.v1", "").await;
    let without: InboxResponse = r.json().await.unwrap();
    assert!(without.items.is_empty(), "an app without threads");
}

#[sqlx::test(migrations = "./migrations")]
async fn seen_follows_your_read_marks(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let root = c.says(&alice, ch, "@bob first").await;
    c.says(&alice, ch, "@bob second").await;
    let in_thread = c.in_thread(&alice, &root, "@bob third").await;
    let seen = async || -> Vec<bool> { c.needs(&bob).await.iter().map(|i| i.seen).collect() };
    let read = async |path: String, seq| {
        let r = c
            .http
            .put(c.url(&path))
            .bearer_auth(&bob)
            .header("yapp-features", APP)
            .json(&json!({ "seq": seq }))
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success(), "{path}: {}", r.status());
    };
    assert_eq!(seen().await, [false, false, false]);
    read(format!("/v1/channels/{ch}/read"), root.seq).await;
    assert_eq!(seen().await, [false, false, true]);
    read(
        format!("/v1/channels/{ch}/threads/{}/read", root.id),
        in_thread.thread_seq,
    )
    .await;
    assert_eq!(seen().await, [true, false, true]);
}

#[sqlx::test(migrations = "./migrations")]
async fn pages_go_back_without_missing_or_repeating_one(pool: PgPool) {
    let c = Ctx::with_config(pool, busy()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut written = Vec::new();
    for i in 0..MAX_INBOX_PAGE + 5 {
        let text = format!("@bob {i}");
        written.push(c.says(&alice, c.s.a_general, &text).await.id);
    }
    // Several at one moment, as an import or a sweep leaves them: still each once.
    sqlx::query("UPDATE inbox_items SET since = date_trunc('day', since)")
        .execute(&c.pool)
        .await
        .unwrap();
    let first = c.page(&bob, "").await;
    assert_eq!(first.items.len(), MAX_INBOX_PAGE);
    let cursor = first.next_cursor.unwrap();
    let last = c.page(&bob, &format!("?before={cursor}")).await;
    assert_eq!((last.items.len(), last.next_cursor), (5, None));
    let listed: Vec<MessageId> = first
        .items
        .iter()
        .chain(&last.items)
        .map(|i| i.message.id)
        .collect();
    written.reverse();
    assert_eq!(listed, written);

    for bad in ["x", "o", "o.1", "o.1.x", "", "o.99999999999999999999.0"] {
        let r = c.inbox_as(&bob, APP, &format!("?before={bad}")).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{bad:?}");
        assert_eq!(error_code(r).await, "invalid_request");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_without_it_finds_no_such_route_and_no_one_reads_it_signed_out(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let r = c.inbox_as(&bob, "threads.v1", "").await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert_eq!(error_code(r).await, "unknown_endpoint");
    let r = c.inbox_as("not-a-token", APP, "").await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
}

/// The most rows one message writes, in a big channel.
#[sqlx::test(migrations = "./migrations")]
async fn a_message_naming_a_crowd_reaches_the_first_fifty(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    sqlx::query(
        "WITH crowd AS (INSERT INTO users (id, username, display_name, password_hash) \
         SELECT gen_random_uuid(), 'crowd' || n, 'Crowd', '!' FROM generate_series(1, 200) n \
         RETURNING id) \
         INSERT INTO memberships (workspace_id, user_id, role) SELECT $1, id, 'member' FROM crowd",
    )
    .bind(c.s.ws_a.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    let everyone: Vec<String> = (1..=200).map(|n| format!("@crowd{n}")).collect();
    c.says(&alice, c.s.a_general, &everyone.join(" ")).await;
    assert_eq!(c.rows().await, MAX_MENTIONED as i64);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_bots_name_gets_nothing(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let bot = insert_user(&c.pool, "helper", "!").await;
    add_member(&c.pool, c.s.ws_a, bot, "member").await;
    sqlx::query("UPDATE users SET kind = 'bot' WHERE id = $1")
        .bind(bot.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    c.says(&alice, c.s.a_general, "@helper hi").await;
    assert_eq!(c.rows().await, 0);
}

/// Sending never waits for a change to someone it names: the channel is locked
/// meanwhile, for everyone.
#[sqlx::test(migrations = "./migrations")]
async fn naming_someone_waits_for_nothing(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut held = c.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM users WHERE username = 'bob' FOR UPDATE")
        .execute(&mut *held)
        .await
        .unwrap();
    let named = c.says(&alice, c.s.a_general, "@bob hi");
    let named = tokio::time::timeout(Duration::from_secs(5), named)
        .await
        .expect("sent while his row is held");
    held.rollback().await.unwrap();
    assert_eq!(c.listed(&bob).await, [(named.id, InboxKind::Mention)]);
}

fn changed(f: ServerFrame) -> Option<()> {
    matches!(f, ServerFrame::InboxChanged).then_some(())
}

async fn hears(ws: &mut Ws) {
    next_matching(ws, "inbox.changed", changed).await;
}

/// No `inbox.changed` comes for a little while.
async fn quiet(ws: &mut Ws, why: &str) {
    let until = tokio::time::Instant::now() + Duration::from_millis(300);
    while let Ok(Some(Ok(Message::Text(t)))) = tokio::time::timeout_at(until, ws.next()).await {
        if let Ok(Some(frame)) = ServerFrame::decode(&t) {
            assert!(changed(frame).is_none(), "{why}");
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn done_and_put_back_hold_on_every_device(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, other) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("bob").await,
    );
    let first = c.says(&alice, c.s.a_general, "@bob one").await.id;
    let second = c.says(&alice, c.s.a_general, "@bob two").await.id;
    let mut there = c.gateway_with(&other, FEATURES).await;
    let mut old = c.gateway(&other).await;
    let mut hers = c.gateway_with(&alice, FEATURES).await;

    c.finish(&bob, &[first]).await;
    hears(&mut there).await;
    let now = c.page(&other, "").await;
    assert_eq!(now.items.len(), 1);
    assert_eq!((now.items[0].message.id, now.done), (second, vec![first]));
    assert_eq!(c.finished(&other).await, [first]);

    c.finish(&bob, &[first]).await;
    quiet(&mut there, "finishing it twice changes nothing").await;

    c.finish(&other, &[second]).await;
    assert_eq!(
        c.finished(&bob).await,
        [second, first],
        "last finished first"
    );
    c.put_back(&bob, &[first, second]).await;
    let listed: Vec<MessageId> = c.listed(&other).await.iter().map(|(id, _)| *id).collect();
    assert_eq!(listed, [second, first], "back where they were");
    assert!(c.page(&bob, "").await.done.is_empty());

    quiet(&mut old, "an app that doesn't speak it").await;
    quiet(&mut hers, "someone else").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn only_your_own_items_change_and_the_rest_are_passed_over(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (_, eve) = c.joins("eve", c.s.ws_a).await;
    let m = c.says(&alice, c.s.a_general, "@bob @eve").await.id;
    c.finish(&eve, &[m, MessageId::new()]).await;
    assert_eq!(c.listed(&bob).await, [(m, InboxKind::Mention)]);
    c.finish(&alice, &[m]).await;
    assert_eq!(c.listed(&bob).await, [(m, InboxKind::Mention)]);

    // One he can't see any more doesn't change either, and the answer doesn't tell.
    c.change(
        "DELETE FROM memberships WHERE workspace_id = $1 AND user_id = $2",
        c.s.ws_a.as_uuid(),
        c.s.bob,
    )
    .await;
    c.finish(&bob, &[m]).await;
    add_member(&c.pool, c.s.ws_a, c.s.bob, "member").await;
    assert_eq!(c.listed(&bob).await, [(m, InboxKind::Mention)]);
}

#[sqlx::test(migrations = "./migrations")]
async fn finished_items_you_lost_are_named_nowhere(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    add_channel_member(&c.pool, c.s.a_private, c.s.bob).await;
    let m = c.says(&alice, c.s.a_private, "@bob secret").await.id;
    c.finish(&bob, &[m]).await;
    assert_eq!(c.finished(&bob).await, [m]);
    c.change(
        "DELETE FROM channel_members WHERE channel_id = $1 AND user_id = $2",
        c.s.a_private.as_uuid(),
        c.s.bob,
    )
    .await;
    assert!(c.finished(&bob).await.is_empty());
    assert!(c.page(&bob, "").await.done.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn a_change_names_a_hundred_at_most_and_nothing_else(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let ids: Vec<MessageId> = (0..=MAX_INBOX_DONE).map(|_| MessageId::new()).collect();
    for bad in [
        json!({ "message_ids": ids, "done": true }),
        json!({ "message_ids": [], "done": true, "user_id": c.s.alice }),
        json!({ "message_ids": [] }),
    ] {
        assert_eq!(
            c.set_done(&bob, bad).await.status(),
            StatusCode::BAD_REQUEST
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn answering_finishes_it(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let mut ws = c.gateway_with(&bob, FEATURES).await;

    let quoted = c.says(&alice, ch, "@bob one").await;
    let root = c.says(&alice, ch, "@bob two").await;
    let within = c.in_thread(&alice, &root, "@bob three").await;
    let left = c.says(&alice, ch, "@bob four").await;
    for _ in 0..4 {
        hears(&mut ws).await;
    }
    c.says(&bob, ch, "just talking").await;
    let r = c
        .http
        .put(c.url(&format!(
            "/v1/channels/{ch}/messages/{}/reactions/👀",
            left.id
        )))
        .bearer_auth(&bob)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{}", r.status());
    quiet(&mut ws, "neither talk nor a reaction answers").await;
    assert_eq!(c.needs(&bob).await.len(), 4);

    c.quotes(&bob, &quoted, "yes").await;
    hears(&mut ws).await;
    assert_eq!(c.finished(&bob).await, [quoted.id]);
    c.in_thread(&bob, &root, "done, both").await;
    hears(&mut ws).await;
    let finished = c.finished(&bob).await;
    assert_eq!(finished.len(), 3);
    assert!(finished.contains(&root.id) && finished.contains(&within.id));
    assert_eq!(c.listed(&bob).await, [(left.id, InboxKind::Mention)]);
}

/// Sending never waits for a change to the sender's items: the channel is locked
/// meanwhile, for everyone.
#[sqlx::test(migrations = "./migrations")]
async fn answering_waits_for_nothing(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let asked = c.says(&alice, c.s.a_general, "@bob?").await;
    let mut held = c.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM inbox_items FOR UPDATE")
        .execute(&mut *held)
        .await
        .unwrap();
    let answer = c.quotes(&bob, &asked, "yes");
    tokio::time::timeout(Duration::from_secs(5), answer)
        .await
        .expect("sent while his item is held");
}

#[sqlx::test(migrations = "./migrations")]
async fn devices_hear_of_each_change_unless_it_is_in_a_channel_they_lost(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (_, eve) = c.joins("eve", c.s.ws_a).await;
    let ch = c.s.a_general;
    let mut ws = c.gateway_with(&bob, FEATURES).await;
    let mut eves = c.gateway_with(&eve, FEATURES).await;

    let m = c.says(&alice, ch, "@bob hi").await;
    hears(&mut ws).await;
    c.edits(&alice, &m, "@eve hi").await;
    hears(&mut ws).await;
    hears(&mut eves).await;
    c.edits(&alice, &m, "@eve @bob hi").await;
    hears(&mut ws).await;
    c.deletes(&alice, &m).await;
    hears(&mut ws).await;
    hears(&mut eves).await;
    c.blocks(&bob, c.s.alice, true).await;
    hears(&mut ws).await;

    let (gone, changed) = (
        c.says(&alice, ch, "@eve one").await,
        c.says(&alice, ch, "@eve two").await,
    );
    hears(&mut eves).await;
    hears(&mut eves).await;
    sqlx::query(
        "DELETE FROM memberships WHERE user_id = (SELECT id FROM users WHERE username = 'eve')",
    )
    .execute(&c.pool)
    .await
    .unwrap();
    c.deletes(&alice, &gone).await;
    c.edits(&alice, &changed, "nobody").await;
    quiet(&mut eves, "what happens there isn't hers to hear").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn finished_pages_have_their_own_cursors(pool: PgPool) {
    let c = Ctx::with_config(pool, busy()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut ids = Vec::new();
    for i in 0..MAX_INBOX_PAGE + 5 {
        ids.push(c.says(&alice, c.s.a_general, &format!("@bob {i}")).await.id);
    }
    // Finished together, as "Done with all seen" does: at one moment.
    c.finish(&bob, &ids[..100]).await;
    c.finish(&bob, &ids[100..]).await;
    let first = c.page(&bob, "?done=true").await;
    let cursor = first.next_cursor.unwrap();
    let last = c.page(&bob, &format!("?done=true&before={cursor}")).await;
    let mut listed: Vec<MessageId> = first
        .items
        .iter()
        .chain(&last.items)
        .map(|i| i.message.id)
        .collect();
    listed.sort();
    listed.dedup();
    assert_eq!((listed, last.next_cursor), (ids, None));
    let r = c.inbox_as(&bob, APP, &format!("?before={cursor}")).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST, "the other list's");
}

// The sweep. Not how many it took: the server's own first pass may only come now.

#[sqlx::test(migrations = "./migrations")]
async fn old_items_are_finished_and_later_forgotten(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let old = c.says(&alice, c.s.a_general, "@bob old").await.id;
    c.days_pass(1).await;
    let newer = c.says(&alice, c.s.a_general, "@bob newer").await.id;
    // Connected before any is old enough for the server's own first pass.
    let mut ws = c.gateway_with(&bob, FEATURES).await;
    c.days_pass(OPEN_DAYS - 1).await;
    sweep(c.srv.state()).await.unwrap();
    hears(&mut ws).await;
    assert_eq!(c.listed(&bob).await, [(newer, InboxKind::Mention)]);
    assert_eq!(c.finished(&bob).await, [old]);

    // Put back, it stays a while, however old it is.
    c.put_back(&bob, &[old]).await;
    c.days_pass(PUT_BACK_DAYS - 1).await;
    sweep(c.srv.state()).await.unwrap();
    assert_eq!(c.listed(&bob).await, [(old, InboxKind::Mention)]);
    c.days_pass(1).await;
    sweep(c.srv.state()).await.unwrap();
    assert_eq!(c.finished(&bob).await, [old, newer]);

    c.days_pass(DONE_DAYS).await;
    sweep(c.srv.state()).await.unwrap();
    assert_eq!(c.rows().await, 0, "forgotten");
}

#[sqlx::test(migrations = "./migrations")]
async fn the_oldest_beyond_the_most_are_finished(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let (_, eve) = c.joins("eve", c.s.ws_a).await;
    let hers = c.says(&alice, c.s.a_general, "@eve").await.id;
    c.piles_up(c.s.bob, c.s.alice, ("m", MAX_OPEN + 3, 0), None)
        .await;
    sweep(c.srv.state()).await.unwrap();
    assert_eq!(
        c.piled(c.s.bob, "m", true).await,
        ["m3", "m2", "m1"],
        "the oldest"
    );
    assert_eq!(c.listed(&eve).await, [(hers, InboxKind::Mention)]);
}

/// Someone you blocked, or a channel you lost, takes no room in your list.
#[sqlx::test(migrations = "./migrations")]
async fn what_you_cannot_see_pushes_nothing_out(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let (eve, _) = c.joins("eve", c.s.ws_a).await;
    c.piles_up(c.s.bob, c.s.alice, ("kept", 3, 60), None).await;
    c.piles_up(c.s.bob, eve, ("hidden", MAX_OPEN + 2, 0), None)
        .await;
    c.blocks(&bob, eve, true).await;
    sweep(c.srv.state()).await.unwrap();
    assert_eq!(
        c.piled(c.s.bob, "kept", false).await,
        ["kept3", "kept2", "kept1"]
    );
    // What's hidden has a limit too, its own.
    assert_eq!(
        c.piled(c.s.bob, "hidden", true).await,
        ["hidden2", "hidden1"]
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn one_busy_person_pushes_out_nobody_else(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (eve, _) = c.joins("eve", c.s.ws_a).await;
    c.piles_up(c.s.bob, c.s.alice, ("old", 3, 60), None).await;
    c.piles_up(c.s.bob, eve, ("busy", MAX_OPEN, 0), None).await;
    sweep(c.srv.state()).await.unwrap();
    assert_eq!(
        c.piled(c.s.bob, "old", false).await,
        ["old3", "old2", "old1"]
    );
    assert_eq!(
        c.piled(c.s.bob, "busy", true).await,
        ["busy3", "busy2", "busy1"],
        "the oldest of theirs make room"
    );
}

/// The channel is locked while an answer is sent, so it finishes no more than a list
/// holds: the rest, if a list ever grew past that, waits for the next one or the sweep.
#[sqlx::test(migrations = "./migrations")]
async fn one_answer_finishes_no_more_than_a_list_holds(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let root = c.says(&alice, c.s.a_general, "@bob").await;
    c.piles_up(c.s.bob, c.s.alice, ("m", MAX_OPEN + 2, 0), Some(&root))
        .await;
    sqlx::query(
        "INSERT INTO threads \
             (root_id, channel_id, last_seq, reply_count, last_reply_at, repliers, rev) \
         VALUES ($1, $2, $3, $3, now(), '{}', 0)",
    )
    .bind(root.id.as_uuid())
    .bind(root.channel_id.as_uuid())
    .bind(MAX_OPEN + 2)
    .execute(&c.pool)
    .await
    .unwrap();
    c.in_thread(&bob, &root, "all of it").await;
    assert_eq!(c.finished(&bob).await.len(), MAX_INBOX_PAGE);
    assert_eq!(c.piled(c.s.bob, "m", false).await, ["m2", "m1"]);
    c.in_thread(&bob, &root, "and the rest").await;
    assert!(c.needs(&bob).await.is_empty());
}

/// Bob's reply in a thread, quoting one message, is written now and sent later by the
/// server; meanwhile another there comes to need him.
async fn sent_later(c: &Ctx, send: impl AsyncFn(&str, Value), release: impl AsyncFn()) {
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let root = c.says(&alice, c.s.a_general, "@bob one").await;
    let quoted = c.in_thread(&alice, &root, "@bob two").await;
    send(
        &bob,
        json!({ "client_message_id": ClientMessageId::new(), "body": "heck yes",
                "thread_root": root.id, "reply_to": quoted.id }),
    )
    .await;
    let meanwhile = c.in_thread(&alice, &root, "@bob three").await;
    release().await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while c.finished(&bob).await.is_empty() {
        assert!(tokio::time::Instant::now() < deadline, "never sent");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(c.finished(&bob).await, [quoted.id], "what it answers");
    let left: Vec<MessageId> = c.needs(&bob).await.iter().map(|i| i.message.id).collect();
    assert_eq!(left, [meanwhile.id, root.id], "he may not have seen these");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_scheduled_message_finishes_only_what_it_quotes(pool: PgPool) {
    let c = Ctx::with_config(pool, busy()).await;
    let schedule = async |token: &str, body: Value| {
        let mut body = body;
        let tomorrow = OffsetDateTime::now_utc() + time::Duration::DAY;
        body["send_at"] = json!(tomorrow.format(&Rfc3339).unwrap());
        let path = format!("/v1/channels/{}/scheduled", c.s.a_general);
        let r = c.post_json(token, &path, &body).await;
        assert_eq!(
            r.status(),
            StatusCode::CREATED,
            "{}",
            r.text().await.unwrap()
        );
    };
    let due = async || {
        sqlx::query("UPDATE scheduled_messages SET send_at = now()")
            .execute(&c.pool)
            .await
            .unwrap();
    };
    sent_later(&c, schedule, due).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_released_message_finishes_only_what_it_quotes(pool: PgPool) {
    let c = Ctx::with_config(pool, busy()).await;
    let alice = c.login("alice").await;
    let filter = format!("/v1/workspaces/{}/word-filter", c.s.ws_a);
    let entry = json!({ "pattern": "heck", "action": "hold" });
    let r = c.post_json(&alice, &filter, &entry).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let hold = async |token: &str, body: Value| {
        let r = c.post(token, c.s.a_general, body).await;
        // Held all the same: this app is too old to be told.
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    };
    let release = async || {
        let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM held_messages")
            .fetch_one(&c.pool)
            .await
            .unwrap();
        let path = format!("/v1/held/{id}/release");
        let r = c.post_json(&alice, &path, &json!({})).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    };
    sent_later(&c, hold, release).await;
}

/// A reply queued while offline says how far its author had read.
#[sqlx::test(migrations = "./migrations")]
async fn an_answer_finishes_only_what_its_author_had_read(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let root = c.says(&alice, c.s.a_general, "@bob one").await;
    let read = c.in_thread(&alice, &root, "@bob two").await;
    let unread = c.in_thread(&alice, &root, "@bob three").await;
    let body = json!({ "body": "yes", "thread_root": root.id, "thread_read_seq": 1 });
    c.write(&bob, c.s.a_general, body).await;
    assert_eq!(c.listed(&bob).await, [(unread.id, InboxKind::Mention)]);
    let finished = c.finished(&bob).await;
    assert!(finished.contains(&root.id) && finished.contains(&read.id));
}

/// A deleted account keeps its place in a group conversation, so its old messages can
/// still be quoted there: that needs nobody.
#[sqlx::test(migrations = "./migrations")]
async fn a_deleted_account_gets_nothing_and_keeps_nothing(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (eve, _) = c.joins("eve", c.s.ws_a).await;
    let group = c.talks(&alice, &[c.s.bob, eve]).await;
    let theirs = c.says(&bob, group, "I'm off").await;
    let hers = c.says(&alice, group, "@eve @bob").await.id;
    // As one written while the account was being emptied.
    sqlx::query("UPDATE users SET deleted_at = now() WHERE id = $1")
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    c.quotes(&alice, &theirs, "bye @bob").await;
    assert_eq!(c.rows().await, 2, "nothing new");
    sweep(c.srv.state()).await.unwrap();
    let left: Vec<(uuid::Uuid, uuid::Uuid)> =
        sqlx::query_as("SELECT user_id, message_id FROM inbox_items")
            .fetch_all(&c.pool)
            .await
            .unwrap();
    assert_eq!(left, [(eve.as_uuid(), hers.as_uuid())]);
}
