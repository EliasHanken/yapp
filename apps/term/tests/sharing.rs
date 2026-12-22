//! The real `yapp-term` between a terminal window and an app. Words waited for are typed
//! with `''` in them, so that the typed command itself doesn't show them.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::time::{Duration, Instant};

use common::{App, Home, Window, shared, until};
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use yapp_terminal::local::{Listener, Tell, Why};
use yapp_terminal::{State, View};

const SHARES: &str = "exec \"$YAPP_TERM_BIN\"";

/// Runs `yapp-term` from a script that says afterwards whether the terminal is as it was,
/// and which code it left with. (`pendin` is macOS saying that keys may wait to be read,
/// after any program that took them raw.)
fn checked(args: &str) -> String {
    format!(
        "now() {{ stty -a | sed s/-*pendin//; }}; before=$(now); \"$YAPP_TERM_BIN\" {args}; \
         code=$?; [ \"$(now)\" = \"$before\" ] && echo \"AS IT WAS $code\" || echo \"CHANGED $code\"; \
         sleep 20"
    )
}

/// The outer and the inner `yapp-term` in `window`.
fn processes(window: &Window) -> (Pid, Pid) {
    let mut found = None;
    until("both processes", || {
        let out = std::process::Command::new("/bin/ps")
            .args(["-A", "-o", "pid=,ppid=,command="])
            .output()
            .unwrap();
        let all: Vec<(i32, i32, bool)> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| {
                let mut words = l.split_whitespace();
                let mut number = || words.next()?.parse::<i32>().ok();
                Some((number()?, number()?, l.contains("yapp-term --inside")))
            })
            .collect();
        let parent = |of: i32| all.iter().find(|p| p.0 == of).map(|p| p.1);
        let window = window.pid() as i32;
        // The outer one is the window's own program, or a child of that.
        found = all.iter().filter(|p| p.2).find_map(|(inside, guard, _)| {
            (*guard == window || parent(*guard) == Some(window)).then_some((*guard, *inside))
        });
        found.is_some()
    });
    let (guard, inside) = found.unwrap();
    (
        Pid::from_raw(guard).unwrap(),
        Pid::from_raw(inside).unwrap(),
    )
}

#[test]
fn nobody_sees_anything_before_the_person_says_yes_or_from_before_it() {
    let home = Home::new();
    let listener = Listener::bind(&home.data()).unwrap();
    let window = Window::open(&home, SHARES);
    let app = App::welcome(&listener);
    window.wait_for("$");
    window.types(b"i=0; while [ $i -lt 60 ]; do echo earlier $i; i=$((i+1)); done\r");
    window.wait_for("earlier 59");
    // Off the screen, but not out of the terminal's history as `clear` would.
    window.types(b"printf '\\033[H\\033[2J'; echo vis''ible\r");
    until("cleared", || {
        !window.shows("earlier") && window.shows("visible")
    });
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(app.told(), 0);

    app.tell(Tell::Share);
    app.wait_for("visible");
    window.types(b"echo la''ter\r");
    app.wait_for("later");
    until("the same screen", || app.rows() == window.rows());
    let sent = app
        .packets
        .lock()
        .unwrap()
        .iter()
        .flat_map(|p| p.1.clone())
        .collect();
    assert!(!String::from_utf8(sent).unwrap().contains("earlier"));

    // Stopped, the shell goes on alone; shared again, it starts afresh.
    app.tell(Tell::Stop);
    until("ended", || app.view.lock().unwrap().state() == State::Ended);
    let told = app.told();
    window.types(b"seq -f private%g 60; printf '\\033[H\\033[2J'; echo ag''ain\r");
    until("only again", || {
        window.shows("again") && !window.shows("private")
    });
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(app.told(), told);
    app.tell(Tell::Share);
    app.wait_for("again");
    assert_eq!(app.view.lock().unwrap().state(), State::Live);

    window.types(b"exit 7\r");
    until("the window closes", || window.ended());
    until("the app hears", || app.is_over());
    assert_eq!(app.view.lock().unwrap().state(), State::Ended);
}

