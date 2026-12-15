#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::OnceLock;

use yapp_client_core::{ClientHandle, ConnectionState};
use yapp_domain::MessageBody;
use yapp_fixtures::{FixtureData, FixtureSpec, generate};

/// Generated once per test binary: v1 is ~122k messages.
fn v1() -> &'static FixtureData {
    static DATA: OnceLock<FixtureData> = OnceLock::new();
    DATA.get_or_init(|| generate(&FixtureSpec::v1()))
}

fn hex(d: [u8; 32]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

fn share(pred: impl Fn(&str) -> bool) -> f64 {
    let msgs = &v1().messages;
    msgs.iter().filter(|m| pred(&m.body)).count() as f64 * 100.0 / msgs.len() as f64
}

fn has(body: &str, ranges: &[(u32, u32)]) -> bool {
    body.chars().any(|c| {
        ranges
            .iter()
            .any(|(lo, hi)| (*lo..=*hi).contains(&(c as u32)))
    })
}

#[test]
fn same_seed_same_digest() {
    let again = generate(&FixtureSpec::v1());
    assert_eq!(v1().digest(), again.digest());
    let mut other = FixtureSpec::v1();
    other.seed ^= 1;
    other.scale_for_tests(0.01);
    let mut small = FixtureSpec::v1();
    small.scale_for_tests(0.01);
    assert_ne!(
        generate(&small).digest(),
        generate(&other).digest(),
        "seed matters"
    );
}

#[test]
fn spec_counts_match() {
    let d = v1();
    let spec = FixtureSpec::v1();
    assert_eq!(spec.seed, 0x5941_5050);
    assert_eq!(d.users.len(), 50);
    assert_eq!(d.workspaces.len(), 2);
    let channels: Vec<_> = d.workspaces.iter().flat_map(|w| &w.channels).collect();
    assert_eq!(channels.len(), 12);
    let count = |name: &str| {
        let ch = channels.iter().find(|c| c.name == name).unwrap();
        d.messages.iter().filter(|m| m.channel_id == ch.id).count()
    };
    assert_eq!(count("general"), 100_000);
    let mut sizes: Vec<usize> = channels.iter().map(|c| count(&c.name)).collect();
    sizes.sort_unstable();
    assert_eq!(sizes[0], 0, "one empty channel");
    assert!(sizes[1..11].iter().all(|n| *n == 2_000));
    assert_eq!(d.messages.len(), 120_000);
    // Seqs are 1..=n per channel and latest_seq matches.
    for ch in &channels {
        let seqs: Vec<i64> = d
            .messages
            .iter()
            .filter(|m| m.channel_id == ch.id)
            .filter_map(|m| m.seq.map(|s| s.get()))
            .collect();
        assert_eq!(seqs, (1..=seqs.len() as i64).collect::<Vec<_>>());
        assert_eq!(ch.latest_seq.get(), seqs.len() as i64);
    }

    let emoji = share(|b| has(b, &[(0x1F300, 0x1FAFF), (0x1F1E6, 0x1F1FF)]));
    let cjk = share(|b| has(b, &[(0x4E00, 0x9FFF), (0x3040, 0x30FF)]));
    let rtl = share(|b| has(b, &[(0x0590, 0x05FF), (0x0600, 0x06FF)]));
    let combining = share(|b| has(b, &[(0x0300, 0x036F)]));
    let markup = share(|b| b.contains("<script>") || b.contains("onerror="));
    let max4000 = share(|b| b.chars().count() == 4000);
    for (name, got, want) in [
        ("emoji", emoji, 15.0),
        ("cjk", cjk, 5.0),
        ("rtl", rtl, 3.0),
        ("combining", combining, 2.0),
        ("markup", markup, 1.0),
        ("exactly 4000", max4000, 2.0),
    ] {
        assert!((got - want).abs() <= 0.5, "{name}: {got:.2}% vs {want}%");
    }
    // Author runs of 1..=6 and gaps of 5 s..=2 h within a channel.
    let general = channels.iter().find(|c| c.name == "general").unwrap().id;
    let g: Vec<_> = d
        .messages
        .iter()
        .filter(|m| m.channel_id == general)
        .collect();
    let mut run = 1;
    let mut max_run = 1;
    for w in g.windows(2) {
        let gap = (w[1].created_at - w[0].created_at).whole_seconds();
        assert!((5..=7200).contains(&gap), "gap {gap}");
        if w[1].author.id == w[0].author.id {
            run += 1
        } else {
            run = 1
        }
        max_run = max_run.max(run);
    }
    assert!(
        max_run >= 6,
        "runs reach 6 (adjacent runs may merge): {max_run}"
    );
    assert!(
        g.last().unwrap().created_at.date() > g[0].created_at.date(),
        "crosses days"
    );
}

#[test]
fn all_bodies_valid() {
    for m in &v1().messages {
        let parsed = MessageBody::parse(&m.body).unwrap_or_else(|e| panic!("seq {:?}: {e}", m.seq));
        assert_eq!(parsed.as_str(), m.body, "bodies are already normalized");
    }
}

#[test]
fn frozen_v1_digest() {
    assert_eq!(hex(v1().digest()), FROZEN_V1_DIGEST);
}

// Frozen 2026-12-13 after reviewing 20 sampled bodies (`--example sample`). Never edit:
// a change here means v1 benchmark results are no longer comparable.
const FROZEN_V1_DIGEST: &str = "acd1c1486215149a531f448b3c52b8b37402c8b2dcde9544cf0b633f8311991f";

#[tokio::test(flavor = "multi_thread")]
async fn open_offline_renders_fixture_without_network() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fixture.sqlite3");
    let d = v1();
    let cache = yapp_client_core::cache::Cache::open(&path).unwrap();
    cache
        .import_snapshot(d.workspaces.clone(), d.users.clone(), d.messages.clone())
        .await
        .unwrap();
    cache.close().await;

    let viewer = d.users[0].id;
    let c = ClientHandle::open_offline(&path, viewer).await.unwrap();
    assert_eq!(c.user().id, viewer);
    let general = c
        .workspaces()
        .unwrap()
        .iter()
        .flat_map(|w| w.channels.clone())
        .find(|ch| ch.name == "general")
        .unwrap();
    let view = c.open_channel(general.id).unwrap();
    assert_eq!(view.len(), 100_000);
    assert_eq!(
        view.rows(99_999..100_000).unwrap()[0].seq.unwrap().get(),
        100_000
    );
    assert!(matches!(c.connection(), ConnectionState::Offline { .. }));
    // Sends stay pending: nothing tries to reach a server.
    c.send_message(general.id, "offline").await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let view = c.open_channel(general.id).unwrap();
    let last = &view.rows(100_000..100_001).unwrap()[0];
    assert_eq!(last.state, yapp_client_core::cache::DeliveryState::Pending);
    c.shutdown().await;
}
