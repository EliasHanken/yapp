//! A profile's extras (`profile_extras.v1`): a status sentence, local time, here since
//! and a personal colour. The sentence rides on presence, so it changes live; none of it
//! reaches an app that doesn't name the feature.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use futures_util::StreamExt;
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, next_matching};
use time::OffsetDateTime;
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ProfileColour, Status, UserId};
use yapp_protocol::gateway::{PresenceEntry, ServerFrame};
use yapp_protocol::http::{ErrorBody, ProfileDto};
use yapp_protocol::profile::StatusTextDto;

const EXTRAS: &str = "profile_extras.v1";
const WITH_EXTRAS: &[&str] = &["resume.v1", "presence.v1", EXTRAS];
const WITHOUT_EXTRAS: &[&str] = &["resume.v1", "presence.v1"];

impl Ctx {
    async fn patch_profile(&self, token: &str, body: Value) -> reqwest::Response {
        self.http
            .patch(self.url("/v1/account/profile"))
            .bearer_auth(token)
            .header("yapp-features", EXTRAS)
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    /// Change your profile; it must work.
    async fn change(&self, token: &str, body: Value) -> ProfileDto {
        let r = self.patch_profile(token, body.clone()).await;
        assert_eq!(r.status(), StatusCode::OK, "{body}");
        r.json().await.unwrap()
    }

    async fn profile_of(&self, token: &str, user: UserId) -> ProfileDto {
        let r = self
            .http
            .get(self.url(&format!("/v1/users/{user}/profile")))
            .bearer_auth(token)
            .header("yapp-features", EXTRAS)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    /// A profile as an app from before the extras reads it: the raw JSON.
    async fn old_app_profile_of(&self, token: &str, user: UserId) -> Value {
        let r = self.get(token, &format!("/v1/users/{user}/profile")).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn set_presence(&self, token: &str, presence: &str) {
        let r = self
            .http
            .put(self.url("/v1/account/presence"))
            .bearer_auth(token)
            .json(&json!({ "presence": presence }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }
}

fn soon(secs: i64) -> OffsetDateTime {
    let at = OffsetDateTime::now_utc() + time::Duration::seconds(secs);
    // RFC 3339 on the wire keeps whole seconds and below; compare what comes back.
    at.replace_nanosecond(0).unwrap()
}

fn rfc3339(at: OffsetDateTime) -> String {
    at.format(&time::format_description::well_known::Rfc3339)
        .unwrap()
}

/// The first `presence.updated` about `user` within two seconds.
async fn update_about(ws: &mut Ws, user: UserId) -> PresenceEntry {
    next_matching(ws, "presence.updated", |f| match f {
        ServerFrame::PresenceUpdated(e) if e.user_id == user => Some(e),
        _ => None,
    })
    .await
}

/// The snapshot that follows `ready` on a presence connection.
async fn snapshot(ws: &mut Ws) -> Vec<PresenceEntry> {
    next_matching(ws, "presence.snapshot", |f| match f {
        ServerFrame::PresenceSnapshot { statuses } => Some(statuses),
        _ => None,
    })
    .await
}

/// Nothing at all for a while (pings aside).
async fn quiet(ws: &mut Ws, why: &str) {
    loop {
        match tokio::time::timeout(Duration::from_millis(300), ws.next()).await {
            Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => continue,
            Ok(Some(Ok(Message::Text(t)))) => panic!("{why}: got {t}"),
            _ => return,
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn you_set_and_clear_each_extra_and_colleagues_see_them(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let until = soon(3600);
    let mine = c
        .change(
            &alice,
            json!({
                "status_text": "  On a train until 3 ",
                "status_clear_at": rfc3339(until),
                "local_time": true,
                "utc_offset_minutes": 60,
                "colour": "teal",
            }),
        )
        .await;
    let sentence = StatusTextDto {
        text: "On a train until 3".into(),
        clear_at: Some(until),
    };
    assert_eq!(mine.status_text.as_ref(), Some(&sentence));
    assert_eq!(mine.utc_offset_minutes, Some(60));
    assert_eq!(mine.colour, Some(ProfileColour::Teal));
    let seen = c.profile_of(&bob, c.s.alice).await;
    assert_eq!(seen, mine, "bob shares a workspace with alice");

    // Each changes alone, and the rest stays.
    let mine = c.change(&alice, json!({ "colour": "coral" })).await;
    assert_eq!(mine.colour, Some(ProfileColour::Coral));
    assert_eq!(mine.status_text.as_ref(), Some(&sentence));
    let mine = c.change(&alice, json!({ "status_clear_at": null })).await;
    assert_eq!(
        mine.status_text,
        Some(StatusTextDto {
            clear_at: None,
            ..sentence.clone()
        }),
        "the same sentence, now until changed"
    );
    let mine = c
        .change(&alice, json!({ "status_text": "Back Monday" }))
        .await;
    assert_eq!(mine.status_text.unwrap().clear_at, None);
    let mine = c.change(&alice, json!({ "utc_offset_minutes": 120 })).await;
    assert_eq!(mine.utc_offset_minutes, Some(120), "summer time");

    // An explicit null clears; local time is turned off.
    let mine = c
        .change(
            &alice,
            json!({ "status_text": null, "colour": null, "local_time": false }),
        )
        .await;
    assert_eq!(
        (mine.status_text, mine.utc_offset_minutes, mine.colour),
        (None, None, None)
    );
    let seen = c.profile_of(&bob, c.s.alice).await;
    assert_eq!((seen.status_text, seen.colour), (None, None));
}

#[sqlx::test(migrations = "./migrations")]
async fn here_since_is_the_day_your_account_was_made(pool: PgPool) {
    let c = Ctx::new(pool).await;
    sqlx::query("UPDATE users SET created_at = '2026-03-14T17:45:12Z' WHERE id = $1")
        .bind(c.s.alice.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let bob = c.login("bob").await;
    let seen = c.profile_of(&bob, c.s.alice).await;
    assert_eq!(
        seen.here_since.map(rfc3339).as_deref(),
        Some("2026-03-14T00:00:00Z"),
        "the day, not the moment"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn extras_that_dont_fit_are_refused_with_a_reason(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    for (body, says) in [
        (json!({ "status_text": "a".repeat(81) }), "80 characters"),
        (json!({ "status_text": "   " }), "empty"),
        (json!({ "status_text": "two\nlines" }), "one line"),
        (
            json!({ "status_text": "late", "status_clear_at": rfc3339(soon(-60)) }),
            "future",
        ),
        (
            json!({ "status_text": "late", "status_clear_at": "9999-12-31T23:59:00-01:00" }),
            "status_clear_at",
        ),
        (json!({ "status_clear_at": rfc3339(soon(60)) }), "no status"),
        (json!({ "local_time": true }), "utc_offset_minutes"),
        (
            json!({ "local_time": true, "utc_offset_minutes": 61 }),
            "quarter hours",
        ),
        (
            json!({ "local_time": true, "utc_offset_minutes": 900 }),
            "between",
        ),
        (json!({ "utc_offset_minutes": 60 }), "local time is off"),
        (
            json!({ "local_time": false, "utc_offset_minutes": 60 }),
            "local time is off",
        ),
    ] {
        let r = c.patch_profile(&alice, body.clone()).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{body}");
        let e: ErrorBody = r.json().await.unwrap();
        assert!(
            e.error.message.contains(says),
            "{body}: {:?} should say {says:?}",
            e.error.message
        );
    }
    let r = c.patch_profile(&alice, json!({ "colour": "mint" })).await;
    assert_eq!(
        r.status(),
        StatusCode::BAD_REQUEST,
        "a colour it doesn't know"
    );
    let mine = c.profile_of(&alice, c.s.alice).await;
    assert_eq!(
        (mine.status_text, mine.utc_offset_minutes, mine.colour),
        (None, None, None),
        "nothing refused was kept"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_status_past_its_end_is_never_sent_and_the_sweep_clears_it(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let end = soon(2);
    c.change(
        &alice,
        json!({ "status_text": "Lunch", "status_clear_at": rfc3339(end) }),
    )
    .await;
    let mut watcher = c.gateway_with(&bob, WITH_EXTRAS).await;
    snapshot(&mut watcher).await;
    let _online = c.gateway_with(&alice, WITH_EXTRAS).await;
    let entry = update_about(&mut watcher, c.s.alice).await;
    assert_eq!(entry.status_text.unwrap().text, "Lunch");

    // Its end passes; the sweep hasn't run yet.
    let wait = end - OffsetDateTime::now_utc() + time::Duration::milliseconds(200);
    tokio::time::sleep(wait.try_into().unwrap_or_default()).await;
    assert_eq!(c.profile_of(&bob, c.s.alice).await.status_text, None);
    assert_eq!(
        c.profile_of(&alice, c.s.alice).await.status_text,
        None,
        "not even to yourself"
    );
    let mut late = c.gateway_with(&bob, WITH_EXTRAS).await;
    let statuses = snapshot(&mut late).await;
    let seen = statuses.iter().find(|e| e.user_id == c.s.alice).unwrap();
    assert_eq!(seen.status_text, None, "not in a snapshot either");

    // Not how many it took: the server's own first pass may only come now, and take them.
    yapp_server::profile_extras::sweep(c.srv.state(), OffsetDateTime::now_utc())
        .await
        .unwrap();
    let left: Option<String> = sqlx::query_scalar("SELECT status_text FROM users WHERE id = $1")
        .bind(c.s.alice.as_uuid())
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(left, None);
    let entry = update_about(&mut watcher, c.s.alice).await;
    assert_eq!(
        (entry.status, entry.status_text),
        (Status::Online, None),
        "watchers are told it went"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn showing_as_invisible_hides_your_status_from_others(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    c.change(&alice, json!({ "status_text": "Heads down" }))
        .await;
    let mut watcher = c.gateway_with(&bob, WITH_EXTRAS).await;
    snapshot(&mut watcher).await;
    let _online = c.gateway_with(&alice, WITH_EXTRAS).await;
    assert!(
        update_about(&mut watcher, c.s.alice)
            .await
            .status_text
            .is_some()
    );

    c.set_presence(&alice, "invisible").await;
    let entry = update_about(&mut watcher, c.s.alice).await;
    assert_eq!((entry.status, entry.status_text), (Status::Offline, None));
    assert_eq!(c.profile_of(&bob, c.s.alice).await.status_text, None);
    assert_eq!(
        c.profile_of(&alice, c.s.alice)
            .await
            .status_text
            .map(|s| s.text)
            .as_deref(),
        Some("Heads down"),
        "you still see your own"
    );
    c.change(&alice, json!({ "status_text": "Still here" }))
        .await;
    quiet(
        &mut watcher,
        "an invisible person's new sentence isn't shown",
    )
    .await;

    c.set_presence(&alice, "do_not_disturb").await;
    let entry = update_about(&mut watcher, c.s.alice).await;
    assert_eq!(entry.status, Status::DoNotDisturb);
    assert_eq!(entry.status_text.unwrap().text, "Still here");
}

#[sqlx::test(migrations = "./migrations")]
async fn local_time_is_shared_only_while_on(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    assert_eq!(
        c.profile_of(&bob, c.s.alice).await.utc_offset_minutes,
        None,
        "off by default"
    );
    c.change(
        &alice,
        json!({ "local_time": true, "utc_offset_minutes": -210 }),
    )
    .await;
    assert_eq!(
        c.profile_of(&bob, c.s.alice).await.utc_offset_minutes,
        Some(-210)
    );
    c.change(&alice, json!({ "local_time": false })).await;
    assert_eq!(c.profile_of(&bob, c.s.alice).await.utc_offset_minutes, None);
    let kept: Option<i16> =
        sqlx::query_scalar("SELECT utc_offset_minutes FROM users WHERE id = $1")
            .bind(c.s.alice.as_uuid())
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(kept, None, "turning it off forgets the offset");
}

#[sqlx::test(migrations = "./migrations")]
async fn people_who_share_nothing_with_you_see_none_of_it(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    c.change(&alice, json!({ "status_text": "Hi", "colour": "rose" }))
        .await;
    let carol = c.login("carol").await;
    let r = c
        .http
        .get(c.url(&format!("/v1/users/{}/profile", c.s.alice)))
        .bearer_auth(&carol)
        .header("yapp-features", EXTRAS)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_without_the_feature_gets_none_of_it(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    c.change(
        &alice,
        json!({
            "status_text": "On a train",
            "local_time": true,
            "utc_offset_minutes": 60,
            "colour": "teal",
        }),
    )
    .await;
    let raw = c.old_app_profile_of(&bob, c.s.alice).await;
    for field in ["status_text", "utc_offset_minutes", "here_since", "colour"] {
        assert!(raw.get(field).is_none(), "{field} in {raw}");
    }
    let r = c
        .http
        .patch(c.url("/v1/account/profile"))
        .bearer_auth(&alice)
        .json(&json!({ "bio": "Hello" }))
        .send()
        .await
        .unwrap();
    let raw: Value = r.json().await.unwrap();
    assert!(
        raw.get("status_text").is_none(),
        "nor in answers to changes: {raw}"
    );

    let mut old = c.gateway_with(&bob, WITHOUT_EXTRAS).await;
    snapshot(&mut old).await;
    let _online = c.gateway_with(&alice, WITH_EXTRAS).await;
    let entry = update_about(&mut old, c.s.alice).await;
    assert_eq!((entry.status, entry.status_text), (Status::Online, None));
    let mut late = c.gateway_with(&bob, WITHOUT_EXTRAS).await;
    let statuses = snapshot(&mut late).await;
    assert!(statuses.iter().all(|e| e.status_text.is_none()));
    c.change(&alice, json!({ "status_text": "Off the train" }))
        .await;
    quiet(&mut old, "only the sentence changed, which it doesn't know").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn presence_carries_your_status_live_to_colleagues_and_your_devices(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut watcher = c.gateway_with(&bob, WITH_EXTRAS).await;
    snapshot(&mut watcher).await;
    let _online = c.gateway_with(&alice, WITH_EXTRAS).await;
    let entry = update_about(&mut watcher, c.s.alice).await;
    assert_eq!((entry.status, entry.status_text), (Status::Online, None));
    let mut other_device = c.gateway_with(&alice, WITH_EXTRAS).await;
    snapshot(&mut other_device).await;

    let until = soon(1800);
    c.change(
        &alice,
        json!({ "status_text": "In a meeting", "status_clear_at": rfc3339(until) }),
    )
    .await;
    let sentence = StatusTextDto {
        text: "In a meeting".into(),
        clear_at: Some(until),
    };
    let entry = update_about(&mut watcher, c.s.alice).await;
    assert_eq!(
        entry.status_text.as_ref(),
        Some(&sentence),
        "without a refetch"
    );
    let told = next_matching(&mut other_device, "presence.set", |f| match f {
        ServerFrame::PresenceSet { status_text, .. } => Some(status_text),
        _ => None,
    })
    .await;
    assert_eq!(told.as_ref(), Some(&sentence), "your other devices hear it");

    let mut late = c.gateway_with(&bob, WITH_EXTRAS).await;
    let statuses = snapshot(&mut late).await;
    let seen = statuses.iter().find(|e| e.user_id == c.s.alice).unwrap();
    assert_eq!(
        seen.status_text.as_ref(),
        Some(&sentence),
        "and in snapshots"
    );

    c.change(&alice, json!({ "colour": "blue" })).await;
    quiet(&mut watcher, "a colour isn't presence").await;
    c.change(&alice, json!({ "status_text": null })).await;
    let entry = update_about(&mut watcher, c.s.alice).await;
    assert_eq!((entry.status, entry.status_text), (Status::Online, None));
}
