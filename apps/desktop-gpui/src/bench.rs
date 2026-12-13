//! Benchmark modes (docs/benchmarks/README.md). Results go to `YAPP_BENCH_OUT` as JSON
//! with top-level numeric fields, which `yapp-bench` collects per run.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use std::time::Duration;

use gpui::{
    App, Bounds, Context, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId,
    Pixels, Style, Window, px,
};
use yapp_domain::ChannelId;

use crate::shell::{Shell, when_painted};

/// Scroll speed and duration for `--bench-scroll`.
pub const SCROLL_PX_PER_S: f64 = 3000.0;
pub const SCROLL_SECONDS: f64 = 20.0;
/// Channel count and switch count for `--bench-switch`.
pub const SWITCH_CHANNELS: usize = 10;
pub const SWITCHES: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Scroll,
    Switch,
}

impl Mode {
    pub fn from_args(args: impl IntoIterator<Item = String>) -> Option<Mode> {
        args.into_iter().find_map(|a| match a.as_str() {
            "--bench-scroll" => Some(Mode::Scroll),
            "--bench-switch" => Some(Mode::Switch),
            _ => None,
        })
    }
}

#[derive(Debug, PartialEq)]
pub struct Summary {
    pub n: usize,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
    pub over_16_7: usize,
    pub over_33_4: usize,
}

/// Nearest-rank percentiles (same definition as `yapp-bench`'s `stats`).
pub fn summarize(samples_ms: &[f64]) -> Option<Summary> {
    if samples_ms.is_empty() {
        return None;
    }
    let mut s = samples_ms.to_vec();
    s.sort_by(f64::total_cmp);
    let rank = |p: f64| {
        let k = ((p / 100.0) * s.len() as f64).ceil() as usize;
        s[k.clamp(1, s.len()) - 1]
    };
    Some(Summary {
        n: s.len(),
        p50: rank(50.0),
        p95: rank(95.0),
        p99: rank(99.0),
        max: s[s.len() - 1],
        over_16_7: s.iter().filter(|x| **x > 16.7).count(),
        over_33_4: s.iter().filter(|x| **x > 33.4).count(),
    })
}

pub fn out_path() -> Option<PathBuf> {
    std::env::var_os("YAPP_BENCH_OUT").map(PathBuf::from)
}

/// Write a result object. `fields` are top-level numeric metrics.
pub fn write(mode: Mode, fields: &[(String, f64)]) -> std::io::Result<()> {
    let mut obj = serde_json::Map::new();
    obj.insert("schema".into(), 1.into());
    obj.insert("toolkit".into(), "gpui".into());
    obj.insert(
        "mode".into(),
        match mode {
            Mode::Scroll => "scroll",
            Mode::Switch => "switch",
        }
        .into(),
    );
    obj.insert(
        "shaders".into(),
        if cfg!(feature = "runtime-shaders") {
            "runtime"
        } else {
            "precompiled"
        }
        .into(),
    );
    obj.insert(
        "profile".into(),
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
        .into(),
    );
    for (k, v) in fields {
        if let Some(n) = serde_json::Number::from_f64(*v) {
            obj.insert(k.clone(), n.into());
        }
    }
    let text = serde_json::to_string_pretty(&serde_json::Value::Object(obj))?;
    match out_path() {
        Some(p) => std::fs::write(p, text),
        None => {
            println!("{text}");
            Ok(())
        }
    }
}

pub fn summary_fields(prefix: &str, s: &Summary) -> Vec<(String, f64)> {
    vec![
        (format!("{prefix}n"), s.n as f64),
        (format!("{prefix}p50_ms"), s.p50),
        (format!("{prefix}p95_ms"), s.p95),
        (format!("{prefix}p99_ms"), s.p99),
        (format!("{prefix}max_ms"), s.max),
        (format!("{prefix}over_16_7"), s.over_16_7 as f64),
        (format!("{prefix}over_33_4"), s.over_33_4 as f64),
    ]
}

/// An invisible element that records when it is painted. Placed last in the root so
/// its paint marks the end of the frame's paint pass; `present()` follows directly.
pub struct PaintProbe(pub Rc<Cell<Option<Instant>>>);

