//! No program that YAPP starts flashes up a black window on Windows.
#![allow(clippy::unwrap_used)]

use std::path::Path;

/// What the app is made of, and what it starts.
const APP: [&str; 7] = [
    "apps/desktop",
    "apps/desktop-gpui",
    "apps/game-window",
    "apps/panel",
    "apps/play",
    "apps/term",
    "crates",
];
/// Tools for whoever works on YAPP, files that only tests use, and what runs a person's own shell
/// on macOS and Linux.
const NOT_IT: [&str; 7] = [
    "crates/lab/",
    "crates/play-pack/",
    "crates/quiet-start/",
    "crates/media-livekit/src/camera/effects/edge_check/",
    "crates/media-livekit/src/camera/effects/windows_ml/cost.rs",
    "apps/term/src/unix/",
    "apps/term/src/guard.rs",
];

/// The lines that start a program some other way. A path from `/` on isn't one of Windows'.
fn others(code: &str) -> Vec<&str> {
    // The tests in it are its end. Those in a file of their own are only named, often at the top.
    let opens = |&(at, tests): &(usize, &str)| {
        let named = code[at + tests.len()..].lines().next();
        named.is_some_and(|rest| rest.contains('{'))
    };
    let tests = ["#[cfg(test)]\nmod ", "\nmod tests "];
    let ends = tests.map(|tests| code.match_indices(tests).find(opens));
    let end = ends.into_iter().flatten().map(|(at, _)| at).min();
    let code = &code[..end.unwrap_or(code.len())];
    let starts = |line: &&str| {
        let line = line.trim_start();
        !line.starts_with("//")
            && (line.contains("creation_flags(")
                || line.contains("Command::new(") && !line.contains("Command::new(\"/"))
    };
    code.lines().filter(starts).map(str::trim).collect()
}

fn look_in(folder: &Path, root: &Path, found: &mut Vec<String>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = path.strip_prefix(root).unwrap().to_string_lossy();
        let name = name.replace('\\', "/");
        if NOT_IT.iter().any(|not| format!("{name}/").starts_with(not)) {
            continue;
        }
        if path.is_dir() {
            let folder = path.file_name().unwrap().to_string_lossy();
            if !["tests", "examples", "benches"].contains(&&*folder) && !folder.ends_with("_tests")
            {
                look_in(&path, root, found);
            }
        } else if name.ends_with(".rs") && !name.ends_with("tests.rs") {
            let code = std::fs::read_to_string(&path).unwrap();
            found.extend(
                others(&code)
                    .into_iter()
                    .map(|line| format!("{name}: {line}")),
            );
        }
    }
}

#[test]
fn whatever_the_app_starts_opens_no_console() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = Vec::new();
    for part in APP {
        look_in(&root.join(part), &root, &mut found);
    }
    assert!(
        found.is_empty(),
        "start it with yapp_quiet_start::command: {found:#?}"
    );
}

#[test]
fn it_sees_one_that_would() {
    let code = "let a = Command::new(\"tar\");\n// Command::new(\"no\")\nCommand::new(\"/bin/sh\");\n\
                #[cfg(test)]\nmod tests { Command::new(\"git\"); }";
    assert_eq!(others(code), ["let a = Command::new(\"tar\");"]);
    // Tests in a file of their own are named near the top, and the code goes on below.
    let code = "#[cfg(test)]\nmod tests;\nlet b = Command::new(\"tar\");\n\
                #[cfg(test)]\nmod more { Command::new(\"git\"); }";
    assert_eq!(others(code), ["let b = Command::new(\"tar\");"]);
}
