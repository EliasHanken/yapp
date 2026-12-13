//! YAPP desktop prototype on Tauri + React (M0 UI comparison; ADR-0008).
//!
//! Same contract as `yapp-gpui`: `YAPP_FIXTURE=<cache>` opens a fixture with no network
//! (`YAPP_FIXTURE_USER` optional); otherwise the session saved by `yapp-cli login` is
//! restored (`YAPP_SERVER`, `YAPP_DATA_DIR`). `--bench-scroll` / `--bench-switch` run
//! the benchmarks and write `YAPP_BENCH_OUT`. Marks go to stdout.

// No console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bench;
mod commands;

use std::path::PathBuf;

use tauri::Manager;
use url::Url;
use uuid::Uuid;
use yapp_client_core::{ClientConfig, ClientHandle};
use yapp_domain::UserId;

use crate::commands::{AppState, Status};

enum Source {
    Fixture { path: PathBuf, user: UserId },
    Live { config: ClientConfig },
}

fn source_from_env() -> Result<Source, String> {
    if let Some(path) = std::env::var_os("YAPP_FIXTURE") {
        let user = match std::env::var("YAPP_FIXTURE_USER") {
            Ok(s) => Uuid::parse_str(&s).map_err(|e| format!("YAPP_FIXTURE_USER: {e}"))?,
            Err(_) => Uuid::nil(),
        };
        return Ok(Source::Fixture {
            path: path.into(),
            user: UserId::from_uuid(user),
        });
    }
    let server = std::env::var("YAPP_SERVER").unwrap_or_else(|_| "http://127.0.0.1:7171".into());
    let server = Url::parse(&server).map_err(|e| format!("YAPP_SERVER: {e}"))?;
    let data_dir = match std::env::var_os("YAPP_DATA_DIR") {
        Some(d) => PathBuf::from(d),
        None => dirs::data_dir()
            .ok_or("no platform data directory; set YAPP_DATA_DIR")?
            .join("yapp"),
    };
    Ok(Source::Live {
        config: ClientConfig::new(server, data_dir),
    })
}

async fn open(source: Source) -> Result<ClientHandle, Status> {
    match source {
        Source::Fixture { path, user } => {
            if !path.exists() {
                return Err(Status::Error {
                    detail: format!("fixture not found: {}", path.display()),
                });
            }
            ClientHandle::open_offline(&path, user)
                .await
                .map_err(|e| Status::Error {
                    detail: e.to_string(),
                })
        }
        Source::Live { config } => {
            let server = config.server_origin.to_string();
            match ClientHandle::restore(config).await {
                Ok(Some(c)) => Ok(c),
                Ok(None) => Err(Status::SignedOut { server }),
                Err(e) => Err(Status::Error {
                    detail: e.to_string(),
                }),
            }
        }
    }
}

fn main() {
    yapp_marks::init();
    yapp_marks::mark("process_start");

    let bench = bench::Mode::from_args(std::env::args());
    let source = match source_from_env() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("yapp-tauri: {e}");
            std::process::exit(2);
        }
    };
    let fixture = matches!(source, Source::Fixture { .. });
    let result = tauri::Builder::default()
        .manage(AppState::new(fixture, bench))
        .setup(move |app| {
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let state = handle.state::<AppState>();
                let opened = open(source).await;
                let status = match opened {
                    Ok(client) => {
                        if let Ok(mut c) = state.client.lock() {
                            *c = Some(client.clone());
                        }
                        tauri::async_runtime::spawn(commands::forward_events(
                            handle.clone(),
                            client,
                        ));
                        Status::Ready
                    }
                    Err(s) => s,
                };
                if let Ok(mut s) = state.status.lock() {
                    *s = status;
                }
                use tauri::Emitter as _;
                let _ = handle.emit("app-state-changed", ());
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_state,
            commands::workspaces,
            commands::channel_open,
            commands::channel_rows,
            commands::position_of,
            commands::send_message,
            commands::retry,
            commands::load_older,
            commands::search,
            commands::bench_report,
            commands::mark,
        ])
        .run(tauri::generate_context!());
    if let Err(e) = result {
        eprintln!("yapp-tauri: {e}");
        std::process::exit(1);
    }
}
