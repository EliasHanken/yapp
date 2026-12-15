#![allow(clippy::unwrap_used)]

use serde_json::json;
use yapp_bench::switches::{Switch, by_channel, from_bench_out, percentiles, table};

fn sw(from: &str, to: &str, painted_ms: f64) -> Switch {
    Switch {
        from: from.into(),
        to: to.into(),
        painted_ms,
        next_frame_ms: painted_ms + 1.0,
    }
}

#[test]
fn switches_are_read_from_the_apps_output() {
    let out = json!({
        "schema": 2,
        "painted_p95_ms": 4.0,
        "switches": [
            {"from": "events", "to": "general", "painted_ms": 41.5, "next_frame_ms": 43.0},
            {"from": "general", "to": "development", "painted_ms": 3.0, "next_frame_ms": 4.0}
        ]
    });
    let s = from_bench_out(&out).unwrap();
    assert_eq!(s.len(), 2);
    assert_eq!(
        s[0],
        Switch {
            from: "events".into(),
            to: "general".into(),
            painted_ms: 41.5,
            next_frame_ms: 43.0
        }
    );
    // Older apps (schema 1) and scroll mode write no `switches`: nothing, not an error.
    assert!(
        from_bench_out(&json!({"painted_p95_ms": 4.0}))
            .unwrap()
            .is_empty()
    );
    // A malformed list is an error rather than silently dropped samples.
    assert!(from_bench_out(&json!({"switches": [{"to": "general"}]})).is_err());
    assert!(from_bench_out(&json!({"switches": 3})).is_err());
}

#[test]
fn nearest_rank_percentiles() {
    let v: Vec<f64> = (1..=20).map(f64::from).collect();
    let p = percentiles(&v).unwrap();
    // Same nearest-rank definition as the app's summary: p50 of 1..=20 is 10, p95 is 19.
    assert_eq!((p.n, p.p50_ms, p.p95_ms, p.max_ms), (20, 10.0, 19.0, 20.0));
    assert_eq!(percentiles(&[7.0]).unwrap().p95_ms, 7.0);
    assert!(percentiles(&[]).is_none());
    assert!(percentiles(&[f64::NAN]).is_none());
}

#[test]
fn per_channel_stats_group_by_target_and_count_sources() {
    let mut samples = Vec::new();
    for i in 0..20 {
        samples.push(sw("events", "general", 40.0 + f64::from(i % 4)));
        samples.push(sw("general", "development", 3.0));
    }
    samples.push(sw("lobby", "general", 10.0));
    let by = by_channel(&samples);
    assert_eq!(
        by.keys().collect::<Vec<_>>(),
        vec!["development", "general"]
    );
    let g = &by["general"];
    assert_eq!(g.painted.n, 21);
    assert_eq!(g.painted.max_ms, 43.0);
    assert_eq!(g.painted.p50_ms, 41.0);
    assert_eq!(g.next_frame.max_ms, 44.0);
    assert_eq!(g.from.get("events"), Some(&20));
    assert_eq!(g.from.get("lobby"), Some(&1));
    assert_eq!(by["development"].from.get("general"), Some(&20));
    assert_eq!(by["development"].painted.p95_ms, 3.0);
}

#[test]
fn the_table_puts_the_slowest_target_first() {
    let samples = [
        sw("general", "development", 3.0),
        sw("events", "general", 42.0),
        sw("development", "design", 2.5),
    ];
    let t = table(&by_channel(&samples));
    let lines: Vec<&str> = t.lines().collect();
    assert!(lines[0].starts_with("| to "), "{t}");
    assert!(lines[2].starts_with("| general | events "), "{t}");
    assert!(lines[2].contains("42.0"), "{t}");
    assert!(lines[3].starts_with("| development | general "), "{t}");
    assert_eq!(lines.len(), 5, "{t}");
    assert!(table(&by_channel(&[])).is_empty());
}
