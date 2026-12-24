//! Where `yapp-cli` keeps its sign-in unless told otherwise: apart from the app's. The
//! real binary, in a home folder of the test's own.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

use sqlx::PgPool;
use yapp_client_core::paths::instance_dir;
use yapp_server::app::{AppState, spawn};
use yapp_server::auth::hash_password;
use yapp_server::testing::{seed_basic_with_hash, server_pool};

const PW: &str = "pw-e2e-123";

/// What one run in `home` printed, and whether it went well.
async fn run(home: &Path, args: &[&str]) -> (bool, String) {
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_yapp-cli"))
        .args(["--wait-s", "5"])
        .args(args)
        .env("HOME", home)
        .env("YAPP_PASSWORD", PW)
        .env_remove("XDG_DATA_HOME")
        .env_remove("YAPP_DATA_DIR")
        .env_remove("RUST_LOG")
        .kill_on_drop(true)
        .output()
        .await
        .unwrap();
    let said = [output.stdout, output.stderr].concat();
    (output.status.success(), String::from_utf8(said).unwrap())
}

/// Older versions kept it in the app's folder. That file may be the app's own, so it's
/// neither used nor touched, and what to do about it is said until the next login.
#[sqlx::test(migrations = "../server/migrations")]
async fn it_logs_in_apart_from_the_app(pool: PgPool) {
    seed_basic_with_hash(&pool, &hash_password(PW).unwrap()).await;
    let state = AppState::new(server_pool(&pool));
    let server = spawn(state, "127.0.0.1:0".parse().unwrap()).await.unwrap();
    let base = format!("http://{}", server.addr);
    let home = tempfile::tempdir().unwrap();
    let platform = home.path().join(match cfg!(target_os = "macos") {
        true => "Library/Application Support",
        false => ".local/share",
    });
    let at = |folder| instance_dir(&platform.join(folder), &base.parse().unwrap());
    let in_the_apps = at("yapp").to_str().unwrap().to_owned();
    let args = |more: &[&'static str]| [&["--server", base.as_str()], more].concat();

    let (_, said) = run(home.path(), &args(&["channels"])).await;
    assert!(said.contains("not logged in") && !said.contains("Devices"));

    // Signed in as alice there.
    let shared = platform.join("yapp");
    let there = ["--data-dir", shared.to_str().unwrap(), "login", "alice"];
    let (ok, said) = run(home.path(), &[&args(&[]), &there[..]].concat()).await;
    assert!(ok && !said.contains("Devices"), "{said}");
    let theirs = Path::new(&in_the_apps).join("session.token");
    let before = std::fs::read(&theirs).unwrap();

    let (ok, said) = run(home.path(), &args(&["channels"])).await;
    assert!(!ok && said.contains("not logged in"), "{said}");
    assert!(said.contains("Settings › Devices"), "{said}");
    let (ok, said) = run(home.path(), &args(&["login", "bob"])).await;
    assert!(ok && said.contains("Settings › Devices"), "{said}");
    let (ok, said) = run(home.path(), &args(&["channels"])).await;
    assert!(ok && !said.contains("Devices"), "{said}");
    assert!(at("yapp-cli").join("session.token").exists());
    assert_eq!(std::fs::read(&theirs).unwrap(), before);
}
