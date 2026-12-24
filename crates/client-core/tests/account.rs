//! Where the session is kept (file or credential store), and signing out.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::sync::Arc;

use sqlx::PgPool;
use support::{Env, PW};
use yapp_client_core::{ClientConfig, ClientError, ClientHandle, TokenStore};

fn files_under(dir: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            if e.path().is_dir() {
                stack.push(e.path());
            } else {
                out.push(e.file_name().to_string_lossy().into_owned());
            }
        }
    }
    out
}

fn keychain_config(env: &Env, store: &Arc<keyring_core::CredentialStore>) -> ClientConfig {
    ClientConfig {
        token_store: TokenStore::Credentials(store.clone()),
        ..env.config(env.origin(), "kc")
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_credential_store_session_is_saved_restored_and_removed_without_a_file(pool: PgPool) {
    let env = Env::new(pool).await;
    let store: Arc<keyring_core::CredentialStore> = keyring_core::mock::Store::new().unwrap();

    let alice = ClientHandle::login(keychain_config(&env, &store), "alice", PW, None)
        .await
        .unwrap();
    alice.shutdown().await;
    let dir = env.dir.path().join("kc");
    assert!(
        !files_under(&dir).iter().any(|f| f.contains("token")),
        "no token file: {:?}",
        files_under(&dir)
    );

    let restored = ClientHandle::restore(keychain_config(&env, &store))
        .await
        .unwrap()
        .expect("restored from the credential store");
    assert_eq!(restored.user().username, "alice");
    restored.logout().await.unwrap();

    assert!(
        ClientHandle::restore(keychain_config(&env, &store))
            .await
            .unwrap()
            .is_none(),
        "logout removed the stored session"
    );
}

/// A sign-in nobody waited for leaves nothing, and takes nothing of the one after it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_undone_sign_in_takes_only_its_own(pool: PgPool) {
    let env = Env::new(pool).await;
    let config = || env.config(env.origin(), "tb");
    let sign_in = || alice_at(config());
    let restored = || async { ClientHandle::restore(config()).await.unwrap() };

    sign_in().await.undo_sign_in().await.unwrap();
    assert!(restored().await.is_none());
    assert!(!ClientHandle::keeps_messages(&config()).unwrap());

    let first = sign_in().await;
    sign_in().await.shutdown().await;
    first.undo_sign_in().await.unwrap();
    let second = restored().await.expect("the later one's session is kept");
    assert_eq!(second.sessions().await.unwrap().len(), 1, "it still works");
    let refused = ClientHandle::delete_kept(&config());
    assert!(matches!(refused, Err(ClientError::OpenThere)), "it's open");
    second.shutdown().await;
    ClientHandle::delete_kept(&config()).unwrap();
    assert!(restored().await.is_none());
}

/// The session ran out, and what was kept with it waits for the next one.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_undone_sign_in_keeps_what_was_here_before(pool: PgPool) {
    let env = Env::new(pool).await;
    let config = || env.config(env.origin(), "tb");
    let before = alice_at(config()).await;
    before.mark_recovery_codes_asked().await.unwrap();
    before.shutdown().await;
    std::fs::remove_file(session_file(&config())).unwrap();

    let undone = alice_at(config()).await;
    undone.undo_sign_in().await.unwrap();
    assert!(!session_file(&config()).exists());
    assert!(ClientHandle::keeps_messages(&config()).unwrap());
    let next = alice_at(config()).await;
    assert!(next.recovery_codes_asked(), "the same cache");
    next.shutdown().await;
}

/// Another client has opened the server, and hasn't saved its session yet.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_undone_sign_in_leaves_all_to_a_client_thats_open(pool: PgPool) {
    let env = Env::new(pool).await;
    let config = || env.config(env.origin(), "tb");
    let first = alice_at(config()).await;
    let its = std::fs::read(session_file(&config())).unwrap();
    let opening = alice_at(config()).await;
    std::fs::write(session_file(&config()), its).unwrap();

    first.undo_sign_in().await.unwrap();
    assert!(session_file(&config()).exists());
    assert!(ClientHandle::keeps_messages(&config()).unwrap());
    opening.shutdown().await;
}

