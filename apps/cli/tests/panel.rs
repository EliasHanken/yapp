//! `yapp-cli app run` as someone starts it who can't code: the real program, in a folder
//! that may not be what it looks like.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::{Output, Stdio};
use std::time::Duration;

/// `app run` in `folder`, with nobody to answer a question.
async fn app_run(folder: &Path) -> Output {
    let run = tokio::process::Command::new(env!("CARGO_BIN_EXE_yapp-cli"))
        .args(["app", "run"])
        .current_dir(folder)
        .env("HOME", folder)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let ended = tokio::time::timeout(Duration::from_secs(20), run).await;
    ended.expect("it ends by itself").unwrap()
}

/// Colours and worse, from a file or a server, never reach the terminal.
#[tokio::test]
async fn an_error_is_only_words() {
    let folder = tempfile::tempdir().unwrap();
    let toml = "run = [\"true\"]\n\"\\u001b[31m\\u202eevil\" = 1\n";
    std::fs::write(folder.path().join("panel.toml"), toml).unwrap();
    let ran = app_run(folder.path()).await;
    let said = String::from_utf8(ran.stderr).unwrap();
    assert!(!ran.status.success());
    assert!(
        said.contains("evil") && said.contains("isn't known"),
        "{said}"
    );
    assert!(!said.contains(['\u{1b}', '\u{202e}']), "{said:?}");
}

/// A folder from a friend, or from a download, with its `.yapp` still in it.
#[tokio::test]
async fn a_folder_linked_on_another_computer_isnt_run_unasked() {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let address = server.local_addr().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let toml = "run = [\"sh\", \"-c\", \"echo > ran\"]\n";
    std::fs::write(folder.path().join("panel.toml"), toml).unwrap();
    let kept = folder.path().join(".yapp");
    std::fs::create_dir(&kept).unwrap();
    let link = format!(
        "server = \"http://{address}/\"\nname = \"Thursday\"\n\
         installation_id = \"0193f7a0-0000-7000-8000-000000000001\"\n\
         maker = \"0193f7a0-0000-7000-8000-000000000002\"\n\
         computer = \"MIRAS-LAPTOP-NOT-THIS-ONE\"\n"
    );
    std::fs::write(kept.join("link.toml"), link).unwrap();
    std::fs::write(kept.join("bot-token"), "yapp_b_somebody-elses").unwrap();
    for (path, mode) in [(kept.clone(), 0o700), (kept.join("bot-token"), 0o600)] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    let ran = app_run(folder.path()).await;
    let said = String::from_utf8(ran.stderr).unwrap();
    assert!(!ran.status.success());
    for word in [
        "Thursday",
        &address.to_string(),
        "MIRAS-LAPTOP-NOT-THIS-ONE",
    ] {
        assert!(said.contains(word), "{word}: {said}");
    }
    assert!(
        !folder.path().join("ran").exists(),
        "its program was started"
    );
    let none = server.accept().unwrap_err();
    assert_eq!(none.kind(), std::io::ErrorKind::WouldBlock);
}
