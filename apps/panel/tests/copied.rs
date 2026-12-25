//! The app's copy of this program, started as people do it: with the line, in their shell.
//! A folder's name may have anything in it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use yapp_helper_program::{copy, line};

/// What `rest` says after the program at `copy`, in the shell people have.
fn in_a_shell(copy: &Path, rest: &str, folder: &Path) -> Output {
    let mut shell = match cfg!(windows) {
        true => {
            let mut shell = Command::new("powershell");
            let line = line::for_powershell(copy, None);
            shell.args(["-NoProfile", "-Command", &format!("{line} {rest}")]);
            shell
        }
        false => {
            let mut shell = Command::new("/bin/sh");
            shell.args(["-c", &format!("{} {rest}", line::for_sh(copy, None))]);
            shell
        }
    };
    shell.current_dir(folder).output().expect("a shell")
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
    for data in ["plain", "Application Support", "Ola's $HOME é"] {
        let copy = copy::ready(&app, &at.path().join(data)).unwrap();
        let ran = in_a_shell(&copy, "--version", at.path());
        assert!(ran.status.success(), "{data}: {}", says(&ran));
        assert!(says(&ran).starts_with("yapp-panel "), "{}", says(&ran));

        // What it finds is about the folder it's started in, and it reaches the system.
        let ran = in_a_shell(&copy, "check", at.path());
        assert!(!ran.status.success());
        assert!(says(&ran).contains("panel.toml"), "{data}: {}", says(&ran));
        let name = at.path().file_name().unwrap().to_string_lossy();
        assert!(says(&ran).contains(&*name), "which folder: {}", says(&ran));
    }
}

/// `cmd` takes the line too, where nothing in it needs quotes.
#[cfg(windows)]
#[test]
fn a_plain_line_starts_it_in_cmd_as_well() {
    let at = tempfile::tempdir().unwrap();
    let app = Path::new(env!("CARGO_BIN_EXE_yapp-panel")).with_file_name("YAPP");
    let copy = copy::ready(&app, at.path()).unwrap();
    let line = line::for_powershell(&copy, None);
    // Windows' own short name for a long folder has a ~ in it.
    if line.starts_with('&') {
        return;
    }
    let ran = Command::new("cmd")
        .args(["/c", &line, "--version"])
        .output();
    assert!(ran.unwrap().status.success());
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
