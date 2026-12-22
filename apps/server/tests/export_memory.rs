//! Building an export holds a bounded part of it in memory, however much its owner wrote.
//! On its own: it counts every byte this process allocates.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Duration;

use reqwest::StatusCode;
use serde_json::json;
use support::{Ctx, PW};
use yapp_server::account::export::ExportConfig;
use yapp_server::app::Config;

/// Bytes allocated now, and the most there were since [`PEAK`] was last set.
static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

struct Counting;

#[global_allocator]
static COUNTING: Counting = Counting;

// SAFETY: forwards to the system allocator unchanged; only counts.
#[allow(unsafe_code)]
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let now = NOW.fetch_add(layout.size(), Relaxed) + layout.size();
        PEAK.fetch_max(now, Relaxed);
        // SAFETY: the caller's contract, passed on.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        NOW.fetch_sub(layout.size(), Relaxed);
        // SAFETY: the caller's contract, passed on.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn an_export_is_never_whole_in_memory(pool: sqlx::PgPool) {
    const MIB: usize = 1024 * 1024;
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        exports: ExportConfig {
            dir: dir.path().to_owned(),
            ..ExportConfig::default()
        },
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let bob = c.login("bob").await;
    // 64 MiB of text, and a file with every message.
    sqlx::query(
        "INSERT INTO messages (id, channel_id, seq, author_id, client_message_id, body) \
         SELECT gen_random_uuid(), $1, n, $2, gen_random_uuid(), repeat(md5(n::text), 256) \
         FROM generate_series(1, 8192) n",
    )
    .bind(c.s.a_general.as_uuid())
    .bind(c.s.bob.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO attachments (id, uploader_id, channel_id, message_id, position, name, size, \
             content_type) \
         SELECT gen_random_uuid(), author_id, channel_id, id, 0, repeat('n', 200) || '.txt', 5, \
             'text/plain' FROM messages",
    )
    .execute(&c.pool)
    .await
    .unwrap();

    let before = NOW.load(Relaxed);
    PEAK.store(before, Relaxed);
    let r = c
        .http
        .post(c.url("/v1/account/export"))
        .bearer_auth(&bob)
        .header("yapp-features", "account.v1")
        .json(&json!({ "password": PW }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::ACCEPTED);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        let state: String = sqlx::query_scalar("SELECT state FROM account_exports")
            .fetch_one(&c.pool)
            .await
            .unwrap();
        match state.as_str() {
            "ready" => break,
            "building" => {}
            other => panic!("{other}"),
        }
        assert!(tokio::time::Instant::now() < deadline, "not ready in time");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Asking checked a password, which alone takes 19 MiB.
    let most = PEAK.load(Relaxed) - before;
    assert!(most < 32 * MIB, "{} MiB at once", most / MIB);
}
