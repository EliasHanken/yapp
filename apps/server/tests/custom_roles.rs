//! Custom roles (`roles.v1`, T90, docs/plans/2026-12-22-roles-and-permissions.md): nobody
//! gives what they don't have themselves, whichever way round; nobody changes someone who
//! isn't below them; no role opens a private channel; taking one counts at once; every
//! change is audited; and an app from before them is answered as it was.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod apps;
#[path = "support/peace.rs"]
mod peace;
#[path = "support/roles.rs"]
mod roles;
#[path = "support/mod.rs"]
mod support;
#[path = "support/voice.rs"]
mod voice;

use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, error_code, next_matching};
use yapp_domain::{
    Level, MAX_CUSTOM_ROLES, MAX_ROLES_PER_PERSON, ProfileColour, Role, RoleIcon, RoleId, Switch,
    Switches, UserId,
};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::AuditAction;
use yapp_protocol::roles::BuiltInRole;
use yapp_server::app::Config;
use yapp_server::db::MIGRATOR;
use yapp_server::testing::{add_member, insert_channel, insert_workspace};

const DONE: StatusCode = StatusCode::NO_CONTENT;
const NO: StatusCode = StatusCode::FORBIDDEN;
const GONE: StatusCode = StatusCode::NOT_FOUND;

/// Someone in `ws_a`.
struct Person {
    id: UserId,
    token: String,
}

/// `ws_a`: alice owns it, erin is an admin, dave a moderator, bob and kim members. Bob also
/// leads: he may manage roles, time people out and move them.
struct Crew {
    c: Ctx,
    alice: Person,
    erin: Person,
    dave: Person,
    bob: Person,
    kim: Person,
    lead: RoleId,
}

impl Crew {
    async fn new(pool: PgPool) -> Crew {
        let config = Config {
            role_changes_per_user: (10_000, Duration::from_secs(60)),
            ..Config::default()
        };
        let c = Ctx::with_config(pool, config).await;
        let ws = c.s.ws_a;
        let alice = Person {
            id: c.s.alice,
            token: c.login("alice").await,
        };
        let bob = Person {
            id: c.s.bob,
            token: c.login("bob").await,
        };
        let mut others = Vec::new();
        for (name, role) in [("erin", "admin"), ("dave", "moderator"), ("kim", "member")] {
            let (id, token) = c.joined(name, ws, role).await;
            others.push(Person { id, token });
        }
        let [erin, dave, kim] = others.try_into().ok().unwrap();
        let switches = [Switch::ManageRoles, Switch::TimeOut, Switch::MovePeople];
        let lead = c.role(&alice.token, "Lead", &switches).await;
        assert_eq!(c.give(&alice.token, bob.id, lead).await, DONE);
        Crew {
            c,
            alice,
            erin,
            dave,
            bob,
            kim,
            lead,
        }
    }

    /// What `who` may do, as their own app is told.
    async fn may(&self, who: &Person) -> Switches {
        let ws = self.c.my_workspace(&who.token, self.c.s.ws_a).await;
        ws.standing.unwrap().switches.into_iter().collect()
    }

    /// The audit log's entries about roles, newest first.
    async fn log(&self) -> Vec<(AuditAction, String)> {
        let log = self.c.audit(&self.alice.token, self.c.s.ws_a).await;
        let about_roles = |a: &AuditAction| {
            use AuditAction::*;
            matches!(
                a,
                RoleCreated | RoleEdited | RoleDeleted | RoleGiven | RoleTaken
            )
        };
        log.into_iter().filter(|(a, _)| about_roles(a)).collect()
    }

    /// Store a switch from a newer server with `role`.
    async fn store_newer_switch(&self, role: RoleId) {
        sqlx::query(
            "UPDATE workspace_roles SET switches = switches || '{fly}', staff = true WHERE id = $1",
        )
        .bind(role.as_uuid())
        .execute(&self.c.pool)
        .await
        .unwrap();
    }
}

