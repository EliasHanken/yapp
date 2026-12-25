//! `yapp-panel run` as someone starts it who can't code: the real program, in a folder
//! that may not be what it looks like.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs::File;
use std::io::{Read as _, Write as _};
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// `yapp-panel run` in `folder`, which is also where this user's own things are.
fn in_folder(folder: &Path) -> Command {
    let mut run = Command::new(env!("CARGO_BIN_EXE_yapp-panel"));
    run.arg("run")
        .current_dir(folder)
        .env("HOME", folder)
        .env_remove("XDG_DATA_HOME");
    run
}

/// `yapp-panel run` in `folder`, with nobody to answer a question.
async fn app_run(folder: &Path) -> Output {
    let run = tokio::process::Command::from(in_folder(folder))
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

/// A folder with a program that leaves a mark, linked at `address` on another computer.
fn from_elsewhere(address: SocketAddr) -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    let toml = "run = [\"sh\", \"-c\", \"echo > ran\"]\n";
    std::fs::write(folder.path().join("panel.toml"), toml).unwrap();
    let kept = folder.path().join(".yapp");
    std::fs::create_dir(&kept).unwrap();
    let link = format!(
        "server = \"http://{address}/\"\nname = \"Thursday\"\n\
         installation_id = \"0193f7a0-0000-7000-8000-000000000001\"\n\
         maker = \"0193f7a0-0000-7000-8000-000000000002\"\n\
         computer = \"MIRAS-LAPTOP\"\n\
         computer_id = \"5b0c2a52-3a52-4f0e-9d0c-0c5f6f0f7a11\"\n"
    );
    std::fs::write(kept.join("link.toml"), link).unwrap();
    std::fs::write(kept.join("bot-token"), "yapp_b_somebody-elses").unwrap();
    for (path, mode) in [(kept.clone(), 0o700), (kept.join("bot-token"), 0o600)] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    folder
}

/// A folder from a friend, or from a download, with its `.yapp` still in it.
#[tokio::test]
async fn a_folder_linked_on_another_computer_isnt_run_unasked() {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let address = server.local_addr().unwrap();
    let folder = from_elsewhere(address);

    let ran = app_run(folder.path()).await;
    let said = String::from_utf8(ran.stderr).unwrap();
    assert!(!ran.status.success());
    for word in ["Thursday", &address.to_string(), "MIRAS-LAPTOP"] {
        assert!(said.contains(word), "{word}: {said}");
    }
    assert!(
        !folder.path().join("ran").exists(),
        "its program was started"
    );
    let none = server.accept().unwrap_err();
    assert_eq!(none.kind(), std::io::ErrorKind::WouldBlock);
}

/// A friend's line may have the answer pasted after it.
#[test]
fn whats_typed_before_the_question_doesnt_answer_it() {
    let nobody = SocketAddr::from(([127, 0, 0, 1], 9));
    let folder = from_elsewhere(nobody);
    let window = nix::pty::openpty(None, None).unwrap();
    let mut keys = File::from(window.master);
    keys.write_all(b"y\ny").unwrap();
    let inside = || Stdio::from(window.slave.try_clone().unwrap());
    let mut helper = in_folder(folder.path())
        .stdin(inside())
        .stdout(inside())
        .stderr(inside())
        .spawn()
        .unwrap();
    drop(window.slave);

    let said = Arc::new(Mutex::new(String::new()));
    let (hears, mut window) = (Arc::clone(&said), keys.try_clone().unwrap());
    std::thread::spawn(move || {
        let mut some = [0; 1024];
        while let Ok(n @ 1..) = window.read(&mut some) {
            let some = String::from_utf8_lossy(&some[..n]);
            hears.lock().unwrap().push_str(&some);
        }
    });
    let comes = |words: &str| {
        let until = Instant::now() + Duration::from_secs(10);
        while !said.lock().unwrap().contains(words) {
            let now = said.lock().unwrap().clone();
            assert!(Instant::now() < until, "{words}: {now}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    comes("Keep it going from this one? [y/N]");
    // Enter alone is a no, whatever stood there before.
    keys.write_all(b"\n").unwrap();
    comes("Nothing was changed.");
    assert!(!helper.wait().unwrap().success());
    assert!(!folder.path().join("ran").exists());
}
