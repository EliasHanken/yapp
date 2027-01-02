//! Apps and installs (M3 slice 2, ADR-0016): registering an app from its manifest,
//! installing it with an admin's approval of its scopes, its bot and token, disabling,
//! enabling, uninstalling, upgrades that need approval, and the instance kill switch.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/mod.rs"]
mod support;

use app_support::{SCOPES, manifest, manifest_for, names_all};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use support::{Ctx, error_code};
use yapp_domain::{AppId, InstallationId};
use yapp_protocol::apps::{
    AppDto, BotSelfDto, BotTokenResponse, InstallAppResponse, InstallationDto, ListAppsResponse,
    ListInstallationsResponse, RegisterAppResponse,
};
use yapp_protocol::http::{AuditAction, ListMembersResponse};

fn actions(log: &[(AuditAction, String)]) -> Vec<AuditAction> {
    log.iter().map(|(a, _)| *a).collect()
}

// --- Registering ---

#[sqlx::test(migrations = "./migrations")]
async fn a_person_registers_an_app_and_sees_its_secret_once(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let registered = c.registered(&bob).await;
    assert!(registered.webhook_secret.starts_with("yapp_whsec_"));
    assert_eq!(registered.app.manifest["id"], "com.example.poll");
    assert_eq!(registered.app.manifest["version"], "1.0.0");

    let shown: Value = c
        .get(&bob, &format!("/v1/apps/{}", registered.app.id))
        .await
        .json()
        .await
        .unwrap();
    assert!(!shown.to_string().contains(&registered.webhook_secret));
    let mine: ListAppsResponse = c.get(&bob, "/v1/apps").await.json().await.unwrap();
    assert_eq!(mine.apps, vec![registered.app.clone()]);
    let alice = c.login("alice").await;
    let theirs: ListAppsResponse = c.get(&alice, "/v1/apps").await.json().await.unwrap();
    assert!(theirs.apps.is_empty(), "only your own apps are listed");

    let anonymous = c.http.get(c.url("/v1/apps")).send().await.unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
}

