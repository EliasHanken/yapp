//! Custom roles (`roles.v1`, T105, docs/plans/2026-12-22-roles-and-permissions.md): nobody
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
    Level, MAX_CUSTOM_ROLES, MAX_ROLES_PER_PERSON, Power, ProfileColour, Role, RoleIcon, RoleId,
    Standing, Switch, Switches, UserId,
};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::AuditAction;
use yapp_protocol::roles::{BuiltInRole, RolesWentResponse};
use yapp_server::app::Config;
use yapp_server::db::MIGRATOR;
use yapp_server::roles::Edit;
use yapp_server::testing::{add_member, empty_database, insert_channel, insert_workspace};

const DONE: StatusCode = StatusCode::NO_CONTENT;
/// Taking one says what else went.
const TAKEN: StatusCode = StatusCode::OK;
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
    assert_eq!(c.take(alice, kim.id, bouncer).await, TAKEN);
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
        assert_eq!(c.take(&alice.token, above.id, helper).await, TAKEN);
    }
    // Admins: not each other, nor the owner.
    let (_, other) = c.joined("olga", c.s.ws_a, "admin").await;
    assert_eq!(c.give(&other, erin.id, helper).await, NO);
    assert_eq!(c.give(&erin.token, alice.id, helper).await, NO);
    assert_eq!(c.give(&erin.token, dave.id, helper).await, DONE);
    assert_eq!(c.take(&erin.token, dave.id, helper).await, TAKEN);

    // Giving kim something made her staff, level with bob. He may take back what he gave;
    // someone else level with her may not.
    let quiet = c.role(&bob.token, "Quiet", &[Switch::TimeOut]).await;
    assert_eq!(c.give(&alice.token, dave.id, crew.lead).await, DONE);
    assert_eq!(c.give(&bob.token, kim.id, quiet).await, DONE);
    assert_eq!(c.take(&dave.token, kim.id, quiet).await, NO);
    assert_eq!(c.take(&bob.token, kim.id, quiet).await, TAKEN);
    // Not from someone who rose above him since.
    assert_eq!(c.give(&bob.token, kim.id, quiet).await, DONE);
    let path = format!("/v1/workspaces/{}/members/{}/role", c.s.ws_a, kim.id);
    let r = c
        .put_json(&alice.token, &path, &json!({ "role": "admin" }))
        .await;
    assert_eq!(r.status(), DONE);
    assert_eq!(c.take(&bob.token, kim.id, quiet).await, NO);
    // Whoever holds one may put it down.
    assert_eq!(c.take(&bob.token, bob.id, crew.lead).await, TAKEN);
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

/// The names of the custom roles that went with a change, by the answer to it.
async fn went(answer: reqwest::Response) -> Vec<String> {
    assert_eq!(answer.status(), StatusCode::OK);
    let said: Value = answer.json().await.unwrap();
    let went = said["went"].as_array().unwrap().iter();
    let mut names: Vec<String> = went
        .map(|r| r["name"].as_str().unwrap().to_owned())
        .collect();
    names.sort();
    names
}

impl Crew {
    /// `by` gives `who` the built-in `role`.
    async fn set(&self, by: &Person, who: &Person, role: &str) -> reqwest::Response {
        let path = format!("/v1/workspaces/{}/members/{}/role", self.c.s.ws_a, who.id);
        let body = json!({ "role": role });
        self.c.ask(&by.token, Method::PUT, &path, &body).await
    }

    async fn holds(&self, who: &Person) -> Vec<RoleId> {
        self.c.member(&self.alice.token, who.id).await.roles
    }

    async fn join_link(&self, by: &Person) -> String {
        let path = format!("/v1/workspaces/{}/invites", self.c.s.ws_a);
        let r = self.c.post_json(&by.token, &path, &json!({})).await;
        assert_eq!(r.status(), StatusCode::OK);
        let made: Value = r.json().await.unwrap();
        made["invite"]["id"].as_str().unwrap().to_owned()
    }

    async fn live_links(&self, of: &Person) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM invites WHERE created_by = $1 AND revoked_at IS NULL",
        )
        .bind(of.id.as_uuid())
        .fetch_one(&self.c.pool)
        .await
        .unwrap()
    }
}

/// Being made less than you were isn't undone by roles you hold: those that do something
/// go with it, whoever gave them, and so do the links you made. Groups stay.
#[sqlx::test(migrations = "./migrations")]
async fn someone_lowered_keeps_nothing_by_another_role(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, erin) = (&crew.c, &crew.alice, &crew.erin);
    let all = c.role(&erin.token, "Everything", &Switch::ALL).await;
    let host = c.role(&alice.token, "Host", &[Switch::InvitePeople]).await;
    let group = c.role(&alice.token, "Raid team", &[]).await;
    assert_eq!(c.give(&erin.token, erin.id, all).await, DONE);
    for role in [host, group] {
        assert_eq!(c.give(&alice.token, erin.id, role).await, DONE);
    }
    crew.join_link(erin).await;
    let mut ws = c.gateway(&erin.token).await;

    let answer = crew.set(alice, erin, "member").await;
    assert_eq!(crew.may(erin).await, Switches::NONE);
    let she = c.member(&alice.token, erin.id).await;
    assert_eq!((she.level, she.roles), (Some(Level::Member), vec![group]));
    assert_eq!(crew.live_links(erin).await, 0);
    let ended = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(m)) = futures_util::StreamExt::next(&mut ws).await {
            if m.is_close() {
                break;
            }
        }
    });
    assert!(ended.await.is_ok(), "her connection starts over");
    let log = crew.log().await;
    for role in ["Everything", "Host"] {
        assert!(
            log.contains(&(AuditAction::RoleTaken, role.into())),
            "{log:?}"
        );
    }
    assert_eq!(went(answer).await, ["Everything", "Host"]);
    // The owner gives one back, and being made more takes nothing.
    assert_eq!(c.give(&alice.token, erin.id, host).await, DONE);
    let raised = crew.set(alice, erin, "moderator").await;
    assert_eq!(went(raised).await, [""; 0]);
    assert!(crew.holds(erin).await.contains(&host));
    // One step down is down too.
    let lowered = crew.set(alice, erin, "member").await;
    assert_eq!(went(lowered).await, ["Host"]);
}

