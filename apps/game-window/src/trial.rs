//! What trial/run.py needs of the window. Never in a release.

use std::io::Write as _;
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use yapp_web_game::package;
use yapp_web_game::page::RULES;

use crate::locks::{self, Locks};
use crate::window::{Fault, Limits};

/// Tell the script.
pub fn line(text: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{text}").and_then(|()| out.flush());
}

/// `yapp-game pack <folder> <file>`: writes the package and prints its digest.
pub fn packed() -> bool {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [what, folder, file] = &args[..] else {
        return false;
    };
    if what != "pack" {
        return false;
    }
    let packed = package::pack(Path::new(folder), &RULES).expect("a game");
    std::fs::write(file, &packed.bytes).expect("written");
    println!("{}", package::digest(&packed.bytes));
    true
}

/// scripts/release-macos.sh looks for these words: walls that can be switched off never ship.
const MARK: &str = "yapp-game: a trial, never for a release";

/// The limits the trial sets, in the environment. It never takes the keys or makes a sound.
pub fn limits() -> Limits {
    eprintln!("{MARK}");
    fn set<T: FromStr>(name: &str, ours: T) -> T {
        let set = std::env::var(name).ok();
        set.and_then(|text| text.parse().ok()).unwrap_or(ours)
    }
    let ours = Limits::ours();
    Limits {
        walls: set("TRIAL_WALLS", ours.walls),
        policy: set("TRIAL_POLICY", ours.policy),
        patience: set("TRIAL_PATIENCE", ours.patience),
        to_load: Duration::from_millis(set("TRIAL_TO_LOAD", ours.to_load.as_millis() as u64)),
        max_memory: set("TRIAL_MAX_MEMORY", ours.max_memory),
        max_kept: set("TRIAL_MAX_KEPT", ours.max_kept),
        quiet: true,
        any_system: set("TRIAL_ANY_SYSTEM", ours.any_system),
        fault: std::env::var("TRIAL_FAULT").ok().map(|fault| {
            let known = [
                ("system", Fault::System),
                ("calls", Fault::Calls),
                ("number", Fault::Number),
                ("drawn", Fault::Drawn),
            ];
            let found = known.into_iter().find(|(name, _)| *name == fault);
            found.expect("a fault there is").1
        }),
    }
}

/// `run <number> <script>`, `early-lookups`, `right-click`, `selection`, `clipboard`, `size`,
/// `windows`, `room`, `watch`, `silent`, `button` (the window's own, to close it) or `quit` (as the system's menu does).
pub fn asked(text: &str, locks: &Locks) {
    let (word, rest) = text.split_once(' ').unwrap_or((text, ""));
    match word {
        "run" => {
            let (number, script) = rest.split_once(' ').unwrap_or((rest, ""));
            let number = number.to_owned();
            locks.run(script, move |answer| {
                line(&format!("trial answer {number} {answer}"))
            });
        }
        "early-lookups" => {
            locks.early_lookups(|count| line(&format!("trial early-lookups {count}")));
        }
        "right-click" => locks.right_click(),
        "button" => locks.press_close(),
        #[cfg(target_os = "macos")]
        "quit" => locks::quit(),
        #[cfg(target_os = "macos")]
        "selection" => locks.selection(),
        #[cfg(target_os = "macos")]
        "clipboard" => line(&format!("trial clipboard {}", locks::clipboard::text())),
        #[cfg(target_os = "macos")]
        "windows" => line(&format!(
            "trial windows {}",
            locks::windows_trial::on_screen()
        )),
        #[cfg(target_os = "macos")]
        "room" => line(&format!("trial room {}", locks::windows_trial::room())),
        #[cfg(target_os = "macos")]
        "silent" => line(&format!("trial silent {}", locks.is_silent())),
        #[cfg(target_os = "macos")]
        "watch" => locks::windows_trial::watch(),
        "size" => {
            let pages = locks.pages().into_iter();
            let page: u64 = pages.filter_map(locks::footprint).sum();
            line(&format!("trial size {} {page}", locks::size(locks)));
        }
        _ => line("trial unknown"),
    }
}
