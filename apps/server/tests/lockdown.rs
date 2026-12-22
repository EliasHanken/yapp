//! Raid lockdown (beta slice 5b, docs/plans/2026-12-17-beta-slice5.md): one button
//! pauses every invite to the workspace, makes those who joined in the hour before
//! read-only and slows every channel to at least 30 s, with a banner for everyone; one
//! button lifts it. A spike of joins suggests one to moderators, never more.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::{Ctx, Ws, error_code, next_matching};
use yapp_domain::WorkspaceId;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{
    AuditAction, AuditLogResponse, CreateInviteResponse, ListWorkspacesResponse,
};
use yapp_protocol::peace::LockdownDto;
use yapp_protocol::version::{FEATURES_HEADER, MODERATION, ONBOARDING};
use yapp_server::app::Config;
use yapp_server::invites;

const PUBLIC: &str = "https://chat.example.org";

/// Workspace A may make sign-up links; the invite page has a public address.
async fn ctx(pool: PgPool) -> Ctx {
    let config = Config {
        workspace_sign_up: true,
        public_origin: Some(PUBLIC.into()),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    assert!(
        invites::set_sign_up_allowed(&c.pool, c.s.ws_a, true)
            .await
            .unwrap()
    );
    c
}

impl Ctx {
    async fn link(&self, token: &str, ws: WorkspaceId, creates_accounts: bool) -> String {
        let r = self
            .http
            .post(self.url(&format!("/v1/workspaces/{ws}/invites")))
            .bearer_auth(token)
            .header(FEATURES_HEADER, ONBOARDING)
            .json(&json!({ "creates_accounts": creates_accounts, "max_uses": 5 }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<CreateInviteResponse>().await.unwrap().code
    }

    async fn lockdown_shown(&self, token: &str, ws: WorkspaceId) -> Option<LockdownDto> {
        let list: ListWorkspacesResponse = self
            .http
            .get(self.url("/v1/workspaces"))
            .bearer_auth(token)
            .header(FEATURES_HEADER, MODERATION)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        list.workspaces
            .into_iter()
            .find(|w| w.id == ws)
            .unwrap()
            .lockdown
    }

    async fn join_with(&self, token: &str, code: &str) -> StatusCode {
        self.post_json(token, "/v1/invites/join", &json!({ "code": code }))
            .await
            .status()
    }

    async fn sign_up_with(&self, code: &str, username: &str) -> StatusCode {
        self.http
            .post(self.url("/v1/accounts"))
            .header(FEATURES_HEADER, ONBOARDING)
            .json(&json!({ "invite": code, "username": username,
                "display_name": "New", "password": "correct horse battery staple" }))
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn page_invites(&self, code: &str) -> bool {
        let body = self
            .http
            .get(self.url(&format!("/i/{code}")))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        body.contains("invited to Workspace A")
    }

    /// Say that `user` joined `ws` `minutes_ago`.
    async fn joined_ago(&self, ws: WorkspaceId, user: yapp_domain::UserId, minutes_ago: i32) {
        sqlx::query(
            "UPDATE memberships SET created_at = now() - make_interval(mins => $3) \
             WHERE workspace_id = $1 AND user_id = $2",
        )
        .bind(ws.as_uuid())
        .bind(user.as_uuid())
        .bind(minutes_ago)
        .execute(&self.pool)
        .await
        .unwrap();
    }
}

async fn lockdown_frame(ws: &mut Ws, workspace: WorkspaceId) -> Option<LockdownDto> {
    next_matching(ws, "workspace.lockdown", |f| match f {
        ServerFrame::WorkspaceLockdown {
            workspace_id,
            lockdown,
        } if workspace_id == workspace => Some(lockdown),
        _ => None,
    })
    .await
}

#[sqlx::test(migrations = "./migrations")]
async fn lockdown_pauses_every_invite_and_lifting_it_restores_them(pool: PgPool) {
    let c = ctx(pool).await;
    let ws = c.s.ws_a;
    let alice = c.login("alice").await;
    let (_, moderator) = c.joined("mona", ws, "moderator").await;
    let bob = c.login("bob").await;
    let carol = c.login("carol").await;
    let join_link = c.link(&alice, ws, false).await;
    let sign_up_link = c.link(&alice, ws, true).await;
    let mut bobs_app = c.gateway_with(&bob, &["resume.v1", MODERATION]).await;
    assert!(c.page_invites(&join_link).await);

    assert_eq!(
        c.lock_down(&bob, ws).await.status(),
        StatusCode::FORBIDDEN,
        "a member can't"
    );
    assert_eq!(
        c.lock_down(&moderator, ws).await.status(),
        StatusCode::NO_CONTENT
    );
    let r = c.lock_down(&moderator, ws).await;
    assert_eq!(error_code(r).await, "conflict", "already started");
    let shown = lockdown_frame(&mut bobs_app, ws).await.expect("started");
    assert_eq!(shown.reason, "raid");
    assert_eq!(c.lockdown_shown(&bob, ws).await, Some(shown));

    // Every invite paused: joining, signing up, and the page.
    assert_eq!(
        c.join_with(&carol, &join_link).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        c.sign_up_with(&sign_up_link, "dana").await,
        StatusCode::BAD_REQUEST
    );
    assert!(!c.page_invites(&join_link).await);
    // Nothing revoked: the owner still sees them.
    let list = c.get(&alice, &format!("/v1/workspaces/{ws}/invites")).await;
    let list: serde_json::Value = list.json().await.unwrap();
    assert_eq!(list["invites"].as_array().unwrap().len(), 2);

    assert_eq!(
        c.lift_lockdown(&moderator, ws).await.status(),
        StatusCode::NO_CONTENT
    );
    let r = c.lift_lockdown(&moderator, ws).await;
    assert_eq!(error_code(r).await, "conflict", "already lifted");
    assert_eq!(lockdown_frame(&mut bobs_app, ws).await, None, "lifted");
    assert_eq!(c.lockdown_shown(&bob, ws).await, None);
    assert!(c.page_invites(&join_link).await);
    assert_eq!(c.join_with(&carol, &join_link).await, StatusCode::OK);
    assert_eq!(c.sign_up_with(&sign_up_link, "dana").await, StatusCode::OK);

    let log: AuditLogResponse = c
        .get(&alice, &format!("/v1/workspaces/{ws}/audit"))
        .await
        .json()
        .await
        .unwrap();
    let actions: Vec<AuditAction> = log.entries.iter().map(|e| e.action).collect();
    assert!(actions.contains(&AuditAction::LockdownStarted));
    assert!(actions.contains(&AuditAction::LockdownLifted));
}

#[sqlx::test(migrations = "./migrations")]
async fn lockdown_makes_the_last_hours_joiners_read_only(pool: PgPool) {
    let c = ctx(pool).await;
    let ws = c.s.ws_a;
    let ch = c.s.a_general;
    let alice = c.login("alice").await;
    let (newcomer, newcomer_token) = c.joined("nina", ws, "member").await;
    let bob = c.login("bob").await;
    c.joined_ago(ws, c.s.bob, 24 * 60).await;
    c.joined_ago(ws, newcomer, 20).await;

    c.lock_down(&alice, ws).await;
    let r = c.say(&newcomer_token, ch, "spam").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = c
        .get(&newcomer_token, &format!("/v1/channels/{ch}/messages"))
        .await;
    assert_eq!(r.status(), StatusCode::OK, "they may still read");
    assert_eq!(
        c.say(&bob, ch, "here a while").await.status(),
        StatusCode::CREATED
    );

    c.lift_lockdown(&alice, ws).await;
    assert_eq!(
        c.say(&newcomer_token, ch, "hello").await.status(),
        StatusCode::CREATED
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn lockdown_slows_every_channel_to_at_least_30_s(pool: PgPool) {
    let c = ctx(pool).await;
    let ws = c.s.ws_a;
    let ch = c.s.a_general;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    c.joined_ago(ws, c.s.bob, 24 * 60).await;
    c.lock_down(&alice, ws).await;

    assert_eq!(c.say(&bob, ch, "one").await.status(), StatusCode::CREATED);
    let r = c.say(&bob, ch, "two").await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    let retry: u64 = r.headers()["retry-after"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((20..=30).contains(&retry), "{retry}");
    // A longer slow mode stays longer.
    c.set_slow_mode(&alice, ch, 600).await;
    let r = c.say(&bob, ch, "two").await;
    let retry: u64 = r.headers()["retry-after"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!(retry > 500, "{retry}");
    // The owner is exempt, as from any slow mode.
    for text in ["a", "b"] {
        assert_eq!(c.say(&alice, ch, text).await.status(), StatusCode::CREATED);
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_join_spike_suggests_a_lockdown_to_moderators_only(pool: PgPool) {
    let c = ctx(pool).await;
    let ws = c.s.ws_a;
    let alice = c.login("alice").await;
    let (_, moderator) = c.joined("mona", ws, "moderator").await;
    let bob = c.login("bob").await;
    let mut moderators_app = c.gateway_with(&moderator, &["resume.v1", MODERATION]).await;
    let mut bobs_app = c.gateway_with(&bob, &["resume.v1", MODERATION]).await;
    let link = c.link(&alice, ws, false).await;
    // Room for the spike.
    sqlx::query("UPDATE invites SET max_uses = 100")
        .execute(&c.pool)
        .await
        .unwrap();

    // Ten joins in ten minutes is the floor: the eleventh suggests it.
    for n in 0..11 {
        let name = format!("raider{n}");
        let id = yapp_server::testing::insert_user(
            &c.pool,
            &name,
            &yapp_server::auth::hash_password(support::PW).unwrap(),
        )
        .await;
        let token = c.login(&name).await;
        assert_eq!(c.join_with(&token, &link).await, StatusCode::OK);
        let _ = id;
    }
    let joins = next_matching(
        &mut moderators_app,
        "moderation.suggest_lockdown",
        |f| match f {
            ServerFrame::SuggestLockdown {
                workspace_id,
                joins,
            } if workspace_id == ws => Some(joins),
            _ => None,
        },
    )
    .await;
    assert!(joins >= 11, "{joins}");
    // A member hears nothing of it.
    let heard = tokio::time::timeout(std::time::Duration::from_millis(500), async {
        next_matching(&mut bobs_app, "a suggestion", |f| {
            matches!(f, ServerFrame::SuggestLockdown { .. }).then_some(())
        })
        .await
    })
    .await;
    assert!(heard.is_err(), "members aren't told");
}

#[sqlx::test(migrations = "./migrations")]
async fn older_apps_get_no_new_fields_or_frames(pool: PgPool) {
    let c = ctx(pool).await;
    let ws = c.s.ws_a;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let mut old_app = c.gateway_with(&bob, &["resume.v1"]).await;
    c.set_slow_mode(&alice, c.s.a_general, 30).await;
    c.time_out(&alice, ws, c.s.bob, 60).await;
    c.lock_down(&alice, ws).await;

    let list: serde_json::Value = c.get(&bob, "/v1/workspaces").await.json().await.unwrap();
    let text = list.to_string();
    for field in ["slow_mode_s", "lockdown", "timed_out_until"] {
        assert!(!text.contains(field), "{field} in {text}");
    }
    let heard = tokio::time::timeout(std::time::Duration::from_millis(500), async {
        next_matching(&mut old_app, "a 5b frame", |f| {
            matches!(
                f,
                ServerFrame::WorkspaceLockdown { .. } | ServerFrame::ModerationYou { .. }
            )
            .then_some(())
        })
        .await
    })
    .await;
    assert!(heard.is_err(), "no new frames");
}

/// Someone read-only in a lockdown can't rewrite what they posted before it either.
#[sqlx::test(migrations = "./migrations")]
async fn a_lockdown_newcomer_cant_edit_their_messages(pool: PgPool) {
    let c = ctx(pool).await;
    let (ws, ch) = (c.s.ws_a, c.s.a_general);
    let alice = c.login("alice").await;
    let (newcomer, nina) = c.joined("nina", ws, "member").await;
    c.joined_ago(ws, newcomer, 20).await;
    let said = c.said(&nina, ch, "hi all").await;
    c.lock_down(&alice, ws).await;
    let r = c.edit(&nina, ch, said, "spam spam").await;
    assert_eq!(error_code(r).await, "forbidden");
    c.lift_lockdown(&alice, ws).await;
    assert_eq!(
        c.edit(&nina, ch, said, "hi everyone").await.status(),
        StatusCode::OK
    );
}

/// Nor start a conversation with someone they share only that workspace with.
#[sqlx::test(migrations = "./migrations")]
async fn a_lockdown_newcomer_cant_start_a_conversation(pool: PgPool) {
    let c = ctx(pool).await;
    let ws = c.s.ws_a;
    let alice = c.login("alice").await;
    let (newcomer, nina) = c.joined("nina", ws, "member").await;
    c.joined_ago(ws, newcomer, 20).await;
    c.lock_down(&alice, ws).await;
    let r = c
        .post_json(&nina, "/v1/dms", &json!({ "user_ids": [c.s.alice] }))
        .await;
    assert_eq!(error_code(r).await, "forbidden");
    c.lift_lockdown(&alice, ws).await;
    let r = c
        .post_json(&nina, "/v1/dms", &json!({ "user_ids": [c.s.alice] }))
        .await;
    assert!(r.status().is_success(), "{}", r.status());
}
