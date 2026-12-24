//! Templates and the welcome page (beta slice 6, docs/plans/2026-12-18-beta-slice6.md): a
//! workspace made from a template has exactly its channels; a workspace's rules are
//! agreed to before anyone posts, and each new version is agreed to again; only owners
//! and admins write them.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, error_code};
use yapp_domain::{ChannelId, ClientMessageId, WorkspaceId, WorkspaceTemplate};
use yapp_protocol::http::{
    AuditAction, AuditLogResponse, CreateInviteResponse, CreateWorkspaceResponse,
    ListWorkspacesResponse, MessageDto, WorkspaceDto,
};
use yapp_protocol::version::{
    DIRECTORY, FEATURES_HEADER, FORUM, THREADS, THREADS_FOLLOW, WELCOME, WELCOME_TO_DO,
};
use yapp_protocol::welcome::WelcomeDto;

impl Ctx {
    async fn welcome(&self, token: &str, ws: WorkspaceId) -> WelcomeDto {
        let r = self
            .get(token, &format!("/v1/workspaces/{ws}/welcome"))
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn set_welcome(&self, token: &str, ws: WorkspaceId, body: Value) -> reqwest::Response {
        self.put_json(token, &format!("/v1/workspaces/{ws}/welcome"), &body)
            .await
    }

    async fn set_rules(&self, token: &str, ws: WorkspaceId, rules: &str) {
        let r = self
            .set_welcome(token, ws, json!({ "description": "", "rules": rules }))
            .await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    async fn accept(&self, token: &str, ws: WorkspaceId, version: u32) -> reqwest::Response {
        self.post_json(
            token,
            &format!("/v1/workspaces/{ws}/welcome/accept"),
            &json!({ "rules_version": version }),
        )
        .await
    }

    /// Whether `token`'s app is told rules wait for it in `ws`, naming `features`.
    async fn rules_pending(&self, token: &str, ws: WorkspaceId, features: &str) -> bool {
        self.listed(token, ws, features).await.rules_pending
    }

    /// Whether it's told the welcome page of `ws` waits for it.
    async fn waits(&self, token: &str, ws: WorkspaceId, features: &str) -> bool {
        self.listed(token, ws, features).await.welcome_waits
    }

    /// Join `ws` with an invite `by` makes.
    async fn joins(&self, token: &str, ws: WorkspaceId, by: &str) {
        let path = format!("/v1/workspaces/{ws}/invites");
        let made = self.post_json(by, &path, &json!({})).await;
        let made: CreateInviteResponse = made.json().await.unwrap();
        let body = json!({ "code": made.code });
        let joined = self.post_json(token, "/v1/invites/join", &body).await;
        assert_eq!(joined.status(), StatusCode::OK);
    }

    async fn seen(&self, token: &str, ws: WorkspaceId) -> StatusCode {
        let path = format!("/v1/workspaces/{ws}/welcome/seen");
        self.post_json(token, &path, &json!({})).await.status()
    }

    async fn listed(&self, token: &str, ws: WorkspaceId, features: &str) -> WorkspaceDto {
        let list: ListWorkspacesResponse = self
            .http
            .get(self.url("/v1/workspaces"))
            .bearer_auth(token)
            .header(FEATURES_HEADER, features)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        list.workspaces.into_iter().find(|w| w.id == ws).unwrap()
    }

    async fn create_from(&self, token: &str, name: &str, template: Value) -> reqwest::Response {
        self.http
            .post(self.url("/v1/workspaces"))
            .bearer_auth(token)
            .header(FEATURES_HEADER, WELCOME)
            .json(&json!({ "name": name, "template": template }))
            .send()
            .await
            .unwrap()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_template_creates_exactly_its_channels(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    for kind in WorkspaceTemplate::ALL {
        let template = kind.template();
        let r = c
            .create_from(&alice, template.title, serde_json::to_value(kind).unwrap())
            .await;
        assert_eq!(r.status(), StatusCode::OK, "{kind:?}");
        let ws = r
            .json::<CreateWorkspaceResponse>()
            .await
            .unwrap()
            .workspace
            .id;

        let rows: Vec<(String, String, String, String, i32)> = sqlx::query_as(
            "SELECT name, kind, medium, topic, slow_mode_s FROM channels \
             WHERE workspace_id = $1 ORDER BY created_at, name",
        )
        .bind(ws.as_uuid())
        .fetch_all(&c.pool)
        .await
        .unwrap();
        let expected: Vec<(String, String, String, String, i32)> = template
            .channels
            .iter()
            .map(|ch| {
                (
                    ch.name.to_owned(),
                    "public".to_owned(),
                    ch.medium.as_str().to_owned(),
                    ch.topic.to_owned(),
                    i32::try_from(ch.slow_mode_s).unwrap(),
                )
            })
            .collect();
        assert_eq!(rows, expected, "{kind:?}: exactly its channels, in order");

        let welcome = c.welcome(&alice, ws).await;
        assert_eq!(welcome.rules, template.rules, "{kind:?}");
        assert_eq!(
            welcome.rules_version,
            u32::from(!template.rules.is_empty()),
            "{kind:?}"
        );
        assert!(!welcome.must_accept, "the owner wrote them");
        let suggested: Vec<&str> = welcome.suggested.iter().map(|s| s.name.as_str()).collect();
        let want: Vec<&str> = template
            .channels
            .iter()
            .filter(|ch| ch.suggested)
            .map(|ch| ch.name)
            .collect();
        assert_eq!(suggested, want, "{kind:?}");
    }

    // No template is a blank workspace, as before; an unknown one is refused.
    let r = c
        .post_json(&alice, "/v1/workspaces", &json!({ "name": "Plain" }))
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let plain = r.json::<CreateWorkspaceResponse>().await.unwrap().workspace;
    let names: Vec<&str> = plain.channels.iter().map(|ch| ch.name.as_str()).collect();
    assert_eq!(names, ["general"]);
    let r = c.create_from(&alice, "Books", json!("book_club")).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "./migrations")]
async fn posting_before_accepting_the_rules_is_refused(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let ch = c.s.a_general;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;

    // Before there are rules: bob posts; alice posts a message, a poll, and opens a forum.
    let mine: MessageDto = c.say(&bob, ch, "before").await.json().await.unwrap();
    let message: MessageDto = c.say(&alice, ch, "hello").await.json().await.unwrap();
    let poll = json!({"client_message_id": ClientMessageId::new(), "body": "",
        "poll": {"question": "Lunch?", "options": ["Pizza", "Sushi"], "choice": "one"}});
    let poll: MessageDto = c.post(&alice, ch, poll).await.json().await.unwrap();
    let pizza = poll.poll.as_ref().unwrap().options[0].id;
    let forum = forum(&c, &alice, ws).await;

    c.set_rules(&alice, ws, "Be kind.").await;
    assert!(c.rules_pending(&bob, ws, WELCOME).await);

    let refused =
        |what: &'static str| move |code: String| assert_eq!(code, "rules_not_accepted", "{what}");
    refused("a message")(error_code(c.say(&bob, ch, "hi").await).await);
    let reply = json!({ "client_message_id": ClientMessageId::new(), "body": "r",
        "reply_to": message.id });
    refused("a reply")(error_code(c.post(&bob, ch, reply).await).await);
    let thread = json!({ "client_message_id": ClientMessageId::new(), "body": "t",
        "thread_root": message.id });
    refused("a thread reply")(error_code(c.post(&bob, ch, thread).await).await);
    refused("an edit")(error_code(c.edit(&bob, ch, mine.id, "changed").await).await);
    let react = c
        .http
        .put(c.url(&format!(
            "/v1/channels/{ch}/messages/{}/reactions/%F0%9F%91%8D",
            message.id
        )))
        .bearer_auth(&bob)
        .send()
        .await
        .unwrap();
    refused("a reaction")(error_code(react).await);
    let vote = c
        .http
        .put(c.url(&format!(
            "/v1/channels/{ch}/messages/{}/poll/votes/{pizza}",
            poll.id
        )))
        .bearer_auth(&bob)
        .send()
        .await
        .unwrap();
    refused("a vote")(error_code(vote).await);
    let command = c
        .post_json(
            &bob,
            &format!("/v1/channels/{ch}/interactions"),
            &json!({ "type": "command", "installation_id": uuid::Uuid::now_v7(),
                "name": "hello" }),
        )
        .await;
    refused("an app command")(error_code(command).await);
    refused("a forum post")(error_code(forum_post(&c, &bob, forum).await).await);
    // Voice: they may listen, not speak.
    let voice = yapp_server::testing::insert_channel(&c.pool, ws, "lounge", "public").await;
    sqlx::query("UPDATE channels SET medium = 'voice' WHERE id = $1")
        .bind(voice.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let mut conn = c.pool.acquire().await.unwrap();
    let rights = yapp_server::authz::media_rights(&mut conn, c.s.bob, voice)
        .await
        .unwrap();
    assert!(
        rights.join && !rights.speak && !rights.share_screen,
        "{rights:?}"
    );
    // Reading is never gated, and conversations have no workspace rules.
    let r = c.get(&bob, &format!("/v1/channels/{ch}/messages")).await;
    assert_eq!(r.status(), StatusCode::OK);
    let dm = c
        .post_json(&bob, "/v1/dms", &json!({ "user_ids": [c.s.alice] }))
        .await;
    assert!(dm.status().is_success(), "{}", dm.status());
    // A moderator agrees like everyone else.
    let (_, moderator) = c.joined("mona", ws, "moderator").await;
    refused("a moderator's message")(error_code(c.say(&moderator, ch, "hi").await).await);
    // The owner and admins write the rules: they aren't asked.
    let (_, admin) = c.joined("adam", ws, "admin").await;
    assert_eq!(c.say(&admin, ch, "ok").await.status(), StatusCode::CREATED);
    assert_eq!(c.say(&alice, ch, "ok").await.status(), StatusCode::CREATED);
    assert!(!c.rules_pending(&admin, ws, WELCOME).await);

    // Agreed: every path works again.
    let welcome = c.welcome(&bob, ws).await;
    assert!(welcome.must_accept);
    assert_eq!(welcome.accepted_version, 0);
    assert_eq!(
        c.accept(&bob, ws, welcome.rules_version).await.status(),
        StatusCode::NO_CONTENT
    );
    assert!(!c.rules_pending(&bob, ws, WELCOME).await);
    assert_eq!(c.say(&bob, ch, "hi").await.status(), StatusCode::CREATED);
    assert!(
        c.edit(&bob, ch, mine.id, "changed")
            .await
            .status()
            .is_success()
    );
    assert_eq!(
        forum_post(&c, &bob, forum).await.status(),
        StatusCode::CREATED
    );
    let rights = yapp_server::authz::media_rights(&mut conn, c.s.bob, voice)
        .await
        .unwrap();
    assert!(rights.speak, "{rights:?}");
}

async fn forum(c: &Ctx, token: &str, ws: WorkspaceId) -> ChannelId {
    let r = c
        .post_json(
            token,
            &format!("/v1/workspaces/{ws}/channels"),
            &json!({ "name": "ideas", "kind": "public", "medium": "forum" }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    r.json::<yapp_protocol::http::CreateChannelResponse>()
        .await
        .unwrap()
        .channel
        .id
}

async fn forum_post(c: &Ctx, token: &str, forum: ChannelId) -> reqwest::Response {
    c.http
        .post(c.url(&format!("/v1/channels/{forum}/posts")))
        .bearer_auth(token)
        .header(FEATURES_HEADER, [THREADS, THREADS_FOLLOW, FORUM].join(", "))
        .json(
            &json!({ "client_message_id": ClientMessageId::new(), "title": "An idea",
            "body": "b" }),
        )
        .send()
        .await
        .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn a_new_rules_version_asks_again(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let ch = c.s.a_general;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let mut bobs_app = c
        .gateway_with(&bob, &["resume.v1", DIRECTORY, WELCOME])
        .await;

    c.set_rules(&alice, ws, "Be kind.").await;
    support::next_matching(&mut bobs_app, "directory.changed", |f| match f {
        yapp_protocol::gateway::ServerFrame::DirectoryChanged => Some(()),
        _ => None,
    })
    .await;
    assert_eq!(c.welcome(&bob, ws).await.rules_version, 1);
    assert_eq!(c.accept(&bob, ws, 1).await.status(), StatusCode::NO_CONTENT);
    assert_eq!(c.say(&bob, ch, "hi").await.status(), StatusCode::CREATED);

    // Saving the same rules again, or with stray spaces at the ends of lines, is no
    // new version.
    c.set_rules(&alice, ws, "Be kind.  \r\n").await;
    assert_eq!(c.welcome(&bob, ws).await.rules_version, 1);
    assert!(!c.rules_pending(&bob, ws, WELCOME).await);

    // Changed: version 2, and bob is asked again.
    c.set_rules(&alice, ws, "Be kind.\nNo spam.").await;
    let welcome = c.welcome(&bob, ws).await;
    assert_eq!((welcome.rules_version, welcome.accepted_version), (2, 1));
    assert!(welcome.must_accept);
    assert!(welcome.rules_changed_at.is_some());
    assert!(c.rules_pending(&bob, ws, WELCOME).await);
    assert_eq!(
        error_code(c.say(&bob, ch, "hi").await).await,
        "rules_not_accepted"
    );

    // Agreeing to the version read before the change is a conflict: read them again.
    let r = c.accept(&bob, ws, 1).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(c.accept(&bob, ws, 3).await.status(), StatusCode::CONFLICT);
    assert_eq!(c.accept(&bob, ws, 2).await.status(), StatusCode::NO_CONTENT);
    assert_eq!(c.say(&bob, ch, "hi").await.status(), StatusCode::CREATED);

    // Rules taken away: nobody is asked anything.
    c.set_rules(&alice, ws, "").await;
    let (_, dora) = c.joined("dora", ws, "member").await;
    assert_eq!(c.say(&dora, ch, "hi").await.status(), StatusCode::CREATED);
    assert!(!c.welcome(&dora, ws).await.must_accept);

    let log: AuditLogResponse = c
        .get(&alice, &format!("/v1/workspaces/{ws}/audit"))
        .await
        .json()
        .await
        .unwrap();
    let changes = log
        .entries
        .iter()
        .filter(|e| e.action == AuditAction::WelcomeChanged)
        .count();
    assert_eq!(changes, 4, "every save is in the log");
}

#[sqlx::test(migrations = "./migrations")]
async fn changing_only_the_description_asks_nobody_again(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    c.set_rules(&alice, ws, "Be kind.").await;
    assert_eq!(c.accept(&bob, ws, 1).await.status(), StatusCode::NO_CONTENT);
    let r = c
        .set_welcome(
            &alice,
            ws,
            json!({ "description": "A place for A.", "rules": "Be kind.",
                "suggested": [c.s.a_general] }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let welcome = c.welcome(&bob, ws).await;
    assert_eq!(welcome.description, "A place for A.");
    assert_eq!(welcome.rules_version, 1);
    assert!(!welcome.must_accept);
    assert_eq!(welcome.suggested.len(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn only_owners_and_admins_edit_the_welcome_page(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let bob = c.login("bob").await;
    let carol = c.login("carol").await;
    let (_, moderator) = c.joined("mona", ws, "moderator").await;
    let (_, admin) = c.joined("adam", ws, "admin").await;
    let body = json!({ "description": "", "rules": "Mine now." });
    for (who, token) in [("a member", &bob), ("a moderator", &moderator)] {
        let r = c.set_welcome(token, ws, body.clone()).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{who}");
    }
    // Outside the workspace it doesn't exist.
    let r = c.set_welcome(&carol, ws, body.clone()).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = c.get(&carol, &format!("/v1/workspaces/{ws}/welcome")).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        c.accept(&carol, ws, 0).await.status(),
        StatusCode::NOT_FOUND
    );
    // An admin may.
    let r = c.set_welcome(&admin, ws, body).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(c.welcome(&bob, ws).await.rules, "Mine now.");
}

#[sqlx::test(migrations = "./migrations")]
async fn rules_text_is_bounded_and_has_no_hidden_characters(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let alice = c.login("alice").await;
    let too_long = "a".repeat(yapp_domain::MAX_RULES_CHARS + 1);
    let too_many = "rule\n".repeat(yapp_domain::MAX_RULES_LINES + 1);
    let long_description = "a".repeat(yapp_domain::MAX_DESCRIPTION_CHARS + 1);
    for (what, description, rules) in [
        ("long rules", "", too_long.as_str()),
        ("many lines", "", too_many.as_str()),
        ("a direction override", "", "Be kind\u{202E}dnik eb"),
        ("a zero-width space", "", "No\u{200B}spam"),
        ("a long description", long_description.as_str(), ""),
        ("a hidden description", "Hi\u{2066}there", ""),
    ] {
        let r = c
            .set_welcome(
                &alice,
                ws,
                json!({ "description": description, "rules": rules }),
            )
            .await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{what}");
    }
    assert_eq!(
        c.welcome(&alice, ws).await.rules_version,
        0,
        "nothing saved"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_suggestion_must_be_a_public_channel_here(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let suggest = |channels: Value| {
        json!({ "description": "", "rules": "",
        "suggested": channels })
    };
    for (what, channels) in [
        ("a private channel", json!([c.s.a_private])),
        ("another workspace's channel", json!([c.s.b_general])),
        ("a channel twice", json!([c.s.a_general, c.s.a_general])),
        ("no such channel", json!([uuid::Uuid::now_v7()])),
    ] {
        let r = c.set_welcome(&alice, ws, suggest(channels)).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{what}");
    }
    let mut six = Vec::new();
    for n in 0..6 {
        six.push(
            yapp_server::testing::insert_channel(&c.pool, ws, &format!("c{n}"), "public").await,
        );
    }
    let r = c.set_welcome(&alice, ws, suggest(json!(six))).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST, "more than five");

    let r = c
        .set_welcome(&alice, ws, suggest(json!([six[2], c.s.a_general])))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let names: Vec<String> = c
        .welcome(&bob, ws)
        .await
        .suggested
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(names, ["c2", "general"], "in order");

    // Made private later: no longer shown to anyone.
    sqlx::query("UPDATE channels SET kind = 'private' WHERE id = $1")
        .bind(six[2].as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let names: Vec<String> = c
        .welcome(&alice, ws)
        .await
        .suggested
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(names, ["general"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn rules_pending_reaches_only_apps_that_ask(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    c.set_rules(&alice, ws, "Be kind.").await;
    assert!(c.rules_pending(&bob, ws, WELCOME).await);
    assert!(!c.rules_pending(&bob, ws, "").await);
    // An older app still can't post: it shows the server's message.
    let r = c.say(&bob, c.s.a_general, "hi").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let body: Value = r.json().await.unwrap();
    assert!(
        body["error"]["message"].as_str().unwrap().contains("rules"),
        "{body}"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_member_who_left_and_came_back_agrees_again(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    c.set_rules(&alice, ws, "Be kind.").await;
    assert_eq!(c.accept(&bob, ws, 1).await.status(), StatusCode::NO_CONTENT);
    sqlx::query("DELETE FROM memberships WHERE workspace_id = $1 AND user_id = $2")
        .bind(ws.as_uuid())
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    yapp_server::testing::add_member(&c.pool, ws, c.s.bob, "member").await;
    assert!(c.welcome(&bob, ws).await.must_accept);
}

/// Whoever joins sees a page with something on it once, on any device; whoever was there
/// before doesn't, and neither does an app that couldn't say it was seen.
#[sqlx::test(migrations = "./migrations")]
async fn a_welcome_page_waits_once_for_someone_new(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let [alice, bob, carol] = [
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    ];
    let page = json!({ "description": "We play late.", "rules": "" });
    let set = c.set_welcome(&alice, ws, page).await;
    assert_eq!(set.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        c.seen(&carol, ws).await,
        StatusCode::NOT_FOUND,
        "not a member yet"
    );

    c.joins(&carol, ws, &alice).await;
    assert!(c.waits(&carol, ws, WELCOME_TO_DO).await);
    assert!(!c.waits(&carol, ws, WELCOME).await, "an older app");
    for before in [&alice, &bob] {
        assert!(!c.waits(before, ws, WELCOME_TO_DO).await);
    }

    for _ in 0..2 {
        assert_eq!(c.seen(&carol, ws).await, StatusCode::NO_CONTENT);
    }
    assert!(!c.waits(&carol, ws, WELCOME_TO_DO).await);
    let elsewhere = c.login("carol").await;
    assert!(!c.waits(&elsewhere, ws, WELCOME_TO_DO).await);
}

/// With nothing on it there's nothing to show, and a page written later isn't for whoever
/// had joined by then.
#[sqlx::test(migrations = "./migrations")]
async fn an_empty_welcome_page_waits_for_nobody(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let alice = c.login("alice").await;
    let carol = c.login("carol").await;
    // Channels alone, as a template suggests them, are nothing written.
    let page = json!({ "description": "", "rules": "", "suggested": [c.s.a_general] });
    c.set_welcome(&alice, ws, page).await;
    c.joins(&carol, ws, &alice).await;
    assert!(!c.waits(&carol, ws, WELCOME_TO_DO).await);
    c.set_rules(&alice, ws, "Be kind.").await;
    assert!(!c.waits(&carol, ws, WELCOME_TO_DO).await);
}

/// A page taken away before someone new looked doesn't open empty.
#[sqlx::test(migrations = "./migrations")]
async fn a_page_emptied_meanwhile_stops_waiting(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let alice = c.login("alice").await;
    let carol = c.login("carol").await;
    c.set_rules(&alice, ws, "Be kind.").await;
    c.joins(&carol, ws, &alice).await;
    assert!(c.waits(&carol, ws, WELCOME_TO_DO).await);
    c.set_rules(&alice, ws, "").await;
    assert!(!c.waits(&carol, ws, WELCOME_TO_DO).await);
}

/// What to do in a channel that's private now is told to nobody, so nothing waits.
#[sqlx::test(migrations = "./migrations")]
async fn a_line_for_a_private_channel_waits_for_nobody(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (ws, general) = (c.s.ws_a, c.s.a_general);
    let alice = c.login("alice").await;
    let carol = c.login("carol").await;
    let to_do = json!({ general.to_string(): "Say hello" });
    let page = json!({ "description": "", "rules": "", "suggested": [general], "to_do": to_do });
    let set = c.set_welcome(&alice, ws, page).await;
    assert_eq!(set.status(), StatusCode::NO_CONTENT);
    c.joins(&carol, ws, &alice).await;
    assert!(c.waits(&carol, ws, WELCOME_TO_DO).await);
    sqlx::query("UPDATE channels SET kind = 'private' WHERE id = $1")
        .bind(general.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    assert!(!c.waits(&carol, ws, WELCOME_TO_DO).await);

    // Nor does it wait for someone who joins only now, should the channel open up later.
    sqlx::query("DELETE FROM memberships WHERE workspace_id = $1 AND role = 'member'")
        .bind(ws.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    c.joins(&carol, ws, &alice).await;
    sqlx::query("UPDATE channels SET kind = 'public' WHERE id = $1")
        .bind(general.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    assert!(!c.waits(&carol, ws, WELCOME_TO_DO).await);
}

/// An older app can't say the page was seen, but shows it with the rules to agree to.
#[sqlx::test(migrations = "./migrations")]
async fn agreeing_to_the_rules_is_seeing_the_page(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let alice = c.login("alice").await;
    let carol = c.login("carol").await;
    c.set_rules(&alice, ws, "Be kind.").await;
    c.joins(&carol, ws, &alice).await;
    assert!(c.waits(&carol, ws, WELCOME_TO_DO).await);
    let agreed = c.accept(&carol, ws, 1).await;
    assert_eq!(agreed.status(), StatusCode::NO_CONTENT);
    assert!(!c.waits(&carol, ws, WELCOME_TO_DO).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_suggested_channel_says_what_to_do_and_is_ticked_for_you_alone(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (ws, general) = (c.s.ws_a, c.s.a_general);
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let with = |to_do: Value| json!({ "description": "", "rules": "", "suggested": [general], "to_do": to_do });
    let first = async |token: &str| c.welcome(token, ws).await.suggested.remove(0);

    let set = c.set_welcome(
        &alice,
        ws,
        with(json!({ general.to_string(): " Say hello " })),
    );
    assert_eq!(set.await.status(), StatusCode::NO_CONTENT);
    assert_eq!(first(&bob).await.to_do, "Say hello");
    assert!(!first(&bob).await.done);
    let said = c.say(&bob, general, "hello").await;
    assert_eq!(said.status(), StatusCode::CREATED);
    assert!(first(&bob).await.done);
    assert!(!first(&alice).await.done, "nobody else's tick shows");

    // An app from before this doesn't take the line away.
    let older = json!({ "description": "Us", "rules": "", "suggested": [general] });
    assert_eq!(
        c.set_welcome(&alice, ws, older).await.status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(first(&bob).await.to_do, "Say hello");

    for (what, wrong) in [
        ("too long", json!({ general.to_string(): "a".repeat(61) })),
        ("hidden", json!({ general.to_string(): "a\u{202e}b" })),
        (
            "another channel",
            json!({ c.s.b_general.to_string(): "Hi" }),
        ),
    ] {
        let set = c.set_welcome(&alice, ws, with(wrong)).await;
        assert_eq!(set.status(), StatusCode::BAD_REQUEST, "{what}");
    }
    assert_eq!(first(&bob).await.to_do, "Say hello", "nothing saved");
    let set = c.set_welcome(&alice, ws, with(json!({}))).await;
    assert_eq!(set.status(), StatusCode::NO_CONTENT);
    assert_eq!(first(&bob).await.to_do, "");
}