/// Whoever may no longer manage roles keeps none they gave themselves, however it ended.
#[sqlx::test(migrations = "./migrations")]
async fn what_someone_gave_themselves_goes_with_managing_roles(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob) = (&crew.c, &crew.alice.token, &crew.bob);
    let leads = [Switch::ManageRoles, Switch::TimeOut, Switch::MovePeople];
    let second = c.role(alice, "Second lead", &leads).await;
    let copy = c.role(&bob.token, "Copy", &leads[1..]).await;
    let given = c.role(alice, "Given", &[Switch::MovePeople]).await;
    let ends = ["taken", "deleted", "turned off", "given up"];
    for how in ends {
        let lead = c.role(alice, &format!("Lead {how}"), &leads).await;
        assert_eq!(c.give(alice, bob.id, lead).await, DONE);
        let _ = c.take(alice, bob.id, crew.lead).await;
        assert_eq!(c.give(alice, bob.id, given).await, DONE);
        for role in [copy, second] {
            assert_eq!(c.give(&bob.token, bob.id, role).await, DONE);
        }
        let hand = |token: &str| {
            let path = format!(
                "/v1/workspaces/{}/members/{}/roles/{lead}",
                c.s.ws_a, bob.id
            );
            let token = token.to_owned();
            async move { c.ask(&token, Method::DELETE, &path, &json!({})).await }
        };
        let answer = match how {
            "taken" => Some(hand(alice).await),
            "given up" => Some(hand(&bob.token).await),
            "deleted" => {
                assert_eq!(c.delete_role(alice, lead).await, DONE);
                None
            }
            _ => {
                let off = just(&[Switch::TimeOut]);
                assert_eq!(c.edit_role(alice, lead, off).await, DONE);
                let _ = c.take(alice, bob.id, lead).await;
                None
            }
        };
        assert_eq!(crew.holds(bob).await, [given], "{how}");
        let left = Switches::of(&[Switch::MovePeople]);
        assert_eq!(crew.may(bob).await, left, "{how}");
        if let Some(answer) = answer {
            let gone = went(answer).await;
            assert_eq!(gone, ["Copy", "Second lead"], "{how}: what he gave himself");
        }
    }
    let log = crew.log().await;
    let copies = log
        .iter()
        .filter(|e| **e == (AuditAction::RoleTaken, "Copy".into()));
    assert_eq!(copies.count(), ends.len());
}

/// Someone who may manage roles by one given to them keeps what they gave themselves when
/// they lose another.
#[sqlx::test(migrations = "./migrations")]
async fn what_someone_gave_themselves_stays_while_they_manage_roles(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob) = (&crew.c, &crew.alice.token, &crew.bob);
    let copy = c.role(&bob.token, "Copy", &[Switch::TimeOut]).await;
    let other = c.role(alice, "Other", &[Switch::TimeOut]).await;
    assert_eq!(c.give(&bob.token, bob.id, copy).await, DONE);
    assert_eq!(c.give(alice, bob.id, other).await, DONE);
    let _ = c.take(alice, bob.id, other).await;
    let holds = crew.holds(bob).await;
    assert!(holds.contains(&copy) && holds.len() == 2, "{holds:?}");
}

/// "Invite people" ends your own links and those of people below you.
#[sqlx::test(migrations = "./migrations")]
async fn a_link_is_its_makers_and_of_those_above_them_to_end(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice) = (&crew.c, &crew.alice.token);
    let host = c.role(alice, "Host", &[Switch::InvitePeople]).await;
    for who in [&crew.bob, &crew.dave, &crew.kim] {
        assert_eq!(c.give(alice, who.id, host).await, DONE);
    }
    let end = async |by: &Person, link: &str| {
        let path = format!("/v1/workspaces/{}/invites/{link}", c.s.ws_a);
        let r = c.ask(&by.token, Method::DELETE, &path, &json!({})).await;
        r.status()
    };
    let (owners, admins) = (
        crew.join_link(&crew.alice).await,
        crew.join_link(&crew.erin).await,
    );
    let (staffs, members) = (
        crew.join_link(&crew.dave).await,
        crew.join_link(&crew.kim).await,
    );
    for link in [&owners, &admins, &staffs] {
        assert_eq!(end(&crew.kim, link).await, NO, "a member who invites");
    }
    assert_eq!(end(&crew.bob, &staffs).await, NO, "staff, a colleague's");
    assert_eq!(end(&crew.bob, &members).await, DONE, "someone below");
    assert_eq!(end(&crew.erin, &owners).await, NO);
    assert_eq!(end(&crew.erin, &staffs).await, DONE);
    assert_eq!(end(&crew.erin, &admins).await, DONE, "her own");
    assert_eq!(end(&crew.alice, &owners).await, DONE);
    assert_eq!(end(&crew.alice, &owners).await, GONE, "ended already");
}

