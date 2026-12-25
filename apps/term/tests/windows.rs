//! The real `yapp-term` between a terminal window and an app, on Windows: its own ConPTY
//! inside another. What doesn't differ between systems is tested in `sharing.rs`. Words
//! waited for are typed in two parts, so that the typed command itself doesn't show them.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::process::Command;
use std::time::Duration;

use common::{App, Home, Window, until};
use yapp_terminal::State;
use yapp_terminal::local::{Listener, Tell, Why};

const CMD: &str = "-- cmd /d";
const POWERSHELL: &str = "-- powershell -NoLogo -NoProfile";

/// Runs `yapp-term` from a script that says afterwards which code it left with, and then
/// waits for a key.
fn told(args: &str) -> String {
    format!("\"%YAPP_TERM_BIN%\" {args}\r\necho CODE %errorlevel%\r\npause >nul")
}

/// The same from PowerShell, which also says whether Ctrl+C is taken as a key, as it isn't
/// unless a program left the console so.
fn checked(args: &str) -> String {
    format!(
        "powershell -NoLogo -NoProfile -Command \"& $env:YAPP_TERM_BIN {args}; \
         'RAW ' + [Console]::TreatControlCAsInput + ' ' + $LASTEXITCODE\"\r\npause >nul"
    )
}

/// `yapp-term` with `args` in a window, shared with an app.
fn shared(home: &Home, script: &str) -> (Listener, Window, App) {
    let listener = Listener::bind(&home.data()).unwrap();
    let window = Window::open(home, script);
    let app = App::welcome(&listener);
    app.tell(Tell::Share);
    window.wait_for("ok>");
    app.wait_for("ok>");
    (listener, window, app)
}

