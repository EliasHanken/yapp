//! Cards in messages (`message_cards.v1`, docs/plans/2026-12-22-official-bots.md): a
//! bot's message may carry one card under its text, holding the nodes a widget has.
//! What's over a limit is refused; people and channels travel as ids alone, so nobody
//! learns a name they couldn't already see; and changing a card marks nothing unread.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, error_code, next_matching};
use uuid::Uuid;
use yapp_domain::MessageId;
use yapp_protocol::apps::BotSelfDto;
use yapp_protocol::bot::BotMessageDto;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::MessageDto;
use yapp_protocol::interactions::ComponentDto;
use yapp_protocol::reports::ReportsResponse;
use yapp_protocol::version::{MESSAGE_CARDS, MESSAGE_CARDS_2, MODERATION};
use yapp_server::app::Config;
use yapp_server::apps::limits::Budget;

/// Bot limits no test here reaches.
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
    async fn bot_posts(&self, bot: &str, components: Value) -> reqwest::Response {
        self.post_json(
            bot,
            &format!("/v1/bot/channels/{}/messages", self.s.a_general),
            &json!({
                "client_message_id": Uuid::now_v7(),
                "body": "Who's in for Valorant?",
                "components": components,
            }),
        )
        .await
    }

    async fn bot_edits(
        &self,
        bot: &str,
        message: MessageId,
        components: Value,
    ) -> reqwest::Response {
        let path = format!("/v1/bot/channels/{}/messages/{message}", self.s.a_general);
        self.http
            .patch(self.url(&path))
            .bearer_auth(bot)
            .json(&json!({ "body": "Who's in for Valorant?", "components": components }))
            .send()
            .await
            .unwrap()
    }

    /// `#a_general`'s history as `token`'s person gets it, as sent.
    async fn history_text(&self, token: &str) -> String {
        let path = format!("/v1/channels/{}/messages", self.s.a_general);
        let r = self.get(token, &path).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.text().await.unwrap()
    }
}

fn card(content: Value) -> Value {
    json!({ "type": "card", "content": content })
}

fn button() -> Value {
    json!({ "type": "button", "custom_id": "in", "label": "In" })
}

