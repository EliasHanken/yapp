//! What an app's log never holds, whatever `RUST_LOG` asks for.

use tracing::{Level, Metadata};

/// The WebSocket library: at `trace` it logs whole requests and messages, so sign-in tokens,
/// the passes into calls, and what people write.
const WEB_SOCKET: [&str; 2] = ["tungstenite", "tokio_tungstenite"];

/// Whether an app may log `what`. Every app puts this over its log's filter, which a longer
/// target in `RUST_LOG` could otherwise get past.
pub fn may_log(what: &Metadata<'_>) -> bool {
    let from = what.target().split("::").next().unwrap_or_default();
    *what.level() != Level::TRACE || !WEB_SOCKET.contains(&from)
}