/// Someone made staff while they're being removed or timed out is decided on as staff.
#[sqlx::test(migrations = "./migrations")]
async fn a_role_given_meanwhile_counts_when_acting_on_someone(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, dave, kim, ws) = (&crew.c, &crew.dave, &crew.kim, crew.c.s.ws_a);
    let quiet = c.role(&crew.alice.token, "Quiet", &[Switch::TimeOut]).await;
    let mut answers = Vec::new();
    for how in ["timed out", "removed"] {
        let mut giving = c.pool.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM workspaces WHERE id = $1 FOR NO KEY UPDATE")
            .bind(ws.as_uuid())
            .execute(&mut *giving)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO member_roles (workspace_id, user_id, role_id) VALUES ($1, $2, $3)",
        )
        .bind(ws.as_uuid())
        .bind(kim.id.as_uuid())
        .bind(quiet.as_uuid())
        .execute(&mut *giving)
        .await
        .unwrap();
        let acting = async {
            let member = format!("/v1/workspaces/{ws}/members/{}", kim.id);
            match how {
                "removed" => {
                    let nothing = json!({});
                    let r = c.ask(&dave.token, Method::DELETE, &member, &nothing);
                    r.await.status()
                }
                _ => c.time_out(&dave.token, ws, kim.id, 10).await,
            }
        };
        let (did, ()) = tokio::join!(acting, async {
            tokio::time::sleep(Duration::from_millis(400)).await;
            giving.commit().await.unwrap();
        });
        answers.push((how, did));
        let _ = c.take(&crew.alice.token, kim.id, quiet).await;
    }
    assert_eq!(answers, [("timed out", NO), ("removed", NO)]);
}

/// A role's name and look show on whoever has it, so changing them needs what changing what
/// it does needs.
#[sqlx::test(migrations = "./migrations")]
async fn a_role_of_someone_not_below_keeps_its_name_and_look(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob) = (&crew.c, &crew.alice.token, &crew.bob);
    let team = c.role(alice, "Team", &[Switch::MovePeople]).await;
    let looks = [
        json!({ "name": "Losers" }),
        json!({ "icon": "smile" }),
        json!({ "colour": "rose" }),
        json!({ "mentionable": false }),
    ];
    for holder in [&crew.dave, &crew.erin] {
        assert_eq!(c.give(alice, holder.id, team).await, DONE);
        for look in &looks {
            assert_eq!(
                c.edit_role(&bob.token, team, look.clone()).await,
                NO,
                "{look}"
            );
        }
        let _ = c.take(alice, holder.id, team).await;
    }
    assert_eq!(c.give(alice, crew.kim.id, team).await, DONE);
    for look in looks {
        assert_eq!(c.edit_role(&bob.token, team, look).await, DONE);
    }
    // How the built-in ones look is an admin's to say, whoever has them.
    for which in [BuiltInRole::Everyone, BuiltInRole::Moderator] {
        let role = c.built_in(alice, which).await;
        let look = json!({ "icon": "smile" });
        assert_eq!(c.edit_role(&crew.erin.token, role, look).await, DONE);
    }
}

/// A workspace made by a server from before roles that still ran while this one took over.
#[sqlx::test(migrations = "./migrations")]
async fn a_workspace_without_the_built_in_roles_gets_them(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, ws) = (&crew.c, &crew.alice.token, crew.c.s.ws_a);
    let forget = async || {
        for sql in [
            "DELETE FROM workspace_roles WHERE workspace_id = $1 AND builtin IS NOT NULL",
            "UPDATE workspaces SET everyone_moves = true WHERE id = $1",
        ] {
            let q = sqlx::query(sql).bind(ws.as_uuid());
            q.execute(&c.pool).await.unwrap();
        }
    };
    forget().await;
    assert_eq!(
        yapp_server::roles::fill_in_built_in(&c.pool).await.unwrap(),
        1
    );
    assert_eq!(
        yapp_server::roles::fill_in_built_in(&c.pool).await.unwrap(),
        0
    );
    let moves = Switches::of(&[Switch::MovePeople]);
    assert_eq!(crew.may(&crew.kim).await, moves, "as that server let them");
    let all = Role::Moderator.switches().and(moves);
    assert_eq!(crew.may(&crew.dave).await, all);

    // Made while this one runs: filled in by the first who changes something about them.
    forget().await;
    let path = format!("/v1/workspaces/{ws}/voice-settings");
    let off = json!({ "everyone_moves": false });
    let r = c.ask(alice, Method::PUT, &path, &off).await;
    assert_eq!(r.status(), DONE);
    assert_eq!(crew.may(&crew.kim).await, Switches::NONE);
    forget().await;
    let r = crew.set(&crew.alice, &crew.kim, "moderator").await;
    assert!(r.status().is_success(), "{}", r.status());
    assert_eq!(crew.may(&crew.kim).await, all);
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
async fn no_switch_opens_a_private_channel(pool: PgPool) {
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
        0 => {
            let gone = c.take(&alice.token, bob.id, crew.lead).await;
            assert_eq!(gone, TAKEN);
            DONE
        }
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
    assert_eq!(c.take(alice, bob.id, guide).await, TAKEN);
    assert_eq!(live().await, 1, "he still may");
    assert_eq!(c.take(alice, bob.id, host).await, TAKEN);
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
        assert_eq!(c.take(alice, kim.id, helper).await, TAKEN);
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

/// Adding to a role you have from someone else would be giving yourself more than they did,
/// for good: it isn't among those you gave yourself, which go when you stop managing roles.
#[sqlx::test(migrations = "./migrations")]
async fn nobody_turns_more_on_in_a_role_someone_else_gave_them(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob, erin) = (&crew.c, &crew.alice, &crew.bob, &crew.erin);
    let host = c.role(&alice.token, "Host", &[Switch::MovePeople]).await;
    let mine = c.role(&bob.token, "Mine", &[]).await;
    assert_eq!(c.give(&alice.token, bob.id, host).await, DONE);
    assert_eq!(c.give(&bob.token, bob.id, mine).await, DONE);

    let more = || just(&[Switch::MovePeople, Switch::TimeOut]);
    assert_eq!(c.edit_role(&bob.token, host, more()).await, NO);
    let named = json!({ "name": "Hosts", "colour": "teal" });
    assert_eq!(c.edit_role(&bob.token, host, named).await, DONE);
    assert_eq!(c.edit_role(&bob.token, host, just(&[])).await, DONE, "off");
    assert_eq!(c.edit_role(&bob.token, mine, more()).await, DONE, "his own");
    assert_eq!(c.edit_role(&erin.token, host, just(&[])).await, DONE);

    // Without the role that let him manage them he keeps nothing of it.
    assert_eq!(c.take(&alice.token, bob.id, crew.lead).await, TAKEN);
    assert_eq!(crew.may(bob).await, Switches::NONE);
    assert_eq!(crew.holds(bob).await, [host]);
    // An admin has everything already, and may add to one they were given.
    assert_eq!(c.give(&alice.token, erin.id, host).await, DONE);
    assert_eq!(c.edit_role(&alice.token, host, more()).await, DONE);
}

