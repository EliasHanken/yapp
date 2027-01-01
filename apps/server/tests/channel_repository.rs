//! A channel's repository on GitHub (docs/plans/2026-12-22-github-cards.md, "Numbers"; T89):
//! who may choose it and who hears of it, and that a number's title is asked for only when
//! someone wants to see it, only of a public one, and never past anyone's share. GitHub is a
//! stand-in on this machine.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/github.rs"]
mod github;
#[path = "support/mod.rs"]
mod support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use github::{FakeGitHub, Reply};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, next_matching};
use yapp_domain::ChannelId;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{AuditAction, AuditLogResponse, ListWorkspacesResponse};
use yapp_protocol::link_cards::{LinkCardDto, LinkCardKind, LinkCardState, NumberResponse};
use yapp_server::app::Config;
use yapp_server::link_cards::{LinkCards, LinkCardsConfig};
use yapp_server::testing::{add_member, insert_user};

const HOUR: Duration = Duration::from_secs(60 * 60);
const ASKED: &str = "/repos/acme/app/issues/7";

struct Chosen {
    c: Ctx,
    github: FakeGitHub,
}

impl std::ops::Deref for Chosen {
    type Target = Ctx;
    fn deref(&self) -> &Ctx {
        &self.c
    }
}

/// An issue as GitHub's API has it (the fields read).
fn issue(number: u32, title: &str) -> Value {
    json!({
        "number": number, "title": title, "state": "open", "assignees": [],
        "html_url": format!("https://github.com/Acme/App/issues/{number}"),
    })
}

/// A server whose stand-in has issue 7, and nothing chosen yet.
async fn server(pool: PgPool, change: impl FnOnce(&mut LinkCardsConfig)) -> Chosen {
    let github = FakeGitHub::start().await;
    github.reply(ASKED, Reply::ok(&issue(7, "The login is slow")));
    let mut config = LinkCardsConfig {
        api_url: github.url.clone(),
        every: Duration::from_millis(50),
        ..Default::default()
    };
    change(&mut config);
    let config = Config {
        link_cards: Some(Arc::new(LinkCards::new(config).unwrap())),
        ..Default::default()
    };
    let c = Ctx::with_config(pool, config).await;
    Chosen { c, github }
}

impl Chosen {
    async fn choose(&self, token: &str, ch: ChannelId, repository: Value) -> StatusCode {
        let url = self.url(&format!("/v1/channels/{ch}/repository"));
        let body = json!({ "repository": repository });
        let r = self.http.put(url).bearer_auth(token).json(&body).send();
        r.await.unwrap().status()
    }

    /// What `#number` in `ch` is.
    async fn number(&self, token: &str, ch: ChannelId, number: &str) -> Option<LinkCardDto> {
        let path = format!("/v1/channels/{ch}/repository/{number}");
        let r = self.get(token, &path).await;
        assert_eq!(r.status(), StatusCode::OK, "{number}");
        r.json::<NumberResponse>().await.unwrap().card
    }

    /// The repository `ch` has in the list `token` gets.
    async fn listed(&self, token: &str, ch: ChannelId) -> Option<String> {
        let r = self.get(token, "/v1/workspaces").await;
        let list: ListWorkspacesResponse = r.json().await.unwrap();
        let mut channels = list.workspaces.into_iter().flat_map(|w| w.channels);
        channels
            .find(|c| c.id == ch)
            .expect("a channel they see")
            .repository
    }

    async fn say(&self, token: &str, ch: ChannelId, text: &str) {
        let body = json!({ "client_message_id": uuid::Uuid::now_v7(), "body": text });
        assert_eq!(
            self.post(token, ch, body).await.status(),
            StatusCode::CREATED
        );
    }

    async fn log(&self, token: &str) -> Vec<String> {
        let path = format!("/v1/workspaces/{}/audit", self.s.ws_a);
        let log: AuditLogResponse = self.get(token, &path).await.json().await.unwrap();
        (log.entries.into_iter())
            .filter(|e| e.action == AuditAction::ChannelRepositoryChanged)
            .map(|e| e.detail)
            .collect()
    }
}