/// Where a lock can't be had, signing in goes on; deleting doesn't.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_client_opens_where_there_can_be_no_lock(pool: PgPool) {
    let env = Env::new(pool).await;
    let config = || env.config(env.origin(), "tb");
    // Something else has its name.
    let lock = session_file(&config()).with_file_name("client.lock");
    std::fs::create_dir_all(lock).unwrap();
    alice_at(config()).await.shutdown().await;
    ClientHandle::delete_kept(&config()).unwrap_err();
    assert!(session_file(&config()).exists());
}

async fn alice_at(config: ClientConfig) -> ClientHandle {
    ClientHandle::login(config, "alice", PW, None)
        .await
        .unwrap()
}

fn session_file(config: &ClientConfig) -> std::path::PathBuf {
    let folder = yapp_client_core::paths::instance_dir(&config.data_dir, &config.server_origin);
    folder.join("session.token")
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn signing_out_of_an_offline_cache_keeps_its_file(pool: PgPool) {
    let env = Env::new(pool).await;
    let bob = env.client("bob").await;
    let user = bob.user().id;
    bob.shutdown().await;
    let cache = files_under(&env.dir.path().join("bob"))
        .into_iter()
        .find(|f| f.ends_with(".sqlite3"))
        .unwrap();
    let path = walk_find(&env.dir.path().join("bob"), &cache);

    let offline = ClientHandle::open_offline(&path, user).await.unwrap();
    offline.logout().await.unwrap();
    assert!(
        path.exists(),
        "an offline (fixture) cache is not ours to delete"
    );
}

fn walk_find(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            if e.path().is_dir() {
                stack.push(e.path());
            } else if e.file_name() == name {
                return e.path();
            }
        }
    }
    panic!("{name} not found")
}

async fn logged_in(env: &Env, dir: &str, client_name: &str) -> ClientHandle {
    let config = ClientConfig {
        client_name: client_name.into(),
        ..env.config(env.origin(), dir)
    };
    ClientHandle::login(config, "alice", PW, None)
        .await
        .unwrap()
}

