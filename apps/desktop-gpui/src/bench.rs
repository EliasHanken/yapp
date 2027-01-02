//! Benchmark modes (docs/benchmarks/README.md). Results go to `YAPP_BENCH_OUT` as JSON
//! with top-level numeric fields, which `yapp-bench` collects per run, and for
//! `--bench-switch` a `switches` list with every switch's channels and times.
//! `--bench-thread` opens the open channel's busiest cached thread (fixture v2:
//! `general`'s 5,000 replies) again and again. `--bench-moves` ([`moves`]) needs the feature
//! `drawing-bench`.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use std::time::Duration;

use gpui::{
    App, Bounds, Context, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId,
    Pixels, Style, Window, px,
};
use yapp_client_core::cache::MessageView;
use yapp_domain::ChannelId;

use crate::shell::{Shell, when_painted};

#[cfg(any(test, feature = "drawing-bench"))]
mod moves;

/// Scroll speed and duration for `--bench-scroll`.
pub const SCROLL_PX_PER_S: f64 = 3000.0;
pub const SCROLL_SECONDS: f64 = 20.0;
/// Channel count and switch count for `--bench-switch`.
pub const SWITCH_CHANNELS: usize = 10;
pub const SWITCHES: usize = 200;
/// How many times `--bench-thread` opens the thread.
pub const THREAD_OPENS: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Scroll,
    Switch,
    Thread,
    #[cfg(any(test, feature = "drawing-bench"))]
    Moves,
}