// ---- choosing one ------------------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn whoever_manages_webhooks_chooses_a_channels_repository(pool: PgPool) {
    let c = server(pool, |_| {}).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut reader = c.gateway_with(&bob, &["directory.v1"]).await;
    let ch = c.s.a_general;
    assert_eq!(c.listed(&bob, ch).await, None);

    let page = json!("https://github.com/Acme/App");
    assert_eq!(c.choose(&alice, ch, page).await, StatusCode::NO_CONTENT);
    next_matching(&mut reader, "directory.changed", |f| {
        matches!(f, ServerFrame::DirectoryChanged).then_some(())
    })
    .await;
    assert_eq!(c.listed(&bob, ch).await.as_deref(), Some("Acme/App"));

    // Again changes nothing; another takes its place; and none is none.
    for repository in [json!("Acme/App"), json!("acme/site"), Value::Null] {
        let chosen = c.choose(&alice, ch, repository).await;
        assert_eq!(chosen, StatusCode::NO_CONTENT);
    }
    assert_eq!(c.listed(&bob, ch).await, None);
    assert_eq!(
        c.log(&alice).await,
        [
            "#general to none",
            "#general to acme/site",
            "#general to Acme/App"
        ]
    );
    assert!(c.github.asked().is_empty(), "choosing asks nobody");
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_else_chooses_and_only_readers_hear_of_it(pool: PgPool) {
    let c = server(pool, |_| {}).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let (open, private) = (c.s.a_general, c.s.a_private);
    let app = || json!("acme/app");
    assert_eq!(c.choose(&bob, open, app()).await, StatusCode::FORBIDDEN);
    // As for a channel that doesn't exist.
    for (who, ch) in [
        (&bob, private),
        (&carol, open),
        (&carol, private),
        (&alice, ChannelId::new()),
    ] {
        assert_eq!(c.choose(who, ch, app()).await, StatusCode::NOT_FOUND);
        let path = format!("/v1/channels/{ch}/repository/7");
        assert_eq!(c.get(who, &path).await.status(), StatusCode::NOT_FOUND);
    }
    for wrong in ["", "app", "acme/app/pull/7", "https://evil.example/a/b"] {
        let chosen = c.choose(&alice, open, json!(wrong)).await;
        assert_eq!(chosen, StatusCode::BAD_REQUEST, "{wrong}");
    }
    let chosen = c.choose(&alice, private, app()).await;
    assert_eq!(chosen, StatusCode::NO_CONTENT);

    // An admin who isn't in the private channel doesn't read there which one it has.
    let hash = yapp_server::auth::hash_password(support::PW).unwrap();
    let dana = insert_user(&c.pool, "dana", &hash).await;
    add_member(&c.pool, c.s.ws_a, dana, "admin").await;
    let dana = c.login("dana").await;
    assert_eq!(c.log(&dana).await, Vec::<String>::new());
    assert_eq!(c.log(&alice).await.len(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_conversation_has_no_repository(pool: PgPool) {
    let c = server(pool, |_| {}).await;
    let alice = c.login("alice").await;
    let r = c
        .post_json(&alice, "/v1/dms", &json!({ "user_ids": [c.s.bob] }))
        .await;
    let dm: Value = r.json().await.unwrap();
    let dm: ChannelId = serde_json::from_value(dm["direct"]["id"].clone()).unwrap();
    let chosen = c.choose(&alice, dm, json!("acme/app")).await;
    assert_eq!(chosen, StatusCode::BAD_REQUEST);
    assert_eq!(c.number(&alice, dm, "7").await, None);
}

// ---- what a number is --------------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn a_number_says_what_it_leads_to_when_someone_wants_to_know(pool: PgPool) {
    let c = server(pool, |_| {}).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    assert_eq!(c.number(&bob, ch, "7").await, None, "none was chosen");
    c.choose(&alice, ch, json!("Acme/App")).await;
    c.say(&alice, ch, "#7 is next").await;
    assert!(c.github.asked().is_empty(), "writing one asks nobody");

    let card = c.number(&bob, ch, "7").await.expect("its title");
    assert_eq!(card.title, "The login is slow");
    assert_eq!(
        (card.kind, card.state),
        (LinkCardKind::Issue, LinkCardState::Open)
    );
    // The answer is good for everyone here for a while, and GitHub learns of nobody.
    assert_eq!(c.number(&alice, ch, "7").await, Some(card));
    assert_eq!(c.github.asked(), [ASKED]);
    assert!(!c.github.headers()[0].contains_key("authorization"));
    // It isn't a card on the message.
    let r = c.get(&bob, &format!("/v1/channels/{ch}/messages")).await;
    let history: Value = r.json().await.unwrap();
    assert_eq!(history["messages"][0]["link_cards"], json!([]));
}

#[sqlx::test(migrations = "./migrations")]
async fn one_that_isnt_there_and_one_that_isnt_public_look_the_same(pool: PgPool) {
    let c = server(pool, |_| {}).await;
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    c.choose(&alice, ch, json!("acme/app")).await;
    assert_eq!(c.number(&alice, ch, "8").await, None);
    c.choose(&alice, ch, json!("acme/secret")).await;
    assert_eq!(c.number(&alice, ch, "7").await, None);
    // Once each, however often someone looks.
    assert_eq!(c.number(&alice, ch, "7").await, None);
    assert_eq!(
        c.github.asked(),
        ["/repos/acme/app/issues/8", "/repos/acme/secret/issues/7"]
    );
    for wrong in ["0", "-1", "x", "4294967296"] {
        let path = format!("/v1/channels/{ch}/repository/{wrong}");
        assert_eq!(c.get(&alice, &path).await.status(), StatusCode::NOT_FOUND);
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_number_asks_nothing_where_cards_are_off(pool: PgPool) {
    let c = server(pool, |_| {}).await;
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    c.choose(&alice, ch, json!("acme/app")).await;
    assert!(c.number(&alice, ch, "7").await.is_some());
    let switch = c.url(&format!("/v1/workspaces/{}/link-cards", c.s.ws_a));
    let off = c.http.put(switch).bearer_auth(&alice);
    let off = off.json(&json!({ "enabled": false })).send().await.unwrap();
    assert_eq!(off.status(), StatusCode::OK);
    assert_eq!(c.number(&alice, ch, "7").await, None, "nor what it knew");
    assert_eq!(c.number(&alice, ch, "8").await, None);
    assert_eq!(c.github.asked(), [ASKED]);
    let kept = c.listed(&alice, ch).await;
    assert_eq!(kept.as_deref(), Some("acme/app"), "the numbers stay links");
}

#[sqlx::test(migrations = "./migrations")]
async fn looking_at_numbers_has_a_share_of_its_own(pool: PgPool) {
    let c = server(pool, |config| config.numbers_per_person = (1, HOUR)).await;
    c.github.pull(412, "Make the login faster", "open");
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    c.choose(&alice, ch, json!("acme/app")).await;
    assert!(c.number(&alice, ch, "7").await.is_some());
    let asked_at = Instant::now();
    assert_eq!(c.number(&alice, ch, "8").await, None);
    assert!(
        asked_at.elapsed() < Duration::from_secs(5),
        "said at once, not waited out"
    );
    assert_eq!(c.github.asked().len(), 1);
    // A new link has its own.
    c.say(&alice, ch, "https://github.com/acme/app/pull/412")
        .await;
    c.github.until_asked(2).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_number_github_didnt_answer_about_isnt_tried_by_itself(pool: PgPool) {
    let c = server(pool, |config| config.per_hour = 10).await;
    let broken = Reply::status(StatusCode::BAD_GATEWAY);
    c.github.reply(ASKED, broken);
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    c.choose(&alice, ch, json!("acme/app")).await;
    assert_eq!(c.number(&alice, ch, "7").await, None);
    let waiting: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM github_items WHERE wanted_at IS NOT NULL OR wanted_by IS NOT NULL",
    )
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(waiting, 0, "nor is it kept who wanted to know");
    // The next one to look asks again. When GitHub has had enough, nobody waits for it.
    let used_up = Reply::status(StatusCode::FORBIDDEN).with("retry-after", 60);
    c.github.reply(ASKED, used_up);
    assert_eq!(c.number(&alice, ch, "7").await, None);
    let asked_at = Instant::now();
    assert_eq!(c.number(&alice, ch, "9").await, None);
    assert!(asked_at.elapsed() < Duration::from_secs(5));
    assert_eq!(c.github.asked(), [ASKED, ASKED]);
}
