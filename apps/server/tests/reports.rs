//! Reports (beta slice 5a, docs/plans/2026-12-17-beta-slice5.md): a member reports a
//! message or a person; that workspace's moderators see it (with the message as it was)
//! and act on it, through the actions' own checks; the reporter learns nothing more,
//! and a report can't be used to learn about what you can't read.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, PW, error_code};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, ClientMessageId, MessageId, UserId, WorkspaceId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{AuditAction, AuditLogResponse, MessageDto};
use yapp_protocol::reports::{ReportGroupDto, ReportStatus, ReportsResponse};
use yapp_protocol::version::{DIRECTORY, MODERATION, THREADS};
use yapp_server::auth::hash_password;
use yapp_server::testing::{add_channel_member, add_member, insert_user};

/// Reports, held as someone resolving them holds them.
const REPORTS: &str = "SELECT 1 FROM reports WHERE id = ANY($1) FOR UPDATE";

impl Ctx {
    async fn member(&self, name: &str, ws: WorkspaceId, role: &str) -> (UserId, String) {
        let id = insert_user(&self.pool, name, &hash_password(PW).unwrap()).await;
        add_member(&self.pool, ws, id, role).await;
        (id, self.login(name).await)
    }

    async fn say(&self, token: &str, ch: ChannelId, text: &str) -> MessageDto {
        let body = json!({ "client_message_id": ClientMessageId::new(), "body": text });
        let r = self.post(token, ch, body).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn report(&self, token: &str, body: Value) -> reqwest::Response {
        self.post_json(token, "/v1/reports", &body).await
    }

    async fn report_message(&self, token: &str, m: &MessageDto, reason: &str) -> StatusCode {
        let body = json!({
            "message": { "channel_id": m.channel_id, "message_id": m.id },
            "reason": reason,
        });
        self.report(token, body).await.status()
    }

    async fn queue(&self, token: &str, ws: WorkspaceId) -> Vec<ReportGroupDto> {
        let r = self
            .get(token, &format!("/v1/workspaces/{ws}/reports"))
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<ReportsResponse>().await.unwrap().groups
    }

    async fn resolve(&self, token: &str, group: &ReportGroupDto, body: Value) -> reqwest::Response {
        let id = group.reports[0].id;
        self.post_json(token, &format!("/v1/reports/{id}/resolve"), &body)
            .await
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_report_reaches_only_that_workspace_s_moderators(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let (_, dave) = c.member("dave", ws, "moderator").await;
    let bob = c.login("bob").await;
    let alice = c.login("alice").await;
    let carol = c.login("carol").await;
    let mut dave_ws = c.gateway_with(&dave, &[MODERATION]).await;
    assert_eq!(heard_open(&mut dave_ws).await, 0, "none as it connects");
    let mut dave_old = c.gateway_with(&dave, &[THREADS]).await;
    let mut bob_ws = c.gateway_with(&bob, &[MODERATION]).await;
    let m = c.say(&bob, c.s.a_general, "you are all fools").await;
    assert_eq!(
        c.report_message(&alice, &m, "harassment").await,
        StatusCode::NO_CONTENT
    );
    let open = support::next_matching(&mut dave_ws, "reports.changed", |f| match f {
        ServerFrame::ReportsChanged { workspace_id, open } => Some((workspace_id, open)),
        _ => None,
    })
    .await;
    assert_eq!(open, (ws, 1));
    // Nobody else hears of it: not bob (who reported), nor an app without moderation.
    let later = json!({ "client_message_id": ClientMessageId::new(), "body": "later" });
    assert!(
        c.post(&alice, c.s.a_general, later)
            .await
            .status()
            .is_success()
    );
    for ws in [&mut dave_old, &mut bob_ws] {
        let heard = support::next_matching(ws, "the later message", |f| match f {
            ServerFrame::ReportsChanged { .. } => Some(true),
            ServerFrame::MessageCreated { .. } => Some(false),
            _ => None,
        })
        .await;
        assert!(!heard);
    }
    // The queue: the workspace's moderators, owner and admins; nobody else.
    let queue = c.queue(&dave, ws).await;
    assert_eq!(queue.len(), 1);
    let group = &queue[0];
    assert_eq!(group.message_id, Some(m.id));
    assert_eq!(group.target.as_ref().map(|u| u.id), Some(c.s.bob));
    assert_eq!(group.status, ReportStatus::Open);
    let snapshot = group.snapshot.as_ref().unwrap();
    assert_eq!(snapshot.body, "you are all fools");
    assert_eq!(c.queue(&alice, ws).await.len(), 1);
    let r = c.get(&bob, &format!("/v1/workspaces/{ws}/reports")).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = c.get(&carol, &format!("/v1/workspaces/{ws}/reports")).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert!(
        c.queue(&carol, c.s.ws_b).await.is_empty(),
        "not another workspace's"
    );
}

/// A moderator's app hears how many wait as it connects (its badge isn't empty after a
/// start or a reconnect), and hears none wait once they're no longer a moderator.
#[sqlx::test(migrations = "./migrations")]
async fn a_moderator_hears_the_count_on_connect_and_none_once_demoted(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let (dave_id, dave) = c.member("dave", ws, "moderator").await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let m = c.say(&bob, c.s.a_general, "you are all fools").await;
    assert_eq!(
        c.report_message(&alice, &m, "harassment").await,
        StatusCode::NO_CONTENT
    );
    // As the app connects: with the directory, a role change doesn't drop the connection.
    let mut dave_ws = c.gateway_with(&dave, &[MODERATION, DIRECTORY]).await;
    let open = support::next_matching(&mut dave_ws, "reports.changed", |f| match f {
        ServerFrame::ReportsChanged { workspace_id, open } => Some((workspace_id, open)),
        _ => None,
    })
    .await;
    assert_eq!(open, (ws, 1));
    // Closed: heard live, and by an app that connects after it.
    let group = c.queue(&dave, ws).await.remove(0);
    let r = c
        .resolve(&alice, &group, json!({ "action": "dismiss" }))
        .await;
    assert!(r.status().is_success(), "{}", r.status());
    assert_eq!(heard_open(&mut dave_ws).await, 0);
    let mut later = c.gateway_with(&dave, &[MODERATION, DIRECTORY]).await;
    assert_eq!(heard_open(&mut later).await, 0);
    // A member isn't told on connect.
    let mut bob_ws = c.gateway_with(&bob, &[MODERATION]).await;
    c.say(&alice, c.s.a_general, "later").await;
    let heard = support::next_matching(&mut bob_ws, "the later message", |f| match f {
        ServerFrame::ReportsChanged { .. } => Some(true),
        ServerFrame::MessageCreated { .. } => Some(false),
        _ => None,
    })
    .await;
    assert!(!heard);
    // Demoted: nothing waits for dave any more.
    let r = c
        .http
        .put(c.url(&format!("/v1/workspaces/{ws}/members/{dave_id}/role")))
        .bearer_auth(&alice)
        .json(&json!({ "role": "member" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(heard_open(&mut dave_ws).await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_reporter_never_learns_who_else_reported(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let (_, dave) = c.member("dave", ws, "moderator").await;
    let (_, nia) = c.member("nia", ws, "member").await;
    let bob = c.login("bob").await;
    let alice = c.login("alice").await;
    let m = c.say(&bob, c.s.a_general, "buy coins").await;
    for token in [&alice, &nia] {
        assert_eq!(
            c.report_message(token, &m, "spam").await,
            StatusCode::NO_CONTENT
        );
    }
    // The answer to a report is empty, the second as the first; reporters have no queue.
    let again = c
        .report(
            &nia,
            json!({ "message": { "channel_id": m.channel_id, "message_id": m.id }, "reason": "spam" }),
        )
        .await;
    assert_eq!(again.status(), StatusCode::NO_CONTENT);
    assert!(again.bytes().await.unwrap().is_empty());
    // Moderators see both, grouped, with who reported.
    let queue = c.queue(&dave, ws).await;
    assert_eq!(queue.len(), 1);
    assert_eq!(
        queue[0].reports.len(),
        2,
        "a duplicate open report records nothing new"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn reporting_something_you_cannot_read_is_404(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let carol = c.login("carol").await;
    let secret = c.say(&alice, c.s.a_private, "plans").await;
    assert_eq!(
        c.report_message(&bob, &secret, "spam").await,
        StatusCode::NOT_FOUND
    );
    // A message id in a channel you can read, but from elsewhere: not found either.
    let forged = json!({
        "message": { "channel_id": c.s.a_general, "message_id": secret.id },
        "reason": "spam",
    });
    assert_eq!(c.report(&bob, forged).await.status(), StatusCode::NOT_FOUND);
    let nothing = json!({
        "message": { "channel_id": c.s.a_general, "message_id": MessageId::new() },
        "reason": "spam",
    });
    assert_eq!(
        c.report(&bob, nothing).await.status(),
        StatusCode::NOT_FOUND
    );
    // A person you don't share the workspace with.
    let stranger = json!({
        "user": { "user_id": c.s.carol, "workspace_id": c.s.ws_a },
        "reason": "harassment",
    });
    assert_eq!(
        c.report(&bob, stranger).await.status(),
        StatusCode::NOT_FOUND
    );
    let outsider = json!({
        "user": { "user_id": c.s.bob, "workspace_id": c.s.ws_a },
        "reason": "harassment",
    });
    assert_eq!(
        c.report(&carol, outsider).await.status(),
        StatusCode::NOT_FOUND
    );
    // Yourself, both or neither, a long note, an unknown reason: invalid.
    let me = json!({ "user": { "user_id": c.s.bob, "workspace_id": c.s.ws_a }, "reason": "spam" });
    assert_eq!(c.report(&bob, me).await.status(), StatusCode::BAD_REQUEST);
    let m = c.say(&alice, c.s.a_general, "hi").await;
    let both = json!({
        "message": { "channel_id": m.channel_id, "message_id": m.id },
        "user": { "user_id": c.s.alice, "workspace_id": c.s.ws_a },
        "reason": "spam",
    });
    assert_eq!(c.report(&bob, both).await.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        c.report(&bob, json!({ "reason": "spam" })).await.status(),
        StatusCode::BAD_REQUEST
    );
    let long = json!({
        "message": { "channel_id": m.channel_id, "message_id": m.id },
        "reason": "spam",
        "note": "x".repeat(501),
    });
    assert_eq!(c.report(&bob, long).await.status(), StatusCode::BAD_REQUEST);
    let odd = json!({
        "message": { "channel_id": m.channel_id, "message_id": m.id },
        "reason": "boring",
    });
    assert_eq!(c.report(&bob, odd).await.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        c.report_message(&bob, &m, "spam").await,
        StatusCode::NO_CONTENT
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn reports_are_rate_limited(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let mut last = StatusCode::OK;
    for n in 0..11 {
        let m = c.say(&alice, c.s.a_general, &format!("m{n}")).await;
        last = c.report_message(&bob, &m, "spam").await;
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS, "10 an hour");
}

#[sqlx::test(migrations = "./migrations")]
async fn resolving_runs_the_action_with_its_own_checks(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let (_, dave) = c.member("dave", ws, "moderator").await;
    let (_, erin) = c.member("erin", ws, "admin").await;
    let (fay_id, fay) = c.member("fay", ws, "admin").await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    // Another admin's message, reported: an admin sees it but can't delete it, remove
    // or ban its author, or close it, from the queue either; it stays open.
    let m = c.say(&fay, c.s.a_general, "rude").await;
    assert_eq!(
        c.report_message(&bob, &m, "harassment").await,
        StatusCode::NO_CONTENT
    );
    let group = c.queue(&erin, ws).await.remove(0);
    for action in ["delete_message", "remove", "ban", "dismiss"] {
        let r = c.resolve(&erin, &group, json!({ "action": action })).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{action}");
    }
    assert_eq!(c.queue(&erin, ws).await.len(), 1, "still open");
    // The owner dismisses it, audited.
    let r = c
        .resolve(&alice, &group, json!({ "action": "dismiss" }))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = c
        .resolve(&alice, &group, json!({ "action": "dismiss" }))
        .await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "conflict");
    let log: AuditLogResponse = c
        .get(&alice, &format!("/v1/workspaces/{ws}/audit"))
        .await
        .json()
        .await
        .unwrap();
    let resolved = log
        .entries
        .iter()
        .find(|e| e.action == AuditAction::ReportResolved)
        .unwrap();
    assert_eq!(resolved.detail, "dismissed");
    assert_eq!(resolved.target.as_ref().map(|u| u.id), Some(fay_id));
    // A member's message: deleted from the queue, which audits both.
    let spam = c.say(&bob, c.s.a_general, "buy coins").await;
    let (_, nia) = c.member("nia", ws, "member").await;
    assert_eq!(
        c.report_message(&nia, &spam, "spam").await,
        StatusCode::NO_CONTENT
    );
    let group = c.queue(&dave, ws).await.remove(0);
    let r = c
        .resolve(&dave, &group, json!({ "action": "delete_message" }))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let history = c
        .get(&alice, &format!("/v1/channels/{}/messages", c.s.a_general))
        .await
        .json::<yapp_protocol::http::HistoryResponse>()
        .await
        .unwrap();
    assert!(
        history
            .messages
            .iter()
            .all(|m| m.id != spam.id || m.deleted),
        "deleted"
    );
    // A member can't resolve at all.
    let r = c
        .resolve(&nia, &group, json!({ "action": "dismiss" }))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn resolving_closes_every_open_report_on_that_message(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let (_, dave) = c.member("dave", ws, "moderator").await;
    let (_, nia) = c.member("nia", ws, "member").await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let m = c.say(&bob, c.s.a_general, "spam").await;
    for token in [&alice, &nia] {
        assert_eq!(
            c.report_message(token, &m, "spam").await,
            StatusCode::NO_CONTENT
        );
    }
    let group = c.queue(&dave, ws).await.remove(0);
    let r = c
        .resolve(&dave, &group, json!({ "action": "remove" }))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert!(c.queue(&dave, ws).await.is_empty(), "both closed");
    let closed: ReportsResponse = c
        .get(&dave, &format!("/v1/workspaces/{ws}/reports?status=closed"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(closed.groups.len(), 1);
    assert_eq!(closed.groups[0].status, ReportStatus::Actioned);
    // bob was removed.
    let r = c.get(&bob, &format!("/v1/workspaces/{ws}/members")).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_snapshot_outlives_the_authors_delete_and_dies_90_days_after_closing(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let (_, dave) = c.member("dave", ws, "moderator").await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let m = c.say(&bob, c.s.a_general, "nasty words").await;
    assert_eq!(
        c.report_message(&alice, &m, "hate").await,
        StatusCode::NO_CONTENT
    );
    let r = c
        .http
        .delete(c.url(&format!("/v1/channels/{}/messages/{}", c.s.a_general, m.id)))
        .bearer_auth(&bob)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());
    let group = c.queue(&dave, ws).await.remove(0);
    let snapshot = group.snapshot.clone().unwrap();
    assert_eq!(snapshot.body, "nasty words");
    assert!(snapshot.deleted_since);
    let r = c
        .resolve(&dave, &group, json!({ "action": "dismiss" }))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    // 89 days on it's still there; 91 days on it's gone.
    let in_days = |d| OffsetDateTime::now_utc() + time::Duration::days(d);
    assert_eq!(
        yapp_server::reports::sweep_snapshots(&c.pool, in_days(89))
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        yapp_server::reports::sweep_snapshots(&c.pool, in_days(91))
            .await
            .unwrap(),
        1
    );
    let closed: ReportsResponse = c
        .get(&dave, &format!("/v1/workspaces/{ws}/reports?status=closed"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(closed.groups.len(), 1);
    assert!(closed.groups[0].snapshot.is_none());
}

#[sqlx::test(migrations = "./migrations")]
async fn a_snapshot_never_holds_attachment_bytes(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns \
         WHERE table_name = 'report_snapshots'",
    )
    .fetch_all(&c.pool)
    .await
    .unwrap();
    for name in &names {
        let kind: String = sqlx::query_scalar(
            "SELECT data_type::text FROM information_schema.columns \
             WHERE table_name = 'report_snapshots' AND column_name = $1",
        )
        .bind(name)
        .fetch_one(&c.pool)
        .await
        .unwrap();
        assert_ne!(kind, "bytea", "{name}");
    }
    assert!(names.iter().any(|n| n == "attachments"));
}

#[sqlx::test(migrations = "./migrations")]
async fn an_instance_report_reaches_only_instance_admins(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let (_, dave) = c.member("dave", ws, "moderator").await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let carol = c.login("carol").await;
    let m = c.say(&bob, c.s.a_general, "something illegal").await;
    let r = c
        .report(
            &alice,
            json!({
                "message": { "channel_id": m.channel_id, "message_id": m.id },
                "reason": "illegal",
                "to_instance": true,
            }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert!(
        c.queue(&dave, ws).await.is_empty(),
        "not the workspace's queue"
    );
    for token in [&dave, &alice, &carol] {
        let r = c.get(token, "/v1/admin/reports").await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
    }
    sqlx::query("UPDATE users SET instance_admin = true WHERE username = 'carol'")
        .execute(&c.pool)
        .await
        .unwrap();
    let queue: ReportsResponse = c
        .get(&carol, "/v1/admin/reports")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(queue.groups.len(), 1);
    assert_eq!(queue.groups[0].workspace_id, None);
    assert_eq!(
        queue.groups[0].snapshot.as_ref().unwrap().body,
        "something illegal"
    );
    // An instance admin dismisses it; a workspace moderator can't.
    let r = c
        .resolve(&dave, &queue.groups[0], json!({ "action": "dismiss" }))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = c
        .resolve(&carol, &queue.groups[0], json!({ "action": "dismiss" }))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_audit_log_filters_by_actor_action_target_and_time(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let (dave_id, dave) = c.member("dave", ws, "moderator").await;
    let (nia_id, _) = c.member("nia", ws, "member").await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let m = c.say(&bob, c.s.a_general, "x").await;
    let del = |token: String, id: MessageId| {
        let c = &c;
        async move {
            c.http
                .delete(c.url(&format!("/v1/channels/{}/messages/{id}", c.s.a_general)))
                .bearer_auth(token)
                .send()
                .await
                .unwrap()
                .status()
        }
    };
    assert!(del(dave.clone(), m.id).await.is_success());
    let ban = |token: String, user: UserId| {
        let c = &c;
        async move {
            c.http
                .put(c.url(&format!("/v1/workspaces/{ws}/bans/{user}")))
                .bearer_auth(token)
                .json(&json!({ "reason": "x" }))
                .send()
                .await
                .unwrap()
                .status()
        }
    };
    assert!(ban(alice.clone(), nia_id).await.is_success());
    let audit = |q: String| {
        let (c, alice) = (&c, alice.clone());
        async move {
            c.get(&alice, &format!("/v1/workspaces/{ws}/audit{q}"))
                .await
        }
    };
    let entries = |r: reqwest::Response| async move {
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<AuditLogResponse>().await.unwrap().entries
    };
    let by_dave = entries(audit(format!("?actor={dave_id}")).await).await;
    assert_eq!(by_dave.len(), 1);
    assert_eq!(by_dave[0].action, AuditAction::MessageDeleted);
    let bans = entries(audit("?action=member_banned".into()).await).await;
    assert_eq!(bans.len(), 1);
    let both = entries(audit("?action=member_banned,message_deleted".into()).await).await;
    assert_eq!(both.len(), 2);
    let on_nia = entries(audit(format!("?target={nia_id}")).await).await;
    assert!(
        on_nia
            .iter()
            .all(|e| e.target.as_ref().map(|t| t.id) == Some(nia_id))
    );
    assert!(!on_nia.is_empty());
    let none = entries(audit(format!("?actor={dave_id}&action=member_banned")).await).await;
    assert!(none.is_empty(), "filters are ANDed");
    let future = (OffsetDateTime::now_utc() + time::Duration::hours(1))
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap();
    let past = (OffsetDateTime::now_utc() - time::Duration::hours(1))
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap();
    assert!(
        entries(audit(format!("?since={future}")).await)
            .await
            .is_empty()
    );
    assert!(
        !entries(audit(format!("?since={past}&until={future}")).await)
            .await
            .is_empty()
    );
    let r = audit(format!("?since={future}&until={past}")).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST, "since after until");
    for past_the_calendar in [
        "?since=9999-12-31T23:59:00-01:00",
        "?until=9999-12-31T23:59:00-01:00",
    ] {
        let r = audit(past_the_calendar.into()).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{past_the_calendar}");
    }
    let r = audit("?action=made_up".into()).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

/// The reports.changed count `ws` hears next.
async fn heard_open(ws: &mut support::Ws) -> u32 {
    support::next_matching(ws, "reports.changed", |f| match f {
        ServerFrame::ReportsChanged { open, .. } => Some(open),
        _ => None,
    })
    .await
}

#[sqlx::test(migrations = "./migrations")]
async fn a_private_channels_report_reaches_only_moderators_who_can_read_it(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (ws, private) = (c.s.ws_a, c.s.a_private);
    let (dave_id, dave) = c.member("dave", ws, "moderator").await;
    let (_, mia) = c.member("mia", ws, "moderator").await;
    let (_, erin) = c.member("erin", ws, "admin").await;
    for user in [dave_id, c.s.bob] {
        add_channel_member(&c.pool, private, user).await;
    }
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let mut dave_ws = c.gateway_with(&dave, &[MODERATION]).await;
    let mut mia_ws = c.gateway_with(&mia, &[MODERATION]).await;
    for app in [&mut dave_ws, &mut mia_ws] {
        assert_eq!(heard_open(app).await, 0, "none as it connects");
    }
    let m = c.say(&bob, private, "between us").await;
    assert_eq!(
        c.report_message(&alice, &m, "harassment").await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(heard_open(&mut dave_ws).await, 1);
    assert_eq!(
        heard_open(&mut mia_ws).await,
        0,
        "mia can't read the channel"
    );
    let group = c.queue(&dave, ws).await.remove(0);
    assert_eq!(group.snapshot.as_ref().unwrap().body, "between us");
    assert!(c.queue(&mia, ws).await.is_empty());
    // A moderator can read it, so it isn't routed past them: the admin isn't in it.
    assert!(c.queue(&erin, ws).await.is_empty());
    assert_eq!(
        c.queue(&alice, ws).await.len(),
        1,
        "the owner is in the channel"
    );
    // Opening it to resolve checks the same: as if it weren't there.
    for token in [&mia, &erin] {
        let r = c
            .resolve(token, &group, json!({ "action": "dismiss" }))
            .await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
    }
    // A report about a person still reaches every moderator.
    let person = json!({
        "user": { "user_id": c.s.bob, "workspace_id": ws },
        "reason": "harassment",
    });
    assert_eq!(
        c.report(&alice, person).await.status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(c.queue(&mia, ws).await.len(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_private_report_no_moderator_can_read_goes_to_admins_and_the_owner(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (ws, private) = (c.s.ws_a, c.s.a_private);
    let (_, dave) = c.member("dave", ws, "moderator").await;
    let (_, erin) = c.member("erin", ws, "admin").await;
    add_channel_member(&c.pool, private, c.s.bob).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let m = c.say(&bob, private, "between us").await;
    assert_eq!(
        c.report_message(&alice, &m, "spam").await,
        StatusCode::NO_CONTENT
    );
    assert!(c.queue(&dave, ws).await.is_empty());
    let group = c.queue(&erin, ws).await.remove(0);
    assert_eq!(group.snapshot.as_ref().unwrap().body, "between us");
    assert_eq!(c.queue(&alice, ws).await.len(), 1);
    let r = c
        .resolve(&dave, &group, json!({ "action": "dismiss" }))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = c
        .resolve(&erin, &group, json!({ "action": "dismiss" }))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_admin_kept_out_of_a_channel_isnt_shown_a_report_from_it(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (ws, private) = (c.s.ws_a, c.s.a_private);
    let (erin_id, erin) = c.member("erin", ws, "admin").await;
    add_channel_member(&c.pool, private, c.s.bob).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let m = c.say(&bob, private, "between us").await;
    assert_eq!(
        c.report_message(&alice, &m, "spam").await,
        StatusCode::NO_CONTENT
    );
    let group = c.queue(&erin, ws).await.remove(0);
    sqlx::query("INSERT INTO channel_bans (channel_id, user_id) VALUES ($1, $2)")
        .bind(private.as_uuid())
        .bind(erin_id.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    assert!(c.queue(&erin, ws).await.is_empty());
    let dismiss = json!({ "action": "dismiss" });
    let r = c.resolve(&erin, &group, dismiss.clone()).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // The owner can't be kept out, so there is always someone.
    let r = c.resolve(&alice, &group, dismiss).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_report_to_moderators_can_still_go_to_the_server_s_admins(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let (_, dave) = c.member("dave", ws, "moderator").await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let m = c.say(&bob, c.s.a_general, "something illegal").await;
    assert_eq!(
        c.report_message(&alice, &m, "illegal").await,
        StatusCode::NO_CONTENT
    );
    let up = json!({
        "message": { "channel_id": m.channel_id, "message_id": m.id },
        "reason": "illegal",
        "to_instance": true,
    });
    assert_eq!(c.report(&alice, up).await.status(), StatusCode::NO_CONTENT);
    assert_eq!(c.queue(&dave, ws).await.len(), 1);
    sqlx::query("UPDATE users SET instance_admin = true WHERE username = 'carol'")
        .execute(&c.pool)
        .await
        .unwrap();
    let carol = c.login("carol").await;
    let queue: ReportsResponse = c
        .get(&carol, "/v1/admin/reports")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(queue.groups.len(), 1, "a second queue, not a duplicate");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_moderator_never_sees_or_resolves_a_report_about_themselves(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let (dave_id, dave) = c.member("dave", ws, "moderator").await;
    let (_, mia) = c.member("mia", ws, "moderator").await;
    let (_, erin) = c.member("erin", ws, "admin").await;
    let bob = c.login("bob").await;
    let m = c.say(&dave, c.s.a_general, "you'll regret it").await;
    assert_eq!(
        c.report_message(&bob, &m, "harassment").await,
        StatusCode::NO_CONTENT
    );
    let person =
        json!({ "user": { "user_id": dave_id, "workspace_id": ws }, "reason": "harassment" });
    assert_eq!(
        c.report(&bob, person).await.status(),
        StatusCode::NO_CONTENT
    );
    // Not dave, whom it's about, nor mia, who doesn't outrank him: the admins and owner.
    assert!(c.queue(&dave, ws).await.is_empty());
    assert!(c.queue(&mia, ws).await.is_empty());
    let groups = c.queue(&erin, ws).await;
    assert_eq!(groups.len(), 2);
    for group in &groups {
        for token in [&dave, &mia] {
            let r = c
                .resolve(token, group, json!({ "action": "dismiss" }))
                .await;
            assert_eq!(r.status(), StatusCode::NOT_FOUND);
        }
    }
    let r = c
        .resolve(&erin, &groups[0], json!({ "action": "dismiss" }))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "./migrations")]
async fn dismissing_needs_to_outrank_the_target(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let (_, erin) = c.member("erin", ws, "admin").await;
    let (fay_id, _) = c.member("fay", ws, "admin").await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let about =
        |user: UserId| json!({ "user": { "user_id": user, "workspace_id": ws }, "reason": "hate" });
    assert_eq!(
        c.report(&bob, about(fay_id)).await.status(),
        StatusCode::NO_CONTENT
    );
    // Erin sees a report about another admin but can't close it: the owner can.
    let group = c.queue(&erin, ws).await.remove(0);
    let r = c
        .resolve(&erin, &group, json!({ "action": "dismiss" }))
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = c
        .resolve(&alice, &group, json!({ "action": "dismiss" }))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    // Nobody in the workspace outranks the owner: a report about them goes to the
    // server's admins.
    assert_eq!(
        c.report(&bob, about(c.s.alice)).await.status(),
        StatusCode::NO_CONTENT
    );
    assert!(c.queue(&erin, ws).await.is_empty());
    assert!(c.queue(&alice, ws).await.is_empty());
    sqlx::query("UPDATE users SET instance_admin = true WHERE username = 'carol'")
        .execute(&c.pool)
        .await
        .unwrap();
    let carol = c.login("carol").await;
    let queue: ReportsResponse = c
        .get(&carol, "/v1/admin/reports")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(queue.groups.len(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_audit_log_never_shows_text_from_a_channel_you_cannot_read(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (ws, private) = (c.s.ws_a, c.s.a_private);
    let (dave_id, dave) = c.member("dave", ws, "moderator").await;
    let (_, erin) = c.member("erin", ws, "admin").await;
    add_channel_member(&c.pool, private, c.s.bob).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let m = c.say(&bob, private, "secret plans").await;
    let r = c
        .http
        .delete(c.url(&format!("/v1/channels/{private}/messages/{}", m.id)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());
    let deletions = |token: String| {
        let c = &c;
        async move {
            let log: AuditLogResponse = c
                .get(
                    &token,
                    &format!("/v1/workspaces/{ws}/audit?action=message_deleted"),
                )
                .await
                .json()
                .await
                .unwrap();
            log.entries.len()
        }
    };
    assert_eq!(
        deletions(dave.clone()).await,
        0,
        "dave can't read the channel"
    );
    assert_eq!(deletions(erin.clone()).await, 1, "admins manage channels");
    add_channel_member(&c.pool, private, dave_id).await;
    assert_eq!(deletions(dave).await, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_old_deleted_message_entry_without_a_channel_is_hidden_from_moderators(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let (_, dave) = c.member("dave", ws, "moderator").await;
    let (_, erin) = c.member("erin", ws, "admin").await;
    // As written before entries kept their channel: only its name in the detail.
    sqlx::query(
        "INSERT INTO audit_log (workspace_id, actor_id, action, target_user_id, detail) \
         VALUES ($1, $2, 'message_deleted', $3, '#secret-plans')",
    )
    .bind(ws.as_uuid())
    .bind(c.s.alice.as_uuid())
    .bind(c.s.bob.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    let entries = |token: String| {
        let c = &c;
        async move {
            let log: AuditLogResponse = c
                .get(&token, &format!("/v1/workspaces/{ws}/audit"))
                .await
                .json()
                .await
                .unwrap();
            log.entries
                .iter()
                .filter(|e| e.action == AuditAction::MessageDeleted)
                .count()
        }
    };
    assert_eq!(entries(dave).await, 0);
    assert_eq!(entries(erin).await, 1, "admins manage channels");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_reported_person_can_still_delete_their_account(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let (_, dave) = c.member("dave", ws, "moderator").await;
    let (zed_id, _) = c.member("zed", ws, "member").await;
    let bob = c.login("bob").await;
    let person = json!({ "user": { "user_id": zed_id, "workspace_id": ws }, "reason": "spam" });
    assert_eq!(
        c.report(&bob, person).await.status(),
        StatusCode::NO_CONTENT
    );
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(zed_id.as_uuid())
        .execute(&c.pool)
        .await
        .expect("the report doesn't hold the account");
    // The report stays, about an account that's gone; it can still be dismissed.
    let group = c.queue(&dave, ws).await.remove(0);
    assert!(group.target.is_none());
    let r = c
        .resolve(&dave, &group, json!({ "action": "dismiss" }))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "./migrations")]
async fn two_moderators_resolving_at_once_act_once(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let (_, dave) = c.member("dave", ws, "moderator").await;
    let (_, mia) = c.member("mia", ws, "moderator").await;
    let (_, spammer) = c.member("spammer", ws, "member").await;
    let bob = c.login("bob").await;
    // Someone can be banned only once anyway; a report could be dismissed twice.
    for action in ["dismiss", "ban"] {
        let m = c.say(&spammer, c.s.a_general, "spam").await;
        let reported = c.report_message(&bob, &m, "spam").await;
        assert_eq!(reported, StatusCode::NO_CONTENT);
        let group = c.queue(&dave, ws).await.remove(0);
        let how = json!({ "action": action, "reason": "spam" });
        let held = c.hold(REPORTS, &[group.reports[0].id.as_uuid()]).await;
        let first = c.resolve(&dave, &group, how.clone());
        let second = c.resolve(&mia, &group, how);
        let (first, second) = c.one_behind_the_other(held, first, second).await;
        assert_eq!(first.status(), StatusCode::NO_CONTENT, "{action}");
        assert_eq!(second.status(), StatusCode::CONFLICT, "{action}");
    }
    let alice = c.login("alice").await;
    let done = format!("/v1/workspaces/{ws}/audit?action=member_banned,report_resolved");
    let log: AuditLogResponse = c.get(&alice, &done).await.json().await.unwrap();
    let mut done: Vec<_> = log.entries.iter().map(|e| e.action).collect();
    done.reverse();
    let (banned, resolved) = (AuditAction::MemberBanned, AuditAction::ReportResolved);
    assert_eq!(done, [resolved, banned, resolved], "one entry each");
}

/// The server's own queue has no workspace whose turn they'd take: the reports are enough.
#[sqlx::test(migrations = "./migrations")]
async fn two_of_the_servers_admins_resolving_at_once_act_once(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let alice = c.login("alice").await;
    let person = json!({
        "user": { "user_id": c.s.bob, "workspace_id": ws },
        "reason": "illegal",
        "to_instance": true,
    });
    let reported = c.report(&alice, person).await;
    assert_eq!(reported.status(), StatusCode::NO_CONTENT);
    let (_, rita) = c.member("rita", ws, "member").await;
    let carol = c.login("carol").await;
    sqlx::query("UPDATE users SET instance_admin = true WHERE username IN ('carol', 'rita')")
        .execute(&c.pool)
        .await
        .unwrap();
    let queue = c.get(&carol, "/v1/admin/reports").await;
    let group = queue
        .json::<ReportsResponse>()
        .await
        .unwrap()
        .groups
        .remove(0);
    let dismiss = || json!({ "action": "dismiss" });
    let held = c.hold(REPORTS, &[group.reports[0].id.as_uuid()]).await;
    let first = c.resolve(&carol, &group, dismiss());
    let second = c.resolve(&rita, &group, dismiss());
    let (first, second) = c.one_behind_the_other(held, first, second).await;
    assert_eq!(first.status(), StatusCode::NO_CONTENT);
    assert_eq!(second.status(), StatusCode::CONFLICT);
}

#[sqlx::test(migrations = "./migrations")]
async fn reports_about_two_deleted_accounts_stay_apart(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let (_, dave) = c.member("dave", ws, "moderator").await;
    let (yan_id, _) = c.member("yan", ws, "member").await;
    let (zed_id, _) = c.member("zed", ws, "member").await;
    let bob = c.login("bob").await;
    for user in [yan_id, zed_id] {
        let person = json!({ "user": { "user_id": user, "workspace_id": ws }, "reason": "spam" });
        assert_eq!(
            c.report(&bob, person).await.status(),
            StatusCode::NO_CONTENT
        );
        sqlx::query("DELETE FROM users WHERE id = $1")
            .bind(user.as_uuid())
            .execute(&c.pool)
            .await
            .unwrap();
    }
    let groups = c.queue(&dave, ws).await;
    assert_eq!(
        groups.len(),
        2,
        "two people, two groups, though both are gone"
    );
    let r = c
        .resolve(&dave, &groups[0], json!({ "action": "dismiss" }))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(c.queue(&dave, ws).await.len(), 1, "the other stays open");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_resolution_the_audit_log_refuses_leaves_the_report_open(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let (_, dave) = c.member("dave", ws, "moderator").await;
    let (_, nia) = c.member("nia", ws, "member").await;
    let bob = c.login("bob").await;
    let m = c.say(&nia, c.s.a_general, "spam").await;
    assert_eq!(
        c.report_message(&bob, &m, "spam").await,
        StatusCode::NO_CONTENT
    );
    // The audit log fails to take the entry.
    for sql in [
        "CREATE FUNCTION refuse_resolutions() RETURNS trigger AS $$ BEGIN \
         IF NEW.action = 'report_resolved' THEN RAISE EXCEPTION 'audit down'; END IF; \
         RETURN NEW; END $$ LANGUAGE plpgsql",
        "CREATE TRIGGER refuse_resolutions BEFORE INSERT ON audit_log \
         FOR EACH ROW EXECUTE FUNCTION refuse_resolutions()",
    ] {
        sqlx::query(sql).execute(&c.pool).await.unwrap();
    }
    let group = c.queue(&dave, ws).await.remove(0);
    let r = c
        .resolve(&dave, &group, json!({ "action": "dismiss" }))
        .await;
    assert_eq!(r.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        c.queue(&dave, ws).await.len(),
        1,
        "never closed without its entry"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn resolving_needs_only_one_database_connection(pool: PgPool) {
    // A server with one connection: resolving must not hold it while asking for another.
    let one = yapp_server::testing::server_pool_of(&pool, 1);
    let c = Ctx::on_pool(one, yapp_server::app::Config::default()).await;
    let ws = c.s.ws_a;
    let (_, dave) = c.member("dave", ws, "moderator").await;
    let bob = c.login("bob").await;
    for (n, action) in ["dismiss", "delete_message", "remove", "ban"]
        .into_iter()
        .enumerate()
    {
        let (_, spammer) = c.member(&format!("spammer{n}"), ws, "member").await;
        let m = c.say(&spammer, c.s.a_general, "spam").await;
        assert_eq!(
            c.report_message(&bob, &m, "spam").await,
            StatusCode::NO_CONTENT
        );
        let group = c.queue(&dave, ws).await.remove(0);
        let body = json!({ "action": action, "reason": "spam" });
        let r = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            c.resolve(&dave, &group, body),
        )
        .await
        .unwrap_or_else(|_| panic!("{action} hung"));
        assert_eq!(r.status(), StatusCode::NO_CONTENT, "{action}");
    }
}
