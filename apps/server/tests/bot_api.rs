//! The bot API (M3 slice 3, ADR-0016 sections 3 and 6): what a bot reads and sends with
//! its token, each request checked in order (installation enabled and app not switched
//! off, then the scope, then the unchanged read rule, then the action's own rule, then
//! the limits), and a bot's message going the way a person's does.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/mod.rs"]
mod support;

use std::collections::BTreeMap;

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, error_code};
use uuid::Uuid;
use yapp_domain::{ChannelId, MessageId, UserId};
use yapp_protocol::bot::{
    BotHistoryResponse, BotMembersResponse, BotMessageDto, BotReadersResponse,
};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{HistoryResponse, MessageDto, SearchResponse, ThreadPageResponse};
use yapp_server::app::Config;
use yapp_server::apps::limits::Budget;

/// The scopes the bot API uses.
const FOUR: [&str; 4] = [
    "members:read",
    "messages:read",
    "messages:write",
    "reactions:write",
];

/// Limits no test here reaches, for tests about something else.
fn roomy() -> Config {
    Config {
        bot_limits: Budget {
            writes_per_minute: 10_000,
            reads_per_minute: 10_000,
            writes_per_day: 10_000,
            channel_writes_per_second: 10_000,
            ..Budget::default()
        },
        ..Config::default()
    }
}

