//! Apps from the client (M3, what `yapp-cli app install` does): an instance admin
//! registers an app, uploads a version asking for more, installs it approving exactly
//! what was shown, approves the waiting upgrade, and rotates the bot's token.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientError, ClientEvent, ClientHandle, ConnectionState};
use yapp_domain::UserId;
use yapp_protocol::apps::Approval;
use yapp_server::apps::official::OfficialBots;

fn manifest(version: &str, scopes: &[&str]) -> String {
    let scopes: Vec<String> = scopes.iter().map(|s| format!("{s:?}")).collect();
    format!(
        "manifest = 1\nid = \"com.example.cli\"\nname = \"Cli\"\nversion = \"{version}\"\n\
         host_api = \"^1\"\nscopes = [{}]\n",
        scopes.join(", ")
    )
}

fn approval(version: &str, scopes: &[&str]) -> Approval {
    Approval {
        version: version.into(),
        scopes: scopes.iter().map(|s| s.to_string()).collect(),
        actions: Vec::new(),
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_admin_registers_installs_upgrades_and_rotates_from_the_client(pool: PgPool) {
    let env = Env::new(pool).await;
    sqlx::query("UPDATE users SET instance_admin = true WHERE username = 'alice'")
        .execute(&env.pool)
        .await
        .unwrap();
    let alice = env.client("alice").await;

    let registered = alice
        .register_app(&manifest("1.0.0", &["messages:write"]))
        .await
        .unwrap();
    assert!(registered.webhook_secret.starts_with("yapp_whsec_"));
    assert!(!format!("{registered:?}").contains(&registered.webhook_secret));
    let mine = alice.my_apps().await.unwrap();
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0].manifest["id"], "com.example.cli");

    let installed = alice
        .install_app(
            env.s.ws_a,
            registered.app.id,
            approval("1.0.0", &["messages:write"]),
            support::proof(),
        )
        .await
        .unwrap();
    assert!(installed.token.starts_with("yapp_b_"));
    assert!(!format!("{installed:?}").contains(&installed.token));

    // A version asking for more waits for approval.
    let up = manifest("1.1.0", &["messages:write", "commands"]);
    alice
        .upload_app_version(registered.app.id, &up)
        .await
        .unwrap();
    let listed = alice.installations(env.s.ws_a).await.unwrap();
    let pending = listed[0].pending_upgrade.as_ref().expect("waiting");
    assert_eq!(pending.version, "1.1.0");
    // Not as it's there now: the server's own words say what to do.
    let id = installed.installation.id;
    let other = approval("1.1.0", &["messages:write"]);
    let refused = alice.approve_app_upgrade(id, other).await.unwrap_err();
    assert!(
        matches!(&refused, ClientError::Refused(why) if why.contains("look again")),
        "{refused:?}"
    );
    let approved = alice
        .approve_app_upgrade(
            installed.installation.id,
            approval("1.1.0", &["commands", "messages:write"]),
        )
        .await
        .unwrap();
    assert_eq!(approved.version, "1.1.0");

    let rotated = alice
        .rotate_bot_token(installed.installation.id, support::proof())
        .await
        .unwrap();
    assert_ne!(rotated.token, installed.token);
    alice.shutdown().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_admin_finds_disables_enables_and_uninstalls_an_app(pool: PgPool) {
    let env = Env::new(pool).await;
    sqlx::query("UPDATE users SET instance_admin = true WHERE username = 'alice'")
        .execute(&env.pool)
        .await
        .unwrap();
    let alice = env.client("alice").await;
    let registered = alice
        .register_app(&manifest("1.0.0", &["messages:write"]))
        .await
        .unwrap();

    let found = alice.app_by_manifest_id("com.example.cli").await.unwrap();
    // Every route names its maker: looked up to install, and its developer's own copy.
    assert_eq!(
        found.developer.as_ref().map(|u| u.username.as_str()),
        Some("alice")
    );
    assert_eq!(found, registered.app);
    assert!(alice.app_by_manifest_id("com.example.none").await.is_err());
    assert!(
        alice.app_by_manifest_id("../../v1/account").await.is_err(),
        "stays one path segment"
    );

    let installed = alice
        .install_app(
            env.s.ws_a,
            found.id,
            approval("1.0.0", &["messages:write"]),
            support::proof(),
        )
        .await
        .unwrap()
        .installation;
    assert!(installed.bot.bot);
    // Any member sees it at work, with who added it.
    let bob = env.client("bob").await;
    let seen = bob.workspace_apps(env.s.ws_a).await.unwrap().apps;
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].bot, installed.bot);
    assert_eq!(
        seen[0].added_by.as_ref().map(|u| u.username.as_str()),
        Some("alice")
    );
    let off = alice.disable_app(installed.id).await.unwrap();
    assert!(!off.enabled);
    let seen = bob.workspace_apps(env.s.ws_a).await.unwrap().apps;
    assert!(seen.is_empty());
    let on = alice.enable_app(installed.id).await.unwrap();
    assert!(on.enabled);
    alice.uninstall_app(installed.id).await.unwrap();
    assert!(alice.installations(env.s.ws_a).await.unwrap().is_empty());
    alice.shutdown().await;
}

