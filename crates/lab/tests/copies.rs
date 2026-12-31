//! examples/copy.sh: what people copy stands on its own.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::process::{Command, Output};

fn copy(example: &str, to: &Path) -> Output {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/copy.sh");
    let mut copy = Command::new(script);
    copy.arg(example).arg(to).arg("Ada").output().unwrap()
}

/// Why an example can't be copied out yet, if its Cargo.toml says so. One that can't and doesn't
/// say it is a mistake.
fn runs_only_here(example: &Path) -> Option<String> {
    let project = std::fs::read_to_string(example.join("Cargo.toml")).unwrap();
    let mut lines = project.lines();
    let why = lines.find_map(|line| line.strip_prefix("runs-only-here = "))?;
    Some(why.trim_matches('"').to_owned())
}

#[test]
fn a_copied_bot_needs_nothing_around_it_and_has_its_own_id() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let folder = tempfile::tempdir().unwrap();
    let mut bots = 0;
    for example in std::fs::read_dir(examples).unwrap() {
        let example = example.unwrap();
        if !example.path().join("Cargo.toml").exists() {
            continue;
        }
        let name = example.file_name().into_string().unwrap();
        let to = folder.path().join(format!("my-{name}"));
        let copied = copy(&name, &to);
        let why = String::from_utf8_lossy(&copied.stderr);
        if let Some(only_here) = runs_only_here(&example.path()) {
            let said = format!(
                "copy: {name} runs only from this repository for now, as {only_here}: \
                 make a copy of the whole repository and change examples/{name} in it\n"
            );
            assert!(!copied.status.success(), "{name} was copied");
            assert_eq!(why, said);
            assert!(!to.exists(), "{name} left a folder");
            continue;
        }
        assert!(copied.status.success(), "{name}: {why}");

        // Cargo finds everything it names, and no other workspace.
        let cargo = Command::new(env!("CARGO"))
            .args([
                "metadata",
                "--offline",
                "--no-deps",
                "--format-version",
                "1",
            ])
            .current_dir(&to)
            .output()
            .unwrap();
        let why = String::from_utf8_lossy(&cargo.stderr);
        assert!(cargo.status.success(), "{name}: {why}");
        let project = std::fs::read_to_string(to.join("Cargo.toml")).unwrap();
        assert!(!project.contains("../"), "{name}: {project}");
        assert!(!project.contains("workspace = true"), "{name}: {project}");

        if let Ok(read_me) = std::fs::read_to_string(to.join("README.md")) {
            assert!(!read_me.contains("](.."), "a link to nowhere: {read_me}");
        }
        // What isn't a bot, but for bots.
        if !example.path().join("yapp-app.toml").exists() {
            continue;
        }

        let app = std::fs::read_to_string(to.join("yapp-app.toml")).unwrap();
        let id = format!("id = \"ada.my-{name}\"");
        assert_eq!(
            app.matches("\nid = ").count(),
            1 + app.matches("[[widgets]]").count()
        );
        assert!(app.contains(&id), "{app}");
        let ignored = std::fs::read_to_string(to.join(".gitignore")).unwrap();
        assert!(ignored.contains(".yapp"), "its token would be shared");
        bots += 1;
    }
    assert!(bots >= 5, "{bots} bots");
}

#[test]
fn a_bot_for_a_machine_brings_what_it_looks_with() {
    let folder = tempfile::tempdir().unwrap();
    let to = folder.path().join("my-game");
    assert!(copy("minecraft", &to).status.success());
    let cargo = Command::new(env!("CARGO"))
        .args(["metadata", "--offline", "--format-version", "1"])
        .current_dir(&to)
        .output()
        .unwrap();
    let all: serde_json::Value = serde_json::from_slice(&cargo.stdout).unwrap();
    let packages = all["packages"].as_array().unwrap();
    let machine = packages.iter().find(|p| p["name"] == "yapp-machine");
    let machine = Path::new(machine.unwrap()["manifest_path"].as_str().unwrap());
    // Its own, not the one here, and one it can change.
    let own = to.join("machine/Cargo.toml").canonicalize().unwrap();
    assert_eq!(machine.canonicalize().unwrap(), own);
    let read = |name: &str| std::fs::read_to_string(to.join(name)).unwrap();
    assert!(!read("machine/Cargo.toml").contains("workspace"));
    assert!(read("README.md").contains("](machine/README.md"));
    assert!(!read("machine/README.md").contains("](.."));
    assert!(!to.join("machine/tests").exists());
}

#[test]
fn a_copy_never_goes_over_what_is_there() {
    let folder = tempfile::tempdir().unwrap();
    assert!(!copy("tour", folder.path()).status.success());
    assert!(!copy("../crates", &folder.path().join("x")).status.success());
}