impl Element for PaintProbe {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (window.request_layout(Style::default(), [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
        self.0.set(Some(Instant::now()));
    }
}

struct ScrollRun {
    start: Instant,
    last: Instant,
    intervals_ms: Vec<f64>,
    scrolled_px: f64,
    start_item: usize,
}

struct SwitchRun {
    channels: Vec<ChannelId>,
    done: usize,
    painted_ms: Vec<f64>,
    next_frame_ms: Vec<f64>,
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

impl Shell {
    pub(crate) fn start_bench(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        match mode {
            Mode::Scroll => {
                let now = Instant::now();
                let start_item = self
                    .list
                    .as_ref()
                    .map_or(0, |l| l.state.logical_scroll_top().item_ix);
                let run = ScrollRun {
                    start: now,
                    last: now,
                    intervals_ms: Vec::new(),
                    scrolled_px: 0.0,
                    start_item,
                };
                self.schedule_scroll(run, window, cx);
            }
            Mode::Switch => {
                let channels: Vec<ChannelId> = self
                    .client
                    .as_ref()
                    .and_then(|c| c.workspaces().ok())
                    .unwrap_or_default()
                    .into_iter()
                    .flat_map(|w| w.channels)
                    .filter(|c| c.latest_seq.get() > 0)
                    .map(|c| c.id)
                    .take(SWITCH_CHANNELS)
                    .collect();
                if channels.len() < SWITCH_CHANNELS {
                    fail(&format!(
                        "--bench-switch needs {SWITCH_CHANNELS} non-empty channels, found {}",
                        channels.len()
                    ));
                }
                let run = SwitchRun {
                    channels,
                    done: 0,
                    painted_ms: Vec::with_capacity(SWITCHES),
                    next_frame_ms: Vec::with_capacity(SWITCHES),
                };
                self.switch_step(run, window, cx);
            }
        }
    }

    fn schedule_scroll(&mut self, run: ScrollRun, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        window.on_next_frame(move |window, cx| {
            let _ = this.update(cx, |s, cx| s.scroll_tick(run, window, cx));
        });
    }

    /// One frame of `--bench-scroll`: record the interval since the previous frame
    /// callback and scroll up (into history) by speed × elapsed time.
    fn scroll_tick(&mut self, mut run: ScrollRun, window: &mut Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        let dt = now - run.last;
        run.intervals_ms.push(ms(dt));
        let dist = SCROLL_PX_PER_S * dt.as_secs_f64();
        if let Some(list) = &self.list {
            list.state.scroll_by(px(-(dist as f32)));
        }
        run.scrolled_px += dist;
        run.last = now;
        cx.notify();
        if (now - run.start).as_secs_f64() < SCROLL_SECONDS {
            self.schedule_scroll(run, window, cx);
            return;
        }
        let end_item = self
            .list
            .as_ref()
            .map_or(0, |l| l.state.logical_scroll_top().item_ix);
        let Some(s) = summarize(&run.intervals_ms) else {
            fail("no frames recorded");
        };
        let mut fields = summary_fields("frame_", &s);
        fields.push(("scrolled_px".into(), run.scrolled_px));
        fields.push((
            "rows_passed".into(),
            run.start_item.saturating_sub(end_item) as f64,
        ));
        fields.push(("duration_s".into(), (now - run.start).as_secs_f64()));
        if let Some(r) = window.refresh_interval(cx) {
            fields.push(("refresh_hz".into(), 1.0 / r.as_secs_f64()));
        }
        finish(Mode::Scroll, &fields, cx);
    }

    /// One channel switch of `--bench-switch`: dispatch, then wait for the first frame
    /// painted after it, and record dispatch → end of that paint (`painted_*`) and
    /// dispatch → the next frame boundary (`next_frame_*`).
    fn switch_step(&mut self, run: SwitchRun, window: &mut Window, cx: &mut Context<Self>) {
        if run.done == SWITCHES {
            let (Some(p), Some(n)) = (summarize(&run.painted_ms), summarize(&run.next_frame_ms))
            else {
                fail("no switches recorded");
            };
            let mut fields = summary_fields("painted_", &p);
            fields.extend(summary_fields("next_frame_", &n));
            fields.push(("channels".into(), run.channels.len() as f64));
            if let Some(r) = window.refresh_interval(cx) {
                fields.push(("refresh_hz".into(), 1.0 / r.as_secs_f64()));
            }
            finish(Mode::Switch, &fields, cx);
            return;
        }
        // Start at the second channel so the first switch leaves the initial one.
        let target = run.channels[(run.done + 1) % run.channels.len()];
        let t0 = Instant::now();
        self.select_channel(target, cx);
        let this = cx.entity().downgrade();
        when_painted(
            window,
            self.probe.clone(),
            t0,
            move |painted_at, window, cx| {
                let now = Instant::now();
                let mut run = run;
                run.painted_ms.push(ms(painted_at - t0));
                run.next_frame_ms.push(ms(now - t0));
                run.done += 1;
                let _ = this.update(cx, |s, cx| s.switch_step(run, window, cx));
            },
        );
    }
}

fn finish(mode: Mode, fields: &[(String, f64)], cx: &mut App) {
    if let Err(e) = write(mode, fields) {
        fail(&format!("writing YAPP_BENCH_OUT: {e}"));
    }
    cx.quit();
}

fn fail(msg: &str) -> ! {
    eprintln!("yapp-gpui bench: {msg}");
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_rank_percentiles_and_jank_counts() {
        let samples: Vec<f64> = (1..=100).map(f64::from).collect();
        let s = summarize(&samples).unwrap();
        assert_eq!(
            (s.n, s.p50, s.p95, s.p99, s.max),
            (100, 50.0, 95.0, 99.0, 100.0)
        );
        assert_eq!(s.over_16_7, 84); // 17..=100
        assert_eq!(s.over_33_4, 67); // 34..=100
        assert_eq!(summarize(&[]), None);
        assert_eq!(summarize(&[8.3]).unwrap().p99, 8.3);
    }

    #[test]
    fn modes_from_flags() {
        let a = |v: &[&str]| Mode::from_args(v.iter().map(|s| s.to_string()));
        assert_eq!(a(&["yapp-gpui", "--bench-scroll"]), Some(Mode::Scroll));
        assert_eq!(a(&["yapp-gpui", "--bench-switch"]), Some(Mode::Switch));
        assert_eq!(a(&["yapp-gpui"]), None);
    }
}
