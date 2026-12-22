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
    assert!(!app.received(0).contains("earlier"));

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

    // Someone who comes during the pause gets an empty screen, and that it's paused.
    app.tell(Tell::Fresh);
    until("fresh", || app.told() == told + 2);
    let mut late = View::default();
    for (fresh, packet) in &app.packets.lock().unwrap()[told..] {
        assert!(fresh);
        late.take(packet);
    }
    assert_eq!(late.state(), State::Paused);
    assert!(late.screen().iter().all(|row| row.runs.is_empty()));

    window.types(b"clear; echo af''ter\r");
    until("cleared", || {
        window.shows("after") && !window.shows("hunter2")
    });
    app.tell(Tell::Resume);
    app.wait_for("after");
    assert!(!app.received(0).contains("hunter2"));
}

/// Its parts meet only here, so that nothing that looks for keys finds one.
fn made_up_key() -> String {
    ["ghp", "Qz7Rw2Xk9Tv4Bn6Hm3Jd8Lf5Pg1Ys0Cu4AeW"].join("_")
}

/// The promise itself. A secret is printed in every state in which nothing may be sent, and
/// just before a pause or a stop, when it's still on its way to the app. And in every way
/// that could keep it for later: scrolled away, cleared (with the cursor on the second row,
/// and nothing written over the first), in a drawing that is never finished, off the
/// screen of a window that then grows. (A drawing is `?2026h`; the prompt after it is in it
/// too.)
#[test]
fn a_secret_printed_while_nothing_may_be_sent_never_leaves() {
    const PRINTS: &str = "printf '\\033[?2026l'; seq -f se''cret%g 60; \
        printf '\\033[?2026h'; seq -f se''cret%g 60; printf '\\033[2;1H\\033[2J\\033[5;1H'";
    let home = Home::new();
    let listener = Listener::bind(&home.data()).unwrap();
    let window = Window::open(&home, SHARES);
    let app = App::welcome(&listener);
    window.wait_for("$");
    let rows = std::cell::Cell::new(24);
    // Goes on, and shows `mark`; then someone comes late and the window grows.
    let goes_on = |tell: Tell, mark: &str| {
        app.tell(tell);
        let (start, end) = mark.split_at(3);
        window.runs(&format!("printf '\\033[?2026l'; echo {start}''{end}"));
        app.wait_for(mark);
        app.late();
        rows.set(rows.get() + 20);
        window.resize(80, rows.get());
        until("the new size", || {
            app.view.lock().unwrap().size() == [80, rows.get()]
        });
        app.late();
    };

    window.runs(PRINTS);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(app.told(), 0, "before the yes");
    goes_on(Tell::Share, "first-share");

    // Keeps the grid and the outbox busy, but not for so long that the app counts as gone.
    const FLOOD: &str = "yes 'all work' | head -n 40000";
    for (tell, state, before, on, mark) in [
        (Tell::Pause, State::Paused, ":", Tell::Resume, "after-pause"),
        (
            Tell::Pause,
            State::Paused,
            FLOOD,
            Tell::Resume,
            "after-flood",
        ),
        (Tell::Stop, State::Ended, ":", Tell::Share, "after-stop"),
        (Tell::Stop, State::Ended, FLOOD, Tell::Share, "after-both"),
    ] {
        let before_it = app.told();
        app.slow(
            || window.runs("echo first"),
            || {
                window.runs("seq -f se''cret%g 9");
                std::thread::sleep(Duration::from_millis(200));
                window.runs(&format!("{before}; echo se''cret"));
                app.tell(tell);
            },
        );
        // The app's end of the channel says it at once, and `yapp-term` when it gets there.
        let word = if state == State::Paused {
            r#""paused""#
        } else {
            r#""ended""#
        };
        until("both said so", || {
            app.received(before_it).matches(word).count() == 2
        });
        assert_eq!(app.view.lock().unwrap().state(), state);
        assert_eq!(app.rows().concat(), "", "{state:?}");
        let told = app.told();
        window.runs(PRINTS);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(app.told(), told, "{state:?}");
        if state == State::Paused {
            app.late();
        }
        goes_on(on, mark);
    }

    // What everyone saw and was then cleared, late viewers don't get.
    window.runs("seq -f cle''ared%g 60");
    app.wait_for("cleared60");
    window.runs("printf '\\033[3J\\033[H\\033[2J'; echo em''pty");
    app.wait_for("empty");
    until("cleared", || !app.rows().concat().contains("cleared"));
    let told = app.told();
    app.late();
    assert!(app.received(told).contains("empty"));
    assert!(!app.received(told).contains("cleared"));

    // Nothing may be sent of a key at any time. From a file, typed, wrapped, scrolled away,
    // half overwritten, in a window that changes.
    let key = made_up_key();
    std::fs::write(home.path().join("key"), format!("{key}\n")).unwrap();
    let from = app.told();
    window.runs("cat key; echo from a fi''le");
    app.wait_for("from a file");
    window
        .runs("printf '%s\\r\\033[6C   \\n' \"$(cat key)\"; printf '%s\\rover\\n' \"$(cat key)\"");
    app.late();
    window.runs("clear; echo type he''re");
    app.wait_for("type here");
    window.types(b": ");
    for letter in key.as_bytes().chunks(1) {
        window.types(letter);
        std::thread::sleep(Duration::from_millis(15));
    }
    window.wait_for(&key);
    window.resize(50, rows.get());
    until("the new size", || {
        app.view.lock().unwrap().size() == [50, rows.get()]
    });
    app.late();
    window.types(b"\r");
    window.runs("i=0; while [ $i -lt 300 ]; do cat key; i=$((i+1)); done; echo many ti''mes");
    app.wait_for("many times");
    app.late();
    let sent = app.received(from);
    assert!(sent.contains("\u{2022}\u{2022}\u{2022}\u{2022} hidden"));
    for piece in key.as_bytes()[4..].windows(3) {
        let piece = std::str::from_utf8(piece).unwrap();
        assert!(!sent.contains(piece), "{piece} of a key left");
    }

    // What everyone saw and the person then hid.
    window.runs("clear; echo oo''ps");
    app.wait_for("oops");
    app.tell(Tell::Hide { lines: 20 });
    until("hidden", || !app.rows().concat().contains("oops"));
    let told = app.told();
    window.runs("echo go''ing on");
    app.wait_for("going on");
    app.late();
    assert!(!app.received(told).contains("oops"));

    window.types(b"exit\r");
    until("the app hears", || app.is_over());
    let all = app.received(0);
    for mark in [
        "first-share",
        "after-pause",
        "after-flood",
        "after-stop",
        "after-both",
        "cleared60",
    ] {
        assert!(all.contains(mark), "{mark} was never seen");
    }
    assert!(!all.contains("secret"));
}

