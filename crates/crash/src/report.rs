//! A crash report as written on the device: exactly the body that is sent, so what the
//! person is shown is what goes ([`to_bytes`]).

use yapp_protocol::crash::{CrashKind, CrashReportRequest, MAX_CRASH_FRAMES};

use crate::paths::repo_relative;
use crate::scrub::{Machine, scrub_frame, scrub_text};

/// How many of the top frames the fingerprint reads.
const FINGERPRINT_FRAMES: usize = 5;

/// What a report says about the app and system, and nothing about the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    pub version: String,
    /// `macos`, `windows`, `linux`: the OS name only.
    pub os: String,
    pub arch: String,
}

impl App {
    /// This build, on this system.
    pub fn this(version: &str) -> App {
        App {
            version: version.to_owned(),
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
        }
    }
}

/// What crashed, before scrubbing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crash {
    pub kind: CrashKind,
    pub summary: String,
    pub location: Option<String>,
    pub thread: Option<String>,
    /// Innermost first.
    pub frames: Vec<String>,
}

/// `crash` as a report from `app`, scrubbed of `machine`.
pub fn build(app: &App, crash: &Crash, machine: &Machine) -> CrashReportRequest {
    // Everything is scrubbed first, and the fingerprint is taken over what is sent: a
    // hash of the raw text could confirm a guess at it (a user name in a path), and the
    // same bug would hash differently on every machine.
    let scrub = |text: &str| scrub_text(text, machine);
    let summary = scrub(&crash.summary);
    let location = crash.location.as_deref().map(|l| scrub(&repo_relative(l)));
    let frames: Vec<String> = crash
        .frames
        .iter()
        .take(MAX_CRASH_FRAMES)
        .map(|f| scrub_frame(f, machine))
        .collect();
    let fingerprint = fingerprint(crash.kind, location.as_deref(), &summary, &frames);
    CrashReportRequest {
        app_version: app.version.clone(),
        os: app.os.clone(),
        arch: app.arch.clone(),
        kind: crash.kind,
        fingerprint,
        summary,
        location,
        thread: crash.thread.as_deref().map(scrub),
        frames,
    }
}

/// The same bug, across builds and machines: the kind, where (a panic's location, or for
/// a native crash its summary, the exception), and the top frames, all as scrubbed and
/// sent. Never addresses or versions.
pub fn fingerprint(
    kind: CrashKind,
    location: Option<&str>,
    summary: &str,
    frames: &[String],
) -> String {
    let mut hash = Fnv::new();
    hash.write(kind.as_str());
    match (kind, location) {
        (CrashKind::Native, _) | (_, None) => hash.write(summary),
        (_, Some(at)) => hash.write(at),
    }
    for frame in frames.iter().take(FINGERPRINT_FRAMES) {
        hash.write(&without_address(frame));
    }
    format!("{:016x}", hash.0)
}

/// A native frame's `module+0x1a2b` without its offset, which a rebuild moves; a
/// resolved function name as it is.
fn without_address(frame: &str) -> String {
    match frame.split_once("+0x") {
        Some((module, _)) => module.to_owned(),
        None => frame.to_owned(),
    }
}

/// FNV-1a, 64-bit: stable across builds and platforms, unlike `std`'s hasher.
struct Fnv(u64);

impl Fnv {
    fn new() -> Fnv {
        Fnv(0xcbf2_9ce4_8422_2325)
    }

    fn write(&mut self, text: &str) {
        for byte in text.bytes().chain([0]) {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

/// The report as it's kept and sent: pretty JSON, so the viewer shows these bytes.
pub fn to_bytes(report: &CrashReportRequest) -> Vec<u8> {
    let mut bytes = serde_json::to_vec_pretty(report).unwrap_or_default();
    bytes.push(b'\n');
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crash() -> Crash {
        Crash {
            kind: CrashKind::Panic,
            summary: "called `Option::unwrap()` on a `None` value".into(),
            location: Some("/Users/someone/dev/yapp/apps/desktop-gpui/src/shell.rs:10:5".into()),
            thread: Some("main".into()),
            frames: vec!["yapp_gpui::shell::Shell::select_channel".into()],
        }
    }

    #[test]
    fn the_fingerprint_ignores_addresses_and_versions() {
        let machine = Machine::none();
        let a = build(&App::this("0.0.2"), &crash(), &machine);
        let b = build(&App::this("0.0.3"), &crash(), &machine);
        assert_eq!(a.fingerprint, b.fingerprint, "versions");
        assert_eq!(a.fingerprint.len(), 16);
        let native = |offset: &str| Crash {
            kind: CrashKind::Native,
            summary: "EXC_BAD_ACCESS".into(),
            location: None,
            thread: None,
            frames: vec![format!("libwebrtc.dylib+0x{offset}")],
        };
        assert_eq!(
            build(&App::this("1"), &native("1a2b"), &machine).fingerprint,
            build(&App::this("1"), &native("9f00"), &machine).fingerprint,
            "addresses"
        );
        let mut elsewhere = crash();
        elsewhere.location = Some("apps/desktop-gpui/src/shell.rs:99:1".into());
        assert_ne!(
            a.fingerprint,
            build(&App::this("0.0.2"), &elsewhere, &machine).fingerprint
        );
    }

    #[test]
    fn the_fingerprint_is_taken_after_scrubbing() {
        let on = |home: &str, user: &str| {
            let machine = Machine {
                home: Some(home.into()),
                user: Some(user.into()),
                host: None,
            };
            let crash = Crash {
                kind: CrashKind::Native,
                summary: format!("EXC_BAD_ACCESS reading {home}/Library/yapp/cache.db"),
                location: None,
                thread: None,
                frames: vec![format!("{home}/Library/libwebrtc.dylib+0x1a2b")],
            };
            build(&App::this("0.0.3"), &crash, &machine)
        };
        let (a, b) = (on("/Users/ana", "ana"), on("/Users/bo", "bo"));
        assert_eq!(a.summary, b.summary);
        assert_eq!(a.fingerprint, b.fingerprint);
        assert!(!a.summary.contains("ana"), "{}", a.summary);
    }

    #[test]
    fn the_location_is_repo_relative_and_the_bytes_are_the_body() {
        let report = build(&App::this("0.0.3"), &crash(), &Machine::none());
        assert_eq!(
            report.location.as_deref(),
            Some("apps/desktop-gpui/src/shell.rs:10:5")
        );
        let bytes = to_bytes(&report);
        let back: CrashReportRequest = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&bytes)));
        assert_eq!(back, report);
    }
}