#[sqlx::test(migrations = "./migrations")]
async fn a_card_reaches_readers_under_its_text_and_changes_in_place(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let bot = c
        .bot_app(
            &alice,
            "com.example.whosin",
            &["commands", "messages:write"],
            "",
        )
        .await
        .token;
    let mut bobs = c.gateway(&bob).await;

    let with = |ids: Vec<yapp_domain::UserId>, value: u32| {
        json!([
            card(json!([
                { "type": "time", "label": "Starts", "at": "2026-12-22T20:00:00Z" },
                { "type": "progress", "label": "Players", "value": value, "max": 5 },
                { "type": "people", "label": "In", "ids": ids },
                { "type": "channel", "id": c.s.a_general },
            ])),
            button(),
        ])
    };
    let r = c.bot_posts(&bot, with(vec![c.s.alice], 1)).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let posted: BotMessageDto = r.json().await.unwrap();

    let live: MessageDto = next_matching(&mut bobs, "the card", |f| match f {
        ServerFrame::MessageCreated { message } => Some(message),
        _ => None,
    })
    .await;
    assert_eq!(live.body, "Who's in for Valorant?");
    assert_eq!(live.components, posted.components);
    assert!(matches!(
        &live.components[..],
        [ComponentDto::Card(c), ComponentDto::Button(_)] if c.content.len() == 4
    ));

    let r = c
        .bot_edits(&bot, posted.id, with(vec![c.s.alice, c.s.bob], 2))
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let changed: MessageDto = next_matching(&mut bobs, "the changed card", |f| match f {
        ServerFrame::MessageUpdated { message } => Some(message),
        ServerFrame::MessageCreated { .. } => panic!("a change is never a new message"),
        _ => None,
    })
    .await;
    assert_eq!(changed.id, posted.id);
    assert_eq!(changed.seq, live.seq, "its place, so what's unread stays");
    assert_ne!(changed.components, live.components);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_card_over_a_limit_or_hiding_something_is_refused(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let alice = c.login("alice").await;
    let bot = c
        .bot_app(
            &alice,
            "com.example.whosin",
            &["commands", "messages:write"],
            "",
        )
        .await
        .token;
    let divider = json!({ "type": "divider" });
    let crowd: Vec<Uuid> = (0..51).map(|_| Uuid::now_v7()).collect();
    let bad = [
        json!([card(json!([]))]),
        json!([card(json!([divider])), card(json!([divider]))]),
        json!([card(json!(vec![divider; 41]))]),
        json!([card(json!([{ "type": "text", "text": "x".repeat(1001) }]))]),
        json!([card(
            json!([{ "type": "text", "text": "look\u{202E}here" }])
        )]),
        json!([card(
            json!([{ "type": "people", "label": "a\u{200B}b", "ids": [c.s.alice] }])
        )]),
        json!([card(json!([{ "type": "people", "ids": crowd }]))]),
        json!([card(json!([{ "type": "people", "ids": ["ada"] }]))]),
        json!([card(
            json!([{ "type": "time", "at": "9999-01-01T00:00:00Z" }])
        )]),
        json!([card(json!([{ "type": "time", "at": "tomorrow" }]))]),
        json!([card(json!([button()]))]),
        json!([card(
            json!([{ "type": "image", "url": "https://example.com/x.png" }])
        )]),
        json!([card(
            json!([{ "type": "list", "items": [{ "type": "list", "items": [
            { "type": "list", "items": [{ "type": "text", "text": "too deep" }] }] }] }])
        )]),
    ];
    for components in bad {
        let r = c.bot_posts(&bot, components.clone()).await;
        assert!(r.status().is_client_error(), "{components}");
        assert_eq!(error_code(r).await, "invalid_request", "{components}");
    }
    // Text always shows above a card, so there is no card without it.
    let r = c
        .post_json(
            &bot,
            &format!("/v1/bot/channels/{}/messages", c.s.a_general),
            &json!({
                "client_message_id": Uuid::now_v7(),
                "body": "  ",
                "components": [card(json!([{ "type": "divider" }]))],
            }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let kept: i64 =
        sqlx::query_scalar("SELECT count(*) FROM messages WHERE components IS NOT NULL")
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(kept, 0);
}

/// A bot in a private channel names it, and people, in a public one. Whoever reads the
/// card gets what the bot sent, ids, and no name for any of them: what exists and what
/// doesn't is stored and answered alike.
#[sqlx::test(migrations = "./migrations")]
async fn a_card_never_tells_a_reader_a_name(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let bot = c
        .bot_app(&alice, "com.example.whosin", &["messages:write"], "")
        .await
        .token;
    sqlx::query("UPDATE channels SET name = 'layoffs' WHERE id = $1")
        .bind(c.s.a_private.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    // carol isn't in this workspace.
    sqlx::query("UPDATE users SET display_name = 'Carol Secret' WHERE id = $1")
        .bind(c.s.carol.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let mut bobs = c.gateway(&bob).await;
    let nobody = Uuid::now_v7();
    let r = c
        .bot_posts(
            &bot,
            json!([card(json!([
                { "type": "channel", "id": c.s.a_private },
                { "type": "channel", "id": c.s.b_general },
                { "type": "channel", "id": nobody },
                { "type": "people", "ids": [c.s.carol, nobody] },
            ]))]),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CREATED, "no hint of what exists");
    let answered = r.text().await.unwrap();
    let live = next_matching(&mut bobs, "the card", |f| match f {
        ServerFrame::MessageCreated { message } => Some(message),
        _ => None,
    })
    .await;
    let live = serde_json::to_string(&live).unwrap();
    let history = c.history_text(&bob).await;
    for text in [&answered, &live, &history] {
        assert!(
            text.contains(&c.s.a_private.to_string()),
            "the id the bot gave"
        );
        for name in ["layoffs", "Carol", "carol"] {
            assert!(!text.contains(name), "{name} in {text}");
        }
    }
}

/// A card has nothing to click, so it asks for no more than posting does.
#[sqlx::test(migrations = "./migrations")]
async fn a_card_needs_no_scope_beyond_posting_but_its_buttons_do(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let alice = c.login("alice").await;
    let bot = c
        .bot_app(&alice, "com.example.news", &["messages:write"], "")
        .await
        .token;
    let news = card(json!([{ "type": "heading", "text": "1.2 is out" }]));
    let r = c.bot_posts(&bot, json!([news])).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let r = c.bot_posts(&bot, json!([news, button()])).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "missing_scope");
    // And it can ask what the server knows before it sends one.
    let me: BotSelfDto = c.get(&bot, "/v1/bot/me").await.json().await.unwrap();
    assert!(me.features.iter().any(|f| f == MESSAGE_CARDS));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_report_keeps_what_the_card_said_too(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let bot = c
        .bot_app(&alice, "com.example.whosin", &["messages:write"], "")
        .await
        .token;
    let rude = card(json!([
        { "type": "text", "text": "Something rude" },
        { "type": "people", "label": "Losers", "ids": [c.s.bob] },
        { "type": "list", "items": [{ "type": "channel", "id": c.s.a_general }] },
    ]));
    let r = c.bot_posts(&bot, json!([rude])).await;
    let posted: BotMessageDto = r.json().await.unwrap();
    let r = c
        .post_json(
            &bob,
            "/v1/reports",
            &json!({
                "message": { "channel_id": c.s.a_general, "message_id": posted.id },
                "reason": "harassment",
            }),
        )
        .await;
    assert!(r.status().is_success(), "{}", r.status());
    let r = c
        .http
        .get(c.url(&format!("/v1/workspaces/{}/reports", c.s.ws_a)))
        .bearer_auth(&alice)
        .header("yapp-features", MODERATION)
        .send()
        .await
        .unwrap();
    let queue: ReportsResponse = r.json().await.unwrap();
    let kept = queue.groups[0].snapshot.as_ref().expect("what it said");
    assert_eq!(
        kept.body,
        "Who's in for Valorant?\n\nSomething rude\nLosers"
    );
    assert_eq!(
        (&kept.people[..], &kept.channels[..]),
        (&[c.s.bob][..], &[c.s.a_general][..])
    );
}

/// `message_cards.v2`: the blocks of a panel, and before each the words for an app without them.
#[sqlx::test(migrations = "./migrations")]
async fn a_chart_and_rows_reach_every_app(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let bot = c
        .bot_app(&alice, "com.example.builds", &["messages:write"], "")
        .await
        .token;
    let me: BotSelfDto = c.get(&bot, "/v1/bot/me").await.json().await.unwrap();
    assert!(me.features.iter().any(|f| f == MESSAGE_CARDS_2));
    let row = json!({ "id": "all", "title": "2 of 214 failed", "tone": "bad" });
    let chart = json!({ "type": "chart", "label": "Time", "unit": "s",
        "from": "2027-01-01T10:00:00Z", "every_seconds": 60,
        "series": [{ "name": "Tests", "values": [64, 58] }] });
    let sent = card(json!([{ "type": "rows", "rows": [row] }, chart]));
    let r = c.bot_posts(&bot, json!([sent])).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let posted: BotMessageDto = r.json().await.unwrap();
    let got: Value = serde_json::from_str(&c.history_text(&bob).await).unwrap();
    let shown = &got["messages"][0]["components"][0]["content"];
    let kinds: Vec<_> = (shown.as_array().unwrap().iter())
        .map(|node| (node["type"].as_str().unwrap(), node["stands_in"] == true))
        .collect();
    let expected = [
        ("text", true),
        ("rows", false),
        ("text", true),
        ("chart", false),
    ];
    assert_eq!(kinds, expected);
    assert_eq!(shown[0]["text"], "2 of 214 failed · bad");
    // What the bot read, sent back as it is, says all of it once.
    let back = serde_json::to_value(&posted.components).unwrap();
    let r = c.bot_edits(&bot, posted.id, back).await;
    assert_eq!(r.status(), StatusCode::OK);
    let again: BotMessageDto = r.json().await.unwrap();
    assert_eq!(again.components, posted.components);
    // Nothing to press gets in with a row.
    let button = json!({ "custom_id": "go", "label": "Go" });
    let row = json!({ "id": "a", "title": "Build", "button": button });
    let pressed = card(json!([{ "type": "rows", "rows": [row] }]));
    let r = c.bot_posts(&bot, json!([pressed])).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}
