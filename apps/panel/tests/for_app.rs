//! `yapp-panel` as the app starts it: what to do comes on its input.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{Read as _, Write as _};
use std::path::Path;
use std::process::{Command, Stdio};

use yapp_helper_program::talk::{Go, LOOK, Looked, Over, RUN, Tell};

/// Leaves a mark if it's started.
const MARKS: [&str; 3] = ["sh", "-c", "echo > ran"];

fn a_bot() -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    let toml = format!("run = {MARKS:?}\n");
    std::fs::write(folder.path().join("bot.toml"), toml).unwrap();
    folder
}

fn helper(todo: &str, folder: &Path) -> Command {
    let mut helper = Command::new(env!("CARGO_BIN_EXE_yapp-panel"));
    // Not in the folder: that may not be there.
    let home = Path::new(env!("CARGO_TARGET_TMPDIR")).join("home");
    helper.args([todo, "--"]).arg(folder);
    helper.env("HOME", home).env_remove("XDG_DATA_HOME");
    helper.stdin(Stdio::piped()).stdout(Stdio::piped());
    helper
}

fn look(folder: &Path) -> Looked {
    let said = helper(LOOK, folder).output().unwrap();
    serde_json::from_slice(&said.stdout).unwrap()
}

/// What it says when it's told `go`, to its end.
fn told(folder: &Path, go: &Go) -> Vec<Tell> {
    let mut child = helper(RUN, folder).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(input, "{}", serde_json::to_string(go).unwrap()).unwrap();
    let mut said = String::new();
    let mut output = child.stdout.take().unwrap();
    output.read_to_string(&mut said).unwrap();
    assert!(!child.wait().unwrap().success());
    drop(input);
    let lines = said.lines();
    lines.map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn parts(run: &[&str]) -> Vec<String> {
    run.iter().map(|&part| part.to_owned()).collect()
}

fn go(run: &[&str], code: Option<&str>) -> Go {
    Go {
        is_bot: true,
        run: parts(run),
        game: None,
        // Nobody is there.
        server: "http://127.0.0.1:9".into(),
        installation: "0193f7a0-0000-7000-8000-000000000001".into(),
        code: code.map(str::to_owned),
    }
}

fn ran(folder: &tempfile::TempDir) -> bool {
    folder.path().join("ran").exists()
}

#[test]
fn looking_into_a_folder_starts_nothing_and_leaves_nothing() {
    let folder = a_bot();
    let found = look(folder.path()).unwrap();
    assert!(found.is_bot && found.link.is_none());
    assert_eq!(found.run, MARKS);
    assert!(!ran(&folder) && !folder.path().join(".yapp").exists());

    let empty = tempfile::tempdir().unwrap();
    let why = look(empty.path()).unwrap_err();
    assert!(why.contains("Choose the folder"), "{why}");
    assert!(!why.contains("paste"), "there's no terminal: {why}");
    let gone = look(&empty.path().join("gone")).unwrap_err();
    assert!(gone.contains("isn't there any more"), "{gone}");
}

/// An app from before games asks about the panel's program alone, and the folder may have got
/// another game since somebody was asked.
#[test]
fn a_game_beside_a_panel_isnt_started_unasked() {
    let folder = tempfile::tempdir().unwrap();
    let toml = format!("run = {MARKS:?}\n[game]\nrun = {MARKS:?}\n");
    std::fs::write(folder.path().join("panel.toml"), toml).unwrap();
    let found = look(folder.path()).unwrap();
    assert_eq!(found.game, Some(parts(&MARKS)));
    let mut a_panel = go(&MARKS, Some("K7QM-4M2B"));
    a_panel.is_bot = false;
    for game in [None, Some(parts(&["sh", "-c", "true"]))] {
        a_panel.game = game;
        assert_eq!(told(folder.path(), &a_panel), [Tell::Over(Over::Changed)]);
    }
    assert!(!ran(&folder));
    // With a yes to both the panel's is tried, before anybody asks the server.
    a_panel.game = found.game;
    let said = told(folder.path(), &a_panel);
    assert!(!said.contains(&Tell::Over(Over::Changed)), "{said:?}");
    assert!(ran(&folder));
}

/// Somebody said yes to something else than what's in the folder by now.
#[test]
fn it_starts_nothing_but_what_was_said_yes_to() {
    let folder = a_bot();
    let other = go(&["sh", "-c", "true"], Some("K7QM-4M2B"));
    assert_eq!(told(folder.path(), &other), [Tell::Over(Over::Changed)]);
    let mut a_panel = go(&MARKS, Some("K7QM-4M2B"));
    a_panel.is_bot = false;
    assert_eq!(told(folder.path(), &a_panel), [Tell::Over(Over::Changed)]);
    assert!(!ran(&folder));
}

/// A folder from a friend says it's linked. Without a code nothing of it is started.
#[test]
fn a_folder_that_wasnt_linked_here_isnt_started_without_a_code() {
    let folder = a_bot();
    let kept = folder.path().join(".yapp");
    std::fs::create_dir(&kept).unwrap();
    let link = "server = \"http://127.0.0.1:9/\"\nname = \"Plants\"\n\
        installation_id = \"0193f7a0-0000-7000-8000-000000000001\"\n\
        maker = \"0193f7a0-0000-7000-8000-000000000002\"\ncomputer = \"MIRAS-LAPTOP\"\n";
    std::fs::write(kept.join("link.toml"), link).unwrap();
    assert!(!look(folder.path()).unwrap().link.unwrap().here);
    let said = told(folder.path(), &go(&MARKS, None));
    let [Tell::Says(why), Tell::Over(Over::Said)] = &said[..] else {
        panic!("{said:?}")
    };
    assert!(why.contains("isn't linked"), "{why}");
    assert!(!ran(&folder));
}

#[test]
fn a_folder_that_runs_already_is_busy() {
    let folder = a_bot();
    std::fs::create_dir(folder.path().join(".yapp")).unwrap();
    let lock = std::fs::File::create(folder.path().join(".yapp/running")).unwrap();
    lock.lock().unwrap();
    let said = told(folder.path(), &go(&MARKS, None));
    assert_eq!(said, [Tell::Over(Over::Busy)]);
}

/// A server that links any folder, and then has something the matter. Says when it's asked for more.
fn a_server(asked: std::sync::mpsc::Sender<()>) -> String {
    let at = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", at.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in at.incoming() {
            let mut stream = stream.unwrap();
            let mut request = Vec::new();
            let mut part = [0; 4096];
            while !request.windows(4).any(|end| end == b"\r\n\r\n") {
                match stream.read(&mut part) {
                    Ok(n @ 1..) => request.extend_from_slice(&part[..n]),
                    _ => break,
                }
            }
            let links = request.starts_with(b"POST /v1/app-links");
            let (status, body) = match links {
                true => ("200 OK", LINKED),
                false => ("503 Service Unavailable", ""),
            };
            let length = body.len();
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{body}"
            );
            if !links && asked.send(()).is_err() {
                break;
            }
        }
    });
    address
}