impl Mode {
    pub fn from_args(args: impl IntoIterator<Item = String>) -> Option<Mode> {
        args.into_iter().find_map(|a| match a.as_str() {
            "--bench-scroll" => Some(Mode::Scroll),
            "--bench-switch" => Some(Mode::Switch),
            "--bench-thread" => Some(Mode::Thread),
            #[cfg(any(test, feature = "drawing-bench"))]
            "--bench-moves" => Some(Mode::Moves),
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

/// Output format. 2: `--bench-switch` adds `switches`.
const SCHEMA: u32 = 2;

/// Write a result object. `fields` are top-level numeric metrics; `extra` holds
/// anything else (the `switches` list).
pub fn write(
    mode: Mode,
    fields: &[(String, f64)],
    extra: serde_json::Map<String, serde_json::Value>,
) -> std::io::Result<()> {
    let mut obj = serde_json::Map::new();
    obj.insert("schema".into(), SCHEMA.into());
    obj.insert("toolkit".into(), "gpui".into());
    obj.insert(
        "mode".into(),
        match mode {
            Mode::Scroll => "scroll",
            Mode::Switch => "switch",
            Mode::Thread => "thread",
            #[cfg(any(test, feature = "drawing-bench"))]
            Mode::Moves => "moves",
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
    obj.extend(extra);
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
        let now = Instant::now();
        self.0.set(Some(now));
        #[cfg(any(test, feature = "drawing-bench"))]
        moves::painted(now);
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
    /// Every channel's name, for the per-switch results.
    names: HashMap<ChannelId, String>,
    samples: Vec<SwitchSample>,
}

struct ThreadRun {
    root: MessageView,
    /// Open → end of the first paint showing it, and → the next frame boundary.
    painted_ms: Vec<f64>,
    next_frame_ms: Vec<f64>,
}

/// One switch of `--bench-switch`.
struct SwitchSample {
    /// The channel open before (none if nothing was).
    from: Option<ChannelId>,
    to: ChannelId,
    painted_ms: f64,
    next_frame_ms: f64,
}

/// The `switches` list of `YAPP_BENCH_OUT`, in order, with channels by name (or id if
/// unnamed). `yapp-bench` reports per-channel times from it.
fn switches_json(
    samples: &[SwitchSample],
    names: &HashMap<ChannelId, String>,
) -> serde_json::Value {
    let name = |id: ChannelId| names.get(&id).cloned().unwrap_or_else(|| id.to_string());
    samples
        .iter()
        .map(|s| {
            serde_json::json!({
                "from": s.from.map(name).unwrap_or_default(),
                "to": name(s.to),
                "painted_ms": s.painted_ms,
                "next_frame_ms": s.next_frame_ms,
            })
        })
        .collect()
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
                let all: Vec<_> = self
                    .client
                    .workspaces()
                    .unwrap_or_default()
                    .into_iter()
                    .flat_map(|w| w.channels)
                    .collect();
                let channels: Vec<ChannelId> = all
                    .iter()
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
                    names: all.into_iter().map(|c| (c.id, c.name)).collect(),
                    samples: Vec::with_capacity(SWITCHES),
                };
                self.switch_step(run, window, cx);
            }
            Mode::Thread => {
                let root = self
                    .channel
                    .and_then(|channel| self.client.busiest_thread(channel).ok().flatten())
                    .and_then(|root| self.client.message(root).ok().flatten());
                let Some(root) = root else {
                    fail("--bench-thread needs a fixture with threads (spec v2)");
                };
                let run = ThreadRun {
                    root,
                    painted_ms: Vec::with_capacity(THREAD_OPENS),
                    next_frame_ms: Vec::with_capacity(THREAD_OPENS),
                };
                self.thread_step(run, window, cx);
            }
            #[cfg(any(test, feature = "drawing-bench"))]
            Mode::Moves => self.bench_moves(window, cx),
        }
    }

    /// One open of `--bench-thread`: close the thread if it's open, open it again, and
    /// record open → end of the first paint after it, and → the next frame boundary.
    fn thread_step(&mut self, run: ThreadRun, window: &mut Window, cx: &mut Context<Self>) {
        let done = run.painted_ms.len();
        if done == THREAD_OPENS {
            let (Some(p), Some(n)) = (summarize(&run.painted_ms), summarize(&run.next_frame_ms))
            else {
                fail("no thread opens recorded");
            };
            let mut fields = summary_fields("painted_", &p);
            fields.extend(summary_fields("next_frame_", &n));
            if let Some(count) = run.root.thread.as_ref().map(|t| t.reply_count) {
                fields.push(("replies".into(), f64::from(count)));
            }
            if let Some(r) = window.refresh_interval(cx) {
                fields.push(("refresh_hz".into(), 1.0 / r.as_secs_f64()));
            }
            finish(Mode::Thread, &fields, serde_json::Map::new(), cx);
            return;
        }
        eprintln!("yapp-gpui bench: thread open {}/{THREAD_OPENS}", done + 1);
        if self.thread.is_some() {
            self.close_thread(window, cx);
        }
        let t0 = Instant::now();
        self.open_thread(&run.root, window, cx);
        let this = cx.entity().downgrade();
        when_painted(
            window,
            self.probe.clone(),
            t0,
            move |painted_at, window, cx| {
                let mut run = run;
                run.painted_ms.push(ms(painted_at - t0));
                run.next_frame_ms.push(ms(Instant::now() - t0));
                let _ = this.update(cx, |s, cx| s.thread_step(run, window, cx));
            },
        );
    }

    fn schedule_scroll(&mut self, run: ScrollRun, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        window.on_next_frame(move |window, cx| {
            let _ = this.update(cx, |s, cx| s.scroll_tick(run, window, cx));
        });
    }

    /// Scroll `dist` pixels up, into history.
    pub(crate) fn scroll_for_bench(&mut self, dist: f64, cx: &mut Context<Self>) {
        if let Some(list) = &self.list {
            list.state.scroll_by(px(-(dist as f32)));
        }
        cx.notify();
    }

    /// One frame of `--bench-scroll`: record the interval since the previous frame
    /// callback and scroll up (into history) by speed × elapsed time.
    fn scroll_tick(&mut self, mut run: ScrollRun, window: &mut Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        let dt = now - run.last;
        run.intervals_ms.push(ms(dt));
        let dist = SCROLL_PX_PER_S * dt.as_secs_f64();
        self.scroll_for_bench(dist, cx);
        run.scrolled_px += dist;
        run.last = now;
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
        finish(Mode::Scroll, &fields, serde_json::Map::new(), cx);
    }

    /// One channel switch of `--bench-switch`: dispatch, then wait for the first frame
    /// painted after it, and record dispatch → end of that paint (`painted_*`) and
    /// dispatch → the next frame boundary (`next_frame_*`), with the channels.
    fn switch_step(&mut self, run: SwitchRun, window: &mut Window, cx: &mut Context<Self>) {
        let done = run.samples.len();
        if done == SWITCHES {
            let painted: Vec<f64> = run.samples.iter().map(|s| s.painted_ms).collect();
            let next_frame: Vec<f64> = run.samples.iter().map(|s| s.next_frame_ms).collect();
            let (Some(p), Some(n)) = (summarize(&painted), summarize(&next_frame)) else {
                fail("no switches recorded");
            };
            let mut fields = summary_fields("painted_", &p);
            fields.extend(summary_fields("next_frame_", &n));
            fields.push(("channels".into(), run.channels.len() as f64));
            if let Some(r) = window.refresh_interval(cx) {
                fields.push(("refresh_hz".into(), 1.0 / r.as_secs_f64()));
            }
            let mut extra = serde_json::Map::new();
            extra.insert("switches".into(), switches_json(&run.samples, &run.names));
            finish(Mode::Switch, &fields, extra, cx);
            return;
        }
        // Start at the second channel so the first switch leaves the initial one.
        let target = run.channels[(done + 1) % run.channels.len()];
        let from = self.channel;
        // Progress on stderr, which `yapp-bench` keeps: a stalled run shows where it stopped.
        eprintln!(
            "yapp-gpui bench: switch {}/{SWITCHES} into {}",
            done + 1,
            run.names.get(&target).map_or("?", String::as_str)
        );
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
                run.samples.push(SwitchSample {
                    from,
                    to: target,
                    painted_ms: ms(painted_at - t0),
                    next_frame_ms: ms(now - t0),
                });
                let _ = this.update(cx, |s, cx| s.switch_step(run, window, cx));
            },
        );
    }
}