fn just(switches: &[Switch]) -> Value {
    json!({ "switches": switches })
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_gives_what_they_dont_have(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, bob, kim) = (&crew.c, &crew.bob, &crew.kim);
    let alice = &crew.alice.token;
    let bouncer = c.role(alice, "Bouncer", &[Switch::RemovePeople]).await;

    // Making one that does more than he may, or that manages roles though he does.
    for more in [
        Switch::RemovePeople,
        Switch::ManageChannels,
        Switch::ManageRoles,
    ] {
        let r = c.new_role(&bob.token, "More", &[more]).await;
        assert_eq!(r.status(), NO, "{more:?}");
    }
    // One that's there already: to a friend, to himself, off someone, changed or deleted.
    for who in [kim.id, bob.id] {
        assert_eq!(c.give(&bob.token, who, bouncer).await, NO);
    }
    assert_eq!(c.give(alice, kim.id, bouncer).await, DONE);
    assert_eq!(c.take(&bob.token, kim.id, bouncer).await, NO);
    assert_eq!(c.take(alice, kim.id, bouncer).await, DONE);
    assert_eq!(c.edit_role(&bob.token, bouncer, just(&[])).await, NO);
    let renamed = c.edit_role(&bob.token, bouncer, json!({ "name": "Mine" }));
    assert_eq!(renamed.await, NO);
    assert_eq!(c.delete_role(&bob.token, bouncer).await, NO);

    // In steps: a harmless one first, given out, and then more on it.
    let group = c.role(&bob.token, "Group", &[]).await;
    assert_eq!(c.give(&bob.token, bob.id, group).await, DONE);
    let grow = |more| c.edit_role(&bob.token, group, just(more));
    assert_eq!(grow(&[Switch::TimeOut, Switch::RemovePeople]).await, NO);
    assert_eq!(grow(&[Switch::ManageRoles]).await, NO);
    assert_eq!(grow(&[Switch::TimeOut]).await, DONE, "that he may");

    // Through a second account: it gets no more than he has, and can't pass it on.
    assert_eq!(c.give(&bob.token, kim.id, group).await, DONE);
    assert_eq!(crew.may(kim).await, Switches::of(&[Switch::TimeOut]));
    assert_eq!(c.give(&kim.token, bob.id, group).await, NO);
    let r = c.new_role(&kim.token, "Hers", &[]).await;
    assert_eq!(r.status(), NO, "a role alone doesn't manage roles");

    // Through the roles everyone has, or the built-in ones.
    for which in [BuiltInRole::Everyone, BuiltInRole::Moderator] {
        let id = c.built_in(alice, which).await;
        let change = just(&[Switch::MovePeople]);
        assert_eq!(c.edit_role(&bob.token, id, change).await, NO, "{which:?}");
    }
    let path = format!("/v1/workspaces/{}/members/{}/role", c.s.ws_a, kim.id);
    let r = c
        .put_json(&bob.token, &path, &json!({ "role": "moderator" }))
        .await;
    assert_eq!(r.status(), NO);
    let has = [Switch::ManageRoles, Switch::TimeOut, Switch::MovePeople];
    assert_eq!(crew.may(bob).await, Switches::of(&has), "nothing gained");
}