fn powershell(command: &str) -> String {
    let out = Command::new("powershell")
        .args(["-NoLogo", "-NoProfile", "-Command", command])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The outer and the inner `yapp-term` in `window`, whose script started the outer one.
fn processes(window: &Window) -> (u32, u32) {
    let mut found = None;
    until("both processes", || {
        let all = powershell(
            "Get-CimInstance Win32_Process -Filter \"Name='yapp-term.exe'\" | \
             ForEach-Object { \"$($_.ProcessId) $($_.ParentProcessId)\" }",
        );
        let all: Vec<(u32, u32)> = all
            .lines()
            .filter_map(|line| {
                let (id, parent) = line.trim().split_once(' ')?;
                Some((id.parse().ok()?, parent.parse().ok()?))
            })
            .collect();
        let started_by = |by: u32| all.iter().find(|p| p.1 == by).map(|p| p.0);
        found = started_by(window.pid()).and_then(|outer| Some((outer, started_by(outer)?)));
        found.is_some()
    });
    found.unwrap()
}

fn kill(process: u32) {
    let done = Command::new("taskkill")
        .args(["/f", "/pid", &process.to_string()])
        .output()
        .unwrap();
    assert!(done.status.success(), "{done:?}");
}

fn runs(process: u32) -> bool {
    let command = format!("[bool](Get-Process -Id {process} -ErrorAction SilentlyContinue)");
    powershell(&command).contains("True")
}

#[test]
fn a_shell_is_shared_from_the_yes_to_its_end() {
    let still = [(CMD, "echo st^ill\r"), (POWERSHELL, "'st' + 'ill'\r")];
    for (shell, says_still) in still {
        let home = Home::new();
        let listener = Listener::bind(&home.data()).unwrap();
        let window = Window::open(&home, &told(shell));
        let app = App::welcome(&listener);
        window.wait_for("YAPP asks");
        assert_eq!(app.told(), 0, "nobody said yes: {shell}");
        assert!(!window.shows(">"), "nothing runs: {:#?}", window.rows());
        app.tell(Tell::Share);
        window.wait_for(">");
        window.types(says_still.as_bytes());
        window.wait_for("still");
        app.wait_for("still");
        window.types(b"exit 3\r");
        window.wait_for("CODE 3");
        until("the app hears", || app.is_over());
        assert_eq!(app.view.lock().unwrap().state(), State::Ended);
    }
}

#[test]
fn without_a_yes_nothing_starts() {
    let home = Home::new();
    let listener = Listener::bind(&home.data()).unwrap();
    let window = Window::open(&home, &checked(CMD));
    let app = App::welcome(&listener);
    window.wait_for("YAPP asks");
    // A no, as the app says it.
    app.tell(Tell::Stop);
    app.terminal.hang_up();
    window.wait_for("RAW False 1");
    assert!(window.shows("wasn't shared"), "{:#?}", window.rows());
    drop((window, app));

    let window = Window::open(&home, &told(CMD));
    let app = App::welcome(&listener);
    window.wait_for("YAPP asks");
    window.types(b"\x03");
    window.wait_for("wasn't shared");
    until("the app hears", || app.is_over());
}

#[test]
fn what_is_typed_while_yapp_asks_reaches_nobody() {
    let home = Home::new();
    let listener = Listener::bind(&home.data()).unwrap();
    let window = Window::open(&home, &told(CMD));
    let app = App::welcome(&listener);
    window.wait_for("YAPP asks");
    window.types(b"echo ea^rly\r");
    // Nothing shows when the console has them.
    std::thread::sleep(Duration::from_millis(500));
    app.tell(Tell::Share);
    app.wait_for("ok>");
    window.types(b"echo la^ter\r");
    app.wait_for("later");
    let seen = [window.rows().concat(), app.rows().concat(), app.received(0)].concat();
    for typed in ["ea^rly", "early"] {
        assert!(!seen.contains(typed), "{:#?}", window.rows());
    }
    window.types(b"exit\r");
    window.wait_for("CODE 0");
}

#[test]
fn without_a_command_it_starts_the_shell_it_was_started_from() {
    let home = Home::new();
    let (listener, window, app) = shared(&home, &told(""));
    window.types(b"echo %prompt%-c^md\r");
    app.wait_for("$G-cmd");
    window.types(b"exit\r");
    window.wait_for("CODE 0");
    drop((window, app));

    let window = Window::open(&home, &checked(""));
    let app = App::welcome(&listener);
    app.tell(Tell::Share);
    window.wait_for("PS ");
    window.types(b"'is ' + $PSVersionTable.PSEdition\r");
    app.wait_for("is Desktop");
    window.types(b"exit\r");
    window.wait_for("RAW False 0");
}

#[test]
fn characters_of_every_kind_go_both_ways() {
    let home = Home::new();
    let (_listener, window, app) = shared(&home, &told(CMD));
    // A caret is dropped by `cmd`, so that only its answer has them together.
    window.types("echo \u{e9}^\u{fc}^\u{4f60}\r".as_bytes());
    window.wait_for("\u{e9}\u{fc}\u{4f60}");
    app.wait_for("\u{e9}\u{fc}\u{4f60}");
}

#[test]
fn ctrl_c_stops_what_runs_and_not_the_shell() {
    let home = Home::new();
    let (_listener, window, app) = shared(&home, &told(CMD));
    window.types(b"ping -t 127.0.0.1\r");
    app.wait_for("TTL=");
    window.types(b"\x03");
    // Keys typed before that may go with what was stopped.
    until("the shell is back", || {
        let rows = window.rows();
        rows.iter()
            .rfind(|row| !row.is_empty())
            .is_some_and(|row| row == "ok>")
    });
    window.types(b"echo af^ter\r");
    window.wait_for("after");
    app.wait_for("after");
    // With a code of its own: `exit` alone leaves with the one of what was stopped.
    window.types(b"exit 5\r");
    window.wait_for("CODE 5");
}

#[test]
fn a_new_size_reaches_the_shell_and_the_viewers() {
    let home = Home::new();
    let (_listener, window, app) = shared(&home, &told(CMD));
    window.resize(100, 30);
    until("the viewers have the new size", || app.rows().len() == 30);
    // In any language, `mode` says how wide the console is.
    window.types(b"mode con\r");
    window.wait_for(" 100");
    app.wait_for(" 100");
}

#[test]
fn clearing_the_window_takes_the_past_off_the_viewers_screens() {
    let home = Home::new();
    let (_listener, window, app) = shared(&home, &told(CMD));
    let past = || app.view.lock().unwrap().past().len();
    for clear in ["cls", "powershell -NoLogo -NoProfile -Command Clear-Host"] {
        window.types(b"for /l %i in (1,1,60) do @echo old %i\r");
        app.wait_for("old 60");
        until("lines have scrolled off", || past() > 20);
        window.types(format!("{clear}\r").as_bytes());
        until(clear, || past() == 0);
    }
}

#[test]
fn the_last_words_of_a_program_arrive() {
    let home = Home::new();
    let count = "@set /p go=ok^>\r\n@for /l %%i in (1,1,2000) do @echo line %%i\r\n";
    std::fs::write(home.path().join("count.cmd"), count).unwrap();
    let (_listener, window, app) = shared(&home, &told("-- cmd /d /c count.cmd"));
    window.types(b"\r");
    window.wait_for("CODE 0");
    assert!(window.shows("line 2000"), "{:#?}", window.rows());
    app.wait_for("line 2000");
}

#[test]
fn a_kill_of_the_inner_one_is_told() {
    let home = Home::new();
    let (_listener, window, app) = shared(&home, &told(CMD));
    let (_, inner) = processes(&window);
    kill(inner);
    window.wait_for("CODE 1");
    assert!(
        window.shows("yapp-term was stopped"),
        "{:#?}",
        window.rows()
    );
    until("the app hears", || app.is_over());
}

#[test]
fn killing_the_outer_process_ends_the_inner_one() {
    let home = Home::new();
    let (_listener, window, app) = shared(&home, &told(CMD));
    let (outer, inner) = processes(&window);
    kill(outer);
    until("the app hears", || app.is_over());
    until("the inner one ends", || !runs(inner));
}

#[test]
fn it_starts_nothing_without_an_app_that_takes_it() {
    let home = Home::new();
    let window = Window::open(&home, &checked(CMD));
    window.wait_for("RAW False 1");
    assert!(window.shows("YAPP isn't open."), "{:#?}", window.rows());

    let listener = Listener::bind(&home.data()).unwrap();
    let window = Window::open(&home, &told(CMD));
    let terminal = listener.accept().unwrap();
    let why = Why::NoCall;
    terminal.tell(Tell::Refused { why }).unwrap();
    window.wait_for("CODE 1");
    assert!(window.shows("Join a call in YAPP first"));

    // Inside a shared terminal.
    let script = format!("set YAPP_TERM=1\r\n{}", told(CMD));
    let window = Window::open(&home, &script);
    window.wait_for("CODE 1");
    assert!(window.shows("already shared"), "{:#?}", window.rows());
}

#[test]
fn a_program_that_cant_start_is_named() {
    let home = Home::new();
    // Not even if one lies in the current folder.
    std::fs::write(home.path().join("planted.exe"), "").unwrap();
    let window = Window::open(&home, &checked("-- planted"));
    window.wait_for("RAW False 1");
    assert!(
        window.shows("Couldn't start planted"),
        "{:#?}",
        window.rows()
    );
}

/// Where each row that isn't empty is, from the first that starts with `first` on.
fn placed(rows: &[String], first: &str) -> Vec<(usize, String)> {
    let rows = rows.iter().cloned().enumerate();
    rows.filter(|(_, row)| !row.is_empty())
        .skip_while(|(_, row)| !row.starts_with(first))
        .collect()
}

#[test]
fn the_shells_first_lines_are_where_the_window_has_them() {
    const BANNER: &str = "Microsoft Windows";
    let home = Home::new();
    let script = format!("for /l %%i in (1,1,6) do @echo before %%i\r\n{}", told(CMD));
    let (_listener, window, app) = shared(&home, &script);
    let same = |what: &str| {
        until(what, || {
            let here = placed(&window.rows(), BANNER);
            // Nothing else, so also nothing twice.
            !here.is_empty() && here == placed(&app.rows(), "")
        });
    };
    same("the viewers have the first lines where the window has them");
    window.types(b"echo af^ter\r");
    app.wait_for("after");
    same("and what comes after them");
    // No wider: the window would join the line of ours that it wrapped, and move up.
    window.resize(80, 30);
    until("the viewers have the new size", || app.rows().len() == 30);
    window.types(b"echo tal^ler\r");
    app.wait_for("taller");
    same("also in a taller window");
}
