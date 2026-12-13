//! Describe the machine and build a result was measured on.

use std::process::Command;

use serde::Serialize;
use sysinfo::System;

#[derive(Debug, Clone, Serialize)]
pub struct MachineInfo {
    pub os: String,
    pub os_version: String,
    pub cpu: String,
    pub ram_bytes: u64,
    pub rustc: String,
    pub git_commit: String,
    /// Profile of the harness itself; the app's profile is recorded with the app.
    pub profile: &'static str,
    pub display_hz: Option<f64>,
}

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

pub fn describe() -> MachineInfo {
    let (cpu, ram_bytes) = match System::new() {
        Ok(mut sys) => {
            sys.refresh_cpu_all();
            sys.refresh_memory();
            let cpu = sys
                .cpus()
                .first()
                .map(|c| c.brand().trim().to_owned())
                .unwrap_or_default();
            (cpu, sys.total_memory())
        }
        Err(_) => (String::new(), 0),
    };
    MachineInfo {
        os: System::name().unwrap_or_default(),
        os_version: System::os_version().unwrap_or_default(),
        cpu,
        ram_bytes,
        rustc: run("rustc", &["-V"]).unwrap_or_default(),
        git_commit: run("git", &["rev-parse", "HEAD"]).unwrap_or_default(),
        profile: if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
        display_hz: display_hz(),
    }
}

#[cfg(target_os = "macos")]
fn display_hz() -> Option<f64> {
    let out = run("system_profiler", &["SPDisplaysDataType", "-json"])?;
    parse_hz(&out)
}

#[cfg(not(target_os = "macos"))]
fn display_hz() -> Option<f64> {
    None
}

/// First `@ <n>Hz` in system_profiler output, e.g. `"1512 x 982 @ 120.00Hz"`.
pub fn parse_hz(text: &str) -> Option<f64> {
    let at = text.find(" @ ")?;
    let rest = &text[at + 3..];
    let end = rest.find("Hz")?;
    rest[..end].trim().parse().ok()
}