#[sqlx::test(migrations = "./migrations")]
async fn what_a_newer_server_stored_is_only_the_owners_to_give(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, erin, kim) = (&crew.c, &crew.erin, &crew.kim);
    let alice = &crew.alice.token;
    let pilot = c.role(alice, "Pilot", &[Switch::MovePeople]).await;
    crew.store_newer_switch(pilot).await;
    assert_eq!(c.give(&erin.token, kim.id, pilot).await, NO);
    assert_eq!(c.edit_role(&erin.token, pilot, just(&[])).await, NO);
    assert_eq!(c.delete_role(&erin.token, pilot).await, NO);

    assert_eq!(c.give(alice, kim.id, pilot).await, DONE);
    assert_eq!(crew.may(kim).await, Switches::of(&[Switch::MovePeople]));
    assert_eq!(
        c.edit_role(alice, pilot, just(&[Switch::TimeOut])).await,
        DONE
    );
    let stored: Vec<String> =
        sqlx::query_scalar("SELECT switches FROM workspace_roles WHERE id = $1")
            .bind(pilot.as_uuid())
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(stored, ["time_out", "fly"], "the newer one stays");
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_changes_someone_who_isnt_below_them(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, bob, dave, erin) = (&crew.c, &crew.bob, &crew.dave, &crew.erin);
    let (alice, kim) = (&crew.alice, &crew.kim);
    let helper = c.role(&bob.token, "Helper", &[]).await;
    // Dave stands level with bob, erin and alice above him.
    for above in [dave, erin, alice] {
        assert_eq!(c.give(&bob.token, above.id, helper).await, NO);
        assert_eq!(c.give(&alice.token, above.id, helper).await, DONE);
        assert_eq!(c.take(&bob.token, above.id, helper).await, NO);
        assert_eq!(
            c.delete_role(&bob.token, helper).await,
            NO,
            "nor by deleting it"
        );
        if above.id == dave.id {
            let change = just(&[Switch::TimeOut]);
            assert_eq!(c.edit_role(&bob.token, helper, change).await, NO);
        }
        assert_eq!(c.take(&alice.token, above.id, helper).await, DONE);
    }
    // Admins: not each other, nor the owner.
    let (_, other) = c.joined("olga", c.s.ws_a, "admin").await;
    assert_eq!(c.give(&other, erin.id, helper).await, NO);
    assert_eq!(c.give(&erin.token, alice.id, helper).await, NO);
    assert_eq!(c.give(&erin.token, dave.id, helper).await, DONE);
    assert_eq!(c.take(&erin.token, dave.id, helper).await, DONE);

    // Giving kim something made her staff, level with bob. He may take back what he gave;
    // someone else level with her may not.
    let quiet = c.role(&bob.token, "Quiet", &[Switch::TimeOut]).await;
    assert_eq!(c.give(&alice.token, dave.id, crew.lead).await, DONE);
    assert_eq!(c.give(&bob.token, kim.id, quiet).await, DONE);
    assert_eq!(c.take(&dave.token, kim.id, quiet).await, NO);
    assert_eq!(c.take(&bob.token, kim.id, quiet).await, DONE);
    // Not from someone who rose above him since.
    assert_eq!(c.give(&bob.token, kim.id, quiet).await, DONE);
    let path = format!("/v1/workspaces/{}/members/{}/role", c.s.ws_a, kim.id);
    let r = c
        .put_json(&alice.token, &path, &json!({ "role": "admin" }))
        .await;
    assert_eq!(r.status(), DONE);
    assert_eq!(c.take(&bob.token, kim.id, quiet).await, NO);
    // Whoever holds one may put it down.
    assert_eq!(c.take(&bob.token, bob.id, crew.lead).await, DONE);
    assert_eq!(crew.may(bob).await, Switches::NONE);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_admin_sets_the_built_in_roles_below_their_own(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, erin, kim, dave) = (&crew.c, &crew.erin, &crew.kim, &crew.dave);
    let set = async |by: &Person, who: &Person, role: &str| {
        let path = format!("/v1/workspaces/{}/members/{}/role", c.s.ws_a, who.id);
        let r = c.put_json(&by.token, &path, &json!({ "role": role })).await;
        r.status()
    };
    assert_eq!(set(erin, kim, "moderator").await, DONE);
    assert_eq!(set(erin, dave, "member").await, DONE);
    assert_eq!(
        set(erin, kim, "admin").await,
        NO,
        "only the owner makes those"
    );
    assert_eq!(set(&crew.alice, kim, "admin").await, DONE);
    assert_eq!(set(erin, kim, "member").await, NO, "or takes it from them");
    // Moderators given more than an admin can judge are the owner's to make.
    let moderator = c.built_in(&crew.alice.token, BuiltInRole::Moderator).await;
    crew.store_newer_switch(moderator).await;
    assert_eq!(set(erin, dave, "moderator").await, NO);
    assert_eq!(set(&crew.alice, dave, "moderator").await, DONE);
}

/// Two at once don't add up: the second is decided on what the first left.
#[sqlx::test(migrations = "./migrations")]
async fn someone_losing_a_role_gives_nothing_more_with_it(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, bob, kim) = (&crew.c, &crew.bob, &crew.kim);
    let quiet = c.role(&crew.alice.token, "Quiet", &[Switch::TimeOut]).await;
    let mut taking = c.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM workspaces WHERE id = $1 FOR NO KEY UPDATE")
        .bind(c.s.ws_a.as_uuid())
        .execute(&mut *taking)
        .await
        .unwrap();
    sqlx::query("DELETE FROM member_roles WHERE user_id = $1")
        .bind(bob.id.as_uuid())
        .execute(&mut *taking)
        .await
        .unwrap();
    let (gave, ()) = tokio::join!(c.give(&bob.token, kim.id, quiet), async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        taking.commit().await.unwrap();
    });
    assert_eq!(gave, NO);
    assert_eq!(crew.may(kim).await, Switches::NONE);
}