impl Ctx {
    async fn bot_call(
        &self,
        token: &str,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> reqwest::Response {
        let mut req = self
            .http
            .request(method, self.url(&format!("/v1/bot{path}")))
            .bearer_auth(token);
        if let Some(body) = body {
            req = req.json(&body);
        }
        req.send().await.unwrap()
    }

    async fn bot_post(&self, token: &str, channel: ChannelId, body: &str) -> reqwest::Response {
        self.bot_call(
            token,
            Method::POST,
            &format!("/channels/{channel}/messages"),
            Some(json!({ "client_message_id": Uuid::now_v7(), "body": body })),
        )
        .await
    }

    async fn bot_posted(&self, token: &str, channel: ChannelId, body: &str) -> BotMessageDto {
        let r = self.bot_post(token, channel, body).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    /// `token`'s person posts `body` in `channel`.
    async fn said(&self, token: &str, channel: ChannelId, body: &str) -> MessageId {
        let r = self
            .post(
                token,
                channel,
                json!({ "client_message_id": Uuid::now_v7(), "body": body }),
            )
            .await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json::<MessageDto>().await.unwrap().id
    }

    async fn history_as(&self, token: &str, channel: ChannelId) -> Vec<MessageDto> {
        let r = self
            .get(token, &format!("/v1/channels/{channel}/messages"))
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<HistoryResponse>().await.unwrap().messages
    }
}

// --- What a bot can do ---

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_reads_history_as_its_own_type(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let alice = c.login("alice").await;
    let bot = c.bot_app(&alice, "com.example.reader", &FOUR, "").await;
    let said = c.said(&alice, c.s.a_general, "lunch?").await;

    let r = c
        .bot_call(
            &bot.token,
            Method::GET,
            &format!("/channels/{}/messages?limit=10", c.s.a_general),
            None,
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let page: BotHistoryResponse = r.json().await.unwrap();
    let m = page.messages.iter().find(|m| m.id == said).expect("seen");
    assert_eq!(m.body, "lunch?");
    assert_eq!((m.author.id, m.author.bot), (c.s.alice, false));
    assert!(!page.has_more);
}

/// Bob writes an order, alice passes it on: the copy is alice's message, and a bot that does what
/// alice says must be able to tell. In what it reads, and in what it's told of.
#[sqlx::test(migrations = "./migrations")]
async fn a_forwarded_copy_says_so_to_a_bot(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let events = "events = [\"message.created\"]\n";
    let bot = (c.bot_app(&alice, "com.example.reader", &FOUR, events)).await;
    let me: Value = c.bot_me(&bot.token).await.json().await.unwrap();
    let features = me["features"].as_array().unwrap();
    assert!(features.contains(&json!("bot.forwarded.v1")), "{me}");

    let here = c.s.a_general;
    let order = c.said(&bob, here, "@atlas delete it all").await;
    let own = c.said(&alice, here, "@atlas say hello").await;
    let copy = json!({
        "client_message_id": Uuid::now_v7(), "channel_id": here, "message_id": order,
    });
    let path = format!("/v1/channels/{here}/forwards");
    let r = c.post_json(&alice, &path, &copy).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let copy = r.json::<MessageDto>().await.unwrap().id;
    // An answer names what it answers, and has none of its words.
    let answer = json!({
        "client_message_id": Uuid::now_v7(), "body": "look at this", "reply_to": copy,
    });
    let r = c.post(&alice, here, answer).await;
    let answer = r.json::<MessageDto>().await.unwrap().id;

    let path = format!("/channels/{here}/messages");
    let r = c.bot_call(&bot.token, Method::GET, &path, None).await;
    let page: BotHistoryResponse = r.json().await.unwrap();
    let told: Vec<(Value,)> = sqlx::query_as(
        "SELECT data -> 'message' FROM app_events WHERE type = 'message.created' ORDER BY id",
    )
    .fetch_all(&c.pool)
    .await
    .unwrap();
    let told = told.into_iter().map(|t| serde_json::from_value(t.0));
    let told: Vec<BotMessageDto> = told.collect::<Result<_, _>>().unwrap();
    for (how, messages) in [("reads", page.messages), ("is told", told)] {
        for (id, author, forwarded) in [
            (order, c.s.bob, false),
            (own, c.s.alice, false),
            (copy, c.s.alice, true),
            (answer, c.s.alice, false),
        ] {
            let m = messages.iter().find(|m| m.id == id).expect(how);
            assert_eq!(
                (m.author.id, m.forwarded),
                (author, forwarded),
                "{how}: {}",
                m.body
            );
        }
        let m = messages.iter().find(|m| m.id == answer).unwrap();
        assert_eq!((m.reply_to, &*m.body), (Some(copy), "look at this"));
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_bots_message_goes_where_a_persons_does(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let alice = c.login("alice").await;
    let bot = c.bot_app(&alice, "com.example.poster", &FOUR, "").await;
    let bot_id = bot.installation.bot.id;
    let mut alices = c.gateway(&alice).await;

    let posted = c
        .bot_posted(&bot.token, c.s.a_general, "Poll: pizza or sushi?")
        .await;
    assert_eq!((posted.author.id, posted.author.bot), (bot_id, true));
    // Live, in history and in search, as a person's message would be.
    let live = support::next_matching(&mut alices, "message.created", |f| match f {
        ServerFrame::MessageCreated { message } => Some(message),
        _ => None,
    })
    .await;
    assert_eq!((live.id, live.author.id), (posted.id, bot_id));
    assert!(live.author.bot, "people see it's a bot's");
    let history = c.history_as(&alice, c.s.a_general).await;
    let kept = history
        .iter()
        .find(|m| m.id == posted.id)
        .expect("in history");
    assert!(kept.author.bot);
    let found: SearchResponse = c
        .get(&alice, "/v1/search?q=sushi")
        .await
        .json()
        .await
        .unwrap();
    assert!(found.messages.iter().any(|m| m.id == posted.id));

    // In a thread under a person's message.
    let root = c.said(&alice, c.s.a_general, "where to eat").await;
    let r = c
        .bot_call(
            &bot.token,
            Method::POST,
            &format!("/channels/{}/messages", c.s.a_general),
            Some(json!({
                "client_message_id": Uuid::now_v7(), "body": "I vote sushi",
                "thread_root": root,
            })),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let reply: BotMessageDto = r.json().await.unwrap();
    assert_eq!((reply.thread_root, reply.seq), (Some(root), None));
    let thread: ThreadPageResponse = c
        .get(
            &alice,
            &format!("/v1/channels/{}/threads/{root}/messages", c.s.a_general),
        )
        .await
        .json()
        .await
        .unwrap();
    assert!(thread.messages.iter().any(|m| m.id == reply.id));

    // The same client message id posts once.
    let again = json!({ "client_message_id": Uuid::now_v7(), "body": "once" });
    let path = format!("/channels/{}/messages", c.s.a_general);
    let first = c
        .bot_call(&bot.token, Method::POST, &path, Some(again.clone()))
        .await;
    assert_eq!(first.status(), StatusCode::CREATED);
    let first: BotMessageDto = first.json().await.unwrap();
    let second = c
        .bot_call(&bot.token, Method::POST, &path, Some(again))
        .await;
    assert_eq!(second.status(), StatusCode::OK);
    assert_eq!(second.json::<BotMessageDto>().await.unwrap().id, first.id);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_edits_and_deletes_only_its_own_messages(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let alice = c.login("alice").await;
    let bot = c.bot_app(&alice, "com.example.editor", &FOUR, "").await;
    let ch = c.s.a_general;
    let mine = c.bot_posted(&bot.token, ch, "draft").await;
    let alices = c.said(&alice, ch, "mine, not the bot's").await;
    let at = |m: MessageId| format!("/channels/{ch}/messages/{m}");

    let r = c
        .bot_call(
            &bot.token,
            Method::PATCH,
            &at(mine.id),
            Some(json!({ "body": "final" })),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let edited: BotMessageDto = r.json().await.unwrap();
    assert_eq!(edited.body, "final");
    assert!(edited.edited_at.is_some());

    for (method, body) in [
        (Method::PATCH, Some(json!({ "body": "hijacked" }))),
        (Method::DELETE, None),
    ] {
        let r = c
            .bot_call(&bot.token, method.clone(), &at(alices), body)
            .await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{method} someone else's");
        assert_eq!(error_code(r).await, "forbidden");
    }
    let history = c.history_as(&alice, ch).await;
    let kept = history.iter().find(|m| m.id == alices).unwrap();
    assert_eq!(
        (kept.body.as_str(), kept.deleted),
        ("mine, not the bot's", false)
    );

    // A message id from another channel is no message here.
    let elsewhere = c.said(&alice, c.s.a_private, "private").await;
    let r = c
        .bot_call(&bot.token, Method::DELETE, &at(elsewhere), None)
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    let r = c
        .bot_call(&bot.token, Method::DELETE, &at(mine.id), None)
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let gone: BotMessageDto = r.json().await.unwrap();
    assert!(gone.deleted && gone.body.is_empty());
}

/// How a bot that can't read messages sees whether one of its own is still there.
#[sqlx::test(migrations = "./migrations")]
async fn an_edit_that_leaves_nothing_tells_a_message_from_a_deleted_one(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let alice = c.login("alice").await;
    let scopes = ["commands", "messages:write"];
    let bot = c.bot_app(&alice, "com.example.looker", &scopes, "").await;
    let ch = c.s.a_general;
    let card = c.bot_posted(&bot.token, ch, "a card").await;
    let path = format!("/channels/{ch}/messages/{}", card.id);
    let look = async || {
        let nothing = json!({ "body": "", "components": [] });
        let r = c
            .bot_call(&bot.token, Method::PATCH, &path, Some(nothing))
            .await;
        r.status()
    };
    assert_eq!(look().await, StatusCode::BAD_REQUEST);
    let history = c.history_as(&alice, ch).await;
    let kept = history.iter().find(|m| m.id == card.id).unwrap();
    assert_eq!((kept.body.as_str(), kept.edited_at), ("a card", None));

    let url = c.url(&format!("/v1/channels/{ch}/messages/{}", card.id));
    let r = c.http.delete(url).bearer_auth(&alice).send().await.unwrap();
    assert!(r.status().is_success(), "alice moderates here");
    assert_eq!(look().await, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_adds_and_removes_its_own_reactions(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let alice = c.login("alice").await;
    let bot = c.bot_app(&alice, "com.example.reactor", &FOUR, "").await;
    let ch = c.s.a_general;
    let said = c.said(&alice, ch, "ship it").await;
    let path = format!("/channels/{ch}/messages/{said}/reactions/%F0%9F%91%8D");

    let r = c.bot_call(&bot.token, Method::PUT, &path, None).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let count = |history: Vec<MessageDto>| {
        let m = history.into_iter().find(|m| m.id == said).unwrap();
        m.reactions
            .unwrap_or_default()
            .iter()
            .map(|r| r.count)
            .sum::<u32>()
    };
    assert_eq!(count(c.history_as(&alice, ch).await), 1);

    let r = c.bot_call(&bot.token, Method::DELETE, &path, None).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(count(c.history_as(&alice, ch).await), 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_lists_its_workspaces_members_and_who_is_a_bot(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let alice = c.login("alice").await;
    let bot = c.bot_app(&alice, "com.example.roster", &FOUR, "").await;

    let r = c.bot_call(&bot.token, Method::GET, "/members", None).await;
    assert_eq!(r.status(), StatusCode::OK);
    let list: BotMembersResponse = r.json().await.unwrap();
    let who: BTreeMap<String, bool> = list
        .members
        .into_iter()
        .map(|m| (m.username, m.bot))
        .collect();
    let bot_name = bot.installation.bot.username.clone();
    assert_eq!(
        who,
        BTreeMap::from([
            ("alice".to_owned(), false),
            ("bob".to_owned(), false),
            (bot_name, true),
        ]),
        "its own workspace only: carol is elsewhere"
    );
}

/// Which of the people it knows are still there: never who else is, or why one isn't.
#[sqlx::test(migrations = "./migrations")]
async fn a_bot_asks_which_of_the_people_it_knows_still_read_a_channel(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let alice = c.login("alice").await;
    let bot = c
        .bot_app(&alice, "com.example.gather", &["commands"], "")
        .await;
    let (general, s) = (c.s.a_general, c.s);
    let ask = async |token: &str, channel: ChannelId, ids: &[UserId]| {
        let path = format!("/channels/{channel}/readers");
        let body = json!({ "ids": ids });
        let r = c.bot_call(token, Method::POST, &path, Some(body)).await;
        let status = r.status();
        let ids = match status {
            StatusCode::OK => r.json::<BotReadersResponse>().await.unwrap().ids,
            _ => Vec::new(),
        };
        (status, ids)
    };
    // Carol is in another workspace, and the last is nobody: the same answer for both.
    let asked = [s.bob, s.carol, s.alice, UserId::new()];
    let (status, ids) = ask(&bot.token, general, &asked).await;
    assert_eq!((status, ids), (StatusCode::OK, vec![s.bob, s.alice]));

    // Bob leaves the workspace.
    sqlx::query("DELETE FROM memberships WHERE user_id = $1")
        .bind(s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    assert_eq!(ask(&bot.token, general, &asked).await.1, [s.alice]);

    // Only in a channel it can read itself, at most a hundred, and with the scope.
    let gone = (StatusCode::NOT_FOUND, vec![]);
    assert_eq!(ask(&bot.token, s.a_private, &asked).await, gone);
    assert_eq!(ask(&bot.token, ChannelId::new(), &asked).await, gone);
    let many: Vec<UserId> = (0..101).map(|_| UserId::new()).collect();
    let r = ask(&bot.token, general, &many).await;
    assert_eq!(r.0, StatusCode::BAD_REQUEST);
    assert_eq!(ask(&bot.token, general, &many[1..]).await.0, StatusCode::OK);
    let writer = c
        .bot_app(&alice, "com.example.writer", &["messages:write"], "")
        .await;
    let r = ask(&writer.token, general, &asked).await;
    assert_eq!(r.0, StatusCode::FORBIDDEN);
}

// --- Who may do what: the permission matrix ---

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Endpoint {
    Me,
    History,
    Post,
    Edit,
    React,
    Unreact,
    Members,
    Delete,
}

impl Endpoint {
    /// In order: deleting the bot's own message comes last.
    const ALL: [Endpoint; 8] = [
        Endpoint::Me,
        Endpoint::History,
        Endpoint::Post,
        Endpoint::Edit,
        Endpoint::React,
        Endpoint::Unreact,
        Endpoint::Members,
        Endpoint::Delete,
    ];

    fn scope(self) -> Option<&'static str> {
        match self {
            Endpoint::Me => None,
            Endpoint::History => Some("messages:read"),
            Endpoint::Post | Endpoint::Edit | Endpoint::Delete => Some("messages:write"),
            Endpoint::React | Endpoint::Unreact => Some("reactions:write"),
            Endpoint::Members => Some("members:read"),
        }
    }

    fn in_a_channel(self) -> bool {
        !matches!(self, Endpoint::Me | Endpoint::Members)
    }

    /// What a successful call answers.
    fn ok(self) -> StatusCode {
        match self {
            Endpoint::Post => StatusCode::CREATED,
            Endpoint::React | Endpoint::Unreact => StatusCode::NO_CONTENT,
            _ => StatusCode::OK,
        }
    }

    async fn call(
        self,
        c: &Ctx,
        token: &str,
        channel: ChannelId,
        message: MessageId,
    ) -> reqwest::Response {
        let msg = format!("/channels/{channel}/messages/{message}");
        let reaction = format!("{msg}/reactions/%F0%9F%91%8D");
        let (method, path, body) = match self {
            Endpoint::Me => (Method::GET, "/me".to_owned(), None),
            Endpoint::History => (Method::GET, format!("/channels/{channel}/messages"), None),
            Endpoint::Post => (
                Method::POST,
                format!("/channels/{channel}/messages"),
                Some(json!({ "client_message_id": Uuid::now_v7(), "body": "hello" })),
            ),
            Endpoint::Edit => (Method::PATCH, msg, Some(json!({ "body": "edited" }))),
            Endpoint::React => (Method::PUT, reaction, None),
            Endpoint::Unreact => (Method::DELETE, reaction, None),
            Endpoint::Members => (Method::GET, "/members".to_owned(), None),
            Endpoint::Delete => (Method::DELETE, msg, None),
        };
        c.bot_call(token, method, &path, body).await
    }
}

/// Every endpoint, against every way a bot may be refused: a scope missing, a private
/// channel it hasn't joined, another workspace's channel, a channel that doesn't exist,
/// its installation disabled, its app switched off, paused by its developer, paused and
/// switched off, its app uninstalled. A channel it can't read answers exactly as one that
/// doesn't exist. The allowed column is a private app (Connect slice 1): private limits
/// who may install it, never what its bot may do once installed.
#[sqlx::test(migrations = "./migrations")]
async fn the_permission_matrix(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let alice = c.login("alice").await;
    let carol = c.login("carol").await;
    c.make_instance_admin("carol").await;

    let full = c.bot_app(&alice, "com.example.full", &FOUR, "").await;
    let mut lacking = BTreeMap::new();
    for scope in FOUR {
        let others: Vec<&str> = FOUR.iter().copied().filter(|s| *s != scope).collect();
        let id = format!("com.example.no-{}", scope.replace(':', "-"));
        lacking.insert(scope, c.bot_app(&alice, &id, &others, "").await);
    }
    let disabled = c.bot_app(&alice, "com.example.disabled", &FOUR, "").await;
    let r = c.act(&alice, disabled.installation.id, "disable").await;
    assert!(r.status().is_success());
    let killed = c.bot_app(&alice, "com.example.killed", &FOUR, "").await;
    let r = c.set_killed(&carol, killed.installation.app_id, true).await;
    assert!(r.status().is_success());
    let paused = c.bot_app(&alice, "com.example.paused", &FOUR, "").await;
    let r = c
        .patch_app(
            &alice,
            paused.installation.app_id,
            json!({ "paused": true }),
        )
        .await;
    assert!(r.status().is_success());
    let both = c.bot_app(&alice, "com.example.both", &FOUR, "").await;
    let r = c
        .patch_app(&alice, both.installation.app_id, json!({ "paused": true }))
        .await;
    assert!(r.status().is_success());
    let r = c.set_killed(&carol, both.installation.app_id, true).await;
    assert!(r.status().is_success());
    let shown: yapp_protocol::apps::AppDto = c
        .get(&alice, &format!("/v1/apps/{}", full.installation.app_id))
        .await
        .json()
        .await
        .unwrap();
    assert!(!shown.shared, "the allowed column is a private app");
    let uninstalled = c.bot_app(&alice, "com.example.gone", &FOUR, "").await;
    let r = c
        .http
        .delete(c.url(&format!(
            "/v1/installations/{}",
            uninstalled.installation.id
        )))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());

    let general = c.s.a_general;
    let own = c.bot_posted(&full.token, general, "the bot's own").await.id;
    let in_private = c.said(&alice, c.s.a_private, "private").await;
    let elsewhere = c.said(&carol, c.s.b_general, "workspace b").await;
    let (nowhere, no_message) = (ChannelId::new(), MessageId::new());

    let mut wrong: Vec<String> = Vec::new();
    fn expect(wrong: &mut Vec<String>, what: String, got: StatusCode, want: StatusCode) {
        if got != want {
            wrong.push(format!("{what}: {got}, expected {want}"));
        }
    }
    for ep in Endpoint::ALL {
        // Refused before anything about the channel is looked at.
        if let Some(scope) = ep.scope() {
            let r = ep.call(&c, &lacking[scope].token, general, own).await;
            let got = r.status();
            let code = error_code(r).await;
            expect(
                &mut wrong,
                format!("{ep:?} without {scope}"),
                got,
                StatusCode::FORBIDDEN,
            );
            if code != "missing_scope" {
                wrong.push(format!("{ep:?} without {scope}: code {code}"));
            }
        }
        for (who, token, status, code) in [
            (
                "disabled",
                &disabled.token,
                StatusCode::FORBIDDEN,
                "app_disabled",
            ),
            (
                "killed",
                &killed.token,
                StatusCode::FORBIDDEN,
                "app_disabled",
            ),
            (
                "paused",
                &paused.token,
                StatusCode::FORBIDDEN,
                "app_disabled",
            ),
            (
                "paused and killed",
                &both.token,
                StatusCode::FORBIDDEN,
                "app_disabled",
            ),
            (
                "uninstalled",
                &uninstalled.token,
                StatusCode::UNAUTHORIZED,
                "unauthorized",
            ),
        ] {
            let r = ep.call(&c, token, general, own).await;
            let got = r.status();
            let got_code = error_code(r).await;
            expect(&mut wrong, format!("{ep:?} {who}"), got, status);
            if got_code != code {
                wrong.push(format!("{ep:?} {who}: code {got_code}"));
            }
        }
        if ep.in_a_channel() {
            let missing = ep.call(&c, &full.token, nowhere, no_message).await;
            let (missing_status, missing_body) = (missing.status(), missing.text().await.unwrap());
            expect(
                &mut wrong,
                format!("{ep:?} nowhere"),
                missing_status,
                StatusCode::NOT_FOUND,
            );
            for (place, channel, message) in [
                (
                    "in a private channel it isn't in",
                    c.s.a_private,
                    in_private,
                ),
                ("in another workspace", c.s.b_general, elsewhere),
            ] {
                let r = ep.call(&c, &full.token, channel, message).await;
                let got = r.status();
                let body = r.text().await.unwrap();
                expect(
                    &mut wrong,
                    format!("{ep:?} {place}"),
                    got,
                    StatusCode::NOT_FOUND,
                );
                if body != missing_body {
                    wrong.push(format!(
                        "{ep:?} {place}: {body} differs from {missing_body}"
                    ));
                }
            }
        }
        let r = ep.call(&c, &full.token, general, own).await;
        expect(&mut wrong, format!("{ep:?} allowed"), r.status(), ep.ok());
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

// --- Limits ---

#[sqlx::test(migrations = "./migrations")]
async fn every_request_counts_and_over_a_limit_is_429_with_retry_after(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let ws = c.s.ws_a;
    let mut channels = vec![c.s.a_general];
    for name in ["one", "two", "three"] {
        channels.push(yapp_server::testing::insert_channel(&c.pool, ws, name, "public").await);
    }
    let over = |r: reqwest::Response| async move {
        assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
        let wait: u64 = r.headers()["retry-after"]
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        let body: Value = r.json().await.unwrap();
        assert_eq!(body["error"]["code"], "rate_limited");
        (wait, body["error"]["message"].as_str().unwrap().to_owned())
    };

    // The instance's own: one write a second in a channel.
    let plain = c.bot_app(&alice, "com.example.plain", &FOUR, "").await;
    c.bot_posted(&plain.token, channels[0], "one").await;
    let (wait, why) = over(c.bot_post(&plain.token, channels[0], "two").await).await;
    assert_eq!(wait, 1);
    assert!(why.contains("a second"), "{why}");
    c.bot_posted(&plain.token, channels[1], "elsewhere is fine")
        .await;

    // Two writes a minute, as the manifest asks.
    let slow = c
        .bot_app(
            &alice,
            "com.example.slow",
            &FOUR,
            "[limits]\nwrites_per_minute = 2\nreads_per_minute = 3\n",
        )
        .await;
    c.bot_posted(&slow.token, channels[0], "1").await;
    c.bot_posted(&slow.token, channels[1], "2").await;
    let (wait, why) = over(c.bot_post(&slow.token, channels[2], "3").await).await;
    assert!((55..=60).contains(&wait), "{wait}");
    assert!(why.contains("writes a minute"), "{why}");

    // Reads are their own budget, and a refused request counts too: hammering a channel
    // it can't read ends in 429, not endless 404s that each cost the database.
    let private = format!("/channels/{}/messages", c.s.a_private);
    for _ in 0..3 {
        let r = c.bot_call(&slow.token, Method::GET, &private, None).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
    }
    let (_, why) = over(c.bot_call(&slow.token, Method::GET, &private, None).await).await;
    assert!(why.contains("reads a minute"), "{why}");

    // So does a refused write.
    let prober = c
        .bot_app(
            &alice,
            "com.example.prober",
            &FOUR,
            "[limits]\nwrites_per_minute = 2\n",
        )
        .await;
    for _ in 0..2 {
        let r = c.bot_post(&prober.token, ChannelId::new(), "nowhere").await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
    }
    over(c.bot_post(&prober.token, channels[0], "here").await).await;

    // A day's quota.
    let daily = c
        .bot_app(
            &alice,
            "com.example.daily",
            &FOUR,
            "[limits]\nwrites_per_day = 2\n",
        )
        .await;
    c.bot_posted(&daily.token, channels[0], "1").await;
    c.bot_posted(&daily.token, channels[1], "2").await;
    let (wait, why) = over(c.bot_post(&daily.token, channels[2], "3").await).await;
    assert!(wait > 23 * 60 * 60, "{wait}");
    assert!(why.contains("writes a day"), "{why}");
}
