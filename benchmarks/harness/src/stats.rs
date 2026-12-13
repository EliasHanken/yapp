//! Summary statistics over repeated runs.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Stats {
    pub median: f64,
    /// Nearest-rank 95th percentile (with 11 runs this is the maximum).
    pub p95: f64,
    pub min: f64,
    pub max: f64,
    pub n: usize,
}

pub fn summarize(values: &[f64]) -> Option<Stats> {
    let mut v: Vec<f64> = values.iter().copied().filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    let n = v.len();
    let median = if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    };
    let rank = ((0.95 * n as f64).ceil() as usize).clamp(1, n);
    Some(Stats {
        median,
        p95: v[rank - 1],
        min: v[0],
        max: v[n - 1],
        n,
    })
}

/// Per-metric summary over runs, skipping the first `warmup` runs (docs/benchmarks
/// README: "warm" is the median of runs 2–11). If there are no more runs than the
/// warm-up, every run counts, so a single cold run is still summarised.
pub fn summarize_runs(
    runs: &[std::collections::BTreeMap<String, f64>],
    warmup: usize,
) -> std::collections::BTreeMap<String, Stats> {
    let counted = if runs.len() > warmup {
        &runs[warmup..]
    } else {
        runs
    };
    let mut keys: Vec<&String> = counted.iter().flat_map(|r| r.keys()).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .filter_map(|k| {
            let values: Vec<f64> = counted.iter().filter_map(|r| r.get(k).copied()).collect();
            summarize(&values).map(|s| (k.clone(), s))
        })
        .collect()
}