#[sqlx::test(migrations = "./migrations")]
async fn no_role_opens_a_private_channel(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob, erin) = (&crew.c, &crew.alice, &crew.bob, &crew.erin);
    let den = c.room(&erin.token, c.s.ws_a, "den", "private").await;
    let every = c.role(&alice.token, "Every", &Switch::ALL).await;
    for who in [alice, bob] {
        assert_eq!(c.give(&alice.token, who.id, every).await, DONE);
        let r = c
            .get(&who.token, &format!("/v1/channels/{den}/messages"))
            .await;
        assert_eq!(r.status(), GONE);
        let mine = c.my_workspace(&who.token, c.s.ws_a).await;
        assert!(mine.channels.iter().all(|ch| ch.id != den));
        let r = c.say(&who.token, den, "hello?").await;
        assert_eq!(r.status(), GONE);
    }
    // Nor by name in the audit log, for someone who isn't an admin.
    sqlx::query(
        "INSERT INTO audit_log (workspace_id, actor_id, action, detail, channel_id) \
         VALUES ($1, $2, 'slow_mode_changed', 'the den', $3)",
    )
    .bind(c.s.ws_a.as_uuid())
    .bind(erin.id.as_uuid())
    .bind(den.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    let sees = async |who: &Person| {
        let log = c.audit(&who.token, c.s.ws_a).await;
        log.iter().any(|(_, detail)| detail == "the den")
    };
    assert!(sees(erin).await && !sees(bob).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn taking_a_role_counts_at_once(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob, kim) = (&crew.c, &crew.alice, &crew.bob, &crew.kim);
    let mut ws = c
        .gateway_with(&bob.token, &["resume.v1", "directory.v1"])
        .await;
    let quiet = async || c.time_out(&bob.token, c.s.ws_a, kim.id, 5).await;
    let lose = async |how: usize| match how {
        0 => c.take(&alice.token, bob.id, crew.lead).await,
        1 => {
            let change = just(&[Switch::MovePeople]);
            c.edit_role(&alice.token, crew.lead, change).await
        }
        _ => c.delete_role(&alice.token, crew.lead).await,
    };
    let all = [Switch::TimeOut, Switch::MovePeople];
    for how in 0..3 {
        assert_eq!(c.give(&alice.token, bob.id, crew.lead).await, DONE);
        let restored = c.edit_role(&alice.token, crew.lead, just(&all)).await;
        assert_eq!(restored, DONE);
        assert_eq!(quiet().await, DONE, "{how}: he may");
        let lifted = c.lift_timeout(&bob.token, c.s.ws_a, kim.id).await;
        assert_eq!(lifted, DONE);
        assert_eq!(lose(how).await, DONE);
        assert_eq!(quiet().await, NO, "{how}: and no longer");
        next_matching(&mut ws, "his app hears of it", |f| {
            matches!(f, ServerFrame::DirectoryChanged).then_some(())
        })
        .await;
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn join_links_end_with_the_role_that_let_their_maker_invite(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob, ws) = (&crew.c, &crew.alice.token, &crew.bob, crew.c.s.ws_a);
    let live = async || {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM invites WHERE created_by = $1 AND revoked_at IS NULL",
        )
        .bind(bob.id.as_uuid())
        .fetch_one(&c.pool)
        .await
        .unwrap()
    };
    let invite = async || {
        let path = format!("/v1/workspaces/{ws}/invites");
        let r = c.post_json(&bob.token, &path, &json!({})).await;
        assert_eq!(r.status(), StatusCode::OK);
    };
    let host = c.role(alice, "Host", &[Switch::InvitePeople]).await;
    let guide = c.role(alice, "Guide", &[Switch::InvitePeople]).await;
    for role in [host, guide] {
        assert_eq!(c.give(alice, bob.id, role).await, DONE);
    }
    invite().await;
    assert_eq!(c.take(alice, bob.id, guide).await, DONE);
    assert_eq!(live().await, 1, "he still may");
    assert_eq!(c.take(alice, bob.id, host).await, DONE);
    assert_eq!(live().await, 0);

    assert_eq!(c.give(alice, bob.id, host).await, DONE);
    invite().await;
    assert_eq!(c.edit_role(alice, host, just(&[])).await, DONE);
    assert_eq!(live().await, 0, "turned off in the role");

    // Everyone may, and then no longer: anyone's links.
    let everyone = c.built_in(alice, BuiltInRole::Everyone).await;
    let on = just(&[Switch::InvitePeople]);
    assert_eq!(c.edit_role(alice, everyone, on).await, DONE);
    invite().await;
    assert_eq!(c.edit_role(alice, everyone, just(&[])).await, DONE);
    assert_eq!(live().await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn every_change_to_roles_is_in_the_audit_log_and_nothing_else_is(pool: PgPool) {
    use AuditAction::*;
    let crew = Crew::new(pool).await;
    let (c, alice, bob, kim) = (&crew.c, &crew.alice.token, &crew.bob, &crew.kim);
    let before = crew.log().await.len();
    let helper = c.role(alice, "Helper", &[Switch::TimeOut]).await;
    for _ in 0..2 {
        // The second time nothing changes, and nothing is written.
        let change = json!({ "name": "Aide", "switches": ["slow_down"] });
        assert_eq!(c.edit_role(alice, helper, change).await, DONE);
        assert_eq!(c.give(alice, kim.id, helper).await, DONE);
    }
    for _ in 0..2 {
        assert_eq!(c.take(alice, kim.id, helper).await, DONE);
    }
    assert_eq!(c.delete_role(&bob.token, helper).await, NO);
    assert_eq!(c.delete_role(alice, helper).await, DONE);
    assert_eq!(c.delete_role(alice, helper).await, GONE);
    let mut log = crew.log().await;
    log.truncate(log.len() - before);
    log.reverse();
    let said: Vec<_> = log.iter().map(|(a, d)| (*a, d.as_str())).collect();
    let expected = [
        (RoleCreated, "Helper; on: time people out"),
        (
            RoleEdited,
            "Helper (now Aide); on: slow mode and lockdown; off: time people out",
        ),
        (RoleGiven, "Aide"),
        (RoleTaken, "Aide"),
        (RoleDeleted, "Aide"),
    ];
    assert_eq!(said, expected);

    // And none without its entry.
    let group = c.role(alice, "Group", &[]).await;
    assert_eq!(c.give(alice, bob.id, group).await, DONE);
    sqlx::query("ALTER TABLE audit_log ADD CONSTRAINT full_up CHECK (id < 0) NOT VALID")
        .execute(&c.pool)
        .await
        .unwrap();
    const FAILED: StatusCode = StatusCode::INTERNAL_SERVER_ERROR;
    let made = c.new_role(alice, "Another", &[]).await;
    assert_eq!(made.status(), FAILED);
    let on = just(&[Switch::TimeOut]);
    assert_eq!(c.edit_role(alice, group, on).await, FAILED);
    assert_eq!(c.give(alice, kim.id, group).await, FAILED);
    assert_eq!(c.take(alice, bob.id, group).await, FAILED);
    assert_eq!(c.delete_role(alice, group).await, FAILED);
    let roles = c.roles(alice).await;
    let custom: Vec<_> = roles.iter().filter(|r| r.built_in.is_none()).collect();
    let names: Vec<_> = custom.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["Group", "Lead"]);
    assert_eq!(custom[0].switches, Some(vec![]));
    assert_eq!(c.member(alice, kim.id).await.roles, []);
    assert!(c.member(alice, bob.id).await.roles.contains(&group));
}

/// What a role turns on, and how high someone stands, is staff's to know: the server says
/// it to nobody else, whatever their app asks.
#[sqlx::test(migrations = "./migrations")]
async fn members_see_who_holds_a_role_but_not_what_it_does(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, bob, kim) = (&crew.c, &crew.bob, &crew.kim);
    for staff in [&crew.alice, &crew.erin, &crew.dave, bob] {
        let roles = c.roles(&staff.token).await;
        assert!(roles.iter().all(|r| r.switches.is_some()));
        let him = c.member(&staff.token, bob.id).await;
        assert_eq!(
            (him.level, him.roles),
            (Some(Level::Staff), vec![crew.lead])
        );
    }
    let roles = c.roles(&kim.token).await;
    let names: Vec<_> = roles.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["Admin", "Moderator", "Everyone", "Lead"]);
    assert!(roles.iter().all(|r| r.switches.is_none()));
    let him = c.member(&kim.token, bob.id).await;
    assert_eq!((him.level, him.roles), (None, vec![crew.lead]));
    // Her own standing she knows.
    let mine = c.my_workspace(&kim.token, c.s.ws_a).await.standing.unwrap();
    assert_eq!((mine.level, mine.switches), (Level::Member, vec![]));
    // Someone outside learns nothing.
    let carol = c.login("carol").await;
    let path = format!("/v1/workspaces/{}/roles", c.s.ws_a);
    let r = c.ask(&carol, Method::GET, &path, &json!({})).await;
    assert_eq!(r.status(), GONE);
}

