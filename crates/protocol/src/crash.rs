//! Crash reports (beta slice 8, docs/plans/2026-12-18-beta-slice8.md, `crash_reports.v1`):
//! an app sends a report of its own crash, only after the person agreed, to the server
//! it's signed in to. The server keeps it without who sent it, 90 days, for the
//! operator to read with `yapp-server admin crashes`.
//!
//! - `POST /v1/crash-reports` ([`CrashReportRequest`]): `204`. At most
//!   [`MAX_CRASH_REPORT_BYTES`]; rate limited per account (`crash_reports`) and per server.

use serde::{Deserialize, Serialize};

/// Largest request body, in bytes: the server's limit for every JSON request.
pub const MAX_CRASH_REPORT_BYTES: usize = 32 * 1024;
/// Longest summary (the panic's message, or the native exception), in characters.
pub const MAX_CRASH_SUMMARY_CHARS: usize = 300;
/// Longest location (`file:line:col`), in characters.
pub const MAX_CRASH_LOCATION_CHARS: usize = 200;
/// Most frames a report holds.
pub const MAX_CRASH_FRAMES: usize = 64;
/// Longest frame, in characters.
pub const MAX_CRASH_FRAME_CHARS: usize = 300;
/// Longest app version, OS and architecture, in characters.
pub const MAX_CRASH_VERSION_CHARS: usize = 32;
pub const MAX_CRASH_OS_CHARS: usize = 64;
pub const MAX_CRASH_ARCH_CHARS: usize = 16;

/// What crashed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrashKind {
    /// A Rust panic.
    Panic,
    /// A fault the OS raised (a bad memory access, an illegal instruction).
    Native,
    /// A kind a newer app knows. Refused in a request.
    #[serde(other)]
    Unknown,
}

impl CrashKind {
    /// The stored spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            CrashKind::Panic => "panic",
            CrashKind::Native => "native",
            CrashKind::Unknown => "unknown",
        }
    }
}

impl yapp_domain::Known for CrashKind {
    fn is_known(&self) -> bool {
        !matches!(self, CrashKind::Unknown)
    }
}

/// Body of `POST /v1/crash-reports`: exactly what the person was shown. Nothing in it
/// says who sent it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrashReportRequest {
    /// The app's version, `0.0.3`.
    pub app_version: String,
    /// The OS and its version, `macos 15.2`.
    pub os: String,
    /// `aarch64`, `x86_64`.
    pub arch: String,
    #[serde(deserialize_with = "crate::strict::known")]
    pub kind: CrashKind,
    /// 16 lowercase hex digits: the same bug across builds has the same one.
    pub fingerprint: String,
    /// The panic's message or the exception, scrubbed.
    pub summary: String,
    /// Where a panic happened, repo-relative (`apps/…/x.rs:12:5`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    /// The thread's name, if it had one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    /// Function names, or `module+0x…` for a native crash; innermost first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frames: Vec<String>,
}
