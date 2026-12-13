//! Exact latency percentiles. Runs record at most a few million samples, so every
//! sample is kept (no histogram bucketing error).

use serde::Serialize;

#[derive(Default, Clone)]
pub struct Latencies {
    us: Vec<u64>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Summary {
    pub n: usize,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub max_ms: f64,
}

impl Latencies {
    pub fn record_us(&mut self, us: u64) {
        self.us.push(us);
    }

    pub fn merge(&mut self, other: Latencies) {
        self.us.extend(other.us);
    }

    pub fn len(&self) -> usize {
        self.us.len()
    }

    pub fn is_empty(&self) -> bool {
        self.us.is_empty()
    }

    /// Nearest-rank percentiles, as in `yapp-bench` and the desktop prototypes.
    pub fn summary(&self) -> Option<Summary> {
        if self.us.is_empty() {
            return None;
        }
        let mut s = self.us.clone();
        s.sort_unstable();
        let rank = |p: f64| {
            let k = ((p / 100.0) * s.len() as f64).ceil() as usize;
            s[k.clamp(1, s.len()) - 1] as f64 / 1000.0
        };
        Some(Summary {
            n: s.len(),
            p50_ms: rank(50.0),
            p95_ms: rank(95.0),
            p99_ms: rank(99.0),
            max_ms: s[s.len() - 1] as f64 / 1000.0,
        })
    }
}
