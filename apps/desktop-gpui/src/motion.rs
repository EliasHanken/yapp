//! Reduced motion (M1.5 slice 4): animated images and emoji play unless the system asks
//! for less motion. They rest while `reduce_motion` is set, while the window isn't active
//! and while they're out of sight (`moving_picture.rs`). GPUI doesn't read the system
//! setting itself, so this does: at start, and again when the window becomes active (at
//! most once a minute).

use std::process::Command;
use std::time::{Duration, Instant};

use gpui::Context;

/// How often activating the window may re-read the setting.
const RECHECK: Duration = Duration::from_secs(60);

/// `CREATE_NO_WINDOW`, for starting a process on Windows: YAPP has no console there, so a console
/// program would open one of its own, on the screen for a moment.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Read the system setting (off the main thread) and apply it, unless it was read less
/// than [`RECHECK`] ago.
pub fn refresh<T: 'static>(last: &mut Option<Instant>, cx: &mut Context<T>) {
    // A test says itself what it runs with (`set_reduce_motion`), whatever the machine asks.
    if cfg!(test) || last.is_some_and(|at| at.elapsed() < RECHECK) {
        return;
    }
    *last = Some(Instant::now());
    let job = cx
        .background_executor()
        .spawn(async { system_prefers_reduced_motion() });
    cx.spawn(async move |_, cx| {
        let reduce = job.await;
        cx.update(|cx| cx.set_reduce_motion(reduce));
    })
    .detach();
}

/// Does the system ask apps for less motion? `false` where it can't be told.
fn system_prefers_reduced_motion() -> bool {
    let output = |program: &str, args: &[&str]| {
        let mut command = Command::new(program);
        command.args(args);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, CREATE_NO_WINDOW);
        command
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    };
    if cfg!(target_os = "macos") {
        output(
            "defaults",
            &["read", "com.apple.universalaccess", "reduceMotion"],
        )
        .is_some_and(|s| macos_reduces(&s))
    } else if cfg!(target_os = "windows") {
        let key = r"HKCU\Control Panel\Desktop\WindowMetrics";
        output("reg", &["query", key, "/v", "MinAnimate"]).is_some_and(|s| windows_reduces(&s))
    } else {
        let schema = "org.gnome.desktop.interface";
        output("gsettings", &["get", schema, "enable-animations"])
            .is_some_and(|s| gnome_reduces(&s))
    }
}

/// `defaults read com.apple.universalaccess reduceMotion` prints `1` when it's on.
fn macos_reduces(out: &str) -> bool {
    out.trim() == "1"
}

/// `reg query … /v MinAnimate` shows `0` when window animations are off.
fn windows_reduces(out: &str) -> bool {
    out.lines()
        .find(|l| l.trim_start().starts_with("MinAnimate"))
        .and_then(|l| l.split_whitespace().last())
        == Some("0")
}

/// `gsettings get org.gnome.desktop.interface enable-animations` prints `false` when
/// animations are off.
fn gnome_reduces(out: &str) -> bool {
    out.trim() == "false"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_systems_answer_is_read() {
        assert!(macos_reduces("1\n"));
        assert!(!macos_reduces("0\n"));
        let off = "\r\nHKEY_CURRENT_USER\\Control Panel\\Desktop\\WindowMetrics\r\n    MinAnimate    REG_SZ    0\r\n";
        assert!(windows_reduces(off));
        assert!(!windows_reduces(&off.replace("REG_SZ    0", "REG_SZ    1")));
        assert!(gnome_reduces("false\n"));
        assert!(!gnome_reduces("true\n"));
        for unclear in ["", "garbage"] {
            assert!(
                !macos_reduces(unclear) && !windows_reduces(unclear) && !gnome_reduces(unclear)
            );
        }
    }
}