#[test]
fn a_pause_shows_nothing_of_what_happens_in_it() {
    let home = Home::new();
    let (_listener, window, app) = shared(&home);
    window.types(b"echo be''fore\r");
    app.wait_for("before");
    app.tell(Tell::Pause);
    until("paused", || {
        app.view.lock().unwrap().state() == State::Paused
    });
    let told = app.told();
    window.types(b"echo hun''ter2\r");
    window.wait_for("hunter2");
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(app.told(), told);

    // Someone who comes during the pause gets the screen from before it, and that it's paused.
    app.tell(Tell::Fresh);
    until("fresh", || app.told() == told + 2);
    let mut late = View::default();
    for (fresh, packet) in &app.packets.lock().unwrap()[told..] {
        assert!(fresh);
        late.take(packet);
    }
    assert_eq!(late.state(), State::Paused);
    assert_eq!(late.screen(), app.view.lock().unwrap().screen());

    window.types(b"clear; echo af''ter\r");
    until("cleared", || {
        window.shows("after") && !window.shows("hunter2")
    });
    app.tell(Tell::Resume);
    app.wait_for("after");
    let sent: Vec<u8> = app
        .packets
        .lock()
        .unwrap()
        .iter()
        .flat_map(|p| p.1.clone())
        .collect();
    assert!(!String::from_utf8(sent).unwrap().contains("hunter2"));
}

#[test]
fn keys_and_output_go_through_byte_for_byte() {
    let home = Home::new();
    let (_listener, window, _app) = shared(&home);
    // Every byte there is, first typed, then printed.
    let every: Vec<u8> = (0..=255).cycle().take(4_096).collect();
    window.types(b"stty raw -echo; echo REA''DY; head -c 4096 > typed; echo GO''T\r");
    window.wait_for("READY");
    window.types(&every);
    window.wait_for("GOT");
    assert_eq!(std::fs::read(home.path().join("typed")).unwrap(), every);

    let before = window.bytes().len();
    window.types(b"cat typed; echo; echo DO''NE\r");
    until("printed", || {
        let printed = &window.bytes()[before..];
        printed.windows(6).any(|w| w == b"\nDONE\n")
    });
    let printed = window.bytes();
    assert!(printed[before..].windows(4_096).any(|w| w == every));
}

#[test]
fn a_program_has_nothing_of_the_app_or_the_other_end_of_its_terminal() {
    let home = Home::new();
    let (_listener, window, _app) = shared(&home);
    // The same shell in a window of its own, to compare with.
    let alone = Window::open(&home, "exec /bin/sh");
    alone.wait_for("$");
    alone.types(b"/bin/ls /dev/fd > alone; echo WRIT''TEN\r");
    alone.wait_for("WRITTEN");
    window.types(b"env | sort > env; /bin/ls /dev/fd > fds; echo WRIT''TEN\r");
    window.wait_for("WRITTEN");
    let read = |name: &str| std::fs::read_to_string(home.path().join(name)).unwrap();
    assert_eq!(read("fds"), read("alone"));
    let env = read("env");
    let added: Vec<&str> = env
        .lines()
        .filter(|l| {
            l.contains("YAPP") && !l.starts_with("YAPP_DATA_DIR") && !l.starts_with("YAPP_TERM_BIN")
        })
        .collect();
    assert_eq!(added, ["YAPP_TERM=1"]);
}