const LINKED: &str = r#"{"token": "yapp_b_fine", "name": "Plants",
    "installation_id": "0193f7a0-0000-7000-8000-000000000001",
    "maker": "0193f7a0-0000-7000-8000-000000000002"}"#;

/// Windows gives a program's first thread 1 MB, an eighth of what macOS and Linux do.
#[test]
fn it_keeps_going_with_as_little_room_as_windows_gives() {
    let folder = tempfile::tempdir().unwrap();
    let answers = ["sh", "-c", r#"echo '{"say": "hi"}'"#];
    let toml = format!("run = {answers:?}\n");
    std::fs::write(folder.path().join("bot.toml"), toml).unwrap();
    let (asks, asked) = std::sync::mpsc::channel();
    let go = Go {
        server: a_server(asks),
        ..go(&answers, Some("K7QM-4M2B"))
    };

    let usual = helper(RUN, folder.path());
    let mut small = Command::new("sh");
    small.args(["-c", "ulimit -s 1024 && exec \"$0\" \"$@\""]);
    small.arg(usual.get_program()).args(usual.get_args());
    for (name, value) in usual.get_envs() {
        match value {
            Some(value) => small.env(name, value),
            None => small.env_remove(name),
        };
    }
    small.stdin(Stdio::piped()).stdout(Stdio::null());
    let mut child = small.spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(input, "{}", serde_json::to_string(&go).unwrap()).unwrap();
    // Linked, and on its way to the bot's work.
    let came = asked.recv_timeout(std::time::Duration::from_secs(60));
    drop(input);
    let ended = child.wait().unwrap();
    assert!(came.is_ok() && ended.success(), "{came:?}, {ended}");
}
