//! HTTP application wiring. Routes arrive in Task 5.

use std::net::SocketAddr;

use sqlx::PgPool;

/// Serve until Ctrl-C.
pub async fn serve(_pool: PgPool, _bind: SocketAddr) -> anyhow::Result<()> {
    anyhow::bail!("serve is implemented with the HTTP API (M0 plan, Task 5)")
}
