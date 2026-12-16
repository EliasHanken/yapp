//! Channel switches one by one: which channel a switch went into, from where, and how
//! long it took, so a slow channel stands out instead of hiding in the overall p95.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

/// One switch as the app's `--bench-switch` records it in `YAPP_BENCH_OUT` (`switches`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Switch {
    pub from: String,
    pub to: String,
    /// Dispatch → end of the first paint showing `to`.
    pub painted_ms: f64,
    /// Dispatch → the next frame callback after that paint.
    pub next_frame_ms: f64,
}

/// The `switches` list of an app's benchmark output; empty if it has none (scroll
/// mode, or an app from before schema 2).
pub fn from_bench_out(json: &serde_json::Value) -> Result<Vec<Switch>> {
    match json.get("switches") {
        None => Ok(Vec::new()),
        Some(list) => Vec::<Switch>::deserialize(list).context("`switches` in YAPP_BENCH_OUT"),
    }
}

/// Nearest-rank percentiles, the same definition as the app's own summary.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Percentiles {
    pub n: usize,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub max_ms: f64,
}

pub fn percentiles(values: &[f64]) -> Option<Percentiles> {
    let mut v: Vec<f64> = values.iter().copied().filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    let n = v.len();
    let rank = |p: f64| v[((p * n as f64).ceil() as usize).clamp(1, n) - 1];
    Some(Percentiles {
        n,
        p50_ms: rank(0.50),
        p95_ms: rank(0.95),
        max_ms: v[n - 1],
    })
}

/// Every switch into one channel.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChannelSwitches {
    /// How many of the switches came from each channel.
    pub from: BTreeMap<String, usize>,
    pub painted: Percentiles,
    pub next_frame: Percentiles,
}

/// Switches grouped by the channel switched into.
pub fn by_channel<'a>(
    switches: impl IntoIterator<Item = &'a Switch>,
) -> BTreeMap<String, ChannelSwitches> {
    #[derive(Default)]
    struct Acc {
        from: BTreeMap<String, usize>,
        painted: Vec<f64>,
        next_frame: Vec<f64>,
    }
    let mut acc: BTreeMap<&str, Acc> = BTreeMap::new();
    for s in switches {
        let a = acc.entry(&s.to).or_default();
        *a.from.entry(s.from.clone()).or_default() += 1;
        a.painted.push(s.painted_ms);
        a.next_frame.push(s.next_frame_ms);
    }
    acc.into_iter()
        .filter_map(|(to, a)| {
            Some((
                to.to_owned(),
                ChannelSwitches {
                    painted: percentiles(&a.painted)?,
                    next_frame: percentiles(&a.next_frame)?,
                    from: a.from,
                },
            ))
        })
        .collect()
}

/// A Markdown table, slowest target (painted p95) first; empty without switches.
pub fn table(by: &BTreeMap<String, ChannelSwitches>) -> String {
    if by.is_empty() {
        return String::new();
    }
    let mut rows: Vec<(&String, &ChannelSwitches)> = by.iter().collect();
    rows.sort_by(|a, b| {
        b.1.painted
            .p95_ms
            .total_cmp(&a.1.painted.p95_ms)
            .then(a.0.cmp(b.0))
    });
    let mut t = String::from(
        "| to | from | n | painted p50 | painted p95 | painted max | next frame p95 |\n\
         |---|---|---|---|---|---|---|\n",
    );
    for (to, c) in rows {
        let from: Vec<&str> = c.from.keys().map(String::as_str).collect();
        let _ = writeln!(
            t,
            "| {to} | {} | {} | {:.1} | {:.1} | {:.1} | {:.1} |",
            from.join(", "),
            c.painted.n,
            c.painted.p50_ms,
            c.painted.p95_ms,
            c.painted.max_ms,
            c.next_frame.p95_ms,
        );
    }
    t
}