/// Someone who still manages roles keeps what they gave themselves, so whoever takes a role
/// from them hears which of those do the same.
#[sqlx::test(migrations = "./migrations")]
async fn taking_a_role_says_which_others_still_do_it(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob) = (&crew.c, &crew.alice, &crew.bob);
    let both = [Switch::TimeOut, Switch::MovePeople];
    let timer = c.role(&alice.token, "Timer", &both).await;
    let bouncer = c.role(&bob.token, "Bouncer", &[Switch::TimeOut]).await;
    let group = c.role(&bob.token, "Group", &[]).await;
    assert_eq!(c.give(&alice.token, bob.id, timer).await, DONE);
    for own in [bouncer, group] {
        assert_eq!(c.give(&bob.token, bob.id, own).await, DONE);
    }
    let take = async |by: &Person, role: RoleId| {
        let ws = c.s.ws_a;
        let path = format!("/v1/workspaces/{ws}/members/{}/roles/{role}", bob.id);
        let r = c.ask(&by.token, Method::DELETE, &path, &json!({})).await;
        r.json::<RolesWentResponse>().await.unwrap()
    };
    let said = take(alice, timer).await;
    assert_eq!(said.went, []);
    let [still] = &said.still[..] else {
        panic!("{said:?}")
    };
    assert_eq!((still.id, &*still.name), (bouncer, "Bouncer"));
    assert_eq!(still.switches, [Switch::TimeOut]);
    assert_eq!(take(alice, bouncer).await, RolesWentResponse::default());
    // Putting one down himself, he knows.
    assert_eq!(c.give(&bob.token, bob.id, bouncer).await, DONE);
    assert_eq!(c.give(&alice.token, bob.id, timer).await, DONE);
    assert_eq!(take(bob, timer).await, RolesWentResponse::default());
}

/// A change says which version it was made on, and undoes nothing someone else did since.
#[sqlx::test(migrations = "./migrations")]
async fn a_change_made_on_an_older_role_undoes_nothing(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, erin) = (&crew.c, &crew.alice, &crew.erin);
    let role = c.role(&alice.token, "Helper", &[]).await;
    let now = async || {
        let roles = c.roles(&alice.token).await;
        roles.into_iter().find(|r| r.id == role).unwrap()
    };
    let seen = now().await.version;
    let on = |from: i32, switches: &[Switch]| json!({ "from": from, "switches": switches });
    let first = c.edit_role(&alice.token, role, on(seen, &[Switch::TimeOut]));
    assert_eq!(first.await, DONE);
    let path = format!("/v1/workspaces/{}/roles/{role}", c.s.ws_a);
    let late = on(seen, &[Switch::MovePeople]);
    let r = c.ask(&erin.token, Method::PATCH, &path, &late).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "conflict");
    let after = now().await;
    assert_eq!(after.switches, Some(vec![Switch::TimeOut]), "still");

    let both = [Switch::TimeOut, Switch::MovePeople];
    let again = c.edit_role(&erin.token, role, on(after.version, &both));
    assert_eq!(again.await, DONE);
    // One that changes nothing makes no version, and one that names none is taken as it is.
    let version = now().await.version;
    let same = c.edit_role(&erin.token, role, on(version, &both)).await;
    assert_eq!((same, now().await.version), (DONE, version));
    let any = c.edit_role(&erin.token, role, json!({ "name": "Helpers" }));
    assert_eq!(any.await, DONE);
    assert_eq!(now().await.version, version + 1);
}