fn finish(
    mode: Mode,
    fields: &[(String, f64)],
    extra: serde_json::Map<String, serde_json::Value>,
    cx: &mut App,
) {
    if let Err(e) = write(mode, fields, extra) {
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
    fn switches_are_written_one_by_one_with_channel_names() {
        let (general, design, gone) = (ChannelId::new(), ChannelId::new(), ChannelId::new());
        let names = HashMap::from([(general, "general".to_owned()), (design, "design".into())]);
        let sample = |from, to, painted_ms| SwitchSample {
            from,
            to,
            painted_ms,
            next_frame_ms: painted_ms + 1.5,
        };
        let json = switches_json(
            &[
                sample(Some(design), general, 41.0),
                sample(Some(general), design, 3.0),
                sample(None, gone, 2.0),
            ],
            &names,
        );
        assert_eq!(
            json,
            serde_json::json!([
                {"from": "design", "to": "general", "painted_ms": 41.0, "next_frame_ms": 42.5},
                {"from": "general", "to": "design", "painted_ms": 3.0, "next_frame_ms": 4.5},
                {"from": "", "to": gone.to_string(), "painted_ms": 2.0, "next_frame_ms": 3.5},
            ])
        );
    }

    #[test]
    fn modes_from_flags() {
        let a = |v: &[&str]| Mode::from_args(v.iter().map(|s| s.to_string()));
        assert_eq!(a(&["yapp-gpui", "--bench-scroll"]), Some(Mode::Scroll));
        assert_eq!(a(&["yapp-gpui", "--bench-switch"]), Some(Mode::Switch));
        assert_eq!(a(&["yapp-gpui", "--bench-thread"]), Some(Mode::Thread));
        assert_eq!(a(&["yapp-gpui", "--bench-moves"]), Some(Mode::Moves));
        assert_eq!(a(&["yapp-gpui"]), None);
    }
}
