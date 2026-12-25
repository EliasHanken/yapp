//! The app's copy of this program, started as people do it: with the line, in their shell.
//! A folder's name may have anything in it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use yapp_helper_program::{copy, line};

/// What `line` says in the shell people have, whose own folder is `home`.
fn in_a_shell(line: &str, home: &Path, folder: &Path) -> Output {
    let mut shell = match cfg!(windows) {
        true => {
            let mut shell = Command::new("powershell");
            shell.args(["-NoProfile", "-Command", line]);
            shell
        }
        false => {
            let mut shell = Command::new("/bin/sh");
            shell.args(["-c", line]);
            shell
        }
    };
    let shell = shell.env("HOME", home).env("APPDATA", home);
    shell.current_dir(folder).output().expect("a shell")
}

/// `copy` as the line may name it: with all of its path, and from `home` where that can be.
fn words(copy: &Path, home: &Path) -> Vec<String> {
    let (whole, from_home) = match cfg!(windows) {
        true => (
            line::for_powershell(copy, None),
            line::for_powershell_from_app_data(copy, home),
        ),
        false => (line::for_sh(copy, None), line::for_sh_from_home(copy, home)),
    };
    [Some(whole), from_home].into_iter().flatten().collect()
}

fn says(ran: &Output) -> String {
    let (out, err) = (&ran.stdout, &ran.stderr);
    String::from_utf8_lossy(out).into_owned() + &String::from_utf8_lossy(err)
}

#[test]
fn the_copy_starts_from_the_line() {
    let at = tempfile::tempdir().unwrap();
    // The app is where the real program is, so that's beside it.
    let app = Path::new(env!("CARGO_BIN_EXE_yapp-panel")).with_file_name("YAPP");
    for (data, ways) in [
        ("plain", 2),
        ("Application Support", 2),
        ("Ola's $HOME é", 1),
    ] {
        let copy = copy::ready(&app, &at.path().join(data)).unwrap();
        let words = words(&copy, at.path());
        assert_eq!(words.len(), ways, "{words:?}");
        for word in words {
            let ran = in_a_shell(&format!("{word} --version"), at.path(), at.path());
            assert!(ran.status.success(), "{word}: {}", says(&ran));
            assert!(says(&ran).starts_with("yapp-panel "), "{}", says(&ran));

            // What it finds is about the folder it's started in, and it reaches the system.
            let ran = in_a_shell(&format!("{word} check"), at.path(), at.path());
            assert!(!ran.status.success());
            assert!(says(&ran).contains("panel.toml"), "{word}: {}", says(&ran));
            let name = at.path().file_name().unwrap().to_string_lossy();
            assert!(says(&ran).contains(&*name), "which folder: {}", says(&ran));
        }
    }
}

/// While one runs, another takes its place: Windows doesn't let go of a program that runs.
#[test]
fn a_running_one_goes_on_when_the_next_comes() {
    let at = tempfile::tempdir().unwrap();
    let beside = at.path().join(copy::PROGRAM);
    std::fs::copy(env!("CARGO_BIN_EXE_yapp-panel"), &beside).unwrap();
    let (app, data) = (at.path().join("YAPP"), at.path().join("data"));
    let copy = copy::ready(&app, &data).unwrap();
    let waits = match cfg!(windows) {
        true => r#"["powershell", "-NoProfile", "-Command", "New-Item started; Start-Sleep 4"]"#,
        false => r#"["sh", "-c", "echo > started; sleep 4"]"#,
    };
    std::fs::write(at.path().join("panel.toml"), format!("run = {waits}\n")).unwrap();
    let running = Command::new(&copy)
        .args(["check", "--json"])
        .current_dir(at.path())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let started = at.path().join("started");
    let soon = Instant::now() + Duration::from_secs(20);
    while !started.exists() {
        assert!(Instant::now() < soon, "its program never started");
        std::thread::sleep(Duration::from_millis(20));
    }

    let mut next = std::fs::read(&beside).unwrap();
    next.push(0);
    std::fs::write(&beside, &next).unwrap();
    assert_eq!(copy::ready(&app, &data).unwrap(), copy);
    assert!(
        std::fs::read(&copy).unwrap() == next,
        "the next is in place"
    );

    let ran = running.wait_with_output().unwrap();
    let report = String::from_utf8(ran.stdout).unwrap();
    // It said nothing, which is what the check has to say.
    assert!(report.contains("\"ok\":false"), "{report}");
}
