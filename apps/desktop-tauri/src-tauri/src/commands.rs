//! The webview's only IPC surface (see `capabilities/default.json`). Every argument
//! from the webview is untrusted: ids are parsed, ranges clamped, bodies validated by
//! client-core, mark names allowlisted.

use std::collections::HashMap;
use std::sync::Mutex;

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use uuid::Uuid;
use yapp_client_core::cache::{ChannelView, DeliveryState, MessageView};
use yapp_client_core::{ClientEvent, ClientHandle, ConnectionState};
use yapp_domain::ChannelId;

use crate::bench;

/// Most rows one `channel_rows` call returns.
const MAX_ROWS_PER_CALL: usize = 512;
const MAX_SEARCH_HITS: usize = 20;

#[derive(Clone, Serialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum Status {
    Loading,
    Ready,
    SignedOut { server: String },
    Error { detail: String },
}

pub struct AppState {
    pub client: Mutex<Option<ClientHandle>>,
    pub status: Mutex<Status>,
    views: Mutex<HashMap<ChannelId, ChannelView>>,
    pub fixture: bool,
    pub bench: Option<bench::Mode>,
}

impl AppState {
    pub fn new(fixture: bool, bench: Option<bench::Mode>) -> AppState {
        AppState {
            client: Mutex::new(None),
            status: Mutex::new(Status::Loading),
            views: Mutex::new(HashMap::new()),
            fixture,
            bench,
        }
    }

    fn client(&self) -> Result<ClientHandle, String> {
        lock(&self.client)?
            .clone()
            .ok_or_else(|| "not ready".to_string())
    }
}

