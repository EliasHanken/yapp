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

        let app = std::fs::read_to_string(to.join("yapp-app.toml")).unwrap();
        let id = format!("id = \"ada.my-{name}\"");
        assert_eq!(
            app.matches("\nid = ").count(),
            1 + app.matches("[[widgets]]").count()
        );
        assert!(app.contains(&id), "{app}");
        if let Ok(read_me) = std::fs::read_to_string(to.join("README.md")) {
            assert!(!read_me.contains("](.."), "a link to nowhere: {read_me}");
        }
        let ignored = std::fs::read_to_string(to.join(".gitignore")).unwrap();
        assert!(ignored.contains(".yapp"), "its token would be shared");
        bots += 1;
    }
    assert!(bots >= 5, "{bots} bots");
}

#[test]
fn a_copy_never_goes_over_what_is_there() {
    let folder = tempfile::tempdir().unwrap();
    assert!(!copy("tour", folder.path()).status.success());
    assert!(!copy("../crates", &folder.path().join("x")).status.success());
}
