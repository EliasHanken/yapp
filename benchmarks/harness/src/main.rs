//! `yapp-bench`: run a desktop app repeatedly and record startup, memory and idle CPU
//! (metric definitions: docs/benchmarks/README.md).

use std::collections::BTreeMap;
use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use serde::Serialize;
use yapp_bench::machine::{self, MachineInfo};
use yapp_bench::marks::parse_mark;
use yapp_bench::proc_tree::{self, Attribution};
use yapp_bench::stats::{Stats, summarize_runs};

#[derive(Parser)]
#[command(name = "yapp-bench", version, about = "YAPP benchmark harness")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Launch a desktop app N times and measure it.
    Desktop(Box<DesktopArgs>),
    /// Print the machine description as JSON.
    Machine,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum, Serialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Startup marks, memory after settling, idle CPU.
    Launch,
    /// App runs its scroll benchmark (`--bench-scroll`) and writes JSON to YAPP_BENCH_OUT.
    Scroll,
    /// App runs its channel-switch benchmark (`--bench-switch`).
    Switch,
}

#[derive(clap::Args)]
struct DesktopArgs {
    /// The app executable.
    #[arg(long)]
    app: PathBuf,
    /// Extra arguments, split on whitespace.
    #[arg(long, default_value = "")]
    app_args: String,
    /// Fixture cache database passed as YAPP_FIXTURE.
    #[arg(long)]
    fixture: Option<PathBuf>,
    #[arg(long, value_enum, default_value_t = Mode::Launch)]
    mode: Mode,
    #[arg(long, default_value_t = 11)]
    runs: usize,
    /// Machine id from docs/benchmarks/README.md, e.g. mac-m5pro.
    #[arg(long)]
    machine: String,
    #[arg(long)]
    out: PathBuf,
    /// Count WebKit helper processes that appear after launch (WKWebView apps on macOS).
    #[arg(long)]
    webkit: bool,
    /// Wait after `interactive` before sampling memory.
    #[arg(long, default_value_t = 30)]
    mem_wait_s: u64,
    /// Settle time between the memory sample and the idle-CPU window.
    #[arg(long, default_value_t = 10)]
    settle_s: u64,
    /// Idle-CPU measurement window.
    #[arg(long, default_value_t = 60)]
    idle_s: u64,
    /// Runs excluded from the summary (still recorded in `runs`). Default: 1 for launch
    /// (warm = runs 2..N, docs/benchmarks/README.md), 0 for scroll and switch.
    #[arg(long)]
    warmup: Option<usize>,
    /// Give up on a run if `interactive` (launch) or exit (scroll/switch) takes longer.
    #[arg(long, default_value_t = 120)]
    timeout_s: u64,
}

#[derive(Serialize)]
struct Report {
    schema: u32,
    machine_id: String,
    machine: MachineInfo,
    app: AppInfo,
    runs: Vec<RunResult>,
    /// Leading runs left out of `summary`.
    summary_warmup_runs: usize,
    summary: BTreeMap<String, Stats>,
}

#[derive(Serialize)]
struct AppInfo {
    exe: String,
    args: Vec<String>,
    mode: Mode,
    fixture: Option<String>,
}

#[derive(Serialize)]
struct RunResult {
    run: usize,
    marks_ns: BTreeMap<String, u64>,
    metrics: BTreeMap<String, f64>,
    pids: Vec<u32>,
}

struct Running {
    child: Child,
    marks: mpsc::Receiver<(String, u64)>,
}

fn spawn(a: &DesktopArgs, extra: Option<&str>, bench_out: Option<&Path>) -> Result<Running> {
    let mut cmd = Command::new(&a.app);
    cmd.args(a.app_args.split_whitespace());
    if let Some(flag) = extra {
        cmd.arg(flag);
    }
    if let Some(f) = &a.fixture {
        cmd.env("YAPP_FIXTURE", f);
    }
    if let Some(o) = bench_out {
        cmd.env("YAPP_BENCH_OUT", o);
    }
    cmd.stdout(Stdio::piped())
        .stderr(Stdio::null())
        .stdin(Stdio::null());
    let mut child = cmd
        .spawn()
        .with_context(|| format!("launching {}", a.app.display()))?;
    let stdout = child.stdout.take().context("no stdout")?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(mark) = parse_mark(&line)
                && tx.send(mark).is_err()
            {
                return;
            }
        }
    });
    Ok(Running { child, marks: rx })
}

/// Kill the app and everything it started.
fn kill_tree(child: &mut Child, attribution: &Attribution) {
    let tree = proc_tree::snapshot(child.id(), attribution);
    let _ = child.kill();
    let _ = child.wait();
    #[cfg(unix)]
    for pid in tree.pids {
        if pid != child.id() {
            let _ = Command::new("kill").arg("-9").arg(pid.to_string()).status();
        }
    }
    #[cfg(not(unix))]
    let _ = tree;
}

fn drain_marks(rx: &mpsc::Receiver<(String, u64)>, marks: &mut BTreeMap<String, u64>) {
    while let Ok((k, v)) = rx.try_recv() {
        marks.entry(k).or_insert(v);
    }
}

fn mb(bytes: u64) -> f64 {
    bytes as f64 / 1_048_576.0
}