/// What a helper gave can put someone level with them, and stays theirs to change.
#[sqlx::test(migrations = "./migrations")]
async fn a_role_only_you_gave_is_yours_to_change(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob, kim, dave) = (&crew.c, &crew.alice, &crew.bob, &crew.kim, &crew.dave);
    let quiet = c.role(&bob.token, "Quiet", &[Switch::TimeOut]).await;
    assert_eq!(c.give(&bob.token, kim.id, quiet).await, DONE);
    let level = c.member(&bob.token, kim.id).await.level;
    assert_eq!(level, Some(Level::Staff));
    let rename = |name: &str| json!({ "name": name });
    assert_eq!(c.edit_role(&bob.token, quiet, rename("Calm")).await, DONE);
    assert_eq!(c.edit_role(&bob.token, quiet, just(&[])).await, DONE);
    let back = just(&[Switch::TimeOut]);
    assert_eq!(c.edit_role(&bob.token, quiet, back).await, DONE);

    // Not once someone level with him has it from another.
    assert_eq!(c.give(&alice.token, dave.id, quiet).await, DONE);
    assert_eq!(c.edit_role(&bob.token, quiet, rename("Hush")).await, NO);
    assert_eq!(c.delete_role(&bob.token, quiet).await, NO);
    assert_eq!(c.take(&alice.token, dave.id, quiet).await, TAKEN);
    assert_eq!(c.delete_role(&bob.token, quiet).await, DONE);
    assert_eq!(crew.may(kim).await, Switches::NONE);
}

/// A workspace may have thousands of members: how Everyone looks isn't news to each.
#[sqlx::test(migrations = "./migrations")]
async fn how_everyone_looks_is_told_to_nobody(pool: PgPool) {
    let crew = Crew::new(pool.clone()).await;
    let (c, ws, alice) = (&crew.c, crew.c.s.ws_a, &crew.alice);
    let everyone = c.built_in(&alice.token, BuiltInRole::Everyone).await;
    let told = async |edit: Edit| {
        let changed = yapp_server::roles::edit(&pool, alice.id, ws, everyone, edit).await;
        changed.unwrap().people.len()
    };
    let look = Edit {
        icon: Some(RoleIcon::Smile),
        colour: Some(Some(ProfileColour::Teal)),
        ..Edit::default()
    };
    assert_eq!(told(look).await, 0);
    let more = Edit {
        switches: Some(Switches::of(&[Switch::InvitePeople])),
        ..Edit::default()
    };
    assert_eq!(told(more).await, c.members(&alice.token, "").await.len());
}

/// An app asks for the few it needs, such as those in a call.
#[sqlx::test(migrations = "./migrations")]
async fn some_of_the_members_can_be_asked_for(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob, kim) = (&crew.c, &crew.alice, &crew.bob, &crew.kim);
    let stranger = UserId::new();
    let query = format!("?of={},{},{stranger}", kim.id, bob.id);
    let some = c.members(&alice.token, &query).await;
    let ids: Vec<UserId> = some.iter().map(|m| m.user.id).collect();
    assert_eq!(ids, [bob.id, kim.id], "by name, and only members");
    assert_eq!(some[0], c.member(&alice.token, bob.id).await);
    assert_eq!(some[0].roles, [crew.lead]);
    let path = format!("/v1/workspaces/{}/members", c.s.ws_a);
    let many = vec![stranger.to_string(); 101].join(",");
    for bad in ["?of=", "?of=nobody", &format!("?of={many}")] {
        let path = format!("{path}{bad}");
        let r = c.ask(&alice.token, Method::GET, &path, &json!({})).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{bad}");
    }
}

/// Turning "Invite people" off for everyone ends the links of all who made one.
#[sqlx::test(migrations = "./migrations")]
async fn everyones_links_end_together_and_each_is_recorded(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob, kim) = (&crew.c, &crew.alice, &crew.bob, &crew.kim);
    let everyone = c.built_in(&alice.token, BuiltInRole::Everyone).await;
    let invites = just(&[Switch::InvitePeople]);
    assert_eq!(c.edit_role(&alice.token, everyone, invites).await, DONE);
    for maker in [alice, bob, kim, kim] {
        crew.join_link(maker).await;
    }
    assert_eq!(c.edit_role(&alice.token, everyone, just(&[])).await, DONE);
    assert_eq!(crew.live_links(bob).await + crew.live_links(kim).await, 0);
    assert_eq!(crew.live_links(alice).await, 1, "the owner still may");
    let log = c.audit(&alice.token, c.s.ws_a).await;
    let ended = log.iter().filter(|(a, _)| *a == AuditAction::InviteRevoked);
    assert_eq!(ended.count(), 2, "one for each person");
}

