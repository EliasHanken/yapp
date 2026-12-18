//! Time-outs (beta slice 5b, docs/plans/2026-12-17-beta-slice5.md): a moderator times
//! someone they outrank out for 5 minutes to a week. The person may still read, but not
//! post, react, vote, reply in threads, use apps, speak in voice or start conversations
//! with the workspace's people, until it ends on its own or is lifted.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/peace.rs"]
mod peace;
mod support;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::{Ctx, error_code, next_matching};
use yapp_domain::{ClientMessageId, UserId, WorkspaceId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{AuditAction, AuditLogResponse, ListWorkspacesResponse, MessageDto};
use yapp_protocol::peace::TimeoutsResponse;
use yapp_protocol::version::MODERATION;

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
/// until it ends: no lockdowns, time-outs, slow mode, bans or deleting others' messages.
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
}