async fn signed_out(c: &ClientHandle) -> bool {
    support::eventually(std::time::Duration::from_secs(5), || async {
        c.connection() == yapp_client_core::ConnectionState::AuthExpired
    })
    .await
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn own_sessions_are_listed_with_client_labels_and_can_be_revoked(pool: PgPool) {
    let env = Env::new(pool).await;
    let desktop = logged_in(&env, "desktop", "YAPP desktop").await;
    let phone = logged_in(&env, "phone", "YAPP phone").await;

    let sessions = desktop.sessions().await.unwrap();
    assert_eq!(sessions.len(), 2);
    let me = sessions.iter().find(|s| s.current).unwrap();
    let label = me.label.clone().unwrap();
    assert!(label.starts_with("YAPP desktop ("), "{label}");
    let other = sessions.iter().find(|s| !s.current).unwrap();

    desktop.revoke_session(other.id).await.unwrap();
    assert!(signed_out(&phone).await, "the revoked device is signed out");
    assert_eq!(desktop.sessions().await.unwrap().len(), 1);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn changing_the_password_signs_out_other_devices(pool: PgPool) {
    use yapp_client_core::ClientError;
    let env = Env::new(pool).await;
    let desktop = logged_in(&env, "desktop", "desktop").await;
    let phone = logged_in(&env, "phone", "phone").await;

    let weak = desktop
        .change_password(PW, "short", Vec::new())
        .await
        .unwrap_err();
    assert!(matches!(weak, ClientError::InvalidPassword(_)), "{weak:?}");
    let wrong = desktop
        .change_password("not it", "a long new password", Vec::new())
        .await
        .unwrap_err();
    assert!(matches!(wrong, ClientError::WrongPassword), "{wrong:?}");

    desktop
        .change_password(PW, "a long new password", Vec::new())
        .await
        .unwrap();
    assert!(signed_out(&phone).await, "other devices are signed out");
    assert_eq!(desktop.sessions().await.unwrap().len(), 1, "this one stays");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_servers_version_is_known_once_connected(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let wait = std::time::Duration::from_secs(5);
    assert!(
        support::eventually(wait, || async { alice.server_version().is_some() }).await,
        "the server says it in ready"
    );
    assert_eq!(alice.server_version(), Some(yapp_server::version::text()));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn asking_for_deletion_signs_this_device_out(pool: PgPool) {
    use yapp_client_core::ClientError;
    let env = Env::new(pool).await;
    let bob = env.client("bob").await;
    let phone = ClientHandle::login(env.config(env.origin(), "bob-phone"), "bob", PW, None)
        .await
        .unwrap();

    let wrong = bob
        .delete_account("not it", "bob", false)
        .await
        .unwrap_err();
    assert!(matches!(wrong, ClientError::WrongPassword), "{wrong:?}");
    let mistyped = bob.delete_account(PW, "bobby", false).await.unwrap_err();
    assert!(matches!(mistyped, ClientError::Refused(_)), "{mistyped:?}");

    let when = bob.delete_account(PW, "Bob", false).await.unwrap();
    let in_7_days = time::OffsetDateTime::now_utc() + time::Duration::days(7);
    assert!((when - in_7_days).abs() < time::Duration::minutes(1));
    assert!(signed_out(&bob).await, "this device is signed out");
    assert!(signed_out(&phone).await, "and every other");
    bob.logout().await.unwrap();
    assert!(
        ClientHandle::restore(env.config(env.origin(), "bob"))
            .await
            .unwrap()
            .is_none()
    );

    // Signing in again cancels it, and the app is told once.
    let back = ClientHandle::login(env.config(env.origin(), "bob"), "bob", PW, None)
        .await
        .unwrap();
    assert!(back.take_deletion_cancelled());
    assert!(!back.take_deletion_cancelled());
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_export_downloads_to_a_file(pool: PgPool) {
    use yapp_client_core::{ClientError, ClientEvent};
    use yapp_protocol::account::ExportDto;
    let env = Env::new(pool).await;
    let bob = env.client("bob").await;
    let mut events = bob.events();
    // Signing in doesn't wait for the live connection, which brings the news below.
    support::back_online(&[&bob]).await;
    assert_eq!(bob.export().await.unwrap(), None);

    let wrong = bob.request_export("not it").await.unwrap_err();
    assert!(matches!(wrong, ClientError::WrongPassword), "{wrong:?}");
    let started = bob.request_export(PW).await.unwrap();
    assert!(matches!(started, ExportDto::Building { .. }), "{started:?}");

    // The device hears when it's ready.
    let ready = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if let Ok(ClientEvent::ExportChanged(e @ ExportDto::Ready { .. })) = events.recv().await
            {
                return e;
            }
        }
    })
    .await
    .expect("told it's ready");
    let ExportDto::Ready { size, .. } = ready else {
        unreachable!()
    };
    assert_eq!(bob.export().await.unwrap(), Some(ready.clone()));

    let folder = tempfile::tempdir().unwrap();
    let first = bob.download_export(folder.path()).await.unwrap();
    let name = first.file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        name.starts_with("YAPP export ") && name.ends_with(".zip"),
        "{name}"
    );
    let bytes = std::fs::read(&first).unwrap();
    assert_eq!(bytes.len() as u64, size);
    assert!(bytes.starts_with(b"PK\x03\x04"), "a zip");
    // Downloading again keeps the first.
    let second = bob.download_export(folder.path()).await.unwrap();
    assert_ne!(first, second);
    assert!(first.exists() && second.exists());
    assert_eq!(
        std::fs::read_dir(folder.path()).unwrap().count(),
        2,
        "and nothing half-written is left"
    );

    // One a day.
    let again = bob.request_export(PW).await.unwrap_err();
    assert!(
        matches!(
            again,
            ClientError::RateLimited {
                limit: Some(yapp_protocol::http::RateLimitKind::Export),
                ..
            }
        ),
        "{again:?}"
    );
}
