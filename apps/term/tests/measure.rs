//! What `yapp-term` costs the person who shares (docs/benchmarks/terminal.md):
//! `cargo test --profile dist -p yapp-term --test measure -- --ignored --nocapture`
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::time::{Duration, Instant};

use common::{App, Home, Window, until, until_for};
use yapp_terminal::local::{Listener, Tell};

const BIN: &str = "exec \"$YAPP_TERM_BIN\" --";

/// Prints back what it reads, a program's own echo: both ways, as an editor does.
const ECHO: &str = "/bin/sh -c 'stty raw -echo; echo READY; exec cat'";

fn percentiles(mut times: Vec<Duration>) -> String {
    times.sort();
    let at = |p: f64| times[((times.len() - 1) as f64 * p) as usize].as_micros();
    format!(
        "median {} us, 95th {} us, 99th {} us, most {} us",
        at(0.5),
        at(0.95),
        at(0.99),
        at(1.0)
    )
}

/// From a key pressed to its character arriving at the window.
fn key(window: &Window) -> Duration {
    let before = window.count();
    let began = Instant::now();
    window.types(b"k");
    while window.count() == before {
        std::hint::spin_loop();
    }
    began.elapsed()
}

/// `ps`'s memory in MB and processor seconds of both `yapp-term`s in `window`.
fn cost() -> Vec<(f64, f64)> {
    let out = std::process::Command::new("/bin/ps")
        .args(["-A", "-o", "rss=,time=,command="])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| l.contains(env!("CARGO_BIN_EXE_yapp-term")))
        .map(|l| {
            let mut words = l.split_whitespace();
            let rss: f64 = words.next().unwrap().parse().unwrap();
            let seconds = words
                .next()
                .unwrap()
                .split(':')
                .fold(0.0, |sum, part| sum * 60.0 + part.parse::<f64>().unwrap());
            (rss / 1024.0, seconds)
        })
        .collect()
}

#[test]
#[ignore = "measures; run it by hand on a quiet machine"]
fn what_sharing_costs() {
    let home = Home::new();
    let listener = Listener::bind(&home.data()).unwrap();

    let alone = Window::open(&home, &format!("exec {ECHO}"));
    let through = Window::open(&home, &format!("{BIN} {ECHO}"));
    let app = App::welcome(&listener);
    app.tell(Tell::Share);
    app.wait_for("READY");
    alone.wait_for("READY");
    let (mut without, mut with, mut seen) = (Vec::new(), Vec::new(), Vec::new());
    for _ in 0..1_000 {
        without.push(key(&alone));
        let (told, began) = (app.told(), Instant::now());
        with.push(key(&through));
        while app.told() == told {
            std::hint::spin_loop();
        }
        seen.push(began.elapsed());
        // Apart, as people type: the next key finds everything at rest.
        std::thread::sleep(Duration::from_millis(60));
    }
    println!("key to screen, without: {}", percentiles(without));
    println!("key to screen, sharing: {}", percentiles(with));
    println!("key to the app:         {}", percentiles(seen));
    println!("typing 1,000 keys, both processes: {:.1?} (MB, s)", cost());
    drop((alone, through, app));

    let line = "\x1b[1m\x1b[32m   Compiling\x1b[0m crate v0.1.0 (/build/crates/crate) and more\n";
    std::fs::write(
        home.path().join("big"),
        line.repeat(100_000_000 / line.len()),
    )
    .unwrap();
    for (what, script, shares) in [
        ("cat 100 MB, without", "exec cat big".to_owned(), None),
        (
            "cat 100 MB, not shared",
            format!("{BIN} cat big"),
            Some(false),
        ),
        (
            "cat 100 MB, sharing",
            format!("{BIN} /bin/sh -c 'sleep 0.3; cat big'"),
            Some(true),
        ),
    ] {
        let mut speeds = Vec::new();
        for _ in 0..3 {
            let window = Window::open_quietly(&home, &script, false);
            let app = shares.map(|yes| {
                let app = App::welcome(&listener);
                if yes {
                    app.tell(Tell::Share);
                }
                app
            });
            until("it begins", || window.count() > 4_096);
            let began = Instant::now();
            until("it ends", || window.ended());
            speeds.push((window.count() as f64 / 1e6 / began.elapsed().as_secs_f64()) as u32);
            drop(app);
        }
        println!("{what}: {speeds:?} MB/s");
    }

    let window = Window::open(&home, "exec \"$YAPP_TERM_BIN\"");
    let app = App::welcome(&listener);
    app.tell(Tell::Share);
    app.wait_for("$");
    std::thread::sleep(Duration::from_secs(10));
    println!(
        "a quiet shell for 10 s, both processes: {:.2?} (MB, s)",
        cost()
    );
    window.types(b"head -n 20000 big; echo OV''ER\r");
    app.wait_for("OVER");
    println!("after a log of 20,000 lines: {:.2?} (MB, s)", cost());
    window.types(b"head -c 20000000 big; echo AG''AIN\r");
    app.wait_for("AGAIN");
    println!("after 20 MB: {:.2?} (MB, s)", cost());
    drop((window, app));

    let mut shared = 0;
    let began = Instant::now();
    for _ in 0..10 {
        let window = Window::open(&home, "exec \"$YAPP_TERM_BIN\"");
        let app = App::welcome(&listener);
        app.tell(Tell::Share);
        app.wait_for("$");
        window.types(b"cat big; echo LA''TER\r");
        until_for("100 MB", Duration::from_secs(60), || window.shows("LATER"));
        // The share ends at the latest when the last of it is read.
        std::thread::sleep(Duration::from_secs(1));
        shared += u32::from(!app.is_over());
    }
    println!(
        "100 MB at once in a new share, ten times: {:.0?}, {shared} still shared",
        began.elapsed()
    );
}