/// Bob does nothing: his app is told to look again, and then finds the bot (or not).
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_app_added_or_removed_by_someone_else_is_seen_at_once(pool: PgPool) {
    const T: Duration = support::PATIENCE;
    let env = Env::new(pool).await;
    sqlx::query("UPDATE users SET instance_admin = true WHERE username = 'alice'")
        .execute(&env.pool)
        .await
        .unwrap();
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    let online = || async { bob.connection() == ConnectionState::Online };
    assert!(eventually(T, online).await);
    // What connecting itself brings.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let general = env.s.a_general;
    let mut events = bob.events();
    // Until bob's app hears that something changed: whether the bot can read #general.
    let mut finds = async |bob: &ClientHandle, bot: UserId| {
        let heard = tokio::time::timeout(T, async {
            while !matches!(events.recv().await, Ok(ClientEvent::ChannelsChanged)) {}
        });
        heard.await.expect("bob's app heard nothing");
        let people = bob.channel_members(general).await.unwrap();
        people.iter().any(|p| p.id == bot)
    };

    let app = alice
        .register_app(&manifest("1.0.0", &["messages:write"]))
        .await
        .unwrap()
        .app
        .id;
    let approved = approval("1.0.0", &["messages:write"]);
    let added = alice
        .install_app(env.s.ws_a, app, approved, support::proof())
        .await
        .unwrap();
    let (id, bot) = (added.installation.id, added.installation.bot.id);
    assert!(finds(&bob, bot).await);
    alice.uninstall_app(id).await.unwrap();
    assert!(!finds(&bob, bot).await);
    assert_eq!(bob.connection(), ConnectionState::Online);
    alice.shutdown().await;
    bob.shutdown().await;
}

/// The same of one of YAPP's own: Bob, online all along, learns that its bot is
/// official, and still knows it once it's removed.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_official_app_added_by_someone_else_is_known_as_one(pool: PgPool) {
    const T: Duration = support::PATIENCE;
    const PROBE: &str = "manifest = 1\nid = \"yapp.probe\"\nname = \"Probe\"\n\
        version = \"1.0.0\"\nhost_api = \"^1\"\nscopes = [\"messages:write\"]\n";
    let key = tempfile::tempdir().unwrap();
    let mut config = support::server_config();
    config.official_bots.carried = OfficialBots::carrying([PROBE]).unwrap();
    config.official_bots.key_file = Some(key.path().join("key"));
    let env = Env::with_config(pool, config).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    let online = || async { bob.connection() == ConnectionState::Online };
    assert!(eventually(T, online).await);
    let ws = env.s.ws_a;
    assert!(
        bob.workspace_apps(ws)
            .await
            .unwrap()
            .official_bots
            .is_empty()
    );
    tokio::time::sleep(Duration::from_secs(1)).await;
    let mut events = bob.events();
    let mut official = async |bob: &ClientHandle| {
        let heard = tokio::time::timeout(T, async {
            while !matches!(events.recv().await, Ok(ClientEvent::ChannelsChanged)) {}
        });
        heard.await.expect("bob's app heard nothing");
        bob.workspace_apps(ws).await.unwrap()
    };

    let offered = alice.official_apps().await.unwrap().apps;
    let approved = approval("1.0.0", &["messages:write"]);
    let added = alice.install_app(ws, offered[0].id, approved, None).await;
    let added = added.unwrap().installation;
    let here = official(&bob).await;
    assert_eq!(here.official_bots, [added.bot.id]);
    assert!(here.apps[0].official);
    alice.uninstall_app(added.id).await.unwrap();
    let here = official(&bob).await;
    assert!(here.apps.is_empty());
    assert_eq!(here.official_bots, [added.bot.id]);
    alice.shutdown().await;
    bob.shutdown().await;
}