/// An app's bot may be handed a role, for the channels that list one. It gets nothing else
/// by it: what a bot may do is what its app was approved for.
#[sqlx::test(migrations = "./migrations")]
async fn a_role_gives_a_bot_nothing_to_do(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice) = (&crew.c, &crew.alice.token);
    let scopes = ["messages:read", "messages:write"];
    let app = c.bot_app(alice, "com.example.poll", &scopes, "").await;
    let bot = app.installation.bot.id;
    let every = c.role(alice, "Every", &Switch::ALL).await;
    assert_eq!(c.give(alice, bot, every).await, DONE);
    let member = c.member(alice, bot).await;
    assert_eq!(
        (member.level, member.roles),
        (Some(Level::Member), vec![every])
    );

    // Its token opens none of the doors those switches are for.
    let ws = c.s.ws_a;
    let doors = [
        (Method::GET, format!("/v1/workspaces/{ws}/audit")),
        (Method::GET, format!("/v1/workspaces/{ws}/roles")),
        (Method::POST, format!("/v1/workspaces/{ws}/invites")),
        (
            Method::DELETE,
            format!("/v1/workspaces/{ws}/members/{}", crew.kim.id),
        ),
        (
            Method::PUT,
            format!("/v1/workspaces/{ws}/members/{bot}/roles/{every}"),
        ),
    ];
    for (method, path) in doors {
        let r = c.ask(&app.token, method, &path, &json!({})).await;
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "{path}");
    }
    // Nor does it stand above anyone: a moderator may still act on it as before.
    let theirs = c.said(alice, c.s.a_general, "the owner's").await;
    let path = format!("/v1/bot/channels/{}/messages/{theirs}", c.s.a_general);
    let r = c.ask(&app.token, Method::DELETE, &path, &json!({})).await;
    assert!(!r.status().is_success(), "{}", r.status());
    // And a built-in role isn't for bots.
    let path = format!("/v1/workspaces/{ws}/members/{bot}/role");
    let r = c
        .put_json(alice, &path, &json!({ "role": "moderator" }))
        .await;
    assert_eq!(error_code(r).await, "uninstall_app");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_workspace_and_a_person_have_only_so_many(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, kim) = (&crew.c, &crew.alice.token, &crew.kim);
    // The lead role is one.
    let mut made = vec![crew.lead];
    for n in 1..MAX_CUSTOM_ROLES {
        made.push(c.role(alice, &format!("Role {n}"), &[]).await);
    }
    let r = c.new_role(alice, "One more", &[]).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    for role in &made[..MAX_ROLES_PER_PERSON] {
        assert_eq!(c.give(alice, kim.id, *role).await, DONE);
    }
    let more = made[MAX_ROLES_PER_PERSON];
    assert_eq!(c.give(alice, kim.id, more).await, StatusCode::CONFLICT);
    assert_eq!(c.give(alice, kim.id, made[0]).await, DONE, "one she has");
}

