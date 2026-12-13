#![allow(clippy::unwrap_used, clippy::expect_used)]

#[cfg(unix)]
use std::process::Command;
#[cfg(unix)]
use std::time::Duration;

use yapp_bench::marks::parse_mark;
#[cfg(unix)]
use yapp_bench::proc_tree::{Attribution, snapshot};
use yapp_bench::stats::summarize;

#[cfg(unix)]
#[test]
fn tree_includes_child_processes() {
    // `wait` keeps the shell itself alive, so the tree is sh + 2 sleeps.
    let mut child = Command::new("sh")
        .args(["-c", "sleep 5 & sleep 5 & wait"])
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let sample = snapshot(child.id(), &Attribution::None);
    child.kill().unwrap();
    let _ = child.wait();
    assert!(sample.pids.len() >= 3, "pids: {:?}", sample.pids);
    assert!(sample.pids.contains(&child.id()));
    assert!(sample.rss_bytes > 0);
    #[cfg(target_os = "macos")]
    assert!(sample.footprint_bytes.unwrap_or(0) > 0, "footprint parsed");
}

#[test]
fn mark_parser() {
    assert_eq!(
        parse_mark("YAPP_MARK interactive 412345678"),
        Some(("interactive".to_string(), 412_345_678))
    );
    assert_eq!(
        parse_mark("  YAPP_MARK first_paint 7\r"),
        Some(("first_paint".to_string(), 7))
    );
    for garbage in [
        "",
        "hello",
        "YAPP_MARK",
        "YAPP_MARK x",
        "YAPP_MARK x -5",
        "YAPP_MARK x 1 extra",
        "YAPP_MARKER x 1",
    ] {
        assert_eq!(parse_mark(garbage), None, "{garbage:?}");
    }
}

#[test]
fn summary_stats() {
    let s = summarize(&[5.0, 1.0, 3.0, 2.0, 4.0]).unwrap();
    assert_eq!((s.median, s.p95, s.min, s.max), (3.0, 5.0, 1.0, 5.0));
    let twenty: Vec<f64> = (1..=20).map(f64::from).collect();
    let s = summarize(&twenty).unwrap();
    assert_eq!((s.median, s.p95), (10.5, 19.0), "nearest-rank p95");
    assert!(summarize(&[]).is_none());
}

#[cfg(unix)]
fn fake_app(dir: &std::path::Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let path = dir.join("fake-app.sh");
    std::fs::write(
        &path,
        r#"#!/bin/sh
case "$1" in
  --bench-scroll) printf '{"frame_p95_ms": 8.5, "label": "x"}' > "$YAPP_BENCH_OUT"; exit 0 ;;
esac
[ -n "$YAPP_FIXTURE" ] || exit 3
echo "not a mark"
echo "YAPP_MARK first_paint 120000000"
echo "YAPP_MARK interactive 250000000"
exec sleep 30
"#,
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[cfg(unix)]
#[test]
fn desktop_launch_and_scroll_modes_produce_reports() {
    let dir = std::env::temp_dir().join(format!("yapp-bench-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let app = fake_app(&dir);
    let out = dir.join("launch.json");
    let status = Command::new(env!("CARGO_BIN_EXE_yapp-bench"))
        .args([
            "desktop",
            "--runs",
            "2",
            "--machine",
            "test",
            "--mem-wait-s",
            "0",
            "--settle-s",
            "0",
            "--idle-s",
            "1",
        ])
        .arg("--app")
        .arg(&app)
        .arg("--fixture")
        .arg(dir.join("fixture.sqlite3"))
        .arg("--out")
        .arg(&out)
        .status()
        .unwrap();
    assert!(status.success());
    let r: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!(r["schema"], 1);
    assert_eq!(r["runs"].as_array().unwrap().len(), 2);
    assert_eq!(r["summary"]["mark_interactive_ms"]["median"], 250.0);
    assert_eq!(r["summary"]["mark_first_paint_ms"]["max"], 120.0);
    assert!(r["summary"]["memory_rss_mb"]["min"].as_f64().unwrap() > 0.0);
    assert!(
        r["summary"]["idle_cpu_pct"]["max"].as_f64().unwrap() < 50.0,
        "sleep is idle"
    );

    let out = dir.join("scroll.json");
    let status = Command::new(env!("CARGO_BIN_EXE_yapp-bench"))
        .args([
            "desktop",
            "--runs",
            "3",
            "--machine",
            "test",
            "--mode",
            "scroll",
        ])
        .arg("--app")
        .arg(&app)
        .arg("--out")
        .arg(&out)
        .status()
        .unwrap();
    assert!(status.success());
    let r: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!(r["summary"]["frame_p95_ms"]["median"], 8.5);
    assert_eq!(r["summary"]["frame_p95_ms"]["n"], 3);
    std::fs::remove_dir_all(&dir).unwrap();
}