/// Whoever may manage roles sees which ones they gave, to take one back from someone it
/// made level with them. Nobody else is told, and nobody learns who gave the others.
#[sqlx::test(migrations = "./migrations")]
async fn whoever_manages_roles_sees_which_ones_they_gave(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob, kim) = (&crew.c, &crew.alice, &crew.bob, &crew.kim);
    let timers = c.role(&bob.token, "Timers", &[Switch::TimeOut]).await;
    let group = c.role(&alice.token, "Group", &[]).await;
    assert_eq!(c.give(&bob.token, kim.id, timers).await, DONE);
    assert_eq!(c.give(&alice.token, kim.id, group).await, DONE);

    let hers = c.member(&bob.token, kim.id).await;
    assert_eq!(hers.roles, [group, timers]);
    assert_eq!(hers.level, Some(Level::Staff), "level with bob now");
    assert_eq!(hers.given_by_you, [timers]);
    assert_eq!(c.member(&alice.token, kim.id).await.given_by_you, [group]);
    for other in [&crew.erin, &crew.dave, kim] {
        let told = c.member(&other.token, kim.id).await.given_by_you;
        assert_eq!(told, [], "they gave none");
    }

    // Without "Manage roles" it isn't his to know any more, nor to take back.
    assert_eq!(c.take(&alice.token, bob.id, crew.lead).await, TAKEN);
    assert_eq!(c.member(&bob.token, kim.id).await.given_by_you, []);
    assert_eq!(c.give(&alice.token, bob.id, crew.lead).await, DONE);
    assert_eq!(c.member(&bob.token, kim.id).await.given_by_you, [timers]);
    assert_eq!(c.take(&bob.token, kim.id, timers).await, TAKEN);
    assert_eq!(c.member(&bob.token, kim.id).await.given_by_you, []);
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
        "\u{410}dmin", // a Cyrillic A
        "\u{ff21}\u{ff44}\u{ff4d}\u{ff49}\u{ff4e}",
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
    assert_eq!(c.take(&alice, c.s.bob, role).await, TAKEN);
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

/// A valid 1×1 PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

/// Handed on by someone below an admin, it would stay when it's taken from them, and come
/// back to them.
#[sqlx::test(migrations = "./migrations")]
async fn only_admins_hand_on_managing_roles(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, erin, bob, kim) = (&crew.c, &crew.erin, &crew.bob, &crew.kim);
    assert_eq!(c.give(&bob.token, kim.id, crew.lead).await, NO);
    assert_eq!(crew.holds(kim).await, []);
    let second = [Switch::ManageRoles, Switch::TimeOut];
    let second = c.role(&erin.token, "Second", &second).await;
    assert_eq!(c.give(&bob.token, kim.id, second).await, NO);
    assert_eq!(c.give(&bob.token, bob.id, second).await, DONE, "himself");
    assert_eq!(c.give(&erin.token, kim.id, crew.lead).await, DONE);
}

/// A row held by the test, until it's committed: what comes for it waits.
async fn holding(c: &Ctx, sql: &'static str, id: uuid::Uuid) -> sqlx::PgTransaction<'static> {
    let mut held = c.pool.begin().await.unwrap();
    sqlx::query(sql).bind(id).execute(&mut *held).await.unwrap();
    held
}

const WORKSPACE: &str = "SELECT 1 FROM workspaces WHERE id = $1 FOR NO KEY UPDATE";

/// Whoever uses a link and whoever ends it take the workspace and the link in one order.
#[sqlx::test(migrations = "./migrations")]
async fn joining_and_ending_the_link_dont_wait_for_each_other(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, kim, ws) = (&crew.c, &crew.alice.token, &crew.kim, crew.c.s.ws_a);
    let carol = c.login("carol").await;
    let everyone = c.built_in(alice, BuiltInRole::Everyone).await;
    for how in ["turned off for everyone", "removed"] {
        let on = just(&[Switch::InvitePeople]);
        assert_eq!(c.edit_role(alice, everyone, on).await, DONE);
        let path = format!("/v1/workspaces/{ws}/invites");
        let r = c.ask(&kim.token, Method::POST, &path, &json!({})).await;
        let link: Value = r.json().await.unwrap();
        // Ending it stops halfway, with the workspace its own.
        let held = match how {
            "removed" => {
                let member = "SELECT 1 FROM memberships WHERE user_id = $1 FOR UPDATE";
                holding(c, member, kim.id.as_uuid()).await
            }
            _ => {
                let role = "SELECT 1 FROM workspace_roles WHERE id = $1 FOR UPDATE";
                holding(c, role, everyone.as_uuid()).await
            }
        };
        let ending = async {
            match how {
                "removed" => {
                    let member = format!("/v1/workspaces/{ws}/members/{}", kim.id);
                    c.delete(alice, &member).await.status()
                }
                _ => c.edit_role(alice, everyone, just(&[])).await,
            }
        };
        let joining = async {
            c.someone_waits().await;
            let code = json!({ "code": link["code"] });
            c.post_json(&carol, "/v1/invites/join", &code).await
        };
        let (ended, joined, ()) = tokio::join!(ending, joining, async {
            c.so_many_wait(2).await;
            held.commit().await.unwrap();
        });
        assert!(ended.is_success(), "{how}: {ended}");
        assert_eq!(joined.status(), StatusCode::BAD_REQUEST, "{how}");
        assert_eq!(error_code(joined).await, "invalid_invite", "{how}");
    }
}

