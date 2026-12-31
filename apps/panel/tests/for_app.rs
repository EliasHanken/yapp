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

fn go(run: &[&str], code: Option<&str>) -> Go {
    Go {
        is_bot: true,
        run: run.iter().map(|&part| part.to_owned()).collect(),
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