#[sqlx::test(migrations = "./migrations")]
async fn names_are_plain_and_nobody_elses(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice) = (&crew.c, &crew.alice.token);
    let helper = c.role(alice, "  Helper ", &[]).await;
    assert!(c.roles(alice).await.iter().any(|r| r.name == "Helper"));
    for bad in [
        "",
        "  ",
        "Admin",
        "everyone",
        "a\nb",
        "x\u{202e}y",
        &"x".repeat(33),
    ] {
        let r = c.new_role(alice, bad, &[]).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{bad:?}");
    }
    // Nor one that would be mentioned as another is.
    for taken in ["HELPER", "helper!"] {
        let r = c.new_role(alice, taken, &[]).await;
        assert_eq!(error_code(r).await, "name_taken", "{taken}");
    }
    let taken = c.edit_role(alice, helper, json!({ "name": "lead" })).await;
    assert_eq!(taken, StatusCode::CONFLICT);
    let own = c
        .edit_role(alice, helper, json!({ "name": "helper" }))
        .await;
    assert_eq!(own, DONE, "its own, written another way");
    // The built-in ones keep theirs, aren't handed out here and don't go.
    let moderator = c.built_in(alice, BuiltInRole::Moderator).await;
    let bad = StatusCode::BAD_REQUEST;
    let renamed = c.edit_role(alice, moderator, json!({ "name": "Mods" }));
    assert_eq!(renamed.await, bad);
    assert_eq!(c.give(alice, crew.kim.id, moderator).await, bad);
    assert_eq!(c.delete_role(alice, moderator).await, bad);
    // Everyone can't be made staff, nor an admin less than one.
    let everyone = c.built_in(alice, BuiltInRole::Everyone).await;
    let staff = just(&[Switch::TimeOut]);
    assert_eq!(c.edit_role(alice, everyone, staff).await, bad);
    let admin = c.built_in(alice, BuiltInRole::Admin).await;
    assert_eq!(c.edit_role(alice, admin, just(&[])).await, bad);
}