/// Something that may be kept only so many of in a workspace is made one at a time, by
/// someone who still may when it's their turn.
#[sqlx::test(migrations = "./migrations")]
async fn a_role_taken_meanwhile_counts_when_adding_something(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, kim, ws) = (&crew.c, &crew.kim, crew.c.s.ws_a);
    let all = [
        Switch::AddEmoji,
        Switch::ManageApps,
        Switch::ManageWorkspace,
    ];
    let keeper = c.role(&crew.alice.token, "Keeper", &all).await;
    let mut answers = Vec::new();
    let doors = ["emoji", "sticker", "webhook", "word", "note"];
    for door in doors {
        assert_eq!(c.give(&crew.alice.token, kim.id, keeper).await, DONE);
        let mut taking = holding(c, WORKSPACE, ws.as_uuid()).await;
        sqlx::query("DELETE FROM member_roles WHERE user_id = $1")
            .bind(kim.id.as_uuid())
            .execute(&mut *taking)
            .await
            .unwrap();
        let adding = async {
            let at = |path: &str| format!("/v1/workspaces/{ws}/{path}");
            let put = Method::PUT;
            let r = match door {
                "emoji" => c.send_png(kim, put, &at("emoji/blob")).await,
                "sticker" => {
                    let path = at("stickers?name=blob");
                    c.send_png(kim, Method::POST, &path).await
                }
                "webhook" => {
                    let body = json!({ "name": "Deploys", "channel_id": c.s.a_general });
                    c.post_json(&kim.token, &at("webhooks"), &body).await
                }
                "word" => {
                    let body = json!({ "pattern": "drat", "action": "hold" });
                    c.post_json(&kim.token, &at("word-filter"), &body).await
                }
                _ => {
                    let body = json!({ "note": "Be kind" });
                    c.put_json(&kim.token, &at("word-filter/note"), &body).await
                }
            };
            r.status()
        };
        let (did, ()) = tokio::join!(adding, async {
            c.someone_waits().await;
            taking.commit().await.unwrap();
        });
        answers.push((door, did));
    }
    assert_eq!(answers, doors.map(|door| (door, NO)));
}

impl Ctx {
    /// Send [`PNG`] as `who`.
    async fn send_png(&self, who: &Person, how: Method, path: &str) -> reqwest::Response {
        let request = self.http.request(how, self.url(path));
        let request = request.bearer_auth(&who.token).body(PNG);
        request.send().await.unwrap()
    }
}

/// "Add emoji and stickers" may be everyone's: it removes your own and those of people below
/// you. Whoever manages the workspace removes any.
#[sqlx::test(migrations = "./migrations")]
async fn emoji_and_stickers_are_their_makers_and_of_those_above_them_to_remove(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, ws) = (&crew.c, &crew.alice, crew.c.s.ws_a);
    let everyone = c.built_in(&alice.token, BuiltInRole::Everyone).await;
    let on = just(&[Switch::AddEmoji]);
    assert_eq!(c.edit_role(&alice.token, everyone, on).await, DONE);
    let manages = c.role(&alice.token, "Keeper", &[Switch::ManageWorkspace]);
    let manages = manages.await;
    let mut count = 0;
    let mut add = async |by: &Person, kind: &str| {
        count += 1;
        let (how, path) = match kind {
            "emoji" => (Method::PUT, format!("emoji/n{count}")),
            _ => (Method::POST, format!("stickers?name=n{count}")),
        };
        let path = format!("/v1/workspaces/{ws}/{path}");
        let r = c.send_png(by, how, &path).await;
        assert!(r.status().is_success(), "{kind}: {}", r.status());
        let made: Value = r.json().await.unwrap();
        format!(
            "/v1/workspaces/{ws}/{kind}/{}",
            made["id"].as_str().unwrap()
        )
    };
    let remove = async |by: &Person, path: &str| {
        let r = c.ask(&by.token, Method::DELETE, path, &json!({})).await;
        r.status()
    };
    let (bob, dave, erin, kim) = (&crew.bob, &crew.dave, &crew.erin, &crew.kim);
    for kind in ["emoji", "stickers"] {
        let kims = add(kim, kind).await;
        assert_eq!(remove(kim, &kims).await, DONE, "her own");
        for (maker, who, may) in [
            (alice, kim, NO),
            (dave, bob, NO),
            (erin, dave, NO),
            (kim, dave, DONE),
            (kim, bob, DONE),
            (alice, erin, DONE),
        ] {
            let made = add(maker, kind).await;
            let answer = remove(who, &made).await;
            assert_eq!(answer, may, "{kind}: {} by {}", maker.id, who.id);
        }
        // Nobody's any more, and one of someone level with her.
        let (gone, bobs) = (add(bob, kind).await, add(bob, kind).await);
        let id = gone.rsplit('/').next().unwrap();
        let table = if kind == "emoji" {
            "custom_emoji"
        } else {
            "stickers"
        };
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE {table} SET created_by = NULL WHERE id::text = '{id}'"
        )))
        .execute(&c.pool)
        .await
        .unwrap();
        assert_eq!(remove(kim, &gone).await, NO);
        assert_eq!(remove(kim, &bobs).await, NO);
        assert_eq!(c.give(&alice.token, kim.id, manages).await, DONE);
        assert_eq!(remove(kim, &gone).await, DONE);
        assert_eq!(remove(kim, &bobs).await, DONE, "any");
        assert_eq!(c.take(&alice.token, kim.id, manages).await, TAKEN);
    }
}

