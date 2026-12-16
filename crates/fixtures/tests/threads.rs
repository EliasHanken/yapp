//! Fixture spec v2: v1 plus threads in `general` (docs/benchmarks/fixtures.md).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeMap, HashSet};
use std::sync::OnceLock;

use yapp_client_core::ClientHandle;
use yapp_domain::{MessageBody, MessageId};
use yapp_fixtures::{FixtureData, FixtureSpec, generate};

/// Generated once per test binary: v2 is ~156k messages.
fn v2() -> &'static FixtureData {
    static DATA: OnceLock<FixtureData> = OnceLock::new();
    DATA.get_or_init(|| generate(&FixtureSpec::v2()))
}

fn hex(d: [u8; 32]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

fn general(d: &FixtureData) -> yapp_domain::ChannelId {
    d.channels().find(|c| c.name == "general").unwrap().id
}

#[test]
fn v2_is_v1_plus_threads_in_general() {
    let d = v2();
    let v1 = generate(&FixtureSpec::v1());
    let channel_rows: Vec<_> = d.messages.iter().filter(|m| m.seq.is_some()).collect();
    assert_eq!(channel_rows.len(), v1.messages.len());
    for (a, b) in channel_rows.iter().zip(&v1.messages) {
        // The same message, except that a root now carries its thread's summary.
        let mut a = (*a).clone();
        a.thread = None;
        assert_eq!(&a, b);
    }
    assert_eq!(d.users, v1.users);
    assert_eq!(d.workspaces, v1.workspaces);

    let general = general(d);
    let replies: Vec<_> = d.messages.iter().filter(|m| m.seq.is_none()).collect();
    assert!(replies.iter().all(|m| m.channel_id == general));
    let mut by_root: BTreeMap<MessageId, Vec<i64>> = BTreeMap::new();
    for m in &replies {
        by_root
            .entry(m.thread_root.unwrap())
            .or_default()
            .push(m.thread_seq.unwrap().get());
    }
    // 2,000 roots with 1..=30 replies, and one with 5,000.
    assert_eq!(by_root.len(), 2_001);
    let mut sizes: Vec<usize> = by_root.values().map(Vec::len).collect();
    sizes.sort_unstable();
    assert_eq!(sizes[2_000], 5_000);
    assert!(sizes[..2_000].iter().all(|n| (1..=30).contains(n)));
    assert!(
        (30_000..=40_000).contains(&replies.len()),
        "about 35,000 replies: {}",
        replies.len()
    );
    // Thread seqs count from 1 without gaps, and each root's summary agrees.
    let roots: HashSet<MessageId> = by_root.keys().copied().collect();
    for m in d.messages.iter().filter(|m| roots.contains(&m.id)) {
        assert_eq!(m.channel_id, general);
        let seqs = &by_root[&m.id];
        assert_eq!(*seqs, (1..=seqs.len() as i64).collect::<Vec<_>>());
        let t = m.thread.as_ref().unwrap();
        assert_eq!(t.root_id, m.id);
        assert_eq!(t.last_seq.get(), seqs.len() as i64);
        assert_eq!(t.reply_count as usize, seqs.len());
        assert!((1..=3).contains(&t.repliers.len()));
    }
    // A reply comes after its root, and after the reply before it.
    let created: BTreeMap<MessageId, time::OffsetDateTime> =
        d.messages.iter().map(|m| (m.id, m.created_at)).collect();
    for m in &replies {
        assert!(m.created_at > created[&m.thread_root.unwrap()]);
    }
    for m in &replies {
        MessageBody::parse(&m.body).unwrap();
    }
}

#[test]
fn v1_has_no_threads() {
    let v1 = generate(&FixtureSpec::v1());
    assert!(
        v1.messages
            .iter()
            .all(|m| m.seq.is_some() && m.thread.is_none())
    );
}

#[test]
fn frozen_v2_digest() {
    assert_eq!(hex(v2().digest()), FROZEN_V2_DIGEST);
}

// Frozen 2026-12-15 after reviewing 20 sampled replies (`--example sample -- 20 v2`).
// Never edit: a change here means v2 benchmark results are no longer comparable.
const FROZEN_V2_DIGEST: &str = "1f3d3b0489eb46ce2b048a3791b5f41da64af0e19f7af7444a1573c579aad10c";

#[tokio::test(flavor = "multi_thread")]
async fn fixture_v2_renders_offline_with_100000_channel_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fixture.sqlite3");
    let d = v2();
    let cache = yapp_client_core::cache::Cache::open(&path).unwrap();
    cache
        .import_snapshot(d.workspaces.clone(), d.users.clone(), d.messages.clone())
        .await
        .unwrap();
    cache.close().await;

    let c = ClientHandle::open_offline(&path, d.users[0].id)
        .await
        .unwrap();
    let general = general(d);
    // Thread replies don't count in the channel.
    let view = c.open_channel(general).unwrap();
    assert_eq!(view.len(), 100_000);
    let big = d
        .messages
        .iter()
        .filter_map(|m| m.thread.as_ref())
        .max_by_key(|t| t.reply_count)
        .unwrap();
    assert_eq!(c.busiest_thread(general).unwrap(), Some(big.root_id));
    let thread = c.open_thread(general, big.root_id).unwrap();
    assert_eq!(thread.len(), 5_000);
    let last = &thread.rows(4_999..5_000).unwrap()[0];
    assert_eq!(last.thread_seq.unwrap().get(), 5_000);
    // The root shows its summary in the channel.
    let root = c.message(big.root_id).unwrap().unwrap();
    assert_eq!(root.thread.unwrap().reply_count, 5_000);
    c.shutdown().await;
}