#[test]
fn every_pause_and_stop_counts_however_quickly_they_come() {
    let home = Home::new();
    let listener = Listener::bind(&home.data()).unwrap();
    let window = Window::open(&home, SHARES);
    let app = App::welcome(&listener);
    window.wait_for("$");
    // Nothing to stop yet, and it doesn't stop what comes after.
    app.tell(Tell::Stop);
    app.tell(Tell::Share);
    app.wait_for("$");

    app.slow(
        || app.tell(Tell::Pause),
        || {
            app.tell(Tell::Resume);
            window.runs("echo se''cret");
            std::thread::sleep(Duration::from_millis(200));
            app.tell(Tell::Pause);
        },
    );
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(app.view.lock().unwrap().state(), State::Paused);
    app.late();
    window.runs("clear");
    app.tell(Tell::Resume);
    window.runs("echo go''ing on");
    app.wait_for("going on");
    app.tell(Tell::Stop);
    app.tell(Tell::Share);
    window.runs("echo ag''ain");
    app.wait_for("again");
    assert_eq!(app.view.lock().unwrap().state(), State::Live);
    assert!(!app.received(0).contains("secret"));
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
    // The terminal is still raw, so a Return isn't made a newline: bash's line editing takes
    // it all the same, dash (`sh` on Ubuntu) doesn't.
    window.types(b"cat typed; echo; echo DO''NE\n");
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
    let sent = app.received(0);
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
    // As much as may wait unread: an unoptimised grid can't keep up with more, and then the
    // share would rightly end.
    window.types(b"yes 'all work and no play' | head -n 140000; echo OV''ER\r");
    window.wait_for("OVER");
    app.wait_for("OVER");
    until("the same screen", || app.rows() == window.rows());
    let sent = app.received(0).len();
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
fn what_the_person_stopped_in_the_app_isnt_told_as_a_fault() {
    // Stop after sharing, and no to the question.
    for shared in [true, false] {
        let home = Home::new();
        let listener = Listener::bind(&home.data()).unwrap();
        let window = Window::open(&home, &checked(""));
        let app = App::welcome(&listener);
        if shared {
            app.tell(Tell::Share);
            app.wait_for("$");
        }
        app.tell(Tell::Stop);
        app.terminal.hang_up();
        window.types(b"echo still'' here\r");
        window.wait_for("still here");
        window.types(b"exit\r");
        window.wait_for("AS IT WAS 0");
        assert!(!window.shows("Sharing ended"), "{:?}", window.rows());
        // The window said nothing at the time, so this is said now.
        assert_eq!(window.shows("wasn't shared any more."), shared);
        assert!(window.shows("This terminal wasn't shared"));
    }
}

/// How the window's title changed: each `Shared in YAPP`, and each way back.
fn titles(window: &Window) -> Vec<&'static str> {
    let sent = String::from_utf8_lossy(&window.bytes()).into_owned();
    let says = |at: usize, what: &str| sent[at..].starts_with(what);
    let at = sent.char_indices().map(|(at, _)| at);
    at.filter_map(|at| match () {
        () if says(at, "\x1b[22;2t\x1b]2;Shared in YAPP\x07") => Some("shared"),
        () if says(at, "\x1b]2;\x07\x1b[23;2t") => Some("back"),
        () => None,
    })
    .collect()
}