/// "Mute people" reaches those level with you, but a mute from above isn't yours to undo,
/// nor to put a shorter one in its place.
#[sqlx::test(migrations = "./migrations")]
async fn a_mute_from_above_stays(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, erin, dave, kim, ws) = (&crew.c, &crew.erin, &crew.dave, &crew.kim, crew.c.s.ws_a);
    let host = c.role(&crew.alice.token, "Host", &[Switch::MutePeople]);
    let host = host.await;
    let (pia, pias) = c.joined("pia", ws, "member").await;
    assert_eq!(c.give(&crew.alice.token, pia, host).await, DONE);
    let mute = async |by: &str, minutes: u32| {
        let path = format!("/v1/workspaces/{ws}/voice-mutes/{}", kim.id);
        let body = json!({ "minutes": minutes });
        let (how, body) = match minutes {
            0 => (Method::DELETE, json!({})),
            _ => (Method::PUT, body),
        };
        c.ask(by, how, &path, &body).await.status()
    };
    let lift = async |by: &str| mute(by, 0).await;
    for above in [&erin.token, &dave.token] {
        assert_eq!(mute(above, 60).await, DONE);
        assert_eq!(lift(&pias).await, NO);
        assert_eq!(mute(&pias, 15).await, NO);
        assert_eq!(lift(&crew.alice.token).await, DONE);
    }
    // Her own, and one of someone level with her.
    assert_eq!(mute(&pias, 60).await, DONE);
    assert_eq!(lift(&pias).await, DONE);
    let (ola, olas) = c.joined("ola", ws, "member").await;
    assert_eq!(c.give(&crew.alice.token, ola, host).await, DONE);
    assert_eq!(mute(&olas, 60).await, DONE);
    assert_eq!(mute(&pias, 15).await, DONE);
    assert_eq!(lift(&pias).await, DONE);
    // One that has run out holds nobody back.
    assert_eq!(mute(&erin.token, 60).await, DONE);
    sqlx::query("UPDATE voice_mutes SET until = now() - interval '1 minute'")
        .execute(&c.pool)
        .await
        .unwrap();
    assert_eq!(mute(&pias, 15).await, DONE);
}

/// The workspaces there before roles: everyone may do, and read, what they could.
#[sqlx::test(migrations = false)]
async fn the_migration_changes_nothing_for_anyone(pool: PgPool) {
    empty_database(&pool).await.unwrap();
    let ours = MIGRATOR.iter().find(|m| m.description == "custom roles");
    let ours = ours.expect("the migration that brings roles").version;
    for m in MIGRATOR.iter().filter(|m| m.version < ours) {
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

    for m in MIGRATOR.iter().filter(|m| m.version >= ours) {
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
    for (id, builtin, switches, staff, held_by) in &rows {
        let expected = match builtin.as_str() {
            "everyone" if *id == lively => Switches::of(&[Switch::MovePeople]),
            "moderator" => Role::Moderator.switches(),
            _ => Switches::NONE,
        };
        assert_eq!(Switches::from_names(switches), expected, "{builtin}");
        assert_eq!(*staff, builtin != "everyone");
        let holders = match builtin.as_str() {
            "everyone" => 4,
            "moderator" => 3,
            _ => 2,
        };
        assert_eq!(held_by.len(), holders, "{builtin}");
    }
    // What each could do before, they can now, and no more: but for moving people, which
    // the switch from before says, and setting roles, which admins may since.
    for (id, moves) in [(calm, false), (lively, true)] {
        for role in [Role::Owner, Role::Admin, Role::Moderator, Role::Member] {
            let on = |everyone: bool| {
                let theirs = rows.iter().filter(|(of, builtin, _, _, held_by)| {
                    let held = held_by.iter().any(|r| r == role.as_str());
                    *of == id && held && (builtin == "everyone") == everyone
                });
                let names: Vec<String> = theirs.flat_map(|r| r.2.clone()).collect();
                Switches::from_names(&names)
            };
            let now = Standing::new(role, on(false), on(true));
            for power in Power::ALL {
                let could = role.may(power)
                    || (moves && power == Power::MovePeople)
                    || (role == Role::Admin && power == Power::ManageRoles);
                assert_eq!(now.may(power), could, "{role:?} {power:?}");
            }
        }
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

/// Moderators there before events get "Manage events", also where a workspace changed what
/// they do; not where it took deleting others' messages from them.
#[sqlx::test(migrations = false)]
async fn moderators_from_before_events_manage_them_if_they_delete_messages(pool: PgPool) {
    empty_database(&pool).await.unwrap();
    let version = |of: &str| {
        let found = MIGRATOR.iter().find(|m| m.description == of);
        found.expect("that migration").version
    };
    let (roles, events) = (version("custom roles"), version("channel events"));
    let run = async |from: i64, to: i64| {
        for m in MIGRATOR.iter().filter(|m| (from..to).contains(&m.version)) {
            sqlx::raw_sql(m.sql.clone()).execute(&pool).await.unwrap();
        }
    };
    run(0, roles).await;
    let [untouched, changed, trimmed] = std::array::from_fn(|_| uuid::Uuid::now_v7());
    for id in [untouched, changed, trimmed] {
        sqlx::query("INSERT INTO workspaces (id, name) VALUES ($1, 'W')")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
    }
    run(roles, events).await;
    let theirs = [
        (
            changed,
            vec!["mute_people", "delete_messages", "manage_channels"],
        ),
        (trimmed, vec!["mute_people", "time_out"]),
    ];
    for (id, switches) in &theirs {
        sqlx::query(
            "UPDATE workspace_roles SET switches = $2 \
             WHERE workspace_id = $1 AND builtin = 'moderator'",
        )
        .bind(id)
        .bind(switches)
        .execute(&pool)
        .await
        .unwrap();
    }
    run(events, i64::MAX).await;
    let now = async |id: uuid::Uuid| -> Vec<String> {
        sqlx::query_scalar(
            "SELECT switches FROM workspace_roles WHERE workspace_id = $1 AND builtin = 'moderator'",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    let names: Vec<&str> = Switches::MODERATOR.iter().map(Switch::as_str).collect();
    assert_eq!(now(untouched).await, names);
    let more = [
        "mute_people",
        "manage_events",
        "delete_messages",
        "manage_channels",
    ];
    assert_eq!(now(changed).await, more);
    assert_eq!(now(trimmed).await, theirs[1].1);
}
