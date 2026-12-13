//! Declares the app's commands so each gets an `allow-<command>` permission; only the
//! permissions listed in `capabilities/default.json` are callable from the webview.

const COMMANDS: &[&str] = &[
    "app_state",
    "workspaces",
    "channel_open",
    "channel_rows",
    "position_of",
    "send_message",
    "retry",
    "load_older",
    "search",
    "bench_report",
    "mark",
];

fn main() {
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
    )
    .unwrap_or_else(|e| panic!("tauri build script: {e}"));
}