#[test]
fn the_windows_title_says_whether_its_shared() {
    let home = Home::new();
    let listener = Listener::bind(&home.data()).unwrap();
    let window = Window::open(&home, &checked(""));
    let app = App::welcome(&listener);
    window.wait_for("$");
    window.runs("true");
    assert!(titles(&window).is_empty(), "nobody said yes");
    let mut so_far = Vec::new();
    for (tell, says) in [
        (Tell::Share, "shared"),
        (Tell::Pause, "back"),
        (Tell::Resume, "shared"),
        (Tell::Stop, "back"),
        (Tell::Share, "shared"),
    ] {
        app.tell(tell);
        so_far.push(says);
        until("the title", || titles(&window) == so_far);
    }
    window.types(b"exit\r");
    window.wait_for("AS IT WAS 0");
    so_far.push("back");
    assert_eq!(titles(&window), so_far);
}

#[test]
fn a_helper_that_is_killed_leaves_no_title_behind() {
    let home = Home::new();
    let listener = Listener::bind(&home.data()).unwrap();
    let window = Window::open(&home, &checked(""));
    let app = App::welcome(&listener);
    window.wait_for("$");
    app.tell(Tell::Share);
    until("the title", || titles(&window) == ["shared"]);
    let (_, inside) = processes(&window);
    kill_process(inside, Signal::KILL).unwrap();
    window.wait_for("AS IT WAS 1");
    assert_eq!(titles(&window), ["shared", "back"]);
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
        for off in [
            &b"\x1b[?1049l"[..],
            b"\x1b[?1000l",
            b"\x1b[<99u",
            b"\x1b[>4m",
            b"\x1b[?25h",
        ] {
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
