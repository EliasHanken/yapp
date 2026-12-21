//! Apps from the client (M3, what `yapp-cli app install` does): an instance admin
//! registers an app, uploads a version asking for more, installs it approving exactly
//! what was shown, approves the waiting upgrade, and rotates the bot's token.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use sqlx::PgPool;
use support::Env;
use yapp_protocol::apps::Approval;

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
    let approved = alice
        .approve_app_upgrade(
            installed.installation.id,
            approval("1.1.0", &["commands", "messages:write"]),
        )
        .await
        .unwrap();
    assert_eq!(approved.version, "1.1.0");

    let rotated = alice
        .rotate_bot_token(installed.installation.id)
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
    // Looked up to install, it names its maker; its developer's own copy doesn't.
    assert_eq!(
        found.developer.as_ref().map(|u| u.username.as_str()),
        Some("alice")
    );
    assert_eq!(
        yapp_protocol::apps::AppDto {
            developer: None,
            ..found.clone()
        },
        registered.app
    );
    assert!(alice.app_by_manifest_id("com.example.none").await.is_err());
    assert!(
        alice.app_by_manifest_id("../../v1/account").await.is_err(),
        "stays one path segment"
    );

    let installed = alice
        .install_app(env.s.ws_a, found.id, approval("1.0.0", &["messages:write"]))
        .await
        .unwrap()
        .installation;
    assert!(installed.bot.bot);
    // Any member sees it at work, with who added it.
    let bob = env.client("bob").await;
    let seen = bob.workspace_apps(env.s.ws_a).await.unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].bot, installed.bot);
    assert_eq!(
        seen[0].added_by.as_ref().map(|u| u.username.as_str()),
        Some("alice")
    );
    let off = alice.disable_app(installed.id).await.unwrap();
    assert!(!off.enabled);
    assert!(bob.workspace_apps(env.s.ws_a).await.unwrap().is_empty());
    let on = alice.enable_app(installed.id).await.unwrap();
    assert!(on.enabled);
    alice.uninstall_app(installed.id).await.unwrap();
    assert!(alice.installations(env.s.ws_a).await.unwrap().is_empty());
    alice.shutdown().await;
}
