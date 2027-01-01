//! Link cards (docs/plans/2026-12-22-github-cards.md, slices 1 and 2; T89): a link to a
//! public pull request, issue or run gets a card its channel's readers see and nobody
//! else learns of. The server asks only GitHub (here a stand-in on this machine), only
//! what it built from checked parts, once however many messages link to an item, and no
//! more than GitHub's hourly count and each person's share allow.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod apps;
#[path = "support/github.rs"]
mod github;
#[path = "support/mod.rs"]
mod support;

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use github::{FakeGitHub, Reply, pull};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, next_matching};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, MessageId, WorkspaceId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{
    AuditAction, AuditLogResponse, HistoryResponse, MessageDto, OpenDirectResponse,
    ThreadPageResponse,
};
use yapp_protocol::link_cards::{LinkCardDto, LinkCardKind, LinkCardState, LinkCardsChange};
use yapp_protocol::version::{LINK_CARDS, THREADS, YOUTUBE_CARDS};
use yapp_server::app::Config;
use yapp_server::link_cards::{LinkCards, LinkCardsConfig};

const QUIET: Duration = Duration::from_millis(400);
const HOUR: Duration = Duration::from_secs(60 * 60);
const PULL: &str = "https://github.com/acme/app/pull/412";
const ASKED: &str = "/repos/acme/app/pulls/412";

struct Linked {
    c: Ctx,
    github: FakeGitHub,
}

impl std::ops::Deref for Linked {
    type Target = Ctx;
    fn deref(&self) -> &Ctx {
        &self.c
    }
}

/// A server with link cards, asking a stand-in that has pull request 412.
async fn linked(pool: PgPool) -> Linked {
    linked_with(pool, |_| {}).await
}

async fn linked_with(pool: PgPool, change: impl FnOnce(&mut LinkCardsConfig)) -> Linked {
    let github = FakeGitHub::start().await;
    github.pull(412, "Make the login faster", "open");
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
    Linked { c, github }
}

impl Linked {
    async fn say(&self, token: &str, ch: ChannelId, text: &str) -> MessageDto {
        self.say_in(token, ch, json!({ "body": text })).await
    }