fn lock<T>(m: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>, String> {
    m.lock().map_err(|_| "internal state poisoned".to_string())
}

fn channel_id(s: &str) -> Result<ChannelId, String> {
    Uuid::parse_str(s)
        .map(ChannelId::from_uuid)
        .map_err(|_| "invalid channel id".to_string())
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ConnectionOut {
    Connecting,
    Online,
    Offline { retry_in_ms: u64 },
    AuthExpired,
}

impl From<ConnectionState> for ConnectionOut {
    fn from(s: ConnectionState) -> Self {
        match s {
            ConnectionState::Connecting => ConnectionOut::Connecting,
            ConnectionState::Online => ConnectionOut::Online,
            ConnectionState::Offline { retry_in_ms } => ConnectionOut::Offline { retry_in_ms },
            ConnectionState::AuthExpired => ConnectionOut::AuthExpired,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStateOut {
    status: Status,
    fixture: bool,
    bench: Option<&'static str>,
    user_name: Option<String>,
    connection: Option<ConnectionOut>,
}

#[tauri::command]
pub fn app_state(state: State<'_, AppState>) -> Result<AppStateOut, String> {
    let client = lock(&state.client)?.clone();
    Ok(AppStateOut {
        status: lock(&state.status)?.clone(),
        fixture: state.fixture,
        bench: state.bench.map(bench::Mode::name),
        user_name: client.as_ref().map(|c| c.user().display_name.clone()),
        connection: client.map(|c| c.connection().into()),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelOut {
    id: String,
    name: String,
    kind: String,
    latest_seq: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceOut {
    id: String,
    name: String,
    channels: Vec<ChannelOut>,
}

#[tauri::command]
pub fn workspaces(state: State<'_, AppState>) -> Result<Vec<WorkspaceOut>, String> {
    let ws = state.client()?.workspaces().map_err(|e| e.to_string())?;
    Ok(ws
        .into_iter()
        .map(|w| WorkspaceOut {
            id: w.id.as_uuid().to_string(),
            name: w.name,
            channels: w
                .channels
                .into_iter()
                .map(|c| ChannelOut {
                    id: c.id.as_uuid().to_string(),
                    name: c.name,
                    kind: format!("{:?}", c.kind),
                    latest_seq: c.latest_seq.get(),
                })
                .collect(),
        })
        .collect())
}

#[derive(Serialize)]
pub struct OpenOut {
    len: usize,
}

/// Build (or refresh) the channel's row index and return its length.
#[tauri::command]
pub fn channel_open(channel_id: String, state: State<'_, AppState>) -> Result<OpenOut, String> {
    let id = self::channel_id(&channel_id)?;
    let client = state.client()?;
    let mut views = lock(&state.views)?;
    let len = match views.get_mut(&id) {
        Some(v) => {
            v.refresh().map_err(|e| e.to_string())?;
            v.len()
        }
        None => {
            let v = client.open_channel(id).map_err(|e| e.to_string())?;
            let len = v.len();
            views.insert(id, v);
            len
        }
    };
    Ok(OpenOut { len })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageOut {
    local_id: i64,
    seq: Option<i64>,
    author_id: String,
    author_name: String,
    body: String,
    created_at_ms: i64,
    state: &'static str,
    fail_reason: Option<String>,
}

impl From<MessageView> for MessageOut {
    fn from(m: MessageView) -> Self {
        let (state, fail_reason) = match m.state {
            DeliveryState::Pending => ("pending", None),
            DeliveryState::Sent => ("sent", None),
            DeliveryState::Failed { reason } => ("failed", Some(reason)),
        };
        let author_name = if m.author.display_name.is_empty() {
            m.author.username
        } else {
            m.author.display_name
        };
        MessageOut {
            local_id: m.local_id,
            seq: m.seq.map(|s| s.get()),
            author_id: m.author.id.as_uuid().to_string(),
            author_name,
            body: m.body,
            created_at_ms: m.created_at_ms,
            state,
            fail_reason,
        }
    }
}

#[tauri::command]
pub fn channel_rows(
    channel_id: String,
    start: usize,
    end: usize,
    state: State<'_, AppState>,
) -> Result<Vec<MessageOut>, String> {
    let id = self::channel_id(&channel_id)?;
    let end = end.min(start.saturating_add(MAX_ROWS_PER_CALL));
    let views = lock(&state.views)?;
    let view = views.get(&id).ok_or("channel not open")?;
    let rows = view.rows(start..end).map_err(|e| e.to_string())?;
    Ok(rows.into_iter().map(MessageOut::from).collect())
}

#[tauri::command]
pub fn position_of(
    channel_id: String,
    local_id: i64,
    state: State<'_, AppState>,
) -> Result<Option<usize>, String> {
    let id = self::channel_id(&channel_id)?;
    let views = lock(&state.views)?;
    let view = views.get(&id).ok_or("channel not open")?;
    view.position_of(local_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn send_message(
    channel_id: String,
    body: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let id = self::channel_id(&channel_id)?;
    let client = state.client()?;
    client
        .send_message(id, &body)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn retry(local_id: i64, state: State<'_, AppState>) -> Result<(), String> {
    state
        .client()?
        .retry(local_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn load_older(channel_id: String, state: State<'_, AppState>) -> Result<usize, String> {
    let id = self::channel_id(&channel_id)?;
    let client = state.client()?;
    if client.connection() != ConnectionState::Online {
        return Ok(0);
    }
    client.load_older(id).await.map_err(|e| e.to_string())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchOut {
    channel_id: String,
    local_id: i64,
    snippet: String,
}

#[tauri::command]
pub fn search(query: String, state: State<'_, AppState>) -> Result<Vec<SearchOut>, String> {
    let hits = state
        .client()?
        .search(&query, MAX_SEARCH_HITS)
        .map_err(|e| e.to_string())?;
    Ok(hits
        .into_iter()
        .map(|h| SearchOut {
            channel_id: h.channel_id.as_uuid().to_string(),
            local_id: h.local_id,
            snippet: h.snippet,
        })
        .collect())
}

/// The bench page finished: write its numeric results and quit.
#[tauri::command]
pub fn bench_report(
    report: serde_json::Map<String, serde_json::Value>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let mode = state.bench.ok_or("not in a bench mode")?;
    bench::write(mode, &report).map_err(|e| format!("writing YAPP_BENCH_OUT: {e}"))?;
    app.exit(0);
    Ok(())
}

/// Print a benchmark mark for a moment `ago_ms` before this call (the page measures
/// paint times; the IPC hop must not count).
#[tauri::command]
pub fn mark(name: String, ago_ms: f64) -> Result<(), String> {
    if !matches!(name.as_str(), "first_frame" | "interactive") {
        return Err("unknown mark".into());
    }
    let ago = if ago_ms.is_finite() && ago_ms > 0.0 {
        std::time::Duration::from_secs_f64((ago_ms / 1000.0).min(60.0))
    } else {
        std::time::Duration::ZERO
    };
    let at = yapp_marks::since_process_start().saturating_sub(ago);
    println!("{}", yapp_marks::format_mark(&name, at));
    use std::io::Write as _;
    let _ = std::io::stdout().flush();
    Ok(())
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase", tag = "type")]
enum EventOut {
    MessagesChanged {
        channel_id: String,
    },
    ChannelsChanged,
    Connection {
        connection: ConnectionOut,
    },
    /// Events were dropped; reload everything.
    Lagged,
}

/// Forward client-core events to the webview as `client-event`.
pub async fn forward_events(app: AppHandle, client: ClientHandle) {
    use tokio::sync::broadcast::error::RecvError;
    let mut rx = client.events();
    loop {
        let out = match rx.recv().await {
            Ok(ClientEvent::MessagesChanged { channel_id }) => EventOut::MessagesChanged {
                channel_id: channel_id.as_uuid().to_string(),
            },
            Ok(ClientEvent::ChannelsChanged) => EventOut::ChannelsChanged,
            Ok(ClientEvent::Connection(s)) => EventOut::Connection {
                connection: s.into(),
            },
            Err(RecvError::Lagged(_)) => EventOut::Lagged,
            Err(RecvError::Closed) => break,
        };
        if app.emit("client-event", out).is_err() {
            break;
        }
    }
}