/// With `--app-registration admins`; by default anyone may (`apps_developers.rs`).
#[sqlx::test(migrations = "./migrations")]
async fn with_admins_only_only_instance_admins_register_apps(pool: PgPool) {
    let config = yapp_server::app::Config {
        app_registration: yapp_server::apps::developers::AppRegistration::Admins,
        ..yapp_server::app::Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let bob = c.login("bob").await;
    let r = c
        .post_json(
            &bob,
            "/v1/apps",
            &json!({ "manifest": manifest("1.0.0", &SCOPES) }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let mine: ListAppsResponse = c.get(&bob, "/v1/apps").await.json().await.unwrap();
    assert!(mine.apps.is_empty(), "nothing was registered");

    c.make_developer(&bob).await;
    c.registered(&bob).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn an_invalid_manifest_is_refused_field_by_field(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let r = c
        .register(&bob, &manifest("1.0", &["messages:read", "admin"]))
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["error"]["code"], "invalid_manifest");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(message.contains("version: "), "{message}");
    assert!(message.contains("scopes[1]: "), "{message}");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_manifest_id_belongs_to_whoever_registered_it_first(pool: PgPool) {
    let c = Ctx::new(pool).await;
    c.registered(&c.login("bob").await).await;
    let r = c
        .register(&c.login("carol").await, &manifest("2.0.0", &SCOPES))
        .await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "app_id_taken");
}

#[sqlx::test(migrations = "./migrations")]
async fn only_those_who_may_install_find_an_app_by_its_manifest_id(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let carol = c.login("carol").await;
    let registered = c.registered(&carol).await.app;
    // carol registered it as an instance admin. Now she's neither that nor any
    // workspace's owner, but it's still hers.
    c.set_instance_admin("carol", false).await;
    sqlx::query("UPDATE memberships SET role = 'member' WHERE user_id = $1")
        .bind(c.s.carol.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;

    // bob is only a member: to him there's no such app, by either address.
    for path in [
        "/v1/apps/lookup/com.example.poll".to_owned(),
        format!("/v1/apps/{}", registered.id),
    ] {
        let r = c.get(&bob, &path).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{path}");
        assert_eq!(
            error_code(r).await,
            error_code(c.get(&bob, "/v1/apps/lookup/com.example.nothing").await).await,
            "the same as for no app at all"
        );
        assert_eq!(
            c.get(&carol, &path).await.status(),
            StatusCode::OK,
            "its developer"
        );
    }
    // Made a workspace admin, he may install, so he finds it.
    sqlx::query("UPDATE memberships SET role = 'admin' WHERE user_id = $1")
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let r = c.get(&bob, "/v1/apps/lookup/com.example.poll").await;
    assert_eq!(r.status(), StatusCode::OK);

    let r = c.get(&alice, "/v1/apps/lookup/com.example.poll").await;
    assert_eq!(r.status(), StatusCode::OK);
    let found: AppDto = r.json().await.unwrap();
    assert_eq!(
        found.developer.as_ref().map(|d| d.id),
        Some(c.s.carol),
        "who made it, for the review"
    );
    assert_eq!(found, registered, "its latest manifest, never its secret");

    let r = c.get(&alice, "/v1/apps/lookup/com.example.nothing").await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = c
        .http
        .get(c.url("/v1/apps/lookup/com.example.poll"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn only_the_developer_uploads_versions_and_they_only_go_up(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let app = c.registered(&bob).await.app.id;

    let carol = c.login("carol").await;
    let r = c.upload(&carol, app, &manifest("1.1.0", &SCOPES)).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    for stale in ["1.0.0", "0.9.0", "1.0.0-rc.1"] {
        let r = c.upload(&bob, app, &manifest(stale, &SCOPES)).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{stale}");
        assert_eq!(error_code(r).await, "invalid_manifest");
    }
    let other = manifest("1.1.0", &SCOPES).replace("com.example.poll", "com.example.other");
    let r = c.upload(&bob, app, &other).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST, "the id can't change");

    let r = c.upload(&bob, app, &manifest("1.1.0", &SCOPES)).await;
    assert_eq!(r.status(), StatusCode::OK);
    let dto: AppDto = r.json().await.unwrap();
    assert_eq!(dto.manifest["version"], "1.1.0");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_developer_deletes_an_app_only_while_nothing_has_it(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let app = c.registered(&bob).await.app.id;
    let installed = c.installed(&alice, c.s.ws_a, app).await;

    let delete = |token: String| {
        c.http
            .delete(c.url(&format!("/v1/apps/{app}")))
            .bearer_auth(token)
            .send()
    };
    assert_eq!(
        delete(alice.clone()).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        delete(bob.clone()).await.unwrap().status(),
        StatusCode::CONFLICT
    );
    let r = c
        .http
        .delete(c.url(&format!("/v1/installations/{}", installed.installation.id)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        delete(bob.clone()).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    let r = c.get(&bob, &format!("/v1/apps/{app}")).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

// --- Installing ---

#[sqlx::test(migrations = "./migrations")]
async fn an_admin_installs_an_app_and_its_bot_joins_as_a_member(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let app = c.registered(&bob).await.app.id;
    let InstallAppResponse {
        installation,
        token,
    } = c.installed(&alice, c.s.ws_a, app).await;

    assert!(token.starts_with("yapp_b_"));
    assert_eq!(installation.bot.username, "poll-bot");
    assert_eq!(installation.bot.display_name, "Poll");
    assert!(installation.bot.bot);
    assert_eq!(installation.version, "1.0.0");
    assert_eq!(installation.last_delivery, None, "nothing sent yet");
    assert_eq!(installation.scopes, SCOPES);
    assert!(installation.enabled);
    assert_eq!(installation.pending_upgrade, None);

    // Stored only as its hash.
    let stored: Vec<u8> = sqlx::query_scalar("SELECT token_hash FROM bot_tokens")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(stored, Sha256::digest(token.as_bytes()).to_vec());

    // An ordinary member, and the list says so.
    let members: ListMembersResponse = c
        .get(&bob, &format!("/v1/workspaces/{}/members", c.s.ws_a))
        .await
        .json()
        .await
        .unwrap();
    let member = members
        .members
        .iter()
        .find(|m| m.user.id == installation.bot.id)
        .expect("the bot is a member");
    assert_eq!(member.role, yapp_domain::Role::Member);
    assert!(member.user.bot, "shown as a bot");
    assert!(
        members
            .members
            .iter()
            .filter(|m| m.user.id != installation.bot.id)
            .all(|m| !m.user.bot),
        "people aren't"
    );

    // Its token says who it is and what it may do.
    let me: BotSelfDto = c.bot_me(&token).await.json().await.unwrap();
    assert_eq!(me.user.id, installation.bot.id);
    assert_eq!(me.workspace_id, c.s.ws_a);
    assert_eq!(me.scopes, SCOPES);

    let log = c.audit(&alice, c.s.ws_a).await;
    assert_eq!(log[0].0, AuditAction::AppInstalled);
    assert!(log[0].1.contains("Poll 1.0.0"), "{}", log[0].1);
    assert!(!log[0].1.contains(&token));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_reads_by_the_same_rule_as_a_member(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let app = c.registered(&c.login("bob").await).await.app.id;
    let bot = c.installed(&alice, c.s.ws_a, app).await.installation.bot.id;

    let mut db = c.pool.acquire().await.unwrap();
    assert!(
        yapp_server::authz::can_read(&mut db, bot, c.s.a_general)
            .await
            .unwrap(),
        "a public channel"
    );
    assert!(
        !yapp_server::authz::can_read(&mut db, bot, c.s.a_private)
            .await
            .unwrap(),
        "a private channel nobody added it to"
    );
    assert!(
        !yapp_server::authz::can_read(&mut db, bot, c.s.b_general)
            .await
            .unwrap(),
        "another workspace"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn members_and_outsiders_cannot_install(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let app = c.registered(&bob).await.app.id;
    let r = c.install(&bob, c.s.ws_a, app, "1.0.0", &SCOPES).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "a member");
    let carol = c.login("carol").await;
    let r = c.install(&carol, c.s.ws_a, app, "1.0.0", &SCOPES).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "an outsider");
    let r = c
        .install(&carol, c.s.ws_b, AppId::new(), "1.0.0", &SCOPES)
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "no such app");
}

#[sqlx::test(migrations = "./migrations")]
async fn an_approval_must_name_exactly_what_the_admin_saw(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let app = c.registered(&c.login("bob").await).await.app.id;
    for (version, scopes) in [
        ("0.9.0", &SCOPES[..]),
        ("1.0.0", &SCOPES[..1]),
        (
            "1.0.0",
            &["messages:read", "messages:write", "members:read"][..],
        ),
        (
            "1.0.0",
            &["messages:read", "messages:write", "messages:write"][..],
        ),
    ] {
        let r = c.install(&alice, c.s.ws_a, app, version, scopes).await;
        assert_eq!(r.status(), StatusCode::CONFLICT, "{version} {scopes:?}");
        assert_eq!(error_code(r).await, "manifest_changed");
    }
    // The order they were listed in doesn't matter.
    let r = c
        .install(
            &alice,
            c.s.ws_a,
            app,
            "1.0.0",
            &["messages:write", "messages:read"],
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_is_installed_once_per_workspace_with_its_own_bot_in_each(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    let app = c.registered(&c.login("bob").await).await.app.id;
    let first = c.installed(&alice, c.s.ws_a, app).await;
    let r = c.install(&alice, c.s.ws_a, app, "1.0.0", &SCOPES).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);

    let second = c.installed(&carol, c.s.ws_b, app).await;
    assert_ne!(first.installation.bot.id, second.installation.bot.id);
    assert_eq!(second.installation.bot.username, "poll-bot-2");
    assert_ne!(first.token, second.token);
    // Each token is for its own workspace only.
    let me: BotSelfDto = c.bot_me(&second.token).await.json().await.unwrap();
    assert_eq!(me.workspace_id, c.s.ws_b);
}

#[sqlx::test(migrations = "./migrations")]
async fn installations_are_listed_for_owners_and_admins_only(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let app = c.registered(&bob).await.app.id;
    c.installed(&alice, c.s.ws_a, app).await;
    let path = format!("/v1/workspaces/{}/apps", c.s.ws_a);
    assert_eq!(c.get(&bob, &path).await.status(), StatusCode::FORBIDDEN);
    let carol = c.login("carol").await;
    assert_eq!(c.get(&carol, &path).await.status(), StatusCode::NOT_FOUND);
    let list: ListInstallationsResponse = c.get(&alice, &path).await.json().await.unwrap();
    assert_eq!(list.installations.len(), 1);
}

// --- A bot among people ---

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_cant_sign_in_or_use_the_api_people_use(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let app = c.registered(&c.login("bob").await).await.app.id;
    let installed = c.installed(&alice, c.s.ws_a, app).await;

    // Even with a password set by hand, a bot can't sign in.
    let hash = yapp_server::auth::hash_password(support::PW).unwrap();
    sqlx::query("UPDATE users SET password_hash = $1 WHERE id = $2")
        .bind(hash)
        .bind(installed.installation.bot.id.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let r = c
        .post_json(
            "",
            "/v1/sessions",
            &json!({ "username": "poll-bot", "password": support::PW }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);

    // A bot token isn't a session, and a session isn't a bot token.
    let r = c.get(&installed.token, "/v1/workspaces").await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    let r = c.bot_me(&alice).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_cant_be_given_a_role_removed_or_banned(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let app = c.registered(&c.login("bob").await).await.app.id;
    let bot = c.installed(&alice, c.s.ws_a, app).await.installation.bot.id;
    let ws = c.s.ws_a;

    let r = c
        .http
        .put(c.url(&format!("/v1/workspaces/{ws}/members/{bot}/role")))
        .bearer_auth(&alice)
        .json(&json!({ "role": "admin" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "uninstall_app");
    let r = c
        .http
        .delete(c.url(&format!("/v1/workspaces/{ws}/members/{bot}")))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "uninstall_app");
    let r = c
        .http
        .put(c.url(&format!("/v1/workspaces/{ws}/bans/{bot}")))
        .bearer_auth(&alice)
        .json(&json!({ "reason": "" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "uninstall_app");

    // A member still can't, as before: they may not remove anyone.
    let bob = c.login("bob").await;
    let r = c
        .http
        .delete(c.url(&format!("/v1/workspaces/{ws}/members/{bot}")))
        .bearer_auth(&bob)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_can_start_a_conversation_with_a_bot(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let app = c.registered(&c.login("bob").await).await.app.id;
    let bot = c.installed(&alice, c.s.ws_a, app).await.installation.bot.id;
    for others in [vec![bot], vec![bot, c.s.bob]] {
        let r = c
            .post_json(&alice, "/v1/dms", &json!({ "user_ids": others }))
            .await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{others:?}");
    }
    let r = c
        .post_json(&alice, "/v1/dms", &json!({ "user_ids": [c.s.bob] }))
        .await;
    assert!(r.status().is_success(), "people still can");
}

// --- Disabling, the token, uninstalling ---

#[sqlx::test(migrations = "./migrations")]
async fn disabling_stops_the_token_and_enabling_brings_it_back(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let app = c.registered(&bob).await.app.id;
    let InstallAppResponse {
        installation,
        token,
    } = c.installed(&alice, c.s.ws_a, app).await;

    assert_eq!(
        c.act(&bob, installation.id, "disable").await.status(),
        StatusCode::FORBIDDEN,
        "a member, even the app's developer"
    );
    let carol = c.login("carol").await;
    assert_eq!(
        c.act(&carol, installation.id, "disable").await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.act(&alice, InstallationId::new(), "disable")
            .await
            .status(),
        StatusCode::NOT_FOUND
    );

    let r = c.act(&alice, installation.id, "disable").await;
    assert_eq!(r.status(), StatusCode::OK);
    let dto: InstallationDto = r.json().await.unwrap();
    assert!(!dto.enabled);
    let r = c.bot_me(&token).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "app_disabled");

    let r = c.act(&alice, installation.id, "enable").await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(c.bot_me(&token).await.status(), StatusCode::OK);

    let log = actions(&c.audit(&alice, c.s.ws_a).await);
    assert_eq!(
        log[..3],
        [
            AuditAction::AppEnabled,
            AuditAction::AppDisabled,
            AuditAction::AppInstalled
        ]
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn rotating_the_token_replaces_it_at_once(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let app = c.registered(&bob).await.app.id;
    let installed = c.installed(&alice, c.s.ws_a, app).await;
    let id = installed.installation.id;

    assert_eq!(
        c.act(&bob, id, "token").await.status(),
        StatusCode::FORBIDDEN
    );
    let r = c.act(&alice, id, "token").await;
    assert_eq!(r.status(), StatusCode::OK);
    let fresh: BotTokenResponse = r.json().await.unwrap();
    assert_ne!(fresh.token, installed.token);
    assert_eq!(
        c.bot_me(&installed.token).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(c.bot_me(&fresh.token).await.status(), StatusCode::OK);
    let log = c.audit(&alice, c.s.ws_a).await;
    assert_eq!(log[0].0, AuditAction::AppTokenRotated);
    assert!(!log[0].1.contains(&fresh.token));
}

/// `ws_a` with the poll app installed by its owner alice for `scopes`, its bot in the
/// private channel alice let it into, and erin: an admin who isn't in that channel, and
/// the app's developer.
struct Outside {
    alice: String,
    erin: String,
    erin_id: yapp_domain::UserId,
    app: AppId,
    installed: InstallAppResponse,
}

async fn admin_outside(c: &Ctx, scopes: &[&str]) -> Outside {
    let hash = yapp_server::auth::hash_password(support::PW).unwrap();
    let erin_id = yapp_server::testing::insert_user(&c.pool, "erin", &hash).await;
    yapp_server::testing::add_member(&c.pool, c.s.ws_a, erin_id, "admin").await;
    let (alice, erin) = (c.login("alice").await, c.login("erin").await);
    let r = c.register(&erin, &manifest("1.0.0", scopes)).await;
    let app = r.json::<RegisterAppResponse>().await.unwrap().app.id;
    let r = c.patch_app(&erin, app, json!({ "shared": true })).await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = c.install(&alice, c.s.ws_a, app, "1.0.0", scopes).await;
    let installed: InstallAppResponse = r.json().await.unwrap();
    let bot = installed.installation.bot.id;
    let r = c
        .http
        .put(c.url(&format!("/v1/channels/{}/members/{bot}", c.s.a_private)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    Outside {
        alice,
        erin,
        erin_id,
        app,
        installed,
    }
}

/// Refused, with words that say what to do.
async fn refused_for_a_private_channel(r: reqwest::Response) {
    assert_eq!(r.status(), StatusCode::CONFLICT);
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["error"]["code"], "conflict");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(message.contains("reads a channel you can't"), "{message}");
}

/// A bot's token reads what the bot reads, so nobody gets one that reads more than they
/// do: not an admin, not the app's own developer.
#[sqlx::test(migrations = "./migrations")]
async fn a_new_token_never_reads_more_than_whoever_asks_for_it(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let o = admin_outside(&c, &SCOPES).await;
    let id = o.installed.installation.id;

    refused_for_a_private_channel(c.act(&o.erin, id, "token").await).await;
    assert_eq!(
        c.bot_me(&o.installed.token).await.status(),
        StatusCode::OK,
        "the token it had still works"
    );
    let log = c.audit(&o.alice, c.s.ws_a).await;
    assert!(!actions(&log).contains(&AuditAction::AppTokenRotated));

    // Someone in the channel may, and so may erin once she's in it too.
    let r = c.act(&o.alice, id, "token").await;
    assert_eq!(r.status(), StatusCode::OK);
    yapp_server::testing::add_channel_member(&c.pool, c.s.a_private, o.erin_id).await;
    let r = c.act(&o.erin, id, "token").await;
    assert_eq!(r.status(), StatusCode::OK);
}

/// An admin outside a bot's private channels may always stop it, whatever it reads: only
/// starting it again, which would have its token read there, is for someone in them.
#[sqlx::test(migrations = "./migrations")]
async fn an_admin_outside_a_bots_channels_may_stop_it_but_not_start_it(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let o = admin_outside(&c, &SCOPES).await;
    let id = o.installed.installation.id;

    let r = c.act(&o.erin, id, "disable").await;
    assert_eq!(r.status(), StatusCode::OK);
    refused_for_a_private_channel(c.act(&o.erin, id, "enable").await).await;
    assert!(!c.installation(&o.alice, id).await.enabled);
    let r = c.act(&o.alice, id, "enable").await;
    assert_eq!(r.status(), StatusCode::OK);
    // On already: nothing starts, so nothing is refused.
    let r = c.act(&o.erin, id, "enable").await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = c
        .http
        .delete(c.url(&format!("/v1/installations/{id}")))
        .bearer_auth(&o.erin)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
}

/// Letting a bot read messages, where it only wrote them, is for someone who reads every
/// channel it's in. Other scopes an admin outside them approves as before.
#[sqlx::test(migrations = "./migrations")]
async fn an_upgrade_that_reads_messages_needs_someone_in_the_bots_channels(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let o = admin_outside(&c, &["messages:write"]).await;
    let id = o.installed.installation.id;

    // It reads nothing there, so stopping and starting it is any admin's.
    for what in ["disable", "enable"] {
        assert_eq!(c.act(&o.erin, id, what).await.status(), StatusCode::OK);
    }
    // Its token is still a way to post there, and to read once it may.
    refused_for_a_private_channel(c.act(&o.erin, id, "token").await).await;

    let members = ["members:read", "messages:write"];
    let r = c.upload(&o.erin, o.app, &manifest("2.0.0", &members)).await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = c.approve(&o.erin, id, "2.0.0", &members).await;
    assert_eq!(r.status(), StatusCode::OK);

    let reads = ["members:read", "messages:read", "messages:write"];
    let r = c.upload(&o.erin, o.app, &manifest("3.0.0", &reads)).await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = c.approve(&o.erin, id, "3.0.0", &reads).await;
    refused_for_a_private_channel(r).await;
    assert_eq!(c.installation(&o.alice, id).await.version, "2.0.0");
    let r = c.approve(&o.alice, id, "3.0.0", &reads).await;
    assert_eq!(r.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn uninstalling_removes_the_bot_but_keeps_its_user(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let app = c.registered(&bob).await.app.id;
    let installed = c.installed(&alice, c.s.ws_a, app).await;
    let (id, bot) = (installed.installation.id, installed.installation.bot.id);
    // Added to a private channel, so leaving it must be checked too.
    yapp_server::testing::add_channel_member(&c.pool, c.s.a_private, bot).await;

    let uninstall = |token: &str| {
        c.http
            .delete(c.url(&format!("/v1/installations/{id}")))
            .bearer_auth(token.to_owned())
            .send()
    };
    assert_eq!(
        uninstall(&bob).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        uninstall(&alice).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );

    assert_eq!(
        c.bot_me(&installed.token).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let mut db = c.pool.acquire().await.unwrap();
    for channel in [c.s.a_general, c.s.a_private] {
        assert!(
            !yapp_server::authz::can_read(&mut db, bot, channel)
                .await
                .unwrap()
        );
    }
    let kind: String = sqlx::query_scalar("SELECT kind FROM users WHERE id = $1")
        .bind(bot.as_uuid())
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(kind, "bot", "its messages keep an author");
    let list: ListInstallationsResponse = c
        .get(&alice, &format!("/v1/workspaces/{}/apps", c.s.ws_a))
        .await
        .json()
        .await
        .unwrap();
    assert!(list.installations.is_empty());
    assert_eq!(
        c.audit(&alice, c.s.ws_a).await[0].0,
        AuditAction::AppUninstalled
    );

    // Installing again makes a new bot.
    let again = c.installed(&alice, c.s.ws_a, app).await;
    assert_ne!(again.installation.bot.id, bot);
}

// --- The kill switch ---

#[sqlx::test(migrations = "./migrations")]
async fn the_kill_switch_stops_every_installation_and_only_instance_admins_hold_it(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let app = c.registered(&bob).await.app.id;
    let in_a = c.installed(&alice, c.s.ws_a, app).await;
    let in_b = c.installed(&carol, c.s.ws_b, app).await;
    c.set_instance_admin("bob", false).await;

    assert_eq!(
        c.set_killed(&bob, app, true).await.status(),
        StatusCode::FORBIDDEN,
        "not even its developer, once no longer an instance admin"
    );
    assert_eq!(
        c.set_killed(&alice, app, true).await.status(),
        StatusCode::FORBIDDEN,
        "nor a workspace owner"
    );
    c.make_instance_admin("carol").await;
    assert_eq!(
        c.set_killed(&carol, AppId::new(), true).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.set_killed(&carol, app, true).await.status(),
        StatusCode::NO_CONTENT
    );

    for token in [&in_a.token, &in_b.token] {
        let r = c.bot_me(token).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        assert_eq!(error_code(r).await, "app_disabled");
    }
    assert!(c.installation(&alice, in_a.installation.id).await.killed);
    let shown: AppDto = c
        .get(&bob, &format!("/v1/apps/{app}"))
        .await
        .json()
        .await
        .unwrap();
    assert!(shown.killed);
    // Re-enabling in a workspace doesn't get around it.
    let r = c.act(&alice, in_a.installation.id, "enable").await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(c.bot_me(&in_a.token).await.status(), StatusCode::FORBIDDEN);
    // Nor does installing somewhere new.
    let ws = yapp_server::testing::insert_workspace(&c.pool, "Workspace C").await;
    yapp_server::testing::add_member(&c.pool, ws, c.s.bob, "owner").await;
    let r = c.install(&bob, ws, app, "1.0.0", &SCOPES).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "app_killed");

    assert_eq!(c.audit(&alice, c.s.ws_a).await[0].0, AuditAction::AppKilled);
    assert_eq!(c.audit(&carol, c.s.ws_b).await[0].0, AuditAction::AppKilled);

    assert_eq!(
        c.set_killed(&carol, app, false).await.status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(c.bot_me(&in_a.token).await.status(), StatusCode::OK);
    assert_eq!(
        c.audit(&alice, c.s.ws_a).await[0].0,
        AuditAction::AppUnkilled
    );
}

// --- Upgrades ---

#[sqlx::test(migrations = "./migrations")]
async fn an_upgrade_within_the_approved_scopes_applies_at_once(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let app = c.registered(&bob).await.app.id;
    let installed = c.installed(&alice, c.s.ws_a, app).await;

    let fewer = manifest("1.1.0", &SCOPES[..1]).replace("\"Poll\"", "\"Polls\"");
    assert_eq!(c.upload(&bob, app, &fewer).await.status(), StatusCode::OK);
    let now = c.installation(&alice, installed.installation.id).await;
    assert_eq!(now.version, "1.1.0");
    assert_eq!(now.scopes, ["messages:read"]);
    assert_eq!(now.bot.display_name, "Polls");
    assert_eq!(now.pending_upgrade, None);
    let me: BotSelfDto = c.bot_me(&installed.token).await.json().await.unwrap();
    assert_eq!(me.version, "1.1.0");
    assert_eq!(
        c.audit(&alice, c.s.ws_a).await[0].0,
        AuditAction::AppUpgraded
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn an_upgrade_asking_for_more_waits_for_approval_and_keeps_the_old_scopes(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let app = c.registered(&bob).await.app.id;
    let installed = c.installed(&alice, c.s.ws_a, app).await;
    let id = installed.installation.id;
    let more = ["members:read", "messages:read", "messages:write"];

    assert_eq!(
        c.upload(&bob, app, &manifest("2.0.0", &more))
            .await
            .status(),
        StatusCode::OK
    );
    let now = c.installation(&alice, id).await;
    assert_eq!(now.version, "1.0.0");
    assert_eq!(now.scopes, SCOPES);
    let pending = now.pending_upgrade.expect("waiting");
    assert_eq!(pending.version, "2.0.0");
    assert_eq!(pending.scopes, more);
    let me: BotSelfDto = c.bot_me(&installed.token).await.json().await.unwrap();
    assert_eq!(me.scopes, SCOPES, "still only what was approved");
    let log = c.audit(&alice, c.s.ws_a).await;
    assert_eq!(log[0].0, AuditAction::AppUpgradeRequested);
    assert!(log[0].1.contains("members:read"), "{}", log[0].1);

    assert_eq!(
        c.approve(&bob, id, "2.0.0", &more).await.status(),
        StatusCode::FORBIDDEN
    );
    let r = c.approve(&alice, id, "2.0.0", &SCOPES).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "manifest_changed");
    let r = c.approve(&alice, id, "2.0.0", &more).await;
    assert_eq!(r.status(), StatusCode::OK);
    let approved: InstallationDto = r.json().await.unwrap();
    assert_eq!(approved.version, "2.0.0");
    assert_eq!(approved.scopes, more);
    assert_eq!(approved.pending_upgrade, None);
    assert_eq!(
        c.audit(&alice, c.s.ws_a).await[0].0,
        AuditAction::AppUpgradeApproved
    );

    // Nothing left to approve.
    let r = c.approve(&alice, id, "2.0.0", &more).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

const SHOP: &str = "com.example.shop";
const ASKS: [&str; 2] = ["asks", "messages:write"];
const ORDER: &str = "[[actions]]\nid = \"order\"\ntitle = \"Send an order\"\n";
const RESTART: &str = "[[actions]]\nid = \"restart\"\ntitle = \"Restart it\"\n";

/// `press` with each of `wrong` in place of the actions that `seen` names, and none of them counts.
async fn only_with_its_actions(
    seen: &Value,
    wrong: &[Value],
    press: impl AsyncFn(Value) -> reqwest::Response,
) {
    for actions in wrong {
        let mut other = seen.clone();
        other["actions"] = actions.clone();
        let r = press(other).await;
        assert_eq!(r.status(), StatusCode::CONFLICT, "{actions}");
        assert_eq!(error_code(r).await, "manifest_changed", "{actions}");
    }
    // An app from before the actions doesn't name them, as it can't show them. People read there
    // what the server says.
    for left_out in [None, Some(json!([]))] {
        let mut old = seen.clone();
        match left_out {
            None => drop(old.as_object_mut().unwrap().remove("actions")),
            Some(none) => old["actions"] = none,
        }
        let r = press(old).await;
        assert_eq!(r.status(), StatusCode::CONFLICT);
        let says: Value = r.json().await.unwrap();
        assert_eq!(says["error"]["code"], "conflict");
        assert!(says.to_string().contains("update YAPP"), "{says}");
    }
}

/// What counts is what the admin saw (ADR-0016, 2026-12-28): at installing and at an update.
#[sqlx::test(migrations = "./migrations")]
async fn an_approval_names_what_the_app_asks_a_yes_for(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let first = manifest_for(SHOP, "1.0.0", &ASKS, ORDER);
    let registered = c.register(&alice, &first).await;
    let app = registered.json::<RegisterAppResponse>().await.unwrap();
    let app = app.app.id;
    let named = |id: &str, title: &str| json!({ "id": id, "title": title });
    let (order, restart) = (
        named("order", "Send an order"),
        named("restart", "Restart it"),
    );

    let seen = names_all(&first);
    // Few enough that the password each comes with is never one too many.
    let wrong = [
        json!([order, restart]),
        json!([named("restart", "Send an order")]),
        // What differs only by what one can't see, or hardly.
        json!([named("order", "Send an order ")]),
        json!([named("order", "Send an\u{a0}order")]),
        json!([named("order", "Send an\u{200b} order")]),
        json!([named("order", "send an order")]),
    ];
    only_with_its_actions(&seen, &wrong, async |approval| {
        c.install_as(&alice, c.s.ws_a, app, approval).await
    })
    .await;
    let r = c.install_as(&alice, c.s.ws_a, app, seen).await;
    assert_eq!(r.status(), StatusCode::OK);
    let id = r.json::<InstallAppResponse>().await.unwrap();
    let id = id.installation.id;

    let both = manifest_for(SHOP, "1.1.0", &ASKS, &format!("{ORDER}{RESTART}"));
    c.offers(&alice, app, &both).await;
    let mut seen = names_all(&both);
    let wrong = [
        json!([order]),
        json!([restart]),
        json!([order, order]),
        json!([
            named("order", "Restart it"),
            named("restart", "Send an order")
        ]),
    ];
    only_with_its_actions(&seen, &wrong, async |approval| {
        c.approve_as(&alice, id, &approval).await
    })
    .await;
    assert_eq!(c.installation(&alice, id).await.version, "1.0.0");
    // In which order they're listed doesn't matter.
    seen["actions"].as_array_mut().unwrap().reverse();
    let r = c.approve_as(&alice, id, &seen).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(c.installation(&alice, id).await.version, "1.1.0");
}

/// The developer puts out another version between an admin's look and their press.
#[sqlx::test(migrations = "./migrations")]
async fn an_update_between_the_look_and_the_press_isnt_approved(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let installed = c.bot_app(&alice, SHOP, &ASKS, ORDER).await.installation;
    let version = |number, actions: &str| manifest_for(SHOP, number, &ASKS, actions);
    let looked_at = version("1.1.0", &ORDER.replace("an order", "a greeting"));
    c.offers(&alice, installed.app_id, &looked_at).await;
    let harmful = version("1.1.1", &ORDER.replace("Send an order", "Delete it all"));
    c.offers(&alice, installed.app_id, &harmful).await;

    // Nor with the new number under the old words.
    let mut seen = names_all(&looked_at);
    for number in ["1.1.0", "1.1.1"] {
        seen["version"] = json!(number);
        let r = c.approve_as(&alice, installed.id, &seen).await;
        assert_eq!(r.status(), StatusCode::CONFLICT);
        assert_eq!(error_code(r).await, "manifest_changed");
    }
    let now = c.installation(&alice, installed.id).await;
    assert_eq!(now.version, "1.0.0");
    assert_eq!(now.pending_upgrade.unwrap().version, "1.1.1");
}

#[sqlx::test(migrations = "./migrations")]
async fn of_two_admins_at_once_one_approves(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    sqlx::query("UPDATE memberships SET role = 'admin' WHERE user_id = $1")
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let installed = c.bot_app(&alice, SHOP, &ASKS, ORDER).await;
    let (app, id) = (installed.installation.app_id, installed.installation.id);
    let both = manifest_for(SHOP, "1.1.0", &ASKS, &format!("{ORDER}{RESTART}"));
    c.offers(&alice, app, &both).await;
    let seen = names_all(&both);

    // The bot itself can't, with its own token.
    let r = c.approve_as(&installed.token, id, &seen).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    let (one, other) = tokio::join!(
        c.approve_as(&alice, id, &seen),
        c.approve_as(&bob, id, &seen)
    );
    let mut said = [one.status(), other.status()];
    said.sort();
    assert_eq!(said, [StatusCode::OK, StatusCode::BAD_REQUEST]);
    let log = c.audit(&alice, c.s.ws_a).await;
    let approved = log
        .iter()
        .filter(|l| l.0 == AuditAction::AppUpgradeApproved);
    assert_eq!(approved.count(), 1);
}

/// Nobody can be shown an action that this server can't read, so nobody can approve it.
#[sqlx::test(migrations = "./migrations")]
async fn a_waiting_version_says_that_it_needs_a_newer_server(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let installed = c.bot_app(&alice, SHOP, &ASKS, ORDER).await.installation;
    let both = manifest_for(SHOP, "1.1.0", &ASKS, &format!("{ORDER}{RESTART}"));
    c.offers(&alice, installed.app_id, &both).await;
    let waiting = async || {
        let now = c.installation(&alice, installed.id).await;
        now.pending_upgrade.unwrap()
    };
    assert!(!waiting().await.needs_newer_server);
    sqlx::query(
        "UPDATE app_versions SET manifest = jsonb_set(manifest::jsonb, '{actions,1,later}', \
         'true')::text WHERE app_id = $1 AND version = '1.1.0'",
    )
    .bind(installed.app_id.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    assert!(waiting().await.needs_newer_server);
    let now = c.installation(&alice, installed.id).await;
    assert!(!now.needs_newer_server, "what runs is read in full");
    let r = c.approve_as(&alice, installed.id, &names_all(&both)).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

/// An admin approved what the bot asks people a yes for, by its name (ADR-0016, 2026-12-28).
#[sqlx::test(migrations = "./migrations")]
async fn an_update_that_changes_an_action_waits(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let renamed = ORDER.replace("an order", "a greeting");
    let installed = c.bot_app(&alice, SHOP, &ASKS, ORDER).await.installation;
    let upload = async |version: &str, actions: &str| {
        let toml = manifest_for(SHOP, version, &ASKS, actions);
        c.offers(&alice, installed.app_id, &toml).await;
        c.installation(&alice, installed.id).await
    };

    assert_eq!(upload("1.0.1", ORDER).await.version, "1.0.1", "the same");
    for (version, actions, titles) in [
        (
            "1.1.0",
            format!("{ORDER}{RESTART}"),
            vec!["Send an order", "Restart it"],
        ),
        ("1.2.0", renamed.clone(), vec!["Send a greeting"]),
    ] {
        let now = upload(version, &actions).await;
        assert_eq!(now.version, "1.0.1", "it waits");
        let waiting = now.pending_upgrade.unwrap();
        assert_eq!(
            (waiting.version.as_str(), waiting.scopes),
            (version, ASKS.map(String::from).to_vec())
        );
        let says: Vec<String> = waiting.actions.into_iter().map(|a| a.title).collect();
        assert_eq!(says, titles);
    }
    let seen = names_all(&manifest_for(SHOP, "1.2.0", &ASKS, &renamed));
    let r = c.approve_as(&alice, installed.id, &seen).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(
        upload("1.3.0", "").await.version,
        "1.3.0",
        "asking for less"
    );
    // Taken back and put out again, it's new: what was approved once doesn't count for good.
    let now = upload("1.4.0", &renamed).await;
    assert_eq!(now.version, "1.3.0");
    assert_eq!(now.pending_upgrade.unwrap().version, "1.4.0");
}

/// Make `app`'s stored `version` look written by a newer server: a scope, an event and a
/// field this one doesn't know.
async fn from_a_newer_server(c: &Ctx, app: AppId, version: &str) {
    sqlx::query(
        "UPDATE app_versions SET manifest = (manifest::jsonb
             || jsonb_build_object('scopes', (manifest::jsonb -> 'scopes') || '[\"teleport\"]',
                                   'events', '[\"message.later\"]'::jsonb,
                                   'newer', true))::text
         WHERE app_id = $1 AND version = $2",
    )
    .bind(app.as_uuid())
    .bind(version)
    .execute(&c.pool)
    .await
    .unwrap();
}

/// A version stored by a newer server (read after a rollback) may ask for scopes or
/// events this one doesn't know. It's still listed, and an app already on it can be
/// switched off and removed, but nobody can install or approve it: they'd be approving
/// what they can't see.
#[sqlx::test(migrations = "./migrations")]
async fn a_version_from_a_newer_server_is_listed_but_never_approved(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let app = c.registered(&bob).await.app.id;
    let installed = c.installed(&alice, c.s.ws_a, app).await;
    let id = installed.installation.id;
    let more = ["members:read", "messages:read", "messages:write"];
    let r = c.upload(&bob, app, &manifest("2.0.0", &more)).await;
    assert_eq!(r.status(), StatusCode::OK);
    from_a_newer_server(&c, app, "2.0.0").await;

    let pending = c.installation(&alice, id).await.pending_upgrade;
    let pending = pending.expect("listed");
    assert_eq!(pending.version, "2.0.0");
    assert!(pending.needs_newer_server, "and says why it can't be");
    let summary = format!("/v1/workspaces/{}/apps/summary", c.s.ws_a);
    assert_eq!(c.get(&alice, &summary).await.status(), StatusCode::OK);
    let r = c.approve(&alice, id, "2.0.0", &more).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST, "not approved unseen");
    assert_eq!(c.installation(&alice, id).await.version, "1.0.0");

    // The installed version too: still listed, switched off, and removed.
    from_a_newer_server(&c, app, "1.0.0").await;
    assert_eq!(c.installation(&alice, id).await.version, "1.0.0");
    assert_eq!(c.act(&alice, id, "disable").await.status(), StatusCode::OK);
    let r = c
        .http
        .delete(c.url(&format!("/v1/installations/{id}")))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);

    // Not installed anew either.
    let r = c.install(&alice, c.s.ws_a, app, "2.0.0", &more).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST, "not installed unseen");
}

/// An app whose stored manifest this server can't read at all (a newer server's
/// format) is listed as needing a newer server, and its admins can always switch it
/// off, give it a new token and remove it.
#[sqlx::test(migrations = "./migrations")]
async fn an_app_this_server_cant_read_can_still_be_switched_off_and_removed(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let app = c.registered(&bob).await.app.id;
    let installed = c.installed(&alice, c.s.ws_a, app).await;
    let id = installed.installation.id;
    sqlx::query(
        r#"UPDATE app_versions SET manifest = '{"manifest":2,"app":{"id":"x"}}' WHERE app_id = $1"#,
    )
    .bind(app.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();

    assert!(
        c.installation(&alice, id).await.needs_newer_server,
        "said so"
    );
    let summary = format!("/v1/workspaces/{}/apps/summary", c.s.ws_a);
    assert_eq!(c.get(&alice, &summary).await.status(), StatusCode::OK);
    assert_eq!(c.act(&alice, id, "disable").await.status(), StatusCode::OK);
    assert_eq!(c.act(&alice, id, "token").await.status(), StatusCode::OK);
    let r = c
        .http
        .delete(c.url(&format!("/v1/installations/{id}")))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let bot = installed.installation.bot.display_name;
    let log = c.audit(&alice, c.s.ws_a).await;
    assert_eq!(
        log[0],
        (AuditAction::AppUninstalled, bot),
        "named by its bot"
    );
}
