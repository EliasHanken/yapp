//! Where `yapp-cli` keeps its sign-in unless told otherwise: apart from the app's. The
//! real binary, in a home folder of the test's own.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use serde_json::Value;
use sqlx::PgPool;
use yapp_client_core::paths::instance_dir;
use yapp_server::app::{AppState, RunningServer, spawn};
use yapp_server::auth::hash_password;
use yapp_server::testing::{seed_basic_with_hash, server_pool};

const PW: &str = "pw-e2e-123";

/// A server, and a home folder with nothing in it.
struct Place {
    server: Option<RunningServer>,
    base: String,
    home: tempfile::TempDir,
}

impl Place {
    async fn new(pool: &PgPool) -> Place {
        seed_basic_with_hash(pool, &hash_password(PW).unwrap()).await;
        let state = AppState::new(server_pool(pool));
        let server = spawn(state, "127.0.0.1:0".parse().unwrap()).await.unwrap();
        Place {
            base: format!("http://{}", server.addr),
            server: Some(server),
            home: tempfile::tempdir().unwrap(),
        }
    }

    /// The platform's data directory in there.
    fn platform(&self) -> PathBuf {
        self.home.path().join(match cfg!(target_os = "macos") {
            true => "Library/Application Support",
            false => ".local/share",
        })
    }

    /// The server's folder in `yapp`, the app's, or in `yapp-cli`.
    fn at(&self, folder: &str) -> PathBuf {
        instance_dir(&self.platform().join(folder), &self.base.parse().unwrap())
    }

    /// What one run printed, and whether it went well.
    async fn run(&self, args: &[&str]) -> (bool, String) {
        self.run_on(&self.base, args).await
    }

    async fn run_on(&self, server: &str, args: &[&str]) -> (bool, String) {
        let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_yapp-cli"))
            .args(["--wait-s", "5", "--server", server])
            .args(args)
            .env("HOME", self.home.path())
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

    /// The server's address with what isn't for a log, and what may be shown of it.
    fn with_secrets(&self) -> (String, String) {
        let whole = self.base.replace("//", "//ida:hush-1@") + "/under/it?key=hush-2";
        (whole, format!("{}/under/it", self.base))
    }
}

/// Older versions kept it in the app's folder. That file may be the app's own, so it's
/// neither used nor touched, and what to do about it is said until the next login.
#[sqlx::test(migrations = "../server/migrations")]
async fn it_logs_in_apart_from_the_app(pool: PgPool) {
    let place = Place::new(&pool).await;
    let (_, said) = place.run(&["channels"]).await;
    assert!(said.contains("not logged in") && !said.contains("Devices"));

    // Signed in as alice there.
    let shared = place.platform().join("yapp");
    let there = ["--data-dir", shared.to_str().unwrap(), "login", "alice"];
    let (ok, said) = place.run(&there).await;
    assert!(ok && !said.contains("Devices"), "{said}");
    let theirs = place.at("yapp").join("session.token");
    let before = std::fs::read(&theirs).unwrap();

    let (ok, said) = place.run(&["channels"]).await;
    assert!(!ok && said.contains("not logged in"), "{said}");
    assert!(said.contains("Settings › Devices"), "{said}");
    let (ok, said) = place.run(&["login", "bob"]).await;
    assert!(ok && said.contains("Settings › Devices"), "{said}");
    let (ok, said) = place.run(&["channels"]).await;
    assert!(ok && !said.contains("Devices"), "{said}");
    assert!(place.at("yapp-cli").join("session.token").exists());
    assert_eq!(std::fs::read(&theirs).unwrap(), before);
}

/// Double quotes: `cmd.exe` takes no others.
#[sqlx::test(migrations = "../server/migrations")]
async fn the_command_it_names_works_and_holds_no_password(pool: PgPool) {
    let place = Place::new(&pool).await;
    std::fs::create_dir_all(place.at("yapp")).unwrap();
    std::fs::write(place.at("yapp").join("session.token"), "someone's").unwrap();
    let (whole, shown) = place.with_secrets();
    let (_, said) = place.run_on(&whole, &["channels"]).await;
    let folder = place.platform().join("yapp");
    let folder = folder.display();
    let command = format!("`yapp-cli --server {shown} --data-dir \"{folder}\" logout`");
    assert!(said.contains(&command), "{said}");
    assert!(!said.contains("hush"), "{said}");
}

#[sqlx::test(migrations = "../server/migrations")]
async fn a_server_it_cant_reach_is_named_without_its_password(pool: PgPool) {
    let mut place = Place::new(&pool).await;
    let (ok, said) = place.run(&["login", "alice"]).await;
    assert!(ok, "{said}");
    place.server.take().unwrap().shutdown().await.unwrap();
    let (whole, shown) = place.with_secrets();
    let install = ["app", "install", "Workspace A"];
    let (ok, said) = place.run_on(&whole, &install).await;
    assert!(!ok, "{said}");
    assert!(said.contains(&format!("couldn't reach {shown};")), "{said}");
    assert!(!said.contains("hush"), "{said}");
}

#[sqlx::test(migrations = "../server/migrations")]
async fn logging_out_of_a_session_that_ran_out_deletes_what_it_kept(pool: PgPool) {
    let place = Place::new(&pool).await;
    let (ok, said) = place.run(&["login", "alice"]).await;
    assert!(ok, "{said}");
    let own = place.at("yapp-cli").join("session.token");
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&own).unwrap()).unwrap();
    saved["expires_at"] = "2020-01-01T00:00:00Z".into();
    std::fs::write(&own, saved.to_string()).unwrap();

    let (ok, said) = place.run(&["logout"]).await;
    assert!(ok && said.contains("local data deleted"), "{said}");
    let left = std::fs::read_dir(place.at("yapp-cli")).unwrap();
    let mut left: Vec<_> = left.map(|f| f.unwrap().file_name()).collect();
    left.sort();
    assert_eq!(left, ["client.lock", "session.lock"]);
    let (ok, said) = place.run(&["logout"]).await;
    assert!(ok && said.contains("not logged in"), "{said}");
}