/// How a role looks and whether it may be mentioned are kept with it, from the server's own
/// lists, and everyone sees them.
#[sqlx::test(migrations = "./migrations")]
async fn a_role_keeps_how_it_looks(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice) = (&crew.c, &crew.alice.token);
    let seen = async |id: RoleId| {
        let roles = c.roles(&crew.kim.token).await;
        let role = roles.into_iter().find(|r| r.id == id).unwrap();
        (role.icon, role.colour, role.mentionable)
    };
    let plain = (RoleIcon::People, None, true);
    assert_eq!(seen(crew.lead).await, plain, "as made without saying");
    let change = json!({ "icon": "ticket", "colour": "teal", "mentionable": false });
    assert_eq!(c.edit_role(alice, crew.lead, change).await, DONE);
    let teal = Some(ProfileColour::Teal);
    assert_eq!(seen(crew.lead).await, (RoleIcon::Ticket, teal, false));
    let (_, said) = crew.log().await.remove(0);
    let expected = "Lead; a new look; only those who manage roles may mention it";
    assert_eq!(said, expected);
    let undone = json!({ "icon": "people", "colour": null, "mentionable": true });
    assert_eq!(c.edit_role(alice, crew.lead, undone).await, DONE);
    assert_eq!(seen(crew.lead).await, plain);
    for bad in [json!({ "icon": "volcano" }), json!({ "colour": "#ff0000" })] {
        let r = c.edit_role(alice, crew.lead, bad).await;
        assert_eq!(r, StatusCode::BAD_REQUEST);
    }
    // What a newer server stored is said to be something, not guessed at.
    sqlx::query("UPDATE workspace_roles SET icon = 'volcano', colour = 'plaid' WHERE id = $1")
        .bind(crew.lead.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let newer = (RoleIcon::Unknown, Some(ProfileColour::Unknown), true);
    assert_eq!(seen(crew.lead).await, newer);

    // The built-in ones aren't mentioned by everyone until an admin says so.
    let everyone = c.built_in(alice, BuiltInRole::Everyone).await;
    assert_eq!(seen(everyone).await, (RoleIcon::People, None, false));
    let on = json!({ "mentionable": true });
    assert_eq!(c.edit_role(&crew.bob.token, everyone, on.clone()).await, NO);
    assert_eq!(c.edit_role(&crew.erin.token, everyone, on).await, DONE);
    assert!(seen(everyone).await.2);
}

#[sqlx::test(migrations = "./migrations")]
async fn roles_arent_changed_without_end(pool: PgPool) {
    let config = Config {
        role_changes_per_user: (3, Duration::from_secs(60)),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let role = c.role(&alice, "Helper", &[]).await;
    assert_eq!(c.give(&alice, c.s.bob, role).await, DONE);
    assert_eq!(c.take(&alice, c.s.bob, role).await, DONE);
    let over = c.give(&alice, c.s.bob, role).await;
    assert_eq!(over, StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_role_stays_in_its_workspace_and_goes_with_whoever_leaves(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob) = (&crew.c, &crew.alice, &crew.bob);
    // Another workspace of alice's, with bob in it.
    let other = insert_workspace(&c.pool, "Other").await;
    add_member(&c.pool, other, alice.id, "owner").await;
    add_member(&c.pool, other, bob.id, "member").await;
    let hand = format!(
        "/v1/workspaces/{other}/members/{}/roles/{}",
        bob.id, crew.lead
    );
    let r = c.ask(&alice.token, Method::PUT, &hand, &json!({})).await;
    assert_eq!(r.status(), GONE);
    let its = format!("/v1/workspaces/{other}/roles/{}", crew.lead);
    for method in [Method::PATCH, Method::DELETE] {
        let r = c.ask(&alice.token, method, &its, &json!({})).await;
        assert_eq!(r.status(), GONE);
    }
    let there = c.my_workspace(&bob.token, other).await.standing.unwrap();
    assert_eq!((there.switches, there.roles), (vec![], vec![]));
    // Nor to someone who isn't in it.
    assert_eq!(c.give(&alice.token, c.s.carol, crew.lead).await, GONE);

    let path = format!("/v1/workspaces/{}/members/{}", c.s.ws_a, bob.id);
    let left = c.delete(&alice.token, &path).await;
    assert_eq!(left.status(), DONE);
    add_member(&c.pool, c.s.ws_a, bob.id, "member").await;
    assert_eq!(crew.may(bob).await, Switches::NONE, "back without it");
}

/// An app that doesn't name `roles.v1` gets the answers it always got.
#[sqlx::test(migrations = "./migrations")]
async fn an_app_from_before_roles_is_answered_as_it_was(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, bob, ws) = (&crew.c, &crew.bob, crew.c.s.ws_a);
    let r = c
        .get(&bob.token, &format!("/v1/workspaces/{ws}/roles"))
        .await;
    assert_eq!(r.status(), GONE);
    assert_eq!(error_code(r).await, "unknown_endpoint");
    let body = async |path: String| -> Value {
        let r = c.get(&crew.alice.token, &path).await;
        r.json().await.unwrap()
    };
    let members = body(format!("/v1/workspaces/{ws}/members")).await;
    for m in members["members"].as_array().unwrap() {
        let mut keys: Vec<_> = m.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["role", "user"]);
    }
    let mine = body("/v1/workspaces".into()).await;
    assert!(mine["workspaces"][0].get("standing").is_none());
    // Bob's app shows him a member, and what his role lets him do works all the same.
    assert_eq!(c.my_workspace(&bob.token, ws).await.role, Role::Member);
    assert_eq!(c.time_out(&bob.token, ws, crew.kim.id, 5).await, DONE);
}

