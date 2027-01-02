//! Time-outs (beta slice 5b, docs/plans/2026-12-17-beta-slice5.md): a moderator times
//! someone they outrank out for 5 minutes to a week. The person may still read, but not
//! post, react, vote, reply in threads, use apps, speak in voice or start conversations
//! with the workspace's people, until it ends on its own or is lifted.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;

use app_support::{SCOPES, manifest, manifest_for};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, PW, error_code, next_matching};
use yapp_domain::{ClientMessageId, UserId, WorkspaceId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{AuditAction, AuditLogResponse, ListWorkspacesResponse, MessageDto};
use yapp_protocol::peace::TimeoutsResponse;
use yapp_protocol::version::{FEATURES_HEADER, MODERATION};
use yapp_server::app::Config;

/// When `token`'s own time-out in `ws` ends, as their app (speaking `moderation.v1`) is
/// told.
async fn my_timeout(c: &Ctx, token: &str, ws: WorkspaceId) -> Option<time::OffsetDateTime> {
    let list: ListWorkspacesResponse = c
        .http
        .get(c.url("/v1/workspaces"))
        .bearer_auth(token)
        .header("yapp-features", MODERATION)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    list.workspaces
        .iter()
        .find(|w| w.id == ws)
        .unwrap()
        .timed_out_until
}

async fn timed_out_users(c: &Ctx, token: &str, ws: WorkspaceId) -> Vec<UserId> {
    let r = c.get(token, &format!("/v1/workspaces/{ws}/timeouts")).await;
    assert_eq!(r.status(), StatusCode::OK);
    let list: TimeoutsResponse = r.json().await.unwrap();
    list.timeouts.iter().map(|t| t.user.id).collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn a_timed_out_person_cannot_post_react_or_start_dms(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let ch = c.s.a_general;
    let (_, moderator) = c.joined("mona", ws, "moderator").await;
    let (dora, _) = c.joined("dora", ws, "member").await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let mut bobs_app = c.gateway_with(&bob, &["resume.v1", MODERATION]).await;

    let message: MessageDto = c.say(&alice, ch, "hello").await.json().await.unwrap();
    let poll = json!({"client_message_id": ClientMessageId::new(), "body": "",
        "poll": {"question": "Lunch?", "options": ["Pizza", "Sushi"], "choice": "one"}});
    let poll: MessageDto = c.post(&alice, ch, poll).await.json().await.unwrap();
    let pizza = poll.poll.as_ref().unwrap().options[0].id;

    assert_eq!(
        c.time_out(&moderator, ws, c.s.bob, 60).await,
        StatusCode::NO_CONTENT
    );
    let until = next_matching(&mut bobs_app, "moderation.you", |f| match f {
        ServerFrame::ModerationYou {
            workspace_id,
            timed_out_until,
        } if workspace_id == ws => timed_out_until,
        _ => None,
    })
    .await;
    assert_eq!(my_timeout(&c, &bob, ws).await, Some(until));
    assert_eq!(timed_out_users(&c, &moderator, ws).await, [c.s.bob]);

    // Posting, a thread reply, a reaction, a vote, an app command: all refused.
    assert_eq!(error_code(c.say(&bob, ch, "hi").await).await, "timed_out");
    let reply = json!({ "client_message_id": ClientMessageId::new(), "body": "r",
        "thread_root": message.id });
    let reply = c.post(&bob, ch, reply).await;
    assert_eq!(error_code(reply).await, "timed_out");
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
    assert_eq!(error_code(react).await, "timed_out");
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
    assert_eq!(error_code(vote).await, "timed_out");
    let command = c
        .post_json(
            &bob,
            &format!("/v1/channels/{ch}/interactions"),
            &json!({ "type": "command", "installation_id": uuid::Uuid::now_v7(),
                "name": "hello" }),
        )
        .await;
    assert_eq!(error_code(command).await, "timed_out");
    // A new conversation with someone they share only this workspace with.
    let dm = c
        .post_json(&bob, "/v1/dms", &json!({ "user_ids": [dora] }))
        .await;
    assert_eq!(error_code(dm).await, "timed_out");
    // Voice: they may listen, not speak.
    let mut conn = c.pool.acquire().await.unwrap();
    let voice = yapp_server::testing::insert_channel(&c.pool, ws, "lounge", "public").await;
    sqlx::query("UPDATE channels SET medium = 'voice' WHERE id = $1")
        .bind(voice.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let rights = yapp_server::authz::media_rights(&mut conn, c.s.bob, voice)
        .await
        .unwrap();
    assert!(rights.join && !rights.speak, "{rights:?}");

    // Reading still works.
    let r = c.get(&bob, &format!("/v1/channels/{ch}/messages")).await;
    assert_eq!(r.status(), StatusCode::OK);
    // Someone else is untouched.
    assert_eq!(
        c.say(&alice, ch, "fine").await.status(),
        StatusCode::CREATED
    );

    // Lifted early: everything works again.
    assert_eq!(
        c.lift_timeout(&moderator, ws, c.s.bob).await,
        StatusCode::NO_CONTENT
    );
    let lifted = next_matching(&mut bobs_app, "moderation.you lifted", |f| match f {
        ServerFrame::ModerationYou {
            workspace_id,
            timed_out_until: None,
        } if workspace_id == ws => Some(()),
        _ => None,
    })
    .await;
    assert_eq!(lifted, ());
    assert_eq!(my_timeout(&c, &bob, ws).await, None);
    assert_eq!(c.say(&bob, ch, "back").await.status(), StatusCode::CREATED);

    let log: AuditLogResponse = c
        .get(&moderator, &format!("/v1/workspaces/{ws}/audit"))
        .await
        .json()
        .await
        .unwrap();
    let actions: Vec<AuditAction> = log.entries.iter().map(|e| e.action).collect();
    assert!(actions.contains(&AuditAction::TimedOut), "{actions:?}");
    assert!(actions.contains(&AuditAction::TimeoutLifted), "{actions:?}");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_timeout_ends_on_its_own(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    assert_eq!(
        c.time_out(&alice, ws, c.s.bob, 5).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        error_code(c.say(&bob, c.s.a_general, "hi").await).await,
        "timed_out"
    );
    // Five minutes later.
    sqlx::query("UPDATE member_timeouts SET until = now() - interval '1 second'")
        .execute(&c.pool)
        .await
        .unwrap();
    assert_eq!(
        c.say(&bob, c.s.a_general, "hi").await.status(),
        StatusCode::CREATED
    );
    assert_eq!(my_timeout(&c, &bob, ws).await, None);
    assert!(timed_out_users(&c, &alice, ws).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn a_moderator_times_out_only_members_for_five_minutes_to_a_week(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let (mona, moderator) = c.joined("mona", ws, "moderator").await;
    let (milo, _) = c.joined("milo", ws, "moderator").await;
    let bob = c.login("bob").await;
    let alice = c.login("alice").await;

    for (minutes, status) in [(4, 400), (10_081, 400), (5, 204), (10_080, 204)] {
        assert_eq!(
            c.time_out(&moderator, ws, c.s.bob, minutes).await.as_u16(),
            status,
            "{minutes}"
        );
    }
    assert_eq!(
        c.time_out(&moderator, ws, milo, 60).await,
        StatusCode::FORBIDDEN,
        "not another moderator"
    );
    assert_eq!(
        c.time_out(&moderator, ws, c.s.alice, 60).await,
        StatusCode::FORBIDDEN,
        "not the owner"
    );
    assert_eq!(
        c.time_out(&moderator, ws, mona, 60).await,
        StatusCode::BAD_REQUEST,
        "not yourself"
    );
    assert_eq!(
        c.time_out(&bob, ws, mona, 60).await,
        StatusCode::FORBIDDEN,
        "a member can't"
    );
    assert_eq!(
        c.time_out(&moderator, ws, c.s.carol, 60).await,
        StatusCode::NOT_FOUND,
        "someone not in the workspace"
    );
    assert_eq!(
        c.time_out(&moderator, ws, UserId::new(), 60).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.time_out(&alice, ws, milo, 60).await,
        StatusCode::NO_CONTENT,
        "the owner may"
    );
    let r = c.get(&bob, &format!("/v1/workspaces/{ws}/timeouts")).await;
    assert_eq!(
        r.status(),
        StatusCode::FORBIDDEN,
        "members don't see the list"
    );
    let carol = c.login("carol").await;
    let r = c
        .get(&carol, &format!("/v1/workspaces/{ws}/timeouts"))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // Lifting needs the power too.
    assert_eq!(
        c.lift_timeout(&bob, ws, c.s.bob).await,
        StatusCode::FORBIDDEN
    );
}

/// Rewriting an old message is saying something new: a time-out stops it too.
#[sqlx::test(migrations = "./migrations")]
async fn a_timed_out_member_cant_edit_their_messages(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (ws, ch) = (c.s.ws_a, c.s.a_general);
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let said = c.said(&bob, ch, "hello").await;
    assert_eq!(
        c.time_out(&alice, ws, c.s.bob, 60).await,
        StatusCode::NO_CONTENT
    );
    let r = c.edit(&bob, ch, said, "something worse").await;
    assert_eq!(error_code(r).await, "timed_out");
    assert_eq!(
        c.lift_timeout(&alice, ws, c.s.bob).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        c.edit(&bob, ch, said, "hello there").await.status(),
        StatusCode::OK
    );
}

/// A moderator who is timed out may read what moderators read, but not act on anyone
/// until it ends: no lockdowns, time-outs, slow mode, removals, bans or deleting others'
/// messages. They may still leave.
#[sqlx::test(migrations = "./migrations")]
async fn a_timed_out_moderator_cannot_moderate(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (ws, ch) = (c.s.ws_a, c.s.a_general);
    let alice = c.login("alice").await;
    let (mod_id, moderator) = c.joined("mona", ws, "moderator").await;
    let (_, dora) = c.joined("dora", ws, "member").await;
    let dora_said = c.said(&dora, ch, "hi").await;
    assert_eq!(
        c.time_out(&alice, ws, mod_id, 60).await,
        StatusCode::NO_CONTENT
    );

    let r = c.lock_down(&moderator, ws).await;
    assert_eq!(error_code(r).await, "timed_out");
    let r = c
        .put_json(
            &moderator,
            &format!("/v1/workspaces/{ws}/timeouts/{}", c.s.bob),
            &json!({ "minutes": 60 }),
        )
        .await;
    assert_eq!(error_code(r).await, "timed_out");
    let r = c
        .put_json(
            &moderator,
            &format!("/v1/channels/{ch}/slow-mode"),
            &json!({ "seconds": 10 }),
        )
        .await;
    assert_eq!(error_code(r).await, "timed_out");
    let r = c
        .put_json(
            &moderator,
            &format!("/v1/workspaces/{ws}/bans/{}", c.s.bob),
            &json!({ "reason": "" }),
        )
        .await;
    assert_eq!(error_code(r).await, "timed_out");
    let r = c
        .delete(
            &moderator,
            &format!("/v1/channels/{ch}/messages/{dora_said}"),
        )
        .await;
    assert_eq!(error_code(r).await, "timed_out");
    let r = c
        .delete(
            &moderator,
            &format!("/v1/workspaces/{ws}/members/{}", c.s.bob),
        )
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "timed_out");
    // Reading is still theirs.
    let r = c
        .get(&moderator, &format!("/v1/workspaces/{ws}/timeouts"))
        .await;
    assert_eq!(r.status(), StatusCode::OK);

    // Lifted, they moderate again; a lockdown they started they may lift.
    assert_eq!(
        c.lift_timeout(&alice, ws, mod_id).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        c.lock_down(&moderator, ws).await.status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        c.time_out(&alice, ws, mod_id, 60).await,
        StatusCode::NO_CONTENT
    );
    let r = c.lift_lockdown(&moderator, ws).await;
    assert_eq!(error_code(r).await, "timed_out");
    let r = c.lift_timeout(&moderator, ws, c.s.bob).await;
    assert_eq!(
        r,
        StatusCode::FORBIDDEN,
        "timed out: refused, as `timed_out`"
    );
    // Leaving is always theirs.
    let r = c
        .delete(&moderator, &format!("/v1/workspaces/{ws}/members/{mod_id}"))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
}

/// A management request: its method, path and body.
type Request = (&'static str, String, Body);

enum Body {
    None,
    Json(Value),
    Image,
}

/// A valid 1×1 PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

/// Send `request` as `token`: the status, and what was answered.
async fn send(c: &Ctx, token: &str, (method, path, body): &Request) -> (StatusCode, String) {
    let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
    let r = c
        .http
        .request(method, c.url(path))
        .bearer_auth(token)
        .header(FEATURES_HEADER, MODERATION);
    let r = match body {
        Body::None => r,
        Body::Json(v) => r.json(v),
        Body::Image => r.body(PNG.to_vec()),
    };
    let r = r.send().await.unwrap();
    (r.status(), r.text().await.unwrap())
}

/// Every way an admin manages a workspace is closed to one who is timed out, and open
/// again when it's lifted, so the requests below are real ones. A new way to manage
/// belongs in this list.
#[sqlx::test(migrations = "./migrations")]
async fn a_timed_out_admin_manages_nothing(pool: PgPool) {
    use Body::{Image, Json, None};
    let config = Config {
        mcp: true,
        docs: true,
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let (ws, ch, private) = (c.s.ws_a, c.s.a_general, c.s.a_private);
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (adam, admin) = c.joined("adam", ws, "admin").await;
    let (dora, _) = c.joined("dora", ws, "member").await;
    let (milo, _) = c.joined("milo", ws, "member").await;
    yapp_server::testing::add_channel_member(&c.pool, private, adam).await;

    // Something of each kind to manage, made by the owner.
    let made = async |request: Request| -> Value {
        let (status, text) = send(&c, &alice, &request).await;
        assert!(status.is_success(), "{} {}: {text}", request.0, request.1);
        serde_json::from_str(&text).unwrap_or(Value::Null)
    };
    let workspace = |path: &str| format!("/v1/workspaces/{ws}{path}");
    let id = |v: &Value, at: &str| v.pointer(at).unwrap().as_str().unwrap().to_owned();
    // A join link is its maker's to end, so this one is Adam's own.
    let invite = ("POST", workspace("/invites"), Json(json!({})));
    let (_, invite) = send(&c, &admin, &invite).await;
    let invite = id(&serde_json::from_str(&invite).unwrap(), "/invite/id");
    let emoji = id(&made(("PUT", workspace("/emoji/old"), Image)).await, "/id");
    let sticker = made(("POST", workspace("/stickers?name=Old"), Image)).await;
    let sticker = id(&sticker, "/id");
    let proof = json!({ "password": PW });
    let hook = json!({ "name": "Old", "channel_id": ch, "proof": proof });
    let hook = made(("POST", workspace("/webhooks"), Json(hook))).await;
    let hook = id(&hook, "/webhook/id");
    let tools = Json(json!({ "enabled": true }));
    made(("PUT", workspace("/ai-tools"), tools)).await;
    let mint = json!({ "workspace_id": ws, "name": "Mine", "password": PW });
    let ai_token = c.post_json(&bob, "/v1/account/ai-tokens", &mint).await;
    let ai_token = id(&ai_token.json().await.unwrap(), "/token/id");
    let app = c.registered(&alice).await.app.id;
    let installed = c.installed(&alice, ws, app).await.installation.id;
    let more = ["members:read", "messages:read", "messages:write"];
    let r = c.upload(&alice, app, &manifest("2.0.0", &more)).await;
    assert_eq!(r.status(), StatusCode::OK);
    let other = manifest_for("com.example.dice", "1.0.0", &SCOPES, "");
    let other: Value = c.register(&alice, &other).await.json().await.unwrap();
    let other = other.pointer("/app/id").unwrap().clone();
    let r = c
        .patch_app(
            &alice,
            other.as_str().unwrap().parse().unwrap(),
            json!({ "shared": true }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let served = Json(json!({ "name": "Friday", "proof": proof }));
    let served = ("POST", format!("/v1/channels/{ch}/panels/make"), served);
    let served = id(&made(served).await, "/installation_id");
    sqlx::query(
        "INSERT INTO games (id, name, maker, version, licence, kind, by_keyboard, package, size, \
             digest, app_id) \
         SELECT id, 'Lantern', 'Ada', '1', 'MIT', 'web', true, id, 1, repeat('0f', 32), app_id \
         FROM app_installations WHERE id = $1::uuid",
    )
    .bind(&served)
    .execute(&c.pool)
    .await
    .unwrap();
    let word = json!({ "pattern": "durian", "action": "hold" });
    let word = made(("POST", workspace("/word-filter"), Json(word))).await;
    let word = id(&word, "/id");
    let doc = Json(json!({ "title": "Old" }));
    let doc = id(&made(("POST", workspace("/docs"), doc)).await, "/id");
    let said = c.said(&bob, ch, "hello").await;
    for _ in 0..2 {
        let text = json!({ "client_message_id": ClientMessageId::new(), "body": "durian" });
        let post = ("POST", format!("/v1/channels/{ch}/messages"), Json(text));
        assert_eq!(send(&c, &bob, &post).await.0, StatusCode::ACCEPTED);
    }
    let held = made(("GET", workspace("/held"), None)).await;
    let (first, second) = (id(&held, "/held/0/id"), id(&held, "/held/1/id"));
    let report = json!({ "user": { "workspace_id": ws, "user_id": milo }, "reason": "spam" });
    let r = c.post_json(&bob, "/v1/reports", &report).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let reports = made(("GET", workspace("/reports"), None)).await;
    let report = id(&reports, "/groups/0/reports/0/id");

    // In an order that works when each is allowed.
    let channel = |path: &str| format!("/v1/channels/{ch}{path}");
    let app_at = |path: &str| format!("/v1/installations/{installed}{path}");
    let minutes = json!({ "minutes": 5 });
    let manages: Vec<Request> = vec![
        (
            "POST",
            workspace("/channels"),
            Json(json!({ "name": "new", "kind": "public" })),
        ),
        ("PUT", channel("/name"), Json(json!({ "name": "lobby" }))),
        ("PUT", channel("/topic"), Json(json!({ "topic": "hi" }))),
        ("PUT", channel("/slow-mode"), Json(json!({ "seconds": 10 }))),
        (
            "PUT",
            format!("/v1/channels/{private}/members/{dora}"),
            None,
        ),
        (
            "DELETE",
            format!("/v1/channels/{private}/members/{dora}"),
            None,
        ),
        ("PUT", channel(&format!("/messages/{said}/pin")), None),
        ("DELETE", channel(&format!("/messages/{said}/pin")), None),
        ("DELETE", channel(&format!("/messages/{said}")), None),
        ("POST", workspace("/invites"), Json(json!({}))),
        ("DELETE", workspace(&format!("/invites/{invite}")), None),
        ("PUT", workspace("/emoji/fresh"), Image),
        ("DELETE", workspace(&format!("/emoji/{emoji}")), None),
        ("POST", workspace("/stickers?name=New"), Image),
        ("DELETE", workspace(&format!("/stickers/{sticker}")), None),
        (
            "POST",
            workspace("/webhooks"),
            Json(json!({ "name": "New", "channel_id": ch, "proof": proof })),
        ),
        (
            "POST",
            format!("/v1/webhooks/{hook}/regenerate"),
            Json(json!({ "proof": proof })),
        ),
        ("DELETE", format!("/v1/webhooks/{hook}"), None),
        (
            "POST",
            workspace("/apps"),
            Json(
                json!({ "app_id": other, "version": "1.0.0", "scopes": SCOPES, "proof": { "password": PW } }),
            ),
        ),
        (
            "POST",
            app_at("/approve"),
            Json(json!({ "version": "2.0.0", "scopes": more })),
        ),
        ("POST", app_at("/disable"), None),
        ("POST", app_at("/enable"), None),
        ("POST", app_at("/token"), Json(json!({ "proof": proof }))),
        ("POST", app_at("/test-event"), None),
        ("POST", format!("/v1/installations/{served}/writes"), None),
        (
            "POST",
            format!("/v1/installations/{served}/games"),
            Json(json!({ "games": [served] })),
        ),
        (
            "POST",
            channel("/panels/make"),
            Json(json!({ "name": "Thursday", "proof": proof })),
        ),
        ("DELETE", app_at(""), None),
        (
            "DELETE",
            workspace(&format!("/ai-tools/tokens/{ai_token}")),
            None,
        ),
        (
            "PUT",
            workspace("/ai-tools"),
            Json(json!({ "enabled": false })),
        ),
        (
            "PUT",
            workspace("/welcome"),
            Json(json!({ "description": "Hi" })),
        ),
        ("POST", workspace("/docs"), Json(json!({ "title": "New" }))),
        (
            "PUT",
            format!("/v1/docs/{doc}"),
            Json(json!({ "title": "Old", "text": "Hi", "version": 1 })),
        ),
        (
            "PUT",
            format!("/v1/docs/{doc}/place"),
            Json(json!({ "parent": null })),
        ),
        (
            "PUT",
            format!("/v1/docs/{doc}/access"),
            Json(json!({ "from": 1, "everyone": true })),
        ),
        ("POST", format!("/v1/docs/{doc}/pictures"), Image),
        ("DELETE", format!("/v1/docs/{doc}"), None),
        (
            "POST",
            workspace("/word-filter"),
            Json(json!({ "pattern": "pomelo", "action": "block" })),
        ),
        (
            "PUT",
            workspace("/word-filter/note"),
            Json(json!({ "note": "no fruit" })),
        ),
        ("DELETE", workspace(&format!("/word-filter/{word}")), None),
        ("POST", format!("/v1/held/{first}/release"), None),
        ("DELETE", format!("/v1/held/{second}"), None),
        (
            "POST",
            format!("/v1/reports/{report}/resolve"),
            Json(json!({ "action": "dismiss" })),
        ),
        (
            "PUT",
            workspace(&format!("/timeouts/{milo}")),
            Json(minutes),
        ),
        ("DELETE", workspace(&format!("/timeouts/{milo}")), None),
        (
            "PUT",
            workspace(&format!("/bans/{milo}")),
            Json(json!({ "reason": "" })),
        ),
        ("DELETE", workspace(&format!("/bans/{milo}")), None),
        ("DELETE", workspace(&format!("/members/{dora}")), None),
        ("PUT", workspace("/lockdown"), Json(json!({ "reason": "" }))),
        ("DELETE", workspace("/lockdown"), None),
    ];

    assert_eq!(
        c.time_out(&alice, ws, adam, 60).await,
        StatusCode::NO_CONTENT
    );
    let mut open = Vec::new();
    for request in &manages {
        let (status, text) = send(&c, &admin, request).await;
        if status != StatusCode::FORBIDDEN || !text.contains("\"timed_out\"") {
            open.push(format!("{} {}: {status} {text}", request.0, request.1));
        }
    }
    assert!(
        open.is_empty(),
        "open to a timed-out admin:\n{}",
        open.join("\n")
    );
    // What managers read stays theirs.
    for path in [
        "/invites",
        "/apps",
        "/webhooks",
        "/ai-tools",
        "/word-filter",
        "/held",
        "/reports",
        "/timeouts",
        "/bans",
        "/audit",
    ] {
        let r = send(&c, &admin, &("GET", workspace(path), None)).await;
        assert_eq!(r.0, StatusCode::OK, "{path}: {}", r.1);
    }

    assert_eq!(
        c.lift_timeout(&alice, ws, adam).await,
        StatusCode::NO_CONTENT
    );
    for request in &manages {
        let (status, text) = send(&c, &admin, request).await;
        assert!(
            status.is_success(),
            "{} {}: {status} {text}",
            request.0,
            request.1
        );
    }
}

/// Being in a private channel is enough to add someone to it, so a member's time-out
/// stops that too. They may still leave it.
#[sqlx::test(migrations = "./migrations")]
async fn a_timed_out_member_lets_nobody_into_a_private_channel(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (ws, private) = (c.s.ws_a, c.s.a_private);
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (dora, _) = c.joined("dora", ws, "member").await;
    yapp_server::testing::add_channel_member(&c.pool, private, c.s.bob).await;
    assert_eq!(
        c.time_out(&alice, ws, c.s.bob, 60).await,
        StatusCode::NO_CONTENT
    );
    let members = format!("/v1/channels/{private}/members");
    let r = c
        .put_json(&bob, &format!("{members}/{dora}"), &json!({}))
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "timed_out");
    let r = c.delete(&bob, &format!("{members}/{}", c.s.bob)).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
}
