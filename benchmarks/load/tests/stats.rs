#![allow(clippy::unwrap_used)]

use yapp_load::stats::Latencies;

#[test]
fn latency_histogram_percentiles() {
    let mut l = Latencies::default();
    for us in 1..=1000u64 {
        l.record_us(us);
    }
    let s = l.summary().unwrap();
    assert_eq!(
        (s.n, s.p50_ms, s.p95_ms, s.p99_ms, s.max_ms),
        (1000, 0.5, 0.95, 0.99, 1.0)
    );
    assert!(Latencies::default().summary().is_none());

    // Merging keeps every sample (per-connection recorders are merged at the end).
    let mut a = Latencies::default();
    a.record_us(10_000);
    let mut b = Latencies::default();
    b.record_us(30_000);
    b.record_us(20_000);
    a.merge(b);
    let s = a.summary().unwrap();
    assert_eq!((s.n, s.p50_ms, s.max_ms), (3, 20.0, 30.0));
}