#[test]
fn what_a_program_prints_reaches_the_app_only_as_text() {
    let home = Home::new();
    let (_listener, window, app) = shared(&home);
    let hostile = r"printf '\033]52;c;c2VjcmV0\007\033]0;evil title\007\033]8;;http://evil.example\007link\033]8;;\007'";
    window.types(format!("clear; {hostile}; echo; echo SHO''WN\r").as_bytes());
    app.wait_for("SHOWN");
    let sent: Vec<u8> = app
        .packets
        .lock()
        .unwrap()
        .iter()
        .flat_map(|p| p.1.clone())
        .collect();
    let sent = String::from_utf8(sent).unwrap();
    assert!(!sent.contains('\u{1b}') && !sent.contains("\\u001b"));
    // The person's own terminal gets all of it, as without yapp-term.
    let shown = window.bytes();
    let title = b"\x1b]0;evil title\x07";
    assert!(shown.windows(title.len()).any(|w| w == title));

    // One that never ends, and goes on for 50 MB.
    window.types(b"printf '\\033]52;c;'; head -c 50000000 /dev/zero | tr '\\0' A; printf '\\007'; echo STILL'' HERE\r");
    app.wait_for("STILL HERE");
}

#[test]
fn a_flood_ends_with_the_same_screen_for_everyone() {
    let home = Home::new();
    let (_listener, window, app) = shared(&home);
    window.types(b"yes 'all work and no play' | head -n 2000000; echo OV''ER\r");
    window.wait_for("OVER");
    app.wait_for("OVER");
    until("the same screen", || app.rows() == window.rows());
    let sent: usize = app.packets.lock().unwrap().iter().map(|p| p.1.len()).sum();
    assert!(sent < 2_000_000, "{sent} bytes sent");
    assert!(!app.is_over());
}

#[test]
fn a_new_size_reaches_the_shell_and_the_viewers() {
    let home = Home::new();
    let (_listener, window, app) = shared(&home);
    for (cols, rows) in [(100, 30), (90, 28), (60, 12)] {
        window.resize(cols, rows);
    }
    window.types(b"clear; stty size\r");
    app.wait_for("12 60");
    assert_eq!(app.view.lock().unwrap().size(), [60, 12]);
    until("the same screen", || app.rows() == window.rows());
    // Larger than can be shared: programs get as much as can.
    window.resize(700, 300);
    window.types(b"clear; stty size\r");
    app.wait_for("200 500");
}

#[test]
fn the_shell_goes_on_when_the_app_closes_and_says_so_at_the_end() {
    let home = Home::new();
    let listener = Listener::bind(&home.data()).unwrap();
    let window = Window::open(&home, &checked(""));
    let app = App::welcome(&listener);
    app.tell(Tell::Share);
    app.wait_for("$");
    app.terminal.hang_up();
    drop(listener);
    window.types(b"echo still'' here\r");
    window.wait_for("still here");
    window.types(b"exit 7\r");
    window.wait_for("AS IT WAS 7");
    assert!(window.shows("Sharing ended before your shell did, because YAPP closed"));
}

#[test]
fn an_app_that_stops_reading_doesnt_slow_the_shell() {
    let home = Home::new();
    let listener = Listener::bind(&home.data()).unwrap();
    let window = Window::open(&home, SHARES);
    let terminal = listener.accept().unwrap();
    terminal.tell(Tell::Welcome).unwrap();
    window.wait_for("$");
    terminal.tell(Tell::Share).unwrap();
    // Nobody reads from here on.
    let began = Instant::now();
    window.types(b"yes 'the same line again and again' | head -n 500000; echo OV''ER\r");
    window.wait_for("OVER");
    assert!(
        began.elapsed() < Duration::from_secs(15),
        "{:?}",
        began.elapsed()
    );
    window.types(b"echo ty''ped\r");
    window.wait_for("typed");
}

#[test]
fn the_terminal_is_as_it_was_after_a_crash_or_a_kill() {
    // In a full-screen program, with keys unlike a shell's, when it goes.
    let full = "-- /bin/sh -c 'stty raw -echo; printf \"\\033[?1049h\\033[?1000h\\033[?25lFULL SCREEN\"; sleep 60'";
    for (signal, to_guard) in [
        (Signal::KILL, false),
        // Ends it like a crash would, but without a crash report on the developer's Mac.
        (Signal::USR1, false),
        (Signal::TERM, true),
        (Signal::HUP, true),
    ] {
        let home = Home::new();
        let listener = Listener::bind(&home.data()).unwrap();
        let window = Window::open(&home, &checked(full));
        let app = App::welcome(&listener);
        app.tell(Tell::Share);
        app.wait_for("FULL SCREEN");
        let (guard, inside) = processes(&window);
        kill_process(if to_guard { guard } else { inside }, signal).unwrap();
        window.wait_for("AS IT WAS 1");
        assert!(window.shows("yapp-term was stopped"), "{:?}", window.rows());
        assert!(!window.shows("FULL SCREEN"));
        let bytes = window.bytes();
        for off in [&b"\x1b[?1049l"[..], b"\x1b[?1000l", b"\x1b[?25h"] {
            assert!(bytes.windows(off.len()).any(|w| w == off));
        }
        until("the app hears", || app.is_over());
        until("both are gone", || test_kill_process(inside).is_err());
    }
}

