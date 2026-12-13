//! Memory and CPU of a process and all of its descendants.
//!
//! Descendants come from `sysinfo` parent links. On macOS, WKWebView content processes
//! are launched by launchd rather than by the app, so they are not descendants; use
//! [`Attribution::WebKitDiff`] to add `com.apple.WebKit.*` processes that appeared
//! after the app started (run nothing else WebKit-based during a benchmark).

use std::collections::{BTreeSet, HashSet};

use serde::Serialize;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

#[derive(Debug, Clone)]
pub enum Attribution {
    /// Only the process tree rooted at the app.
    None,
    /// Also count WebKit helper processes whose pid is not in this pre-launch set.
    WebKitDiff(HashSet<u32>),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TreeSample {
    pub pids: Vec<u32>,
    /// Sum of resident set sizes (overcounts shared pages).
    pub rss_bytes: u64,
    /// Sum of macOS `phys_footprint` (what Activity Monitor calls Memory); None elsewhere.
    pub footprint_bytes: Option<u64>,
    /// Total CPU time consumed so far by the processes in the tree.
    pub cpu_time_ms: u64,
}

fn system() -> Option<System> {
    let mut sys = System::new().ok()?;
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_memory()
            .with_cpu()
            .with_exe(UpdateKind::Never),
    );
    Some(sys)
}

/// Pids of WebKit helper processes now running (macOS; empty elsewhere).
pub fn webkit_pids() -> HashSet<u32> {
    let Some(sys) = system() else {
        return HashSet::new();
    };
    sys.processes()
        .iter()
        .filter(|(_, p)| p.name().to_string_lossy().starts_with("com.apple.WebKit"))
        .map(|(pid, _)| pid.as_u32())
        .collect()
}

pub fn snapshot(root_pid: u32, attribution: &Attribution) -> TreeSample {
    let Some(sys) = system() else {
        return TreeSample {
            pids: Vec::new(),
            rss_bytes: 0,
            footprint_bytes: None,
            cpu_time_ms: 0,
        };
    };
    let mut tree: BTreeSet<u32> = BTreeSet::new();
    if sys.process(Pid::from_u32(root_pid)).is_some() {
        tree.insert(root_pid);
    }
    // Repeat until no new descendants appear (parents may be listed after children).
    loop {
        let before = tree.len();
        for (pid, p) in sys.processes() {
            if let Some(parent) = p.parent()
                && tree.contains(&parent.as_u32())
            {
                tree.insert(pid.as_u32());
            }
        }
        if tree.len() == before {
            break;
        }
    }
    if let Attribution::WebKitDiff(before) = attribution {
        for (pid, p) in sys.processes() {
            if p.name().to_string_lossy().starts_with("com.apple.WebKit")
                && !before.contains(&pid.as_u32())
            {
                tree.insert(pid.as_u32());
            }
        }
    }
    let mut rss = 0;
    let mut cpu = 0;
    for pid in &tree {
        if let Some(p) = sys.process(Pid::from_u32(*pid)) {
            rss += p.memory();
            cpu += p.accumulated_cpu_time();
        }
    }
    let pids: Vec<u32> = tree.into_iter().collect();
    TreeSample {
        footprint_bytes: footprint(&pids),
        pids,
        rss_bytes: rss,
        cpu_time_ms: cpu,
    }
}

#[cfg(target_os = "macos")]
fn footprint(pids: &[u32]) -> Option<u64> {
    if pids.is_empty() {
        return None;
    }
    let mut cmd = std::process::Command::new("footprint");
    cmd.args(["-f", "bytes"]);
    for p in pids {
        cmd.arg("-p").arg(p.to_string());
    }
    let out = cmd.output().ok()?;
    parse_footprint(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(not(target_os = "macos"))]
fn footprint(_pids: &[u32]) -> Option<u64> {
    None
}

/// Sum the `phys_footprint: <n> B` lines of `footprint -f bytes` output.
pub fn parse_footprint(text: &str) -> Option<u64> {
    let values: Vec<u64> = text
        .lines()
        .filter_map(|l| l.trim().strip_prefix("phys_footprint:"))
        .filter_map(|rest| rest.trim().strip_suffix('B')?.trim().parse().ok())
        .collect();
    if values.is_empty() {
        None
    } else {
        Some(values.iter().sum())
    }
}