    async fn say_in(&self, token: &str, ch: ChannelId, mut body: Value) -> MessageDto {
        body["client_message_id"] = json!(uuid::Uuid::now_v7());
        let r = self.post(token, ch, body).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn edit(&self, token: &str, ch: ChannelId, m: MessageId, text: &str) {
        let r = self
            .http
            .patch(self.url(&format!("/v1/channels/{ch}/messages/{m}")))
            .bearer_auth(token)
            .json(&json!({ "body": text }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
    }

    async fn delete(&self, token: &str, ch: ChannelId, m: MessageId) {
        let url = self.url(&format!("/v1/channels/{ch}/messages/{m}"));
        let r = self.http.delete(url).bearer_auth(token).send().await;
        assert!(r.unwrap().status().is_success());
    }

    async fn put(&self, token: &str, path: &str, body: Value) -> reqwest::Response {
        let req = self.http.put(self.url(path)).bearer_auth(token);
        req.json(&body).send().await.unwrap()
    }

    async fn hide(&self, token: &str, ch: ChannelId, m: MessageId) -> reqwest::Response {
        let path = format!("/v1/channels/{ch}/messages/{m}/link-cards/hidden");
        self.put(token, &path, json!({})).await
    }

    async fn switch(&self, token: &str, ws: WorkspaceId, on: bool) -> reqwest::Response {
        let path = format!("/v1/workspaces/{ws}/link-cards");
        self.put(token, &path, json!({ "enabled": on })).await
    }

    async fn refresh(&self, token: &str, ch: ChannelId) -> StatusCode {
        let path = format!("/v1/channels/{ch}/link-cards/refresh");
        self.post_json(token, &path, &json!({})).await.status()
    }

    /// The newest message in `ch`, as its history has it.
    async fn newest(&self, token: &str, ch: ChannelId) -> MessageDto {
        let r = self
            .get(token, &format!("/v1/channels/{ch}/messages"))
            .await;
        let h: HistoryResponse = r.json().await.unwrap();
        h.messages.into_iter().next_back().unwrap()
    }

    /// Every answer was this long ago.
    async fn time_passes(&self, hours: i32) {
        sqlx::query("UPDATE github_items SET looked_at = looked_at - make_interval(hours => $1)")
            .bind(hours)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    /// Wait until `times` items are written down as not answered once, with the next try to
    /// come. That's after GitHub was asked (`until_asked`).
    async fn until_unanswered(&self, times: i64) {
        let sql = "SELECT count(*) FROM github_items WHERE failures = 1 AND wanted_at > now()";
        self.until_counted(sql, times).await;
    }

    /// Wait until no message links to anything: that's written down after an edit or a
    /// deletion was answered.
    async fn until_unlinked(&self) {
        let sql = "SELECT count(*) FROM message_links";
        self.until_counted(sql, 0).await;
    }

    /// Wait until `sql` counts `count`, however slow the machine is.
    async fn until_counted(&self, sql: &'static str, count: i64) {
        let give_up = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let counted: i64 = sqlx::query_scalar(sql).fetch_one(&self.pool).await.unwrap();
            if counted == count {
                return;
            }
            assert!(
                tokio::time::Instant::now() < give_up,
                "{counted}, not {count}: {sql}"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

async fn changed(ws: &mut Ws) -> LinkCardsChange {
    next_matching(ws, "link_card.changed", |f| match f {
        ServerFrame::LinkCardChanged(change) => Some(change),
        _ => None,
    })
    .await
}

/// The next edited message, as its channel's readers hear of it.
async fn updated(ws: &mut Ws) -> MessageDto {
    next_matching(ws, "message.updated", |f| match f {
        ServerFrame::MessageUpdated { message } => Some(message),
        _ => None,
    })
    .await
}

/// No news of cards comes for a while. Where GitHub is to be asked, wait for that first
/// (`until_asked`): a busy machine may take longer than this.
async fn quiet(ws: &mut Ws) {
    let until = tokio::time::Instant::now() + QUIET;
    while let Ok(Some(Ok(Message::Text(t)))) = tokio::time::timeout_at(until, ws.next()).await {
        assert!(!t.contains("link_card.changed"), "unexpected {t}");
    }
}

fn only(cards: &[LinkCardDto]) -> &LinkCardDto {
    let [card] = cards else {
        panic!("one card, not {cards:?}");
    };
    card
}

// ---- a link gets its card ----------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn a_linked_pull_request_gets_a_card_after_the_message(pool: PgPool) {
    let c = linked(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut reader = c.gateway(&bob).await;
    let said = c
        .say(&alice, c.s.a_general, &format!("have a look? {PULL}/files"))
        .await;
    assert_eq!(said.link_cards, None, "the message doesn't wait for it");
    let change = changed(&mut reader).await;
    assert_eq!(
        (change.channel_id, change.message_id),
        (c.s.a_general, said.id)
    );
    assert!(change.rev > said.rev);
    let card = only(&change.cards);
    assert_eq!(card.kind, LinkCardKind::PullRequest);
    assert_eq!(card.state, LinkCardState::Open);
    assert_eq!(card.title, "Make the login faster");
    assert_eq!((card.repo.as_str(), card.number), ("acme/app", 412));
    assert_eq!(card.url, PULL);

    let held = c.newest(&bob, c.s.a_general).await;
    assert_eq!(held.rev, change.rev);
    assert_eq!(held.link_cards, Some(change.cards));
    assert!(held.edited_at.is_none(), "nobody edited it");

    // Asked once, of what was built from the link's parts, and saying nothing of anyone.
    assert_eq!(c.github.asked(), [ASKED]);
    let headers = &c.github.headers()[0];
    assert_eq!(headers["user-agent"], "yapp-server");
    for private in ["authorization", "cookie", "referer", "x-forwarded-for"] {
        assert!(!headers.contains_key(private), "{private}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_workspace_asks_about_an_item_once_whoever_links_to_it(pool: PgPool) {
    let c = linked(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut ws = c.gateway(&bob).await;
    c.say(&alice, c.s.a_general, PULL).await;
    let first = changed(&mut ws).await;
    // Someone else, with other capitals: the answer is there already.
    let again = "https://github.com/ACME/App/pull/412#issuecomment-1";
    c.say(&bob, c.s.a_general, again).await;
    let second = changed(&mut ws).await;
    assert_eq!(second.cards, first.cards);
    assert_eq!(c.github.asked().len(), 1);
    let items = "SELECT count(*) FROM github_items";
    let items: i64 = sqlx::query_scalar(items).fetch_one(&c.pool).await.unwrap();
    assert_eq!(items, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_workspace_learns_nothing_of_what_another_links_to(pool: PgPool) {
    let c = linked(pool).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    let mut a = c.gateway(&alice).await;
    let mut b = c.gateway(&carol).await;
    c.say(&alice, c.s.a_general, PULL).await;
    let first = changed(&mut a).await;
    c.github.pull(412, "Make the login faster", "merged");
    c.say(&carol, c.s.b_general, PULL).await;
    // Asked for itself: not the answer the other one has, nor its time.
    let theirs = changed(&mut b).await;
    assert_eq!(only(&theirs.cards).state, LinkCardState::Merged);
    assert_eq!(c.github.asked().len(), 2);
    // And its news isn't the other's.
    quiet(&mut a).await;
    let held = c.newest(&alice, c.s.a_general).await;
    assert_eq!(held.link_cards, Some(first.cards));
    assert_eq!(held.rev, first.rev);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_mistyped_or_private_link_stays_a_link_and_is_asked_about_once_a_day(pool: PgPool) {
    let c = linked(pool).await;
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    let gone = "https://github.com/acme/secret/issues/9";
    c.say(&alice, c.s.a_general, gone).await;
    c.github.until_asked(1).await;
    quiet(&mut ws).await;
    c.say(&alice, c.s.a_general, gone).await;
    quiet(&mut ws).await;
    assert_eq!(c.github.asked(), ["/repos/acme/secret/issues/9"]);
    let held = c.newest(&alice, c.s.a_general).await;
    assert_eq!(held.link_cards, Some(vec![]), "none, and no word why");
    c.time_passes(3).await;
    c.say(&alice, c.s.a_general, gone).await;
    c.refresh(&alice, c.s.a_general).await;
    quiet(&mut ws).await;
    assert_eq!(c.github.asked().len(), 1);
    c.time_passes(24).await;
    c.refresh(&alice, c.s.a_general).await;
    c.github.until_asked(2).await;
    quiet(&mut ws).await;
    assert_eq!(c.github.asked().len(), 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_reply_in_a_thread_has_its_card_there(pool: PgPool) {
    let c = linked(pool).await;
    let alice = c.login("alice").await;
    let mut new = c.gateway_with(&alice, &[THREADS]).await;
    let mut old = c.gateway(&alice).await;
    let root = c.say(&alice, c.s.a_general, "about the login").await;
    let body = json!({ "body": PULL, "thread_root": root.id });
    let reply = c.say_in(&alice, c.s.a_general, body).await;
    let change = changed(&mut new).await;
    assert_eq!(change.message_id, reply.id);
    // An app from before threads never hears of a reply it doesn't know.
    quiet(&mut old).await;
    let path = format!(
        "/v1/channels/{}/threads/{}/messages",
        c.s.a_general, root.id
    );
    let page: ThreadPageResponse = c.get(&alice, &path).await.json().await.unwrap();
    assert_eq!(page.root.link_cards, Some(vec![]));
    assert_eq!(page.messages[0].link_cards, Some(change.cards));
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_that_was_away_gets_the_cards_it_missed(pool: PgPool) {
    let c = linked(pool).await;
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    let said = c.say(&alice, c.s.a_general, PULL).await;
    changed(&mut ws).await;
    let ch = c.s.a_general;
    // It holds the message, from before the card.
    let mut back = c
        .gateway_resuming(
            &alice,
            &["resume.v1"],
            [(ch, said.seq.unwrap())].into(),
            [(ch, 0)].into(),
        )
        .await;
    let missed = updated(&mut back).await;
    assert_eq!(only(&missed.link_cards.unwrap()).number, 412);
}

// ---- the text changes, the message goes ----------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn an_edit_changes_the_cards_with_the_links(pool: PgPool) {
    let c = linked(pool).await;
    c.github.pull(413, "Another", "merged");
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    let ch = c.s.a_general;
    let m = c.say(&alice, ch, "nothing yet").await.id;
    c.edit(&alice, ch, m, PULL).await;
    assert_eq!(only(&changed(&mut ws).await.cards).number, 412);
    let both = format!("https://github.com/acme/app/pull/413 {PULL}");
    c.edit(&alice, ch, m, &both).await;
    // The one known at once, then both in the links' order.
    let numbers = async |ws: &mut Ws| {
        let cards = changed(ws).await.cards;
        cards.iter().map(|c| c.number).collect::<Vec<_>>()
    };
    assert_eq!(numbers(&mut ws).await, [413, 412]);
    // One that's left stays, and one that goes is gone with the edit itself.
    c.edit(&alice, ch, m, PULL).await;
    let left = updated(&mut ws).await;
    assert_eq!(only(&left.link_cards.unwrap()).number, 412);
    c.edit(&alice, ch, m, "never mind").await;
    assert_eq!(updated(&mut ws).await.link_cards, Some(vec![]));
    c.until_unlinked().await;
    quiet(&mut ws).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_link_taken_out_unnoticed_takes_its_card_along(pool: PgPool) {
    let c = linked(pool).await;
    c.github.pull(413, "Another", "open");
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    let ch = c.s.a_general;
    let both = format!("{PULL} https://github.com/acme/app/pull/413");
    let m = c.say(&alice, ch, &both).await.id;
    while changed(&mut ws).await.cards.len() < 2 {}
    // The server stopped between the edit and reading its links.
    sqlx::query("UPDATE messages SET body = $2 WHERE id = $1")
        .bind(m.as_uuid())
        .bind(PULL)
        .execute(&c.pool)
        .await
        .unwrap();
    let held = c.newest(&alice, ch).await.link_cards.unwrap();
    assert_eq!(only(&held).number, 412);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_deleted_message_leaves_no_card_and_no_link(pool: PgPool) {
    let c = linked(pool).await;
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    let ch = c.s.a_general;
    let m = c.say(&alice, ch, PULL).await.id;
    changed(&mut ws).await;
    c.delete(&alice, ch, m).await;
    c.until_unlinked().await;
    quiet(&mut ws).await;
    let history = c.newest(&alice, ch).await;
    assert!(history.deleted);
    assert_eq!(history.link_cards, Some(vec![]));
}

// ---- who learns of a card ------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn someone_who_cant_read_the_channel_learns_nothing(pool: PgPool) {
    let c = linked(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let mut alices = c.gateway(&alice).await;
    let mut bobs = c.gateway(&bob).await;
    let mut carols = c.gateway(&carol).await;
    let ch = c.s.a_private;
    let m = c.say(&alice, ch, PULL).await.id;
    changed(&mut alices).await;
    quiet(&mut bobs).await;
    quiet(&mut carols).await;
    let nowhere = ChannelId::new();
    for who in [&bob, &carol] {
        // The same answers as for a channel and a message that don't exist.
        assert_eq!(c.refresh(who, ch).await, StatusCode::NOT_FOUND);
        assert_eq!(c.refresh(who, nowhere).await, StatusCode::NOT_FOUND);
        assert_eq!(c.hide(who, ch, m).await.status(), StatusCode::NOT_FOUND);
        let path = format!("/v1/channels/{ch}/messages");
        assert_eq!(c.get(who, &path).await.status(), StatusCode::NOT_FOUND);
    }
    let r = c.switch(&carol, c.s.ws_a, false).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // Through a channel they do read, the message isn't found either.
    let r = c.hide(&bob, c.s.a_general, m).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn bots_search_and_conversations_have_no_cards(pool: PgPool) {
    let c = linked(pool).await;
    let alice = c.login("alice").await;
    let app = c
        .bot_app(&alice, "com.example.poll", &apps::SCOPES, "")
        .await;
    let mut ws = c.gateway(&alice).await;
    let ch = c.s.a_general;
    c.say(&alice, ch, PULL).await;
    changed(&mut ws).await;
    let bots = c
        .get(
            app.token.as_str(),
            &format!("/v1/bot/channels/{ch}/messages"),
        )
        .await;
    assert_eq!(bots.status(), StatusCode::OK);
    let found = c.get(&alice, "/v1/search?q=github").await;
    for answer in [bots, found] {
        let text = answer.text().await.unwrap();
        assert!(text.contains(PULL), "the message is there");
        assert!(!text.contains("link_cards") && !text.contains("Make the login"));
    }

    // What a bot links to isn't asked about: its text says what it has to say.
    let body = json!({
        "client_message_id": uuid::Uuid::now_v7(),
        "body": "https://github.com/acme/app/pull/1",
    });
    let path = format!("/v1/bot/channels/{ch}/messages");
    let r = c.post_json(app.token.as_str(), &path, &body).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    // Nor what's said in a conversation.
    let r = c
        .post_json(&alice, "/v1/dms", &json!({ "user_ids": [c.s.bob] }))
        .await;
    assert!(r.status().is_success(), "{}", r.status());
    let dm = r.json::<OpenDirectResponse>().await.unwrap().direct.id;
    c.say(&alice, dm, "https://github.com/acme/app/pull/2")
        .await;
    quiet(&mut ws).await;
    assert_eq!(c.github.asked(), [ASKED]);
    assert_eq!(c.newest(&alice, dm).await.link_cards, None);
}

// ---- what goes by a name ---------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn commits_releases_and_lines_of_files_get_cards(pool: PgPool) {
    let c = linked(pool).await;
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    let commit = json!({
        "sha": "1a2b3c4d5e6f7a8b9c0d1a2b3c4d5e6f7a8b9c0d",
        "html_url": "https://github.com/acme/app/commit/1a2b3c4d5e6f7a8b9c0d1a2b3c4d5e6f7a8b9c0d",
        "commit": {"message": "Make the login faster\n\nMore."}, "author": {"login": "ada"},
    });
    let release = json!({
        "tag_name": "v1.2.0", "name": "Faster login", "prerelease": true,
        "html_url": "https://github.com/acme/app/releases/tag/v1.2.0",
        "author": {"login": "ada"},
    });
    // "one\ntwo\nthree\n"
    let file = json!({
        "html_url": "https://github.com/acme/app/blob/main/src/a.rs",
        "content": "b25lCnR3bwp0\naHJlZQo=\n", "encoding": "base64",
    });
    let asked = [
        "/repos/acme/app/commits/1a2b3c4?per_page=1",
        "/repos/acme/app/releases/tags/v1.2.0",
        "/repos/acme/app/contents/src/a.rs?ref=main",
    ];
    for (path, answer) in asked.iter().zip([commit, release, file]) {
        c.github.reply(path, Reply::ok(&answer));
    }
    let mut ws = c.gateway(&alice).await;
    let page = "https://github.com/acme/app";
    let text =
        format!("{page}/commit/1a2b3c4 {page}/releases/tag/v1.2.0 {page}/blob/main/src/a.rs#L2-L3");
    c.say(&alice, ch, &text).await;
    let cards = loop {
        let change = changed(&mut ws).await;
        if change.cards.len() == 3 {
            break change.cards;
        }
    };
    assert_eq!(c.github.asked(), asked);
    let kinds: Vec<_> = cards.iter().map(|c| c.kind).collect();
    let (commit, release, file) = (
        LinkCardKind::Commit,
        LinkCardKind::Release,
        LinkCardKind::File,
    );
    assert_eq!(kinds, [commit, release, file]);
    assert_eq!(cards[0].title, "Make the login faster");
    assert_eq!(cards[1].state, LinkCardState::PreRelease);
    let lines = cards[2].lines.as_ref().expect("its lines");
    assert_eq!(lines.text, ["two", "three"]);
    // Read again as they're held.
    assert_eq!(c.newest(&alice, ch).await.link_cards, Some(cards));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_commit_of_a_renamed_repository_is_found_only_by_its_own_name(pool: PgPool) {
    let c = linked(pool).await;
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    let api = c.github.url.clone();
    let there = "/repositories/77/commits/1a2b3c4?per_page=1";
    let sha = "1a2b3c4d5e6f7a8b9c0d1a2b3c4d5e6f7a8b9c0d";
    c.github.reply(
        there,
        Reply::ok(&json!({
            "sha": sha, "html_url": format!("https://github.com/acme/app/commit/{sha}"),
            "commit": {"message": "Renamed"}, "author": null,
        })),
    );
    for (old, to) in [
        ("1a2b3c4", there.to_owned()),
        ("2222222", there.to_owned()),
        (
            "3333333",
            "/repositories/77/commits/../../../user".to_owned(),
        ),
    ] {
        let path = format!("/repos/old/name/commits/{old}?per_page=1");
        c.github.reply(&path, Reply::moved(format!("{api}{to}")));
    }
    let say = async |id: &str| {
        let link = format!("https://github.com/old/name/commit/{id}");
        c.say(&alice, c.s.a_general, &link).await;
    };
    say("1a2b3c4").await;
    assert_eq!(only(&changed(&mut ws).await.cards).repo, "acme/app");
    assert_eq!(c.github.asked().len(), 2);
    for (id, asked) in [("2222222", 3), ("3333333", 4)] {
        say(id).await;
        c.github.until_asked(asked).await;
        quiet(&mut ws).await;
        assert_eq!(c.github.asked().len(), asked, "not followed");
    }
}

// ---- what the server may ask -----------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn only_githubs_own_way_to_a_renamed_repository_is_followed(pool: PgPool) {
    let c = linked(pool).await;
    let elsewhere = FakeGitHub::start().await;
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    let ch = c.s.a_general;
    let old = |n: u32| format!("/repos/old/name/pulls/{n}");
    let api = c.github.url.clone();
    c.github.reply(
        &old(1),
        Reply::moved(format!("{api}/repositories/77/pulls/1")),
    );
    let renamed = Reply::ok(&pull("acme/app", 1, "Renamed", "open"));
    c.github.reply("/repositories/77/pulls/1", renamed);
    c.say(&alice, ch, "https://github.com/old/name/pull/1")
        .await;
    let cards = changed(&mut ws).await.cards;
    assert_eq!(only(&cards).repo, "acme/app", "its name now");
    assert_eq!(c.github.asked().len(), 2);

    // Anywhere else, or a second time, isn't.
    let there = &elsewhere.url;
    let to = [
        format!("{there}/repositories/77/pulls/1"),
        format!("{api}/repositories/77/pulls/1/../../../../user"),
        format!("{api}/repositories/77/issues/1"),
        format!("{api}/repos/acme/app/pulls/412"),
        format!(
            "{api}@{}/repositories/77/pulls/1",
            &there["http://".len()..]
        ),
        "//repositories/77/pulls/1".to_owned(),
    ];
    for (n, to) in (2u32..).zip(to) {
        c.github.reply(&old(n), Reply::moved(to));
        let before = c.github.asked().len();
        c.say(&alice, ch, &format!("https://github.com/old/name/pull/{n}"))
            .await;
        c.github.until_asked(before + 1).await;
        quiet(&mut ws).await;
        assert_eq!(c.github.asked()[before..], [old(n)]);
    }
    let loops = Reply::moved(format!("{api}/repositories/78/pulls/9"));
    c.github.reply(&old(9), loops.clone());
    c.github.reply("/repositories/78/pulls/9", loops);
    let before = c.github.asked().len();
    c.say(&alice, ch, "https://github.com/old/name/pull/9")
        .await;
    c.github.until_asked(before + 2).await;
    quiet(&mut ws).await;
    assert_eq!(c.github.asked().len() - before, 2, "once, then no more");
    assert!(elsewhere.asked().is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn a_broken_or_endless_answer_is_no_card(pool: PgPool) {
    let c = linked(pool).await;
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    let mut long = pull("acme/app", 1, "Long", "open");
    long["body"] = "x".repeat(1024 * 1024).into();
    let replies = [
        Reply::ok(&long),
        Reply::status(StatusCode::INTERNAL_SERVER_ERROR),
        Reply(StatusCode::OK, vec![], "<html>".into()),
    ];
    for (n, reply) in (1u32..).zip(replies) {
        c.github.reply(&format!("/repos/acme/app/pulls/{n}"), reply);
        c.say(
            &alice,
            c.s.a_general,
            &format!("https://github.com/acme/app/pull/{n}"),
        )
        .await;
    }
    c.until_unanswered(3).await;
    quiet(&mut ws).await;
    // Each once: the next try is minutes away.
    assert_eq!(c.github.asked().len(), 3);
}

// ---- the hourly limit --------------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn once_the_hours_requests_are_used_up_links_wait_and_cards_stay(pool: PgPool) {
    let c = linked(pool).await;
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    let ch = c.s.a_general;
    let soon = time::OffsetDateTime::now_utc() + time::Duration::minutes(20);
    let last = Reply::ok(&pull("acme/app", 412, "Make the login faster", "open"))
        .with("x-ratelimit-remaining", 0)
        .with("x-ratelimit-reset", soon.unix_timestamp());
    c.github.reply(ASKED, last);
    let first = c.say(&alice, ch, PULL).await;
    changed(&mut ws).await;
    c.github.pull(413, "Later", "open");
    c.say(&alice, ch, "https://github.com/acme/app/pull/413")
        .await;
    c.time_passes(2).await;
    assert_eq!(c.refresh(&alice, ch).await, StatusCode::NO_CONTENT);
    quiet(&mut ws).await;
    assert_eq!(c.github.asked(), [ASKED], "nothing more is asked");
    assert_eq!(c.newest(&alice, ch).await.link_cards, Some(vec![]));
    let path = format!("/v1/channels/{ch}/messages?limit=2");
    let h: HistoryResponse = c.get(&alice, &path).await.json().await.unwrap();
    assert_eq!(h.messages[0].id, first.id);
    assert_eq!(h.messages[0].link_cards.as_ref().unwrap().len(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_refusal_stops_every_request_for_a_while(pool: PgPool) {
    let c = linked(pool).await;
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    let too_much = Reply::status(StatusCode::TOO_MANY_REQUESTS).with("retry-after", 600);
    c.github.reply("/repos/acme/app/pulls/1", too_much);
    c.say(&alice, c.s.a_general, "https://github.com/acme/app/pull/1")
        .await;
    c.github.until_asked(1).await;
    quiet(&mut ws).await;
    c.say(&alice, c.s.a_general, PULL).await;
    quiet(&mut ws).await;
    assert_eq!(c.github.asked(), ["/repos/acme/app/pulls/1"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn one_person_cant_use_up_everyones_requests(pool: PgPool) {
    let c = linked_with(pool, |config| {
        config.looks_per_person = (2, HOUR);
        config.looks_per_workspace = (3, HOUR);
    })
    .await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let mut ws = c.gateway(&alice).await;
    let link = |n: u32| format!("https://github.com/acme/app/pull/{n}");
    c.say(
        &bob,
        c.s.a_general,
        &format!("{} {} {}", link(1), link(2), link(3)),
    )
    .await;
    c.github.until_asked(2).await;
    quiet(&mut ws).await;
    assert_eq!(c.github.asked().len(), 2, "bob's share");
    let for_him = "SELECT count(*) FROM github_items WHERE wanted_by IS NOT NULL";
    c.until_counted(for_him, 0).await;
    c.say(&alice, c.s.a_general, &format!("{} {}", link(4), link(5)))
        .await;
    c.github.until_asked(3).await;
    quiet(&mut ws).await;
    assert_eq!(c.github.asked().len(), 3, "the workspace's");
    c.say(&carol, c.s.b_general, &link(6)).await;
    c.github.until_asked(4).await;
    quiet(&mut ws).await;
    assert_eq!(c.github.asked().len(), 4, "another workspace has its own");
}

#[sqlx::test(migrations = "./migrations")]
async fn every_request_counts_against_the_share_of_who_caused_it(pool: PgPool) {
    let c = linked_with(pool, |config| config.looks_per_person = (3, HOUR)).await;
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    for n in 1..=3 {
        let to = format!("{}/repositories/77/pulls/{n}", c.github.url);
        let old = format!("/repos/old/name/pulls/{n}");
        c.github.reply(&old, Reply::moved(to));
    }
    let link = |n: u32| format!("https://github.com/old/name/pull/{n}");
    let text = format!("{} {} {}", link(1), link(2), link(3));
    c.say(&alice, c.s.a_general, &text).await;
    c.github.until_asked(3).await;
    quiet(&mut ws).await;
    assert_eq!(
        c.github.asked().len(),
        3,
        "the way to the new name is one too"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn an_item_github_keeps_from_us_doesnt_stop_the_others(pool: PgPool) {
    let c = linked(pool).await;
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    let blocked = Reply::status(StatusCode::FORBIDDEN).with("x-ratelimit-remaining", 40);
    c.github.reply("/repos/acme/app/pulls/1", blocked);
    c.say(&alice, c.s.a_general, "https://github.com/acme/app/pull/1")
        .await;
    c.github.until_asked(1).await;
    quiet(&mut ws).await;
    c.say(&alice, c.s.a_general, PULL).await;
    assert_eq!(only(&changed(&mut ws).await.cards).number, 412);
    // GitHub's other limit names no time, only its reason.
    let mut slow_down = Reply::status(StatusCode::FORBIDDEN);
    slow_down.2 = json!({"message": "You have exceeded a secondary rate limit"})
        .to_string()
        .into();
    c.github.reply("/repos/acme/app/pulls/2", slow_down);
    c.github.pull(3, "Waits", "open");
    c.say(&alice, c.s.a_general, "https://github.com/acme/app/pull/2")
        .await;
    c.github.until_asked(3).await;
    quiet(&mut ws).await;
    c.say(&alice, c.s.a_general, "https://github.com/acme/app/pull/3")
        .await;
    quiet(&mut ws).await;
    assert_eq!(c.github.asked().len(), 3);
}

// ---- opening a channel again -----------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn opening_a_channel_looks_again_at_what_is_old(pool: PgPool) {
    let c = linked(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut ws = c.gateway(&alice).await;
    let ch = c.s.a_general;
    c.say(&alice, ch, PULL).await;
    let first = changed(&mut ws).await;
    // An answer from just now is good enough, whoever opens the channel.
    assert_eq!(c.refresh(&bob, ch).await, StatusCode::NO_CONTENT);
    quiet(&mut ws).await;
    assert_eq!(c.github.asked().len(), 1);

    c.time_passes(2).await;
    c.refresh(&bob, ch).await;
    let same = changed(&mut ws).await;
    assert_eq!(same.rev, first.rev, "nothing changed but the time");
    assert!(same.cards[0].as_of > first.cards[0].as_of);

    c.github.pull(412, "Make the login faster", "merged");
    c.time_passes(2).await;
    c.refresh(&bob, ch).await;
    let merged = changed(&mut ws).await;
    assert!(merged.rev > first.rev);
    assert_eq!(only(&merged.cards).state, LinkCardState::Merged);

    // What's merged seldom changes: a day.
    c.time_passes(3).await;
    c.refresh(&bob, ch).await;
    quiet(&mut ws).await;
    assert_eq!(c.github.asked().len(), 3);

    // Made private or deleted since: the card goes.
    c.github.reply(ASKED, Reply::status(StatusCode::NOT_FOUND));
    c.time_passes(24).await;
    c.refresh(&bob, ch).await;
    assert_eq!(changed(&mut ws).await.cards, []);
    assert_eq!(c.newest(&alice, ch).await.link_cards, Some(vec![]));
}

#[sqlx::test(migrations = "./migrations")]
async fn opening_a_channel_takes_nothing_from_new_links(pool: PgPool) {
    let c = linked_with(pool, |config| {
        config.looks_per_person = (2, HOUR);
        config.looks_per_workspace = (4, HOUR);
        config.visits_per_person = (2, HOUR);
        config.visits_per_workspace = (3, HOUR);
    })
    .await;
    c.github.pull(413, "Another", "open");
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut ws = c.gateway(&alice).await;
    let ch = c.s.a_general;
    for n in [1, 4, 7] {
        let link = |n: u32| format!("https://github.com/acme/app/pull/{n}");
        let dead = format!("{} {} {}", link(n), link(n + 1), link(n + 2));
        c.say(&bob, ch, &dead).await;
    }
    c.github.until_asked(2).await;
    quiet(&mut ws).await;
    assert_eq!(c.github.asked().len(), 2, "bob's links have his share");
    // Opening the channel looks at what's left, with a share of its own.
    for (who, asked) in [(&alice, 4), (&alice, 4), (&bob, 5), (&bob, 5)] {
        c.refresh(who, ch).await;
        c.github.until_asked(asked).await;
        quiet(&mut ws).await;
        assert_eq!(c.github.asked().len(), asked);
    }
    let both = format!("{PULL} https://github.com/acme/app/pull/413");
    c.say(&alice, ch, &both).await;
    while changed(&mut ws).await.cards.len() < 2 {}
}

#[sqlx::test(migrations = "./migrations")]
async fn a_visit_uses_nothing_kept_for_new_links(pool: PgPool) {
    let c = linked_with(pool, |config| config.looks_per_person = (1, HOUR)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut ws = c.gateway(&alice).await;
    let ch = c.s.a_general;
    let soon = time::OffsetDateTime::now_utc() + time::Duration::minutes(20);
    let few_left = Reply::status(StatusCode::NOT_FOUND)
        .with("x-ratelimit-remaining", 6)
        .with("x-ratelimit-reset", soon.unix_timestamp());
    c.github.reply("/repos/acme/app/pulls/1", few_left);
    c.say(&bob, ch, "https://github.com/acme/app/pull/1").await;
    c.github.until_asked(1).await;
    quiet(&mut ws).await;
    c.say(&bob, ch, PULL).await;
    quiet(&mut ws).await;
    c.refresh(&alice, ch).await;
    quiet(&mut ws).await;
    assert_eq!(c.github.asked(), ["/repos/acme/app/pulls/1"]);
    // Linked to by someone who may still ask, it's a new link, though a visit waits for it.
    c.say(&alice, ch, PULL).await;
    assert_eq!(only(&changed(&mut ws).await.cards).number, 412);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_visit_looks_at_cards_before_links_without_one(pool: PgPool) {
    let c = linked_with(pool, |config| {
        config.looks_per_person = (1, HOUR);
        config.visits_per_person = (1, HOUR);
    })
    .await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut ws = c.gateway(&alice).await;
    let ch = c.s.a_general;
    c.say(&alice, ch, PULL).await;
    changed(&mut ws).await;
    let dead = "https://github.com/acme/app/pull/1 https://github.com/acme/app/pull/2";
    c.say(&bob, ch, dead).await;
    c.github.until_asked(2).await;
    quiet(&mut ws).await;
    c.time_passes(2).await;
    c.refresh(&alice, ch).await;
    assert_eq!(only(&changed(&mut ws).await.cards).number, 412);
    quiet(&mut ws).await;
    let asked = c.github.asked();
    assert_eq!(asked.len(), 3);
    assert_eq!(asked[2], ASKED);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_withdrawn_card_leaves_every_message_that_showed_it(pool: PgPool) {
    let c = linked(pool).await;
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    let ch = c.s.a_general;
    c.say(&alice, ch, PULL).await;
    let shown = changed(&mut ws).await;
    // More messages than hear of it live.
    sqlx::query(
        "WITH more AS (INSERT INTO messages (id, channel_id, seq, author_id, client_message_id, body) \
             SELECT gen_random_uuid(), $1, 1 + n, $2, gen_random_uuid(), 'x' \
             FROM generate_series(1, 150) n RETURNING id) \
         INSERT INTO message_links (message_id, item_id, channel_id, position) \
         SELECT more.id, i.id, $1, 0 FROM more, github_items i",
    )
    .bind(ch.as_uuid())
    .bind(c.s.alice.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE channels SET last_seq = 151 WHERE id = $1")
        .bind(ch.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    c.github.reply(ASKED, Reply::status(StatusCode::NOT_FOUND));
    c.time_passes(2).await;
    c.refresh(&alice, ch).await;
    assert_eq!(changed(&mut ws).await.cards, []);
    let (newer, last): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(DISTINCT rev) FROM messages WHERE channel_id = $1 AND rev > $2), \
         (SELECT last_rev FROM channels WHERE id = $1)",
    )
    .bind(ch.as_uuid())
    .bind(shown.rev as i64)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(
        newer, 151,
        "an app that was away or holds older ones hears of each"
    );
    assert_eq!(last, shown.rev as i64 + 151);
}

// ---- only the link -------------------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn a_sender_or_a_moderator_shows_only_the_link(pool: PgPool) {
    let c = linked(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut ws = c.gateway(&alice).await;
    let ch = c.s.a_general;
    let hers = c.say(&alice, ch, PULL).await.id;
    changed(&mut ws).await;
    let r = c.hide(&bob, ch, hers).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "not a member's to hide");
    let hidden: LinkCardsChange = c.hide(&alice, ch, hers).await.json().await.unwrap();
    assert_eq!(hidden.cards, []);
    assert_eq!(changed(&mut ws).await, hidden);
    // Again changes nothing.
    let again: LinkCardsChange = c.hide(&alice, ch, hers).await.json().await.unwrap();
    assert_eq!(again, hidden);

    // The same link stays only a link through an edit; a new one is a new card.
    c.github.pull(413, "Another", "open");
    let text = format!("{PULL} https://github.com/acme/app/pull/413");
    c.edit(&alice, ch, hers, &text).await;
    assert_eq!(only(&changed(&mut ws).await.cards).number, 413);

    // Taken out and put back, it's still hidden.
    c.edit(&alice, ch, hers, "never mind").await;
    assert_eq!(updated(&mut ws).await.link_cards, Some(vec![]));
    c.edit(&alice, ch, hers, PULL).await;
    quiet(&mut ws).await;
    assert_eq!(c.newest(&alice, ch).await.link_cards, Some(vec![]));

    let his = c.say(&bob, ch, PULL).await.id;
    changed(&mut ws).await;
    let r = c.hide(&alice, ch, his).await;
    assert_eq!(r.status(), StatusCode::OK, "the owner moderates");
    let path = format!("/v1/workspaces/{}/audit", c.s.ws_a);
    let log: AuditLogResponse = c.get(&alice, &path).await.json().await.unwrap();
    let hides: Vec<_> = (log.entries.iter())
        .filter(|e| e.action == AuditAction::LinkCardsHidden)
        .collect();
    let [entry] = hides[..] else {
        panic!("one entry: your own aren't moderation");
    };
    assert_eq!(entry.target.as_ref().unwrap().id, c.s.bob);
    assert_eq!(entry.detail, "#general");
}

// ---- the switches --------------------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn a_workspace_turned_off_shows_and_asks_nothing(pool: PgPool) {
    let c = linked(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut ws = c.gateway_with(&bob, &["directory.v1"]).await;
    let ch = c.s.a_general;
    let edited = c.say(&alice, ch, PULL).await.id;
    changed(&mut ws).await;
    let kept = c.say(&alice, ch, PULL).await.id;
    let before = changed(&mut ws).await;

    let off = c.switch(&bob, c.s.ws_a, false).await;
    assert_eq!(off.status(), StatusCode::FORBIDDEN);
    let off = c.switch(&alice, c.s.ws_a, false).await;
    assert_eq!(off.status(), StatusCode::OK);
    next_matching(&mut ws, "directory.changed", |f| {
        matches!(f, ServerFrame::DirectoryChanged).then_some(())
    })
    .await;
    let is_off = async || {
        let list: Value = c.get(&bob, "/v1/workspaces").await.json().await.unwrap();
        list["workspaces"][0]["link_cards_off"].clone()
    };
    assert_eq!(is_off().await, json!(true));
    assert_eq!(c.newest(&bob, ch).await.link_cards, Some(vec![]));
    // An edit meanwhile takes its card off for good, for those who still hold it.
    c.edit(&alice, ch, edited, "never mind").await;
    let change = updated(&mut ws).await;
    assert_eq!((change.id, change.link_cards), (edited, Some(vec![])));
    c.say(&alice, ch, "https://github.com/acme/app/pull/1")
        .await;
    c.time_passes(48).await;
    c.refresh(&alice, ch).await;
    quiet(&mut ws).await;
    assert_eq!(c.github.asked(), [ASKED]);

    let on = c.switch(&alice, c.s.ws_a, true).await;
    assert_eq!(on.status(), StatusCode::OK);
    let back = changed(&mut ws).await;
    assert_eq!((back.message_id, &back.cards), (kept, &before.cards));
    assert!(back.rev > before.rev, "for an app that was away too");
    assert_eq!(is_off().await, Value::Null);
    let path = format!("/v1/workspaces/{}/audit", c.s.ws_a);
    let log: AuditLogResponse = c.get(&alice, &path).await.json().await.unwrap();
    let actions: Vec<_> = log.entries.iter().map(|e| e.action).collect();
    assert_eq!(
        actions,
        [
            AuditAction::LinkCardsEnabled,
            AuditAction::LinkCardsDisabled
        ]
    );
}

/// Cards in two of a workspace's channels, then turned off: the channels in the order
/// they're gone through, and their messages.
async fn off_in_two_channels(c: &Linked, alice: &str) -> [(ChannelId, MessageDto); 2] {
    let mut ws = c.gateway(alice).await;
    let mut channels = [c.s.a_general, c.s.a_private];
    channels.sort_by_key(|ch| ch.as_uuid());
    let mut said = Vec::new();
    for ch in channels {
        c.say(alice, ch, PULL).await;
        changed(&mut ws).await;
        said.push((ch, c.newest(alice, ch).await));
    }
    let off = c.switch(alice, c.s.ws_a, false).await;
    assert_eq!(off.status(), StatusCode::OK);
    said.try_into().unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn turning_cards_on_again_holds_up_one_channel_at_a_time(pool: PgPool) {
    let c = linked(pool).await;
    let alice = c.login("alice").await;
    let [(first, _), (second, _)] = off_in_two_channels(&c, &alice).await;
    let mut busy = c.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM channels WHERE id = $1 FOR UPDATE")
        .bind(second.as_uuid())
        .execute(&mut *busy)
        .await
        .unwrap();
    let meanwhile = async {
        tokio::time::sleep(QUIET).await;
        let said = c.say(&alice, first, "hello");
        let said = tokio::time::timeout(Duration::from_secs(5), said).await;
        busy.rollback().await.unwrap();
        said.expect("the first channel doesn't wait for the second");
    };
    let (on, ()) = tokio::join!(c.switch(&alice, c.s.ws_a, true), meanwhile);
    assert_eq!(on.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn turning_cards_on_once_more_finishes_what_was_left(pool: PgPool) {
    let c = linked(pool).await;
    let alice = c.login("alice").await;
    let [first, second] = off_in_two_channels(&c, &alice).await;
    sqlx::raw_sql(
        "CREATE FUNCTION fails() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
             IF OLD.id = (SELECT max(channel_id::text)::uuid FROM message_links) \
             THEN RAISE 'stopped here'; END IF; RETURN NEW; END $$; \
         CREATE TRIGGER fails BEFORE UPDATE ON channels FOR EACH ROW EXECUTE FUNCTION fails()",
    )
    .execute(&c.pool)
    .await
    .unwrap();
    let on = c.switch(&alice, c.s.ws_a, true).await;
    assert_eq!(on.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let newer = async |(ch, before): &(ChannelId, MessageDto)| {
        let now = c.newest(&alice, *ch).await;
        assert_eq!(now.link_cards, before.link_cards, "it's on");
        now.rev > before.rev
    };
    assert!(newer(&first).await);
    assert!(!newer(&second).await);
    sqlx::raw_sql("DROP TRIGGER fails ON channels")
        .execute(&c.pool)
        .await
        .unwrap();
    let on = c.switch(&alice, c.s.ws_a, true).await;
    assert_eq!(on.status(), StatusCode::OK);
    assert!(newer(&second).await);
    // Once done, once more does nothing.
    let done = c.newest(&alice, second.0).await.rev;
    c.switch(&alice, c.s.ws_a, true).await;
    assert_eq!(c.newest(&alice, second.0).await.rev, done);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_server_without_link_cards_says_so_and_keeps_links(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let ready = |c: &Ctx| c.url("/v1/gateway").replacen("http", "ws", 1);
    let mut ws = tokio_tungstenite::connect_async(ready(&c)).await.unwrap().0;
    let hello = json!({"t": "hello", "d": {
        "protocol": 1, "token": alice, "features": [LINK_CARDS, YOUTUBE_CARDS], "resume": {}, "revisions": {},
    }});
    futures_util::SinkExt::send(&mut ws, Message::text(hello.to_string()))
        .await
        .unwrap();
    let features = next_matching(&mut ws, "ready", |f| match f {
        ServerFrame::Ready(r) => Some(r.features),
        _ => None,
    })
    .await;
    assert!(
        !features
            .iter()
            .any(|f| f == LINK_CARDS || f == YOUTUBE_CARDS)
    );
    let body = json!({"client_message_id": uuid::Uuid::now_v7(), "body": PULL});
    let r = c.post(&alice, c.s.a_general, body).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    quiet(&mut ws).await;
    let items: i64 = sqlx::query_scalar("SELECT count(*) FROM github_items")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(items, 0);
}
