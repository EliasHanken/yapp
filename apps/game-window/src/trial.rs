//! What trial/run.py needs of the window. Never in a release.

use std::io::Write as _;
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use yapp_web_game::link::talk::Counts;
use yapp_web_game::package;
use yapp_web_game::page::RULES;

use crate::locks::{self, Locks};
#[cfg(windows)]
use crate::window::Wall;
use crate::window::{Event, Fault, Limits};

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

/// The limits the trial sets, in the environment. It never takes the keys or makes
/// a sound, but where run.py itself presses keys.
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
        gives_up: set("TRIAL_GIVES_UP", ours.gives_up),
        to_load: Duration::from_millis(set("TRIAL_TO_LOAD", ours.to_load.as_millis() as u64)),
        to_draw: Duration::from_millis(set("TRIAL_TO_DRAW", ours.to_draw.as_millis() as u64)),
        max_memory: set("TRIAL_MAX_MEMORY", ours.max_memory),
        max_kept: set("TRIAL_MAX_KEPT", ours.max_kept),
        quiet: set("TRIAL_QUIET", true),
        any_system: set("TRIAL_ANY_SYSTEM", ours.any_system),
        fault: std::env::var("TRIAL_FAULT").ok().map(|fault| {
            let known = [
                ("system", Fault::System),
                ("calls", Fault::Calls),
                ("number", Fault::Number),
                ("drawn", Fault::Drawn),
                ("late", Fault::Late),
            ];
            let found = known.into_iter().find(|(name, _)| *name == fault);
            found.expect("a fault there is").1
        }),
        #[cfg(windows)]
        without: wall("TRIAL_WITHOUT"),
        #[cfg(windows)]
        only: wall("TRIAL_ONLY"),
    }
}

/// The wall this word of the environment names, if there is one.
#[cfg(windows)]
fn wall(word: &str) -> Option<Wall> {
    let named = std::env::var(word).ok()?;
    let known = [
        ("elsewhere", Wall::Elsewhere),
        ("proxy", Wall::Proxy),
        ("names", Wall::Names),
        ("policy", Wall::Policy),
        ("leaving", Wall::Leaving),
        ("new-window", Wall::NewWindow),
        ("download", Wall::Download),
        ("permission", Wall::Permission),
        ("settings", Wall::Settings),
    ];
    let found = known.into_iter().find(|(name, _)| *name == named);
    Some(found.expect("a wall there is").1)
}

/// On which display the trial's windows open, from `TRIAL_DISPLAY`: 1 is the first in the
/// system's list, as for the app's `YAPP_DISPLAY`, and `None` is wherever the system puts
/// them. Somebody may be working on another display, so a wrong word is an error and never
/// "anywhere".
#[cfg(target_os = "macos")]
pub fn display() -> Result<Option<usize>, String> {
    chosen_display(std::env::var("TRIAL_DISPLAY").ok().as_deref())
}

#[cfg(any(target_os = "macos", test))]
fn chosen_display(named: Option<&str>) -> Result<Option<usize>, String> {
    let Some(named) = named else {
        return Ok(None);
    };
    let number = named.trim().parse::<usize>().ok();
    let found = number.and_then(|number| number.checked_sub(1));
    found
        .map(Some)
        .ok_or_else(|| "TRIAL_DISPLAY isn't a display's number".into())
}

/// `TRIAL_LOCKS_AFTER`: so many milliseconds pass before the page may load, as on a computer
/// that is slow to put the locks on. Whether this word of the locks has to come again then.
pub fn locks_later(to_loop: &winit::event_loop::EventLoopProxy<Event>) -> bool {
    static WAITED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let after = std::env::var("TRIAL_LOCKS_AFTER").ok();
    let Some(after) = after.and_then(|after| after.parse().ok()) else {
        return false;
    };
    if WAITED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return false;
    }
    let to_loop = to_loop.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(after));
        let _ = to_loop.send_event(Event::Locked);
    });
    true
}

/// What went through the page's door and what didn't, and what waits on the road to it. Only
/// numbers: nothing a page said is printed here either.
pub fn talked(door: Counts, (waiting, on_the_way, let_go): (usize, usize, u64)) {
    let Counts {
        passed,
        too_long,
        too_many,
        unknown,
    } = door;
    line(&format!(
        r#"trial talked {{"passed":{passed},"too_long":{too_long},"too_many":{too_many},"unknown":{unknown},"waiting":{waiting},"on_the_way":{on_the_way},"let_go":{let_go}}}"#
    ));
}

/// A package has no server that could send its page on to somewhere else. In the trial it does:
/// `/redirect/<port>` leads to that port of this computer.
#[cfg(windows)]
pub fn sent_on(asked: &http::Uri) -> Option<http::Response<std::borrow::Cow<'static, [u8]>>> {
    let port: u16 = asked.path().strip_prefix("/redirect/")?.parse().ok()?;
    let to = format!("http://127.0.0.1:{port}/redirect");
    let answer = http::Response::builder()
        .status(302)
        .header("Location", to)
        .body(Vec::new().into());
    Some(answer.expect("a redirect"))
}

/// `TRIAL_SECURE`: the page counts as one that came safely, so that the browser offers it what
/// it keeps from others. No game's page does.
#[cfg(windows)]
pub fn secure() -> Option<String> {
    let secure = std::env::var("TRIAL_SECURE").is_ok_and(|said| said == "true");
    secure.then(|| "--unsafely-treat-insecure-origin-as-secure=http://game.play".to_owned())
}

/// `run <number> <script>`, `early-lookups`, `right-click`, `strike` (a key and a press as macOS
/// hands them to the program in front), `selection`, `clipboard`, `size`,
/// `windows`, `room`, `watch`, `silent`, `question`, `answer wait` or `answer close` (the buttons
/// of the question about a page that doesn't answer), `pressed <number> <script>` (as if somebody
/// had just pressed something), `fill` (what F11 does), `settings` (as the web view has them),
/// `screen` (whether the window has all of it), `button` (the window's own, to close it)
/// or `quit` (as the system's menu does). `talked` is answered by the window itself.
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
        "strike" => locks.strike(),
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
        "question" => line(&format!("trial question {}", locks.asks_busy())),
        #[cfg(windows)]
        "screen" => line(&format!("trial screen {}", locks.has_the_screen())),
        #[cfg(windows)]
        "pressed" => {
            let (number, script) = rest.split_once(' ').unwrap_or((rest, ""));
            let number = number.to_owned();
            locks.pressed(script, move |ran| {
                line(&format!("trial pressed {number} {ran}"))
            });
        }
        #[cfg(windows)]
        "fill" => locks.fill_or_not(),
        #[cfg(windows)]
        "settings" => match locks.settings() {
            Ok(says) => {
                let says = says.into_iter().map(|(name, on)| (name.into(), on.into()));
                let says = serde_json::Value::Object(says.collect());
                line(&format!("trial settings {says}"));
            }
            Err(e) => {
                eprintln!("yapp-game: no settings: {e}");
                line("trial settings null");
            }
        },
        "answer" => match rest {
            "wait" => locks.answer(locks::Answer::Wait),
            "close" => locks.answer(locks::Answer::Close),
            _ => line("trial unknown"),
        },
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_trials_display_is_a_number_from_one_or_an_error() {
        assert_eq!(chosen_display(None), Ok(None));
        assert_eq!(chosen_display(Some("1")), Ok(Some(0)));
        assert_eq!(chosen_display(Some(" 2 ")), Ok(Some(1)));
        for odd in ["0", "", "left", "-1", "1.5"] {
            assert!(chosen_display(Some(odd)).is_err(), "{odd}");
        }
    }
}