#[sqlx::test(migrations = "./migrations")]
async fn everyone_may_move_people_is_one_setting_however_its_asked(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, ws) = (&crew.c, &crew.alice.token, crew.c.s.ws_a);
    let path = format!("/v1/workspaces/{ws}/voice-settings");
    let body = json!({ "everyone_moves": true });
    let r = c.ask(alice, Method::PUT, &path, &body).await;
    assert_eq!(r.status(), DONE);
    assert_eq!(
        crew.may(&crew.kim).await,
        Switches::of(&[Switch::MovePeople])
    );
    let everyone = c.built_in(alice, BuiltInRole::Everyone).await;
    assert_eq!(c.edit_role(alice, everyone, just(&[])).await, DONE);
    assert!(!c.my_workspace(&crew.kim.token, ws).await.everyone_moves);
    // What an admin may set, a role that manages roles doesn't.
    let r = c.ask(&crew.bob.token, Method::PUT, &path, &body).await;
    assert_eq!(r.status(), NO);
}

/// The workspaces there before roles: everyone may do, and read, what they could.
#[sqlx::test(migrations = false)]
async fn the_migration_changes_nothing_for_anyone(pool: PgPool) {
    const ROLES: i64 = 77;
    for m in MIGRATOR.iter().filter(|m| m.version < ROLES) {
        sqlx::raw_sql(m.sql.clone()).execute(&pool).await.unwrap();
    }
    let (calm, lively) = (uuid::Uuid::now_v7(), uuid::Uuid::now_v7());
    for (id, moves) in [(calm, false), (lively, true)] {
        sqlx::query("INSERT INTO workspaces (id, name, everyone_moves) VALUES ($1, 'W', $2)")
            .bind(id)
            .bind(moves)
            .execute(&pool)
            .await
            .unwrap();
    }
    let ws = yapp_domain::WorkspaceId::from_uuid(calm);
    let person = yapp_server::testing::insert_user(&pool, "ada", "x").await;
    add_member(&pool, ws, person, "moderator").await;
    insert_channel(&pool, ws, "general", "public").await;

    for m in MIGRATOR.iter().filter(|m| m.version >= ROLES) {
        sqlx::raw_sql(m.sql.clone()).execute(&pool).await.unwrap();
    }
    type Row = (uuid::Uuid, String, Vec<String>, bool, Vec<String>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT workspace_id, builtin, switches, staff, held_by FROM workspace_roles \
         ORDER BY workspace_id, builtin",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(rows.len(), 6);
    for (id, builtin, switches, staff, held_by) in rows {
        let expected = match builtin.as_str() {
            "everyone" if id == lively => Switches::of(&[Switch::MovePeople]),
            "moderator" => Role::Moderator.switches(),
            _ => Switches::NONE,
        };
        assert_eq!(Switches::from_names(&switches), expected, "{builtin}");
        assert_eq!(staff, builtin != "everyone");
        let holders = match builtin.as_str() {
            "everyone" => 4,
            "moderator" => 3,
            _ => 2,
        };
        assert_eq!(held_by.len(), holders, "{builtin}");
    }
    // A workspace made since has the same rows as one from before.
    let fresh = insert_workspace(&pool, "Fresh").await;
    let differ: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ( \
         SELECT builtin, name, handle, icon, colour, mentionable, switches, staff, held_by \
           FROM workspace_roles WHERE workspace_id = $1 \
         EXCEPT \
         SELECT builtin, name, handle, icon, colour, mentionable, switches, staff, held_by \
           FROM workspace_roles WHERE workspace_id = $2) d",
    )
    .bind(fresh.as_uuid())
    .bind(calm)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(differ, 0);
}
