//! Widgets (M3 slice 6, ADR-0016 section 8): a bot sets what its widget shows in a
//! channel as a checked tree of host components; people who can read the channel get it
//! and are told when it changes; its buttons send the bot interactions. Only a widget its
//! approved manifest declares, with `widgets`, where the bot may post.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/bot_gateway.rs"]
mod bot_ws;
#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use bot_ws::{ack, event, gateway};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, error_code, next_matching};
use yapp_domain::{ChannelId, MessageId};
use yapp_protocol::apps::InstallAppResponse;
use yapp_protocol::events::Event;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::interactions::{InteractResponse, InteractionAction, InteractionData};
use yapp_protocol::widgets::{WidgetDto, WidgetNode, WidgetsResponse};
use yapp_server::app::Config;
use yapp_server::apps::delivery::DeliveryConfig;
use yapp_server::apps::limits::Budget;

const POLL_WIDGET: &str =
    "[[widgets]]\nid = \"poll\"\nslot = \"channel.details\"\ntitle = \"Current poll\"\n";

fn quick() -> Config {
    Config {
        delivery: DeliveryConfig {
            poll: Duration::from_millis(50),
            development: true,
            ..DeliveryConfig::default()
        },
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

fn content() -> Value {
    json!([
        { "type": "heading", "text": "Lunch?" },
        { "type": "progress", "label": "Pizza", "value": 3, "max": 5 },
        { "type": "button", "custom_id": "vote:pizza", "label": "Pizza", "style": "primary" },
    ])
}

impl Ctx {
    async fn widget_app(&self, alice: &str, id: &str, scopes: &[&str]) -> InstallAppResponse {
        self.bot_app(alice, id, scopes, POLL_WIDGET).await
    }

    async fn set_widget(
        &self,
        bot_token: &str,
        channel: ChannelId,
        widget: &str,
        content: Value,
    ) -> reqwest::Response {
        self.http
            .put(self.url(&format!("/v1/bot/channels/{channel}/widgets/{widget}")))
            .bearer_auth(bot_token)
            .json(&json!({ "content": content }))
            .send()
            .await
            .unwrap()
    }

    async fn clear_widget(
        &self,
        bot_token: &str,
        channel: ChannelId,
        widget: &str,
    ) -> reqwest::Response {
        self.http
            .delete(self.url(&format!("/v1/bot/channels/{channel}/widgets/{widget}")))
            .bearer_auth(bot_token)
            .send()
            .await
            .unwrap()
    }

    async fn widgets(&self, token: &str, channel: ChannelId) -> reqwest::Response {
        self.get(token, &format!("/v1/channels/{channel}/widgets"))
            .await
    }

    async fn widget_list(&self, token: &str, channel: ChannelId) -> Vec<WidgetDto> {
        let r = self.widgets(token, channel).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<WidgetsResponse>().await.unwrap().widgets
    }

    async fn press(
        &self,
        token: &str,
        channel: ChannelId,
        installed: &InstallAppResponse,
        widget: &str,
        custom_id: &str,
    ) -> reqwest::Response {
        self.post_json(
            token,
            &format!("/v1/channels/{channel}/interactions"),
            &json!({ "type": "widget_button", "installation_id": installed.installation.id,
                     "widget_id": widget, "custom_id": custom_id }),
        )
        .await
    }
}

async fn changed(ws: &mut Ws) -> ChannelId {
    next_matching(ws, "widgets.changed", |f| match f {
        ServerFrame::WidgetsChanged { channel_id } => Some(channel_id),
        _ => None,
    })
    .await
}

async fn next_interaction(ws: &mut Ws) -> InteractionData {
    loop {
        let e = event(ws).await;
        ack(ws, e.delivery_id).await;
        if let Event::Interaction(data) = e.event {
            return data;
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_sets_its_widget_and_readers_see_it_change(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let poll = c.widget_app(&alice, "com.example.poll", &["widgets"]).await;
    let mut bobs = c.gateway(&bob).await;
    assert!(
        c.widget_list(&bob, c.s.a_general).await.is_empty(),
        "nothing set yet"
    );

    let r = c
        .set_widget(&poll.token, c.s.a_general, "poll", content())
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let set: WidgetDto = r.json().await.unwrap();
    assert_eq!(set.rev, 1);
    assert_eq!(changed(&mut bobs).await, c.s.a_general);
    let shown = c.widget_list(&bob, c.s.a_general).await;
    assert_eq!(shown.len(), 1);
    let w = &shown[0];
    assert_eq!(
        (
            w.widget_id.as_str(),
            w.title.as_str(),
            w.bot.username.as_str()
        ),
        ("poll", "Current poll", "poll-bot")
    );
    assert_eq!(w.installation_id, poll.installation.id);
    assert_eq!(w.content.len(), 3);
    assert!(matches!(&w.content[0], WidgetNode::Heading { text } if text == "Lunch?"));

    // Set again: replaced, its rev up by one.
    let r = c
        .set_widget(
            &poll.token,
            c.s.a_general,
            "poll",
            json!([{ "type": "divider" }]),
        )
        .await;
    assert_eq!(r.json::<WidgetDto>().await.unwrap().rev, 2);
    changed(&mut bobs).await;
    let shown = c.widget_list(&bob, c.s.a_general).await;
    assert_eq!(shown[0].content, vec![WidgetNode::Divider]);
    // Per channel: another channel has none.
    let other = yapp_server::testing::insert_channel(&c.pool, c.s.ws_a, "lunch", "public").await;
    assert!(c.widget_list(&bob, other).await.is_empty());

    // Cleared: gone, and readers told.
    let r = c.clear_widget(&poll.token, c.s.a_general, "poll").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    changed(&mut bobs).await;
    assert!(c.widget_list(&bob, c.s.a_general).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn only_a_declared_widget_with_its_scope_where_the_bot_may_post(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let poll = c.widget_app(&alice, "com.example.poll", &["widgets"]).await;
    // Not approved for `widgets` (a manifest can't declare widgets without it).
    let quiet = c
        .bot_app(&alice, "com.example.quiet", &["messages:write"], "")
        .await;

    let set = |token: &str, channel: ChannelId, widget: &'static str| {
        let token = token.to_owned();
        let c = &c;
        async move { c.set_widget(&token, channel, widget, content()).await }
    };
    let r = set(&quiet.token, c.s.a_general, "poll").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "missing_scope");
    // A widget the manifest doesn't declare.
    let r = set(&poll.token, c.s.a_general, "chart").await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // A private channel the bot wasn't added to; another workspace's channel.
    let r = set(&poll.token, c.s.a_private, "poll").await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = set(&poll.token, c.s.b_general, "poll").await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // A person's token isn't a bot's.
    let r = set(&alice, c.s.a_general, "poll").await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    let r = c.clear_widget(&poll.token, c.s.a_general, "chart").await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    // Set, then the installation disabled: readers no longer see it, nor may it set.
    let r = set(&poll.token, c.s.a_general, "poll").await;
    assert_eq!(r.status(), StatusCode::OK);
    c.act(&alice, poll.installation.id, "disable").await;
    assert!(c.widget_list(&alice, c.s.a_general).await.is_empty());
    let r = set(&poll.token, c.s.a_general, "poll").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "app_disabled");
    c.act(&alice, poll.installation.id, "enable").await;
    assert_eq!(c.widget_list(&alice, c.s.a_general).await.len(), 1);

    // Someone who can't read the channel learns nothing.
    let carol = c.login("carol").await;
    assert_eq!(
        c.widgets(&carol, c.s.a_general).await.status(),
        StatusCode::NOT_FOUND
    );
    // Uninstalled: its widgets go with it.
    let r = c
        .http
        .delete(c.url(&format!("/v1/installations/{}", poll.installation.id)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "uninstall: {}", r.status());
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM app_widgets")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn widget_content_is_checked_strictly(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let poll = c.widget_app(&alice, "com.example.poll", &["widgets"]).await;
    let bad = [
        json!([{ "type": "html", "html": "<script>alert(1)</script>" }]),
        json!([{ "type": "text", "text": "look\u{202E}here" }]),
        json!([{ "type": "heading", "text": "two\nlines" }]),
        json!([{ "type": "progress", "value": 6, "max": 5 }]),
        json!([{ "type": "list", "items": [{ "type": "list", "items": [
            { "type": "list", "items": [{ "type": "text", "text": "too deep" }] }] }] }]),
        json!(vec![json!({ "type": "divider" }); 65]),
        json!([{ "type": "button", "custom_id": "a b", "label": "Go" }]),
        json!([{ "type": "button", "custom_id": "x", "label": "A" },
               { "type": "button", "custom_id": "x", "label": "B" }]),
        json!([{ "type": "image", "url": "https://example.com/x.png" }]),
    ];
    for content in bad {
        let r = c
            .set_widget(&poll.token, c.s.a_general, "poll", content.clone())
            .await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{content}");
    }
    // Unknown fields of the request itself are refused too.
    let r = c
        .http
        .put(c.url(&format!("/v1/bot/channels/{}/widgets/poll", c.s.a_general)))
        .bearer_auth(&poll.token)
        .json(&json!({ "content": [], "script": "x" }))
        .send()
        .await
        .unwrap();
    assert!(r.status().is_client_error());
    let stored: i64 = sqlx::query_scalar("SELECT count(*) FROM app_widgets")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(stored, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_widget_button_reaches_its_bot_and_only_one_that_is_there(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let poll = c.widget_app(&alice, "com.example.poll", &["widgets"]).await;
    let mut bot = gateway(&c, &poll.token).await;
    let r = c
        .set_widget(&poll.token, c.s.a_general, "poll", content())
        .await;
    assert_eq!(r.status(), StatusCode::OK);

    let r = c
        .press(&bob, c.s.a_general, &poll, "poll", "vote:pizza")
        .await;
    assert_eq!(r.status(), StatusCode::ACCEPTED);
    let id = r.json::<InteractResponse>().await.unwrap().interaction_id;
    let got = next_interaction(&mut bot).await;
    assert_eq!(got.interaction_id, id);
    assert_eq!(
        got.action,
        InteractionAction::WidgetButton {
            widget_id: "poll".into(),
            custom_id: "vote:pizza".into(),
            row: None,
            private_only: false,
        }
    );
    assert_eq!(got.user.username, "bob");
    // The bot answers it (only to bob): the widgets scope is enough.
    let r = c
        .post_json(
            &poll.token,
            &format!("/v1/bot/interactions/{id}/answer"),
            &json!({ "body": "Counted", "ephemeral": true }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    // A widgets-only app may not post in the channel: that needs `messages:write`.
    let id = c
        .press(&bob, c.s.a_general, &poll, "poll", "vote:pizza")
        .await
        .json::<InteractResponse>()
        .await
        .unwrap()
        .interaction_id;
    let r = c
        .post_json(
            &poll.token,
            &format!("/v1/bot/interactions/{id}/answer"),
            &json!({ "body": "Counted, everyone" }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "missing_scope");
    // A bare acknowledgement is fine.
    let r = c
        .post_json(
            &poll.token,
            &format!("/v1/bot/interactions/{id}/answer"),
            &json!({}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    // And components in the channel need `commands`.
    let id = c
        .press(&bob, c.s.a_general, &poll, "poll", "vote:pizza")
        .await
        .json::<InteractResponse>()
        .await
        .unwrap()
        .interaction_id;
    let r = c
        .post_json(
            &poll.token,
            &format!("/v1/bot/interactions/{id}/answer"),
            &json!({ "body": "Vote again?", "components": [
                { "type": "button", "custom_id": "again", "label": "Again" }] }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "missing_scope");

    let status = |r: reqwest::Response| r.status();
    // A button the widget doesn't have; a widget not set in this channel; one not declared.
    assert_eq!(
        status(
            c.press(&bob, c.s.a_general, &poll, "poll", "vote:tacos")
                .await
        ),
        StatusCode::NOT_FOUND
    );
    let other = yapp_server::testing::insert_channel(&c.pool, c.s.ws_a, "lunch", "public").await;
    assert_eq!(
        status(c.press(&bob, other, &poll, "poll", "vote:pizza").await),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        status(
            c.press(&bob, c.s.a_general, &poll, "chart", "vote:pizza")
                .await
        ),
        StatusCode::NOT_FOUND
    );
    // Someone who can't post there.
    let carol = c.login("carol").await;
    assert_eq!(
        status(
            c.press(&carol, c.s.a_general, &poll, "poll", "vote:pizza")
                .await
        ),
        StatusCode::NOT_FOUND
    );
    // Cleared: its buttons go with it.
    c.clear_widget(&poll.token, c.s.a_general, "poll").await;
    assert_eq!(
        status(
            c.press(&bob, c.s.a_general, &poll, "poll", "vote:pizza")
                .await
        ),
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_widget_the_approved_manifest_no_longer_declares_is_gone(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let poll = c.widget_app(&alice, "com.example.poll", &["widgets"]).await;
    let r = c
        .set_widget(&poll.token, c.s.a_general, "poll", content())
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(c.widget_list(&bob, c.s.a_general).await.len(), 1);

    // 1.1.0 renames the widget; within the approved scopes, so it applies at once.
    let chart = "[[widgets]]\nid = \"chart\"\nslot = \"channel.details\"\ntitle = \"Chart\"\n";
    let r = c
        .upload(
            &alice,
            poll.installation.app_id,
            &app_support::manifest_for("com.example.poll", "1.1.0", &["widgets"], chart),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(
        c.widget_list(&bob, c.s.a_general).await.is_empty(),
        "not shown"
    );
    assert_eq!(
        c.press(&bob, c.s.a_general, &poll, "poll", "vote:pizza")
            .await
            .status(),
        StatusCode::NOT_FOUND,
        "not pressable"
    );
    assert_eq!(
        c.set_widget(&poll.token, c.s.a_general, "poll", content())
            .await
            .status(),
        StatusCode::NOT_FOUND,
        "nor settable"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn widgets_go_with_their_channel(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let poll = c.widget_app(&alice, "com.example.poll", &["widgets"]).await;
    // No API deletes a channel yet: the database's rule is what's tested.
    let lunch = yapp_server::testing::insert_channel(&c.pool, c.s.ws_a, "lunch", "public").await;
    let r = c.set_widget(&poll.token, lunch, "poll", content()).await;
    assert_eq!(r.status(), StatusCode::OK);
    sqlx::query("DELETE FROM channels WHERE id = $1")
        .bind(lunch.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM app_widgets")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

/// The wire has rows, presses on them and `take_there` (`panels.v1`); widgets have none.
#[sqlx::test(migrations = "./migrations")]
async fn what_only_panels_have_is_refused(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let poll = c.widget_app(&alice, "com.example.poll", &["widgets"]).await;
    let rows = json!([{ "type": "rows", "rows": [{ "id": "a", "title": "Ada" }] }]);
    let r = c.set_widget(&poll.token, c.s.a_general, "poll", rows).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);

    let button = json!([{ "type": "button", "custom_id": "in", "label": "In" }]);
    let r = c
        .set_widget(&poll.token, c.s.a_general, "poll", button)
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = c
        .post_json(
            &bob,
            &format!("/v1/channels/{}/interactions", c.s.a_general),
            &json!({ "type": "widget_button", "installation_id": poll.installation.id,
                     "widget_id": "poll", "custom_id": "in", "row": "a" }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    let id = c
        .press(&bob, c.s.a_general, &poll, "poll", "in")
        .await
        .json::<InteractResponse>()
        .await
        .unwrap()
        .interaction_id;
    let r = c
        .post_json(
            &poll.token,
            &format!("/v1/bot/interactions/{id}/answer"),
            &json!({ "body": "Here", "take_there": true }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

/// Where only some may use commands, a widget's button is no way around that. A button on a
/// message is: whoever posted it there put it before everyone.
#[sqlx::test(migrations = "./migrations")]
async fn a_widget_button_says_no_more_in_the_channel_than_a_command_would(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let scopes = ["widgets", "messages:write", "commands"];
    let poll = c.widget_app(&alice, "com.example.poll", &scopes).await;
    let mut bot = gateway(&c, &poll.token).await;
    let here = c.s.a_general;
    let r = c.set_widget(&poll.token, here, "poll", content()).await;
    assert_eq!(r.status(), StatusCode::OK);
    let asks = json!({ "client_message_id": MessageId::new(), "body": "Lunch?", "components": [
        { "type": "button", "custom_id": "yes", "label": "Yes" }] });
    let path = format!("/v1/bot/channels/{here}/messages");
    let r = c.post_json(&poll.token, &path, &asks).await;
    assert!(r.status().is_success(), "{}", r.text().await.unwrap());
    let message: Value = r.json().await.unwrap();
    sqlx::query("UPDATE channels SET limited = '{commands}'")
        .execute(&c.pool)
        .await
        .unwrap();
    let answer = async |r: reqwest::Response, body: Value| {
        assert_eq!(r.status(), StatusCode::ACCEPTED);
        let id = r.json::<InteractResponse>().await.unwrap().interaction_id;
        let path = format!("/v1/bot/interactions/{id}/answer");
        c.post_json(&poll.token, &path, &body).await
    };
    let private_only = async |bot: &mut Ws| match next_interaction(bot).await.action {
        InteractionAction::WidgetButton { private_only, .. } => private_only,
        other => panic!("{other:?}"),
    };

    let all = json!({ "body": "Counted, everyone" });
    let r = c.press(&bob, here, &poll, "poll", "vote:pizza").await;
    assert!(private_only(&mut bot).await);
    let r = answer(r, all.clone()).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "private_only");
    let r = c.press(&bob, here, &poll, "poll", "vote:pizza").await;
    assert!(private_only(&mut bot).await);
    let r = answer(r, json!({ "body": "Counted", "ephemeral": true })).await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = c.press(&alice, here, &poll, "poll", "vote:pizza").await;
    assert!(!private_only(&mut bot).await);
    assert_eq!(answer(r, all.clone()).await.status(), StatusCode::OK);

    let id = message["message"]["id"].as_str().or(message["id"].as_str());
    let press = json!({ "type": "button", "message_id": id.unwrap(), "custom_id": "yes" });
    let path = format!("/v1/channels/{here}/interactions");
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let r = c.post_json(&bob, &path, &press).await;
    assert_eq!(answer(r, all).await.status(), StatusCode::OK);
}
