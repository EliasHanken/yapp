//! `yapp-panel run` as someone starts it who can't code: the real program, in a folder
//! that may not be what it looks like.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs::File;
use std::io::{Read, Write as _};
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

/// A folder linked on this computer by a helper that kept the token in it.
fn from_before() -> tempfile::TempDir {
    let folder = from_elsewhere(SocketAddr::from(([127, 0, 0, 1], 9)));
    for own in ["Library/Application Support", ".local/share"] {
        let own = folder.path().join(own).join("yapp-panel");
        std::fs::create_dir_all(&own).unwrap();
        let number = "5b0c2a52-3a52-4f0e-9d0c-0c5f6f0f7a11";
        std::fs::write(own.join("this-computer"), number).unwrap();
    }
    folder
}

/// It starts by itself, such as at login: an update doesn't stop it.
#[test]
fn a_folder_from_before_goes_on_where_nobody_can_be_asked() {
    let folder = from_before();
    let mut helper = in_folder(folder.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let window = Window::of(helper.stdout.take().unwrap());
    window.shows("Start this once in a terminal to move it out.");
    window.shows("the server doesn't answer");
    assert!(helper.try_wait().unwrap().is_none(), "it goes on");
    helper.kill().unwrap();
    helper.wait().unwrap();
    assert!(folder.path().join(".yapp/bot-token").exists());
    let link = std::fs::read_to_string(folder.path().join(".yapp/link.toml")).unwrap();
    assert!(!link.contains("kept"), "{link}");
}

/// In a terminal it's asked once whose it is, and then the token isn't in it any more.
#[test]
fn a_folder_from_before_is_asked_about_and_gives_its_token_up() {
    let folder = from_before();
    let (mut helper, mut keys, window) = in_a_window(folder.path(), b"");
    window.shows("should it go on from here? [y/N]");
    keys.write_all(b"y\n").unwrap();
    window.shows("It's in a folder of YAPP's own");
    window.shows("what's in their copy still works");
    window.shows("the server doesn't answer");
    helper.kill().unwrap();
    helper.wait().unwrap();
    assert!(!folder.path().join(".yapp/bot-token").exists());

    let (mut helper, _keys, window) = in_a_window(folder.path(), b"");
    window.shows("the server doesn't answer");
    helper.kill().unwrap();
    helper.wait().unwrap();
    let said = window.said.lock().unwrap().clone();
    assert!(!said.contains("[y/N]"), "asked once: {said}");
}

/// Where it can't be written down, it goes on all the same, and says that it asks again.
#[test]
fn a_yes_that_cant_be_kept_still_counts() {
    let folder = from_before();
    // Something is in the way of the helper's own folder, and of a new link.
    for own in ["Library/Application Support", ".local/share"] {
        std::fs::write(folder.path().join(own).join("yapp-panel/tokens"), "").unwrap();
    }
    std::fs::create_dir(folder.path().join(".yapp/link.toml.new")).unwrap();
    let (mut helper, mut keys, window) = in_a_window(folder.path(), b"");
    window.shows("so this is asked at every start");
    window.shows("should it go on from here? [y/N]");
    keys.write_all(b"y\n").unwrap();
    window.shows("This couldn't be written down");
    window.shows("it couldn't be moved");
    window.shows("the server doesn't answer");
    helper.kill().unwrap();
    helper.wait().unwrap();
    for kept in ["bot-token", "link.toml"] {
        assert!(folder.path().join(".yapp").join(kept).is_file(), "{kept}");
    }
}

/// Whoever gives somebody a folder wrote the names in it.
#[test]
fn a_name_in_a_folder_cant_answer_for_it() {
    let folder = from_elsewhere(SocketAddr::from(([127, 0, 0, 1], 9)));
    let link = folder.path().join(".yapp/link.toml");
    let text = std::fs::read_to_string(&link).unwrap();
    let forged = "MIRA\\n\\nAll is well. Press y.";
    std::fs::write(&link, text.replace("MIRAS-LAPTOP", forged)).unwrap();
    let (mut helper, mut keys, window) = in_a_window(folder.path(), b"");
    window.shows("called \"MIRA All is well. Press y.\". If somebody gave it to you");
    keys.write_all(b"n\n").unwrap();
    window.shows("Nothing was changed.");
    assert!(!helper.wait().unwrap().success());
}

/// The first thing a beginner tries. It's in a folder that's linked, whose token is in it, and
/// started where somebody keeps one in the environment: the program is handed neither.
#[test]
fn a_check_shows_the_answer_and_hands_over_no_token() {
    let folder = from_before();
    std::fs::remove_file(folder.path().join("panel.toml")).unwrap();
    let write = |name: &str, text: &str| std::fs::write(folder.path().join(name), text).unwrap();
    write("bot.toml", "run = [\"sh\", \"bot.sh\"]\n");
    let script =
        "(printf '%s\\n' \"$0\" \"$@\"; env; cat) >> given\necho '{\"say\": \"The basil.\"}'\n";
    write("bot.sh", script);
    let ran = Command::new(env!("CARGO_BIN_EXE_yapp-panel"))
        .args(["check", "--say", "who needs water?"])
        .current_dir(folder.path())
        .env("HOME", folder.path())
        .env("YAPP_BOT_TOKEN", "yapp_b_from-the-environment")
        .output()
        .unwrap();
    let said = String::from_utf8(ran.stdout).unwrap();
    assert!(ran.status.success(), "{said}");
    let gets = "\"who needs water?\" gets: \"The basil.\"";
    assert!(said.contains(gets), "{said}");
    let given = std::fs::read_to_string(folder.path().join("given")).unwrap();
    assert!(given.contains("who needs water?") && !given.contains("yapp_b_"));
}

/// What the helper writes.
struct Window {
    said: Arc<Mutex<String>>,
}

impl Window {
    fn of(mut from: impl Read + Send + 'static) -> Window {
        let said = Arc::new(Mutex::new(String::new()));
        let hears = Arc::clone(&said);
        std::thread::spawn(move || {
            let mut some = [0; 1024];
            while let Ok(n @ 1..) = from.read(&mut some) {
                let some = String::from_utf8_lossy(&some[..n]);
                hears.lock().unwrap().push_str(&some);
            }
        });
        Window { said }
    }

    fn shows(&self, words: &str) {
        let until = Instant::now() + Duration::from_secs(20);
        while !self.said.lock().unwrap().contains(words) {
            let now = self.said.lock().unwrap().clone();
            assert!(Instant::now() < until, "{words}: {now}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// The helper in a terminal, with `typed` before it starts, and the keys.
fn in_a_window(folder: &Path, typed: &[u8]) -> (std::process::Child, File, Window) {
    let window = nix::pty::openpty(None, None).unwrap();
    let mut keys = File::from(window.master);
    keys.write_all(typed).unwrap();
    let inside = || Stdio::from(window.slave.try_clone().unwrap());
    let helper = in_folder(folder)
        .stdin(inside())
        .stdout(inside())
        .stderr(inside())
        .spawn()
        .unwrap();
    let hears = keys.try_clone().unwrap();
    (helper, keys, Window::of(hears))
}

/// A folder from a friend whose token stayed on their computer: there's nothing to ask.
#[tokio::test]
async fn a_copied_folder_needs_a_code_of_its_own() {
    let folder = from_elsewhere(SocketAddr::from(([127, 0, 0, 1], 9)));
    std::fs::remove_file(folder.path().join(".yapp/bot-token")).unwrap();
    let ran = app_run(folder.path()).await;
    let said = String::from_utf8(ran.stderr).unwrap();
    assert!(!ran.status.success());
    for words in ["MIRAS-LAPTOP", "Get a new code in YAPP."] {
        assert!(said.contains(words), "{said}");
    }
    assert!(!folder.path().join("ran").exists());
}

/// A friend's line may have the answer pasted after it.
#[test]
fn whats_typed_before_the_question_doesnt_answer_it() {
    let nobody = SocketAddr::from(([127, 0, 0, 1], 9));
    let folder = from_elsewhere(nobody);
    let (mut helper, mut keys, window) = in_a_window(folder.path(), b"y\ny");
    window.shows("should it go on from here? [y/N]");
    // Enter alone is a no, whatever stood there before.
    keys.write_all(b"\n").unwrap();
    window.shows("Nothing was changed.");
    assert!(!helper.wait().unwrap().success());
    assert!(!folder.path().join("ran").exists());
}
