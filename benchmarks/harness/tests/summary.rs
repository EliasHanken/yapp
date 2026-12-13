#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use yapp_bench::stats::summarize_runs;

fn run(ms: f64) -> BTreeMap<String, f64> {
    BTreeMap::from([("interactive_ms".to_string(), ms)])
}

#[test]
fn warm_summary_excludes_the_warmup_runs() {
    // Run 1 is the slow first launch of a fresh binary; "warm" is runs 2..=11.
    let runs: Vec<_> = [
        900.0, 100.0, 101.0, 102.0, 103.0, 104.0, 105.0, 106.0, 107.0, 108.0, 109.0,
    ]
    .into_iter()
    .map(run)
    .collect();
    let s = summarize_runs(&runs, 1);
    let warm = s["interactive_ms"];
    assert_eq!((warm.n, warm.max, warm.median), (10, 109.0, 104.5));
    // With no warm-up, everything counts (cold launches are single runs).
    assert_eq!(summarize_runs(&runs, 0)["interactive_ms"].max, 900.0);
    // Never summarise nothing: with fewer runs than the warm-up, all runs count.
    assert_eq!(summarize_runs(&runs[..1], 1)["interactive_ms"].n, 1);
}