#[test]
fn killing_the_outer_process_ends_the_inner_one() {
    let home = Home::new();
    let listener = Listener::bind(&home.data()).unwrap();
    let window = Window::open(&home, &checked("-- /bin/sleep 60"));
    let app = App::welcome(&listener);
    let (guard, inside) = processes(&window);
    kill_process(guard, Signal::KILL).unwrap();
    until("the inner one ends", || test_kill_process(inside).is_err());
    until("the app hears", || app.is_over());
}

#[test]
fn being_told_to_stop_like_a_job_is_ignored() {
    let home = Home::new();
    let listener = Listener::bind(&home.data()).unwrap();
    let window = Window::open(&home, &checked(""));
    let _app = App::welcome(&listener);
    window.wait_for("$");
    let (guard, inside) = processes(&window);
    for process in [guard, inside] {
        kill_process(process, Signal::TSTP).unwrap();
    }
    window.types(b"echo ty''ped\r");
    window.wait_for("typed");
    window.types(b"exit\r");
    window.wait_for("AS IT WAS 0");
}

#[test]
fn it_starts_nothing_without_an_app_that_takes_it() {
    let home = Home::new();
    let window = Window::open(&home, &checked(""));
    window.wait_for("AS IT WAS 1");
    assert!(window.shows("YAPP isn't open."));

    let listener = Listener::bind(&home.data()).unwrap();
    for (why, words) in [
        (Why::NoCall, "Join a call in YAPP first"),
        (Why::AlreadySharing, "sharing another terminal already"),
    ] {
        let window = Window::open(&home, &checked(""));
        let terminal = listener.accept().unwrap();
        terminal.tell(Tell::Refused { why }).unwrap();
        window.wait_for("AS IT WAS 1");
        assert!(window.shows(words), "{:?}", window.rows());
    }
    // Inside a shared terminal.
    let window = Window::open(
        &home,
        "YAPP_TERM=1 \"$YAPP_TERM_BIN\"; echo CODE $?; sleep 20",
    );
    window.wait_for("CODE 1");
    assert!(window.shows("already shared"));
}

#[test]
fn a_program_that_cant_start_is_named() {
    let home = Home::new();
    let listener = Listener::bind(&home.data()).unwrap();
    let window = Window::open(&home, &checked("-- /no/such/program"));
    let _app = App::welcome(&listener);
    window.wait_for("AS IT WAS 1");
    assert!(window.shows("Couldn't start /no/such/program"));
}

#[test]
fn nothing_typed_or_shown_is_written_to_disk() {
    let home = Home::new();
    let (_listener, window, app) = shared(&home);
    // Typed without an echo, then shown.
    window.types(b"stty -echo; read typed; stty echo; echo shown-$((1000+234)); echo RE''AD\r");
    std::thread::sleep(Duration::from_millis(200));
    window.types(b"typed-5678\r");
    app.wait_for("READ");
    let (_, inside) = processes(&window);
    kill_process(inside, Signal::KILL).unwrap();
    until("the window closes", || window.ended());
    for (path, bytes) in home.files() {
        for secret in [&b"typed-5678"[..], b"shown-1234"] {
            assert!(
                !bytes.windows(secret.len()).any(|w| w == secret),
                "{path:?}"
            );
        }
    }
}