fn launch_run(a: &DesktopArgs, run: usize) -> Result<RunResult> {
    let attribution = if a.webkit {
        Attribution::WebKitDiff(proc_tree::webkit_pids())
    } else {
        Attribution::None
    };
    let mut app = spawn(a, None, None)?;
    let deadline = Instant::now() + Duration::from_secs(a.timeout_s);
    let mut marks = BTreeMap::new();
    loop {
        match app.marks.recv_timeout(Duration::from_millis(50)) {
            Ok((k, v)) => {
                marks.entry(k).or_insert(v);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                kill_tree(&mut app.child, &attribution);
                bail!("run {run}: app exited before printing `YAPP_MARK interactive`");
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if marks.contains_key("interactive") {
            break;
        }
        if Instant::now() >= deadline {
            kill_tree(&mut app.child, &attribution);
            bail!("run {run}: no `interactive` mark within {} s", a.timeout_s);
        }
    }
    std::thread::sleep(Duration::from_secs(a.mem_wait_s));
    // A process caught mid-exec can read as 0 bytes; never record that as a result.
    let mut mem = proc_tree::snapshot(app.child.id(), &attribution);
    for _ in 0..20 {
        if mem.rss_bytes > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
        mem = proc_tree::snapshot(app.child.id(), &attribution);
    }
    std::thread::sleep(Duration::from_secs(a.settle_s));
    let cpu0 = proc_tree::snapshot(app.child.id(), &attribution);
    let window = Instant::now();
    std::thread::sleep(Duration::from_secs(a.idle_s));
    let cpu1 = proc_tree::snapshot(app.child.id(), &attribution);
    let elapsed_ms = window.elapsed().as_secs_f64() * 1000.0;
    drain_marks(&app.marks, &mut marks);
    kill_tree(&mut app.child, &attribution);

    let mut metrics = BTreeMap::new();
    for (k, ns) in &marks {
        metrics.insert(format!("mark_{k}_ms"), *ns as f64 / 1e6);
    }
    if mem.rss_bytes > 0 {
        metrics.insert("memory_rss_mb".into(), mb(mem.rss_bytes));
    } else {
        eprintln!("run {run}: warning: RSS read as 0; memory_rss_mb omitted for this run");
    }
    if let Some(f) = mem.footprint_bytes {
        metrics.insert("memory_footprint_mb".into(), mb(f));
    }
    metrics.insert("process_count".into(), mem.pids.len() as f64);
    if a.idle_s > 0 {
        let cpu_ms = cpu1.cpu_time_ms.saturating_sub(cpu0.cpu_time_ms) as f64;
        // Percent of one core over the window.
        metrics.insert("idle_cpu_pct".into(), cpu_ms * 100.0 / elapsed_ms);
    }
    Ok(RunResult {
        run,
        marks_ns: marks,
        metrics,
        pids: mem.pids,
    })
}

fn bench_run(a: &DesktopArgs, run: usize) -> Result<RunResult> {
    let flag = match a.mode {
        Mode::Scroll => "--bench-scroll",
        Mode::Switch => "--bench-switch",
        Mode::Launch => unreachable!("launch runs use launch_run"),
    };
    let out = std::env::temp_dir().join(format!("yapp-bench-{}-{run}.json", std::process::id()));
    let _ = std::fs::remove_file(&out);
    let mut app = spawn(a, Some(flag), Some(&out))?;
    let deadline = Instant::now() + Duration::from_secs(a.timeout_s);
    let status = loop {
        if let Some(status) = app.child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            kill_tree(&mut app.child, &Attribution::None);
            bail!("run {run}: {flag} did not finish within {} s", a.timeout_s);
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    if !status.success() {
        bail!("run {run}: app exited with {status}");
    }
    let mut marks = BTreeMap::new();
    drain_marks(&app.marks, &mut marks);
    let text =
        std::fs::read_to_string(&out).with_context(|| format!("reading {}", out.display()))?;
    let _ = std::fs::remove_file(&out);
    let json: serde_json::Value =
        serde_json::from_str(&text).context("YAPP_BENCH_OUT is not JSON")?;
    let mut metrics = BTreeMap::new();
    if let Some(obj) = json.as_object() {
        for (k, v) in obj {
            if let Some(x) = v.as_f64() {
                metrics.insert(k.clone(), x);
            }
        }
    }
    if metrics.is_empty() {
        bail!("run {run}: YAPP_BENCH_OUT has no numeric metrics");
    }
    Ok(RunResult {
        run,
        marks_ns: marks,
        metrics,
        pids: Vec::new(),
    })
}

fn desktop(a: DesktopArgs) -> Result<()> {
    let mut runs = Vec::new();
    for run in 1..=a.runs {
        let r = match a.mode {
            Mode::Launch => launch_run(&a, run)?,
            Mode::Scroll | Mode::Switch => bench_run(&a, run)?,
        };
        eprintln!("run {run}/{}: {:?}", a.runs, r.metrics);
        runs.push(r);
    }
    let warmup = a
        .warmup
        .unwrap_or(if a.mode == Mode::Launch { 1 } else { 0 });
    let metrics: Vec<_> = runs.iter().map(|r| r.metrics.clone()).collect();
    let summary = summarize_runs(&metrics, warmup);
    let report = Report {
        schema: 1,
        machine_id: a.machine.clone(),
        machine: machine::describe(),
        app: AppInfo {
            exe: yapp_bench::redact::for_report(&a.app),
            args: a.app_args.split_whitespace().map(str::to_owned).collect(),
            mode: a.mode,
            fixture: a.fixture.as_deref().map(yapp_bench::redact::for_report),
        },
        runs,
        summary_warmup_runs: if metrics.len() > warmup { warmup } else { 0 },
        summary,
    };
    if let Some(dir) = a.out.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&a.out, serde_json::to_string_pretty(&report)?)?;
    eprintln!("wrote {}", a.out.display());
    Ok(())
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Desktop(a) => desktop(*a),
        Cmd::Machine => {
            println!("{}", serde_json::to_string_pretty(&machine::describe())?);
            Ok(())
        }
    }
}
