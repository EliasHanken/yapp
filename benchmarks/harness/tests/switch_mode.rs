//! End to end: `yapp-bench desktop --mode switch` against a scripted fake app.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

fn fake_app(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let path = dir.join("fake-app.sh");
    std::fs::write(
        &path,
        r#"#!/bin/sh
echo "starting in $HOME as $(id -un)" >&2
if [ -n "$FAKE_STALL" ]; then
  echo "stuck waiting for a frame" >&2
  exec sleep 30
fi
cat > "$YAPP_BENCH_OUT" <<JSON
{"schema": 2, "painted_p95_ms": 41.0, "painted_n": 4,
 "switches": [
  {"from": "events", "to": "general", "painted_ms": 41.0, "next_frame_ms": 42.0},
  {"from": "general", "to": "development", "painted_ms": 3.0, "next_frame_ms": 4.0},
  {"from": "events", "to": "general", "painted_ms": 40.0, "next_frame_ms": 41.0},
  {"from": "general", "to": "development", "painted_ms": 2.0, "next_frame_ms": 3.0}
 ]}
JSON
"#,
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("yapp-bench-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn bench(app: &Path, out: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_yapp-bench"));
    cmd.args(["desktop", "--machine", "test", "--mode", "switch"])
        .arg("--app")
        .arg(app)
        .arg("--out")
        .arg(out);
    cmd
}

#[test]
fn switch_mode_reports_times_per_target_channel() {
    let dir = scratch("switch");
    let app = fake_app(&dir);
    let out = dir.join("x-gpui-switch.json");
    let output = bench(&app, &out).args(["--runs", "2"]).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let r: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!(r["schema"], 2);
    // The existing summary is unchanged...
    assert_eq!(r["summary"]["painted_p95_ms"]["median"], 41.0);
    // ...each run keeps its samples...
    assert_eq!(r["runs"][0]["switches"].as_array().unwrap().len(), 4);
    assert_eq!(r["runs"][1]["switches"][0]["to"], "general");
    // ...and the per-channel summary pools the counted runs.
    let general = &r["switch_by_channel"]["general"];
    assert_eq!(general["painted"]["n"], 4);
    assert_eq!(general["painted"]["p50_ms"], 40.0);
    assert_eq!(general["painted"]["p95_ms"], 41.0);
    assert_eq!(general["painted"]["max_ms"], 41.0);
    assert_eq!(general["next_frame"]["max_ms"], 42.0);
    assert_eq!(general["from"]["events"], 4);
    assert_eq!(
        r["switch_by_channel"]["development"]["painted"]["max_ms"],
        3.0
    );
    // The table is printed for the log.
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("| general | events "), "{stderr}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_apps_stderr_is_kept_scrubbed_next_to_the_results() {
    let dir = scratch("stderr");
    let app = fake_app(&dir);
    let out = dir.join("x-gpui-switch.json");
    let status = bench(&app, &out).args(["--runs", "1"]).status().unwrap();
    assert!(status.success());
    let log = std::fs::read_to_string(dir.join("x-gpui-switch.stderr.log")).unwrap();
    assert!(log.contains("== run 1/1: ok =="), "{log}");
    assert!(log.contains("starting in ~ as <user>"), "{log}");
    let home = std::env::var("HOME").unwrap();
    assert!(!log.contains(&home), "{log}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_stalled_run_leaves_its_stderr() {
    let dir = scratch("stall");
    let app = fake_app(&dir);
    let out = dir.join("x-gpui-switch.json");
    let output = bench(&app, &out)
        .args(["--runs", "2", "--timeout-s", "1"])
        .env("FAKE_STALL", "1")
        .output()
        .unwrap();
    assert!(!output.status.success(), "a stall fails the benchmark");
    // The last lines are printed with the error, too.
    let printed = String::from_utf8_lossy(&output.stderr);
    assert!(printed.contains("stuck waiting for a frame"), "{printed}");
    assert!(printed.contains("x-gpui-switch.stderr.log"), "{printed}");
    assert!(!out.exists(), "no report from a failed benchmark");
    let log = std::fs::read_to_string(dir.join("x-gpui-switch.stderr.log")).unwrap();
    assert!(log.contains("== run 1/2: failed"), "{log}");
    assert!(log.contains("did not finish within 1 s"), "{log}");
    assert!(log.contains("stuck waiting for a frame"), "{log}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn thread_mode_asks_the_app_for_its_thread_benchmark() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = scratch("thread");
    let app = dir.join("fake-thread-app.sh");
    std::fs::write(
        &app,
        r#"#!/bin/sh
case "$*" in *--bench-thread*) ;; *) echo "not asked for threads: $*" >&2; exit 2 ;; esac
echo '{"schema": 2, "painted_p95_ms": 12.5, "painted_n": 200, "replies": 5000}' > "$YAPP_BENCH_OUT"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&app, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = dir.join("x-gpui-thread.json");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_yapp-bench"));
    let output = cmd
        .args([
            "desktop",
            "--machine",
            "test",
            "--mode",
            "thread",
            "--runs",
            "1",
        ])
        .arg("--app")
        .arg(&app)
        .arg("--out")
        .arg(&out)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let r: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!(r["app"]["mode"], "thread");
    assert_eq!(r["summary"]["painted_p95_ms"]["median"], 12.5);
    std::fs::remove_dir_all(&dir).unwrap();
}
