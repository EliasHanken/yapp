//! Open app registration (Connect slice 1, ADR-0016's 2026-12-20 amendment, threat T74):
//! every account may register apps unless the operator says admins only; apps are
//! private until shared, and the install itself checks that; ids start with the
//! developer's username and hold no reserved word; non-admins have lower limits; the
//! developer can pause an app, which works wherever the kill does but never lifts one;
//! uploads stop while killed; the operator can bar a developer.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/mod.rs"]
mod support;

use app_support::{SCOPES, manifest_for};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, error_code};
use yapp_domain::{AppId, Username, WorkspaceId};
use yapp_protocol::apps::{AppDto, InstallAppResponse, RegisterAppResponse};
use yapp_protocol::http::{AccountDto, AuditAction};
use yapp_protocol::interactions::CommandsResponse;
use yapp_server::app::Config;
use yapp_server::apps::developers::{self, AppRegistration};
use yapp_server::testing::{add_member, insert_workspace};

/// The app `id` at `version`, asking for [`SCOPES`].
fn app(id: &str, version: &str) -> String {
    manifest_for(id, version, &SCOPES, "")
}

impl Ctx {
    /// Register `toml` as `token`'s person, as they are, and expect it to work.
    async fn made(&self, token: &str, toml: &str) -> RegisterAppResponse {
        let r = self.register_as_is(token, toml).await;
        assert_eq!(r.status(), StatusCode::OK, "{}", r.text().await.unwrap());
        r.json().await.unwrap()
    }

    /// A new workspace `name` that `owner` owns.
    async fn own_workspace(&self, owner: yapp_domain::UserId, name: &str) -> WorkspaceId {
        let ws = insert_workspace(&self.pool, name).await;
        add_member(&self.pool, ws, owner, "owner").await;
        ws
    }

    async fn account(&self, token: &str) -> AccountDto {
        self.get(token, "/v1/account").await.json().await.unwrap()
    }

    async fn app_as(&self, token: &str, app: AppId) -> reqwest::Response {
        self.get(token, &format!("/v1/apps/{app}")).await
    }

    async fn delete_app(&self, token: &str, app: AppId) -> StatusCode {
        self.http
            .delete(self.url(&format!("/v1/apps/{app}")))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status()
    }

    /// How many commands `token`'s person is offered in Workspace A's #general.
    async fn commands_in_general(&self, token: &str) -> usize {
        let path = format!("/v1/channels/{}/commands", self.s.a_general);
        let list: CommandsResponse = self.get(token, &path).await.json().await.unwrap();
        list.commands.len()
    }

    /// How many apps Workspace A's members see at work there.
    async fn apps_at_work(&self, token: &str) -> usize {
        let path = format!("/v1/workspaces/{}/apps/summary", self.s.ws_a);
        let summary: Value = self.get(token, &path).await.json().await.unwrap();
        summary["apps"].as_array().unwrap().len()
    }

    async fn queued_events(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM app_events")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

/// `r` is a `400 invalid_manifest` whose message holds `words`.
async fn refused_manifest(r: reqwest::Response, words: &str) {
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["error"]["code"], "invalid_manifest");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(message.contains(words), "{message} should say {words}");
}

/// `r` is `429 rate_limited` for the apps limit, with a wait.
async fn limited(r: reqwest::Response) {
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    let wait: u64 = r.headers()[reqwest::header::RETRY_AFTER]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!(wait > 0);
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["error"]["code"], "rate_limited");
    assert_eq!(body["error"]["limit"], "apps");
}

// --- Who registers ---

#[sqlx::test(migrations = "./migrations")]
async fn anyone_registers_unless_the_operator_says_admins(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    assert_eq!(c.account(&bob).await.may_register_apps, Some(true));
    let made = c.made(&bob, &app("bob.dice", "1.0.0")).await;
    assert!(!made.app.shared, "private by default");
    assert!(!made.app.paused);
}

#[sqlx::test(migrations = "./migrations")]
async fn with_admins_only_a_member_cant_register(pool: PgPool) {
    let config = Config {
        app_registration: AppRegistration::Admins,
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let bob = c.login("bob").await;
    assert_eq!(c.account(&bob).await.may_register_apps, Some(false));
    let r = c.register_as_is(&bob, &app("bob.dice", "1.0.0")).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);

    c.make_developer(&bob).await;
    assert_eq!(c.account(&bob).await.may_register_apps, Some(true));
    c.made(&bob, &app("bob.dice", "1.0.0")).await;
}

// --- Private and shared ---

#[sqlx::test(migrations = "./migrations")]
async fn a_private_app_is_404_to_another_workspaces_admin(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let dice = c.made(&bob, &app("bob.dice", "1.0.0")).await.app.id;
    let by_id = format!("/v1/apps/{dice}");
    let by_manifest_id = "/v1/apps/lookup/bob.dice".to_owned();
    let nothing = error_code(c.get(&carol, "/v1/apps/lookup/bob.nothing").await).await;

    // carol owns Workspace B, alice Workspace A: neither may see bob's private app.
    for token in [&carol, &alice] {
        for path in [&by_id, &by_manifest_id] {
            let r = c.get(token, path).await;
            assert_eq!(r.status(), StatusCode::NOT_FOUND, "{path}");
            assert_eq!(error_code(r).await, nothing, "as if there were no app");
        }
    }
    // Its developer and instance admins may.
    for path in [&by_id, &by_manifest_id] {
        assert_eq!(c.get(&bob, path).await.status(), StatusCode::OK);
    }
    c.make_instance_admin("carol").await;
    assert_eq!(c.get(&carol, &by_id).await.status(), StatusCode::OK);
    c.set_instance_admin("carol", false).await;

    // Shared, any workspace's admin finds it, and sees who made it.
    let r = c.patch_app(&bob, dice, json!({ "shared": true })).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(r.json::<AppDto>().await.unwrap().shared);
    for path in [&by_id, &by_manifest_id] {
        let r = c.get(&carol, path).await;
        assert_eq!(r.status(), StatusCode::OK);
        let shown: AppDto = r.json().await.unwrap();
        assert!(shown.shared);
        let maker = shown.developer.expect("the maker line");
        assert_eq!(maker.id, c.s.bob);
        assert_eq!(maker.username.as_str(), "bob");
    }
    // A member who manages nothing still doesn't.
    let dave = yapp_server::testing::insert_user(
        &c.pool,
        "dave",
        &yapp_server::auth::hash_password(support::PW).unwrap(),
    )
    .await;
    add_member(&c.pool, c.s.ws_a, dave, "member").await;
    let dave = c.login("dave").await;
    assert_eq!(c.get(&dave, &by_id).await.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_private_app_cant_be_installed_by_id_alone(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let dice = c.made(&bob, &app("bob.dice", "1.0.0")).await.app.id;

    // Someone who learned its id (it shows in every installation list it's in) and
    // manages a workspace can't install it.
    let r = c.install(&carol, c.s.ws_b, dice, "1.0.0", &SCOPES).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = c.install(&alice, c.s.ws_a, dice, "1.0.0", &SCOPES).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // Nor its developer, into a workspace they only belong to.
    let r = c.install(&bob, c.s.ws_a, dice, "1.0.0", &SCOPES).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    // Its developer, into a workspace they own: yes.
    let own = c.own_workspace(c.s.bob, "Dice test").await;
    let r = c.install(&bob, own, dice, "1.0.0", &SCOPES).await;
    assert_eq!(r.status(), StatusCode::OK);
    // An instance admin, into a workspace they run: yes.
    c.make_instance_admin("carol").await;
    let r = c.install(&carol, c.s.ws_b, dice, "1.0.0", &SCOPES).await;
    assert_eq!(r.status(), StatusCode::OK);
    c.set_instance_admin("carol", false).await;

    // Shared, alice may; made private again, new installs stop and old ones stay.
    assert!(
        c.patch_app(&bob, dice, json!({ "shared": true }))
            .await
            .status()
            .is_success()
    );
    let in_a: InstallAppResponse = c
        .install(&alice, c.s.ws_a, dice, "1.0.0", &SCOPES)
        .await
        .json()
        .await
        .unwrap();
    assert!(
        c.patch_app(&bob, dice, json!({ "shared": false }))
            .await
            .status()
            .is_success()
    );
    assert_eq!(c.bot_me(&in_a.token).await.status(), StatusCode::OK);
    let elsewhere = c.own_workspace(c.s.alice, "Elsewhere").await;
    let r = c.install(&alice, elsewhere, dice, "1.0.0", &SCOPES).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn only_the_developer_pauses_or_shares(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let poll = c.registered(&bob).await.app.id;
    c.installed(&alice, c.s.ws_a, poll).await;
    c.make_instance_admin("carol").await;

    // A workspace that has it, and an instance admin: neither is its developer.
    for token in [&alice, &carol] {
        for body in [json!({ "paused": true }), json!({ "shared": false })] {
            let r = c.patch_app(token, poll, body).await;
            assert_eq!(r.status(), StatusCode::NOT_FOUND);
        }
    }
    let r = c
        .patch_app(&bob, AppId::new(), json!({ "paused": true }))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = c.patch_app(&bob, poll, json!({ "killed": false })).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST, "only its own fields");
    let shown: AppDto = c.app_as(&bob, poll).await.json().await.unwrap();
    assert!(!shown.paused && shown.shared, "nothing changed");
}

// --- Pause ---

#[sqlx::test(migrations = "./migrations")]
async fn pausing_stops_what_the_kill_stops_and_resuming_brings_no_backlog(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let toml = manifest_for(
        "bob.poll",
        "1.0.0",
        &["messages:read", "commands"],
        "events = [\"message.created\"]\n[[commands]]\nname = \"poll\"\ndescription = \"Start a poll\"\n",
    );
    let poll = c.made(&bob, &toml).await.app.id;
    assert!(
        c.patch_app(&bob, poll, json!({ "shared": true }))
            .await
            .status()
            .is_success()
    );
    let scopes = ["commands", "messages:read"];
    let install = |token: String, ws: WorkspaceId| {
        let c = &c;
        async move {
            let r = c.install(&token, ws, poll, "1.0.0", &scopes).await;
            assert_eq!(r.status(), StatusCode::OK);
            r.json::<InstallAppResponse>().await.unwrap()
        }
    };
    let in_a = install(alice.clone(), c.s.ws_a).await;
    let in_b = install(carol.clone(), c.s.ws_b).await;
    assert_eq!(c.commands_in_general(&alice).await, 1);
    assert_eq!(c.apps_at_work(&alice).await, 1);

    let r = c.patch_app(&bob, poll, json!({ "paused": true })).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(r.json::<AppDto>().await.unwrap().paused);

    for token in [&in_a.token, &in_b.token] {
        let r = c.bot_me(token).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        assert_eq!(error_code(r).await, "app_disabled");
    }
    assert!(c.installation(&alice, in_a.installation.id).await.paused);
    assert_eq!(
        c.commands_in_general(&alice).await,
        0,
        "its commands are hidden"
    );
    assert_eq!(c.apps_at_work(&alice).await, 0, "and it isn't at work");
    let queued = c.queued_events().await;
    let r = c
        .post(
            &alice,
            c.s.a_general,
            json!({ "client_message_id": uuid::Uuid::now_v7(), "body": "while paused" }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    assert_eq!(c.queued_events().await, queued, "nothing is queued");
    let own = c.own_workspace(c.s.bob, "Dice test").await;
    let r = c.install(&bob, own, poll, "1.0.0", &scopes).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "app_paused");
    for (token, ws) in [(&alice, c.s.ws_a), (&carol, c.s.ws_b)] {
        let log = c.audit(token, ws).await;
        assert_eq!(log[0], (AuditAction::AppPaused, "bob.poll".to_owned()));
    }

    let r = c.patch_app(&bob, poll, json!({ "paused": false })).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(c.bot_me(&in_a.token).await.status(), StatusCode::OK);
    assert_eq!(c.commands_in_general(&alice).await, 1);
    assert_eq!(
        c.queued_events().await,
        queued,
        "no backlog from while it was paused"
    );
    assert_eq!(
        c.audit(&alice, c.s.ws_a).await[0].0,
        AuditAction::AppResumed
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn pause_changes_are_limited_to_ten_an_hour(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let dice = c.made(&bob, &app("bob.dice", "1.0.0")).await.app.id;
    for n in 0..developers::PAUSE_CHANGES_PER_HOUR {
        let r = c
            .patch_app(&bob, dice, json!({ "paused": n % 2 == 0 }))
            .await;
        assert_eq!(r.status(), StatusCode::OK, "change {n}");
    }
    // Saying what it already is changes nothing, so it doesn't count; sharing isn't
    // limited.
    let r = c.patch_app(&bob, dice, json!({ "paused": false })).await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = c.patch_app(&bob, dice, json!({ "shared": true })).await;
    assert_eq!(r.status(), StatusCode::OK);
    limited(c.patch_app(&bob, dice, json!({ "paused": true })).await).await;
    let shown: AppDto = c.app_as(&bob, dice).await.json().await.unwrap();
    assert!(!shown.paused);
}

// --- The kill, sharpened ---

#[sqlx::test(migrations = "./migrations")]
async fn a_developer_cant_lift_a_kill_or_upload_while_killed(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (bob, carol) = (c.login("bob").await, c.login("carol").await);
    c.make_instance_admin("carol").await;
    let dice = c.made(&bob, &app("bob.dice", "1.0.0")).await.app.id;
    let own = c.own_workspace(c.s.bob, "Dice test").await;
    let installed: InstallAppResponse = c
        .install(&bob, own, dice, "1.0.0", &SCOPES)
        .await
        .json()
        .await
        .unwrap();
    assert!(c.set_killed(&carol, dice, true).await.status().is_success());

    for paused in [true, false] {
        let r = c.patch_app(&bob, dice, json!({ "paused": paused })).await;
        assert_eq!(r.status(), StatusCode::OK);
        let shown: AppDto = r.json().await.unwrap();
        assert!(shown.killed, "pausing or resuming never touches the kill");
        assert_eq!(
            c.bot_me(&installed.token).await.status(),
            StatusCode::FORBIDDEN
        );
    }
    let r = c.upload(&bob, dice, &app("bob.dice", "1.1.0")).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "app_killed");

    // Paused and killed: lifting the kill leaves it paused.
    assert!(
        c.patch_app(&bob, dice, json!({ "paused": true }))
            .await
            .status()
            .is_success()
    );
    assert!(
        c.set_killed(&carol, dice, false)
            .await
            .status()
            .is_success()
    );
    assert_eq!(
        c.bot_me(&installed.token).await.status(),
        StatusCode::FORBIDDEN
    );
    assert!(
        c.patch_app(&bob, dice, json!({ "paused": false }))
            .await
            .status()
            .is_success()
    );
    assert_eq!(c.bot_me(&installed.token).await.status(), StatusCode::OK);
    let r = c.upload(&bob, dice, &app("bob.dice", "1.1.0")).await;
    assert_eq!(r.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_barred_developer_cant_register(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let dice = c.made(&bob, &app("bob.dice", "1.0.0")).await.app.id;
    let coin = c.made(&bob, &app("bob.coin", "1.0.0")).await.app.id;
    let own = c.own_workspace(c.s.bob, "Dice test").await;
    let installed: InstallAppResponse = c
        .install(&bob, own, dice, "1.0.0", &SCOPES)
        .await
        .json()
        .await
        .unwrap();
    let username = Username::parse("bob").unwrap();

    // The operator's command: every app of theirs is killed, recorded where it's
    // installed, and they can't register more.
    assert_eq!(
        developers::bar(&c.pool, &username, true).await.unwrap(),
        Some(2)
    );
    for app in [dice, coin] {
        let shown: AppDto = c.app_as(&bob, app).await.json().await.unwrap();
        assert!(shown.killed);
    }
    assert_eq!(
        c.bot_me(&installed.token).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(c.audit(&bob, own).await[0].0, AuditAction::AppKilled);
    assert_eq!(c.account(&bob).await.may_register_apps, Some(false));
    let r = c.register_as_is(&bob, &app("bob.other", "1.0.0")).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    // Being an instance admin doesn't get around it.
    c.make_developer(&bob).await;
    let r = c.register_as_is(&bob, &app("bob.other", "1.0.0")).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    c.set_instance_admin("bob", false).await;

    // Lifted, they may register again; their apps stay killed until an instance admin
    // looks at each.
    assert_eq!(
        developers::bar(&c.pool, &username, false).await.unwrap(),
        Some(0)
    );
    c.made(&bob, &app("bob.other", "1.0.0")).await;
    let shown: AppDto = c.app_as(&bob, dice).await.json().await.unwrap();
    assert!(shown.killed);
    let nobody = Username::parse("nobody").unwrap();
    assert_eq!(developers::bar(&c.pool, &nobody, true).await.unwrap(), None);
}

// --- Names ---

#[sqlx::test(migrations = "./migrations")]
async fn reserved_words_and_other_peoples_id_prefixes_are_refused_for_non_admins(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    for (id, why) in [
        ("com.example.poll", "must start with `bob.`"),
        ("alice.poll", "must start with `bob.`"),
        ("bobby.poll", "must start with `bob.`"),
        ("bob.yapp-helper", "`yapp`"),
        ("bob.y4pp", "`yapp`"),
        ("bob.support", "`support`"),
    ] {
        refused_manifest(c.register_as_is(&bob, &app(id, "1.0.0")).await, why).await;
    }
    for name in ["Official Poll", "Аdmin", "Y A P P", "Moderat0r"] {
        let toml =
            app("bob.poll", "1.0.0").replace("name = \"Poll\"", &format!("name = \"{name}\""));
        refused_manifest(c.register_as_is(&bob, &toml).await, "name: ").await;
    }
    let made = c.made(&bob, &app("bob.poll", "1.0.0")).await.app.id;
    // A new version's name is checked too.
    let renamed = app("bob.poll", "1.1.0").replace("name = \"Poll\"", "name = \"YAPP Staff\"");
    refused_manifest(c.upload(&bob, made, &renamed).await, "name: ").await;
    // So is a panel's title, which stands beside YAPP's own tabs.
    let panel = format!(
        "{}\n[[widgets]]\nid = \"help\"\nslot = \"channel.panel\"\ntitle = \"YAPP help\"\n",
        manifest_for("bob.poll", "1.1.0", &["widgets"], "")
    );
    refused_manifest(c.upload(&bob, made, &panel).await, "a panel's title").await;
    let mine: Vec<Value> = sqlx::query_scalar::<_, String>("SELECT manifest_id FROM apps")
        .fetch_all(&c.pool)
        .await
        .unwrap()
        .into_iter()
        .map(Value::from)
        .collect();
    assert_eq!(
        mine,
        vec![Value::from("bob.poll")],
        "nothing else registered"
    );

    // Instance admins are trusted with any id and name.
    let alice = c.login("alice").await;
    let toml =
        app("com.yapp.support", "1.0.0").replace("name = \"Poll\"", "name = \"YAPP Support\"");
    assert_eq!(c.register(&alice, &toml).await.status(), StatusCode::OK);
}

// --- Limits ---

#[sqlx::test(migrations = "./migrations")]
async fn non_admin_limits_are_refused(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let mut apps = Vec::new();
    for n in 0..developers::MAX_APPS {
        apps.push(
            c.made(&bob, &app(&format!("bob.app{n}"), "1.0.0"))
                .await
                .app
                .id,
        );
    }
    let r = c.register_as_is(&bob, &app("bob.one-more", "1.0.0")).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert!(r.text().await.unwrap().contains("at most 5 apps"));

    // Deleting one frees its place, but not the day's registrations: register and
    // delete until the day's are used up.
    let mut registered = developers::MAX_APPS;
    while registered < developers::REGISTRATIONS_PER_DAY {
        assert_eq!(
            c.delete_app(&bob, apps.pop().unwrap()).await,
            StatusCode::NO_CONTENT
        );
        apps.push(
            c.made(&bob, &app(&format!("bob.again{registered}"), "1.0.0"))
                .await
                .app
                .id,
        );
        registered += 1;
    }
    assert_eq!(
        c.delete_app(&bob, apps.pop().unwrap()).await,
        StatusCode::NO_CONTENT
    );
    limited(c.register_as_is(&bob, &app("bob.too-many", "1.0.0")).await).await;

    // An instance admin keeps 25 apps and no daily limit.
    let alice = c.login("alice").await;
    c.make_developer(&alice).await;
    for n in 0..=developers::REGISTRATIONS_PER_DAY {
        let r = c
            .register_as_is(&alice, &app(&format!("com.example.a{n}"), "1.0.0"))
            .await;
        assert_eq!(r.status(), StatusCode::OK, "admin app {n}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn uploads_are_limited_a_day_and_versions_an_app(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let dice = c.made(&bob, &app("bob.dice", "1.0.0")).await.app.id;
    for n in 1..=developers::UPLOADS_PER_DAY {
        let r = c
            .upload(&bob, dice, &app("bob.dice", &format!("1.{n}.0")))
            .await;
        assert_eq!(r.status(), StatusCode::OK, "upload {n}");
    }
    limited(c.upload(&bob, dice, &app("bob.dice", "2.0.0")).await).await;

    // A day later the uploads are free again, but an app keeps at most 100 versions.
    sqlx::query("UPDATE app_developer_actions SET at = at - interval '25 hours'")
        .execute(&c.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO app_versions (id, app_id, ordinal, version, manifest, scopes, events) \
         SELECT gen_random_uuid(), $1, n, '0.0.' || n, v.manifest, v.scopes, v.events \
         FROM generate_series(1000, 1000 + $2) n, \
         (SELECT manifest, scopes, events FROM app_versions WHERE app_id = $1 LIMIT 1) v",
    )
    .bind(dice.as_uuid())
    .bind(i32::try_from(developers::MAX_VERSIONS).unwrap())
    .execute(&c.pool)
    .await
    .unwrap();
    let r = c.upload(&bob, dice, &app("bob.dice", "9.0.0")).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert!(r.text().await.unwrap().contains("at most 100 versions"));
}

// --- Webhooks ---

#[sqlx::test(migrations = "./migrations")]
async fn a_non_admins_webhook_port_is_443_or_unprivileged(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let dice = c.made(&bob, &app("bob.dice", "1.0.0")).await.app.id;
    let set = |token: String, url: &'static str| {
        let req = c
            .http
            .put(c.url(&format!("/v1/apps/{dice}/webhook")))
            .bearer_auth(token)
            .json(&json!({ "url": url, "proof": { "password": support::PW } }));
        async move { req.send().await.unwrap().status() }
    };
    for url in ["https://example.com:22/hook", "https://example.com:1023/"] {
        assert_eq!(
            set(bob.clone(), url).await,
            StatusCode::BAD_REQUEST,
            "{url}"
        );
    }
    for url in [
        "https://example.com/hook",
        "https://example.com:443/",
        "https://example.com:1024/",
        "https://example.com:8443/",
    ] {
        assert_eq!(set(bob.clone(), url).await, StatusCode::OK, "{url}");
    }
    c.make_developer(&bob).await;
    assert_eq!(
        set(bob.clone(), "https://example.com:22/hook").await,
        StatusCode::OK,
        "instance admins may use any port"
    );
}

/// A person with `username`, signed in.
async fn person(c: &Ctx, username: &str) -> String {
    let hash = yapp_server::auth::hash_password(support::PW).unwrap();
    yapp_server::testing::insert_user(&c.pool, username, &hash).await;
    c.login(username).await
}

/// Two usernames that a rewrite would give one prefix: the one that would need it is
/// refused, so nobody registers inside someone else's ids; and a dot in a username
/// would nest one person's ids under another's, so it's refused too.
#[sqlx::test(migrations = "./migrations")]
async fn usernames_that_would_share_or_nest_a_prefix_cant_register(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (under, dash) = (person(&c, "dev_x").await, person(&c, "dev-x").await);
    let (dotted, dev) = (person(&c, "dev.x").await, person(&c, "dev").await);
    for token in [&under, &dotted] {
        refused_manifest(
            c.register_as_is(token, &app("dev-x.dice", "1.0.0")).await,
            "can't start an app id",
        )
        .await;
    }
    c.made(&dash, &app("dev-x.dice", "1.0.0")).await;
    refused_manifest(
        c.register_as_is(&dash, &app("dev.dice", "1.0.0")).await,
        "must start with `dev-x.`",
    )
    .await;
    // `dev` owns every id whose first part is `dev`; no username can claim `dev.x`.
    c.made(&dev, &app("dev.x.dice", "1.0.0")).await;
    refused_manifest(
        c.register_as_is(&dev, &app("dev-x.other", "1.0.0")).await,
        "must start with `dev.`",
    )
    .await;
}

/// The whole id is checked for reserved words, the username included: someone named
/// after YAPP doesn't get official-looking ids.
#[sqlx::test(migrations = "./migrations")]
async fn a_reserved_word_in_the_username_is_refused_in_the_id(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let fan = person(&c, "yapp-fan").await;
    refused_manifest(
        c.register_as_is(&fan, &app("yapp-fan.dice", "1.0.0")).await,
        "id: can't hold the word `yapp`",
    )
    .await;
    c.make_developer(&fan).await;
    c.made(&fan, &app("yapp-fan.dice", "1.0.0")).await;
}

/// The lookalike fold knows Latin, Greek and Cyrillic; a letter from any other script
/// would slip past it, so a non-admin's app name with one is refused (fail closed).
/// Emoji and punctuation are fine; instance admins may use any script.
#[sqlx::test(migrations = "./migrations")]
async fn a_name_in_a_script_the_fold_doesnt_know_is_refused_for_non_admins(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let named = |id: &str, name: &str| {
        app(id, "1.0.0").replace("name = \"Poll\"", &format!("name = \"{name}\""))
    };
    // Armenian `օ` for `o`: "Official Poll" to the eye.
    for name in ["\u{585}fficial Poll", "サイコロ"] {
        refused_manifest(
            c.register_as_is(&bob, &named("bob.poll", name)).await,
            "App names can use Latin, Greek and Cyrillic letters",
        )
        .await;
    }
    c.made(&bob, &named("bob.dice", "Dice 🎲! (d6)")).await;
    let alice = c.login("alice").await;
    assert_eq!(
        c.register(&alice, &named("com.example.saikoro", "サイコロ"))
            .await
            .status(),
        StatusCode::OK,
        "an instance admin may"
    );
}

/// Six registrations at once, with room for five: the developer's row lock makes the
/// count hold, so exactly five are made.
#[sqlx::test(migrations = "./migrations")]
async fn registrations_at_once_never_pass_the_app_limit(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let tomls: Vec<String> = (0..=developers::MAX_APPS)
        .map(|n| app(&format!("bob.race{n}"), "1.0.0"))
        .collect();
    let statuses: Vec<StatusCode> =
        futures_util::future::join_all(tomls.iter().map(|toml| c.register_as_is(&bob, toml)))
            .await
            .into_iter()
            .map(|r| r.status())
            .collect();
    let made = statuses.iter().filter(|s| **s == StatusCode::OK).count();
    let refused = statuses
        .iter()
        .filter(|s| **s == StatusCode::BAD_REQUEST)
        .count();
    assert_eq!((made, refused), (5, 1), "{statuses:?}");
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM apps WHERE developer_id = $1")
        .bind(c.s.bob.as_uuid())
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(count, 5);
}

/// Every route returning an app returns the same shape, the maker included: what
/// registering answers is what the lookup finds.
#[sqlx::test(migrations = "./migrations")]
async fn every_route_returns_an_app_the_same_way(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let registered = c.made(&bob, &app("bob.poll", "1.0.0")).await.app;
    assert_eq!(
        registered.developer.as_ref().map(|d| d.id),
        Some(c.s.bob),
        "registering names the maker"
    );
    let got: AppDto = c.app_as(&bob, registered.id).await.json().await.unwrap();
    let found: AppDto = c
        .get(&bob, "/v1/apps/lookup/bob.poll")
        .await
        .json()
        .await
        .unwrap();
    let mine: Value = c.get(&bob, "/v1/apps").await.json().await.unwrap();
    let mine: Vec<AppDto> = serde_json::from_value(mine["apps"].clone()).unwrap();
    assert_eq!(got, registered);
    assert_eq!(found, registered);
    assert_eq!(mine, std::slice::from_ref(&registered));

    let r = c
        .patch_app(&bob, registered.id, json!({ "shared": true }))
        .await;
    let patched: AppDto = r.json().await.unwrap();
    assert_eq!(
        patched,
        AppDto {
            shared: true,
            ..registered.clone()
        }
    );
    let r = c
        .upload(&bob, registered.id, &app("bob.poll", "1.1.0"))
        .await;
    let uploaded: AppDto = r.json().await.unwrap();
    let got: AppDto = c.app_as(&bob, registered.id).await.json().await.unwrap();
    assert_eq!(uploaded, got);
    assert_eq!(uploaded.developer, registered.developer);
}

/// Greek and Cyrillic lookalikes of a reserved word are refused, named by the fold or
/// not; an ordinary Cyrillic name is fine.
#[sqlx::test(migrations = "./migrations")]
async fn greek_and_cyrillic_lookalikes_of_a_reserved_word_are_refused(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let named = |name: &str| {
        app("bob.poll", "1.0.0").replace("name = \"Poll\"", &format!("name = \"{name}\""))
    };
    // U+04AF for y; U+03F2 and U+04CF for c and l; U+04D3, which the fold doesn't name.
    for name in ["үapp Helper", "Offiϲiaӏ Poll", "үӓрр"] {
        refused_manifest(
            c.register_as_is(&bob, &named(name)).await,
            "can't hold the word",
        )
        .await;
    }
    c.made(&bob, &named("Кубик")).await;
}
