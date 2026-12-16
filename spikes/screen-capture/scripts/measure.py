#!/usr/bin/env python3
"""Run one sharing scenario and measure it.

Starts the watcher, then the sharer, and while both run samples each process's CPU time,
resident memory and physical footprint, plus the GPU's utilisation (system-wide, from
IOAccelerator's PerformanceStatistics, so it includes everything else on screen). CPU is
averaged over the steady part of the run (after a warm-up), from cumulative CPU time,
not from ps's decaying %CPU.

    scripts/measure.py NAME --fps 60 --codec h264 --capture sck --content layers \
        [--watch-window --draw surface|image] [--seconds 30] [--display 2]

Writes results/NAME.json. Build first: cargo build --release.
"""

import argparse
import json
import os
import pathlib
import re
import subprocess
import sys
import time

HERE = pathlib.Path(__file__).resolve().parent.parent
BIN = HERE / "target" / "release"
RESULTS = HERE / "results"


def cpu_seconds(pid):
    out = subprocess.run(["ps", "-o", "cputime=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    if not out:
        return None
    parts = out.split(":")
    total = 0.0
    for p in parts:
        total = total * 60 + float(p)
    return total


def rss_mb(pid):
    out = subprocess.run(["ps", "-o", "rss=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    return int(out) / 1024 if out else None


def footprint_mb(pid):
    out = subprocess.run(["footprint", str(pid)], capture_output=True, text=True).stdout
    m = re.search(r"Footprint:\s*([\d.]+)\s*(KB|MB|GB)", out)
    if not m:
        return None
    value, unit = float(m.group(1)), m.group(2)
    return value / 1024 if unit == "KB" else value * 1024 if unit == "GB" else value


def gpu_util():
    out = subprocess.run(["ioreg", "-r", "-d", "1", "-w", "0", "-c", "IOAccelerator"], capture_output=True, text=True).stdout
    m = re.search(r'"Device Utilization %"=(\d+)', out)
    return int(m.group(1)) if m else None


def pid_of(name):
    out = subprocess.run(["pgrep", "-x", name], capture_output=True, text=True).stdout.split()
    return int(out[0]) if out else None


def livekit_cpu():
    out = subprocess.run(["docker", "stats", "--no-stream", "--format", "{{.CPUPerc}}", "yapp-spike-livekit"],
                         capture_output=True, text=True).stdout.strip().rstrip("%")
    try:
        return float(out)
    except ValueError:
        return None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("name")
    ap.add_argument("--fps", type=int, default=30)
    ap.add_argument("--codec", default="h264")
    ap.add_argument("--capture", default="sck")
    ap.add_argument("--content", default="layers")
    ap.add_argument("--seconds", type=int, default=30)
    ap.add_argument("--display", default="2")
    ap.add_argument("--watch-window", action="store_true")
    ap.add_argument("--watch-display", default="3")
    ap.add_argument("--draw", default="surface")
    ap.add_argument("--warmup", type=int, default=6)
    ap.add_argument("--metal-check", action="store_true")
    args = ap.parse_args()

    RESULTS.mkdir(exist_ok=True)
    out_watch = RESULTS / f"{args.name}.watch.json"
    watch_cmd = [str(BIN / "watch"), "--fps", str(args.fps), "--seconds", str(args.seconds), "--out", str(out_watch)]
    if args.metal_check:
        watch_cmd.append("--metal-check")
    if args.watch_window:
        watch_cmd += ["--window", "--draw", args.draw, "--display", args.watch_display]
    watch = None
    if args.capture != "none":
        watch = subprocess.Popen(watch_cmd, stdout=subprocess.DEVNULL, stderr=open(RESULTS / f"{args.name}.watch.log", "w"))
        time.sleep(1.5)
    share_cmd = [str(BIN / "share"), "--capture", args.capture, "--content", args.content, "--fps", str(args.fps),
                 "--codec", args.codec, "--seconds", str(args.seconds), "--display", args.display]
    share_log = open(RESULTS / f"{args.name}.share.log", "w")
    share = subprocess.Popen(share_cmd, stdout=subprocess.PIPE, stderr=share_log, text=True)

    procs = {"share": share.pid}
    if watch:
        procs["watch"] = watch.pid
    # The system's side of capture and compositing. System-wide: it includes whatever
    # else the Mac is drawing, so compare with the baseline run.
    for name in ["WindowServer", "replayd"]:
        pid = pid_of(name)
        if pid:
            procs[name] = pid
    time.sleep(max(args.warmup - 2, 0))
    lk = [c for c in [livekit_cpu()] if c is not None] if watch else []
    load_start = os.getloadavg()[0]
    start = {k: cpu_seconds(p) for k, p in procs.items()}
    t0 = time.monotonic()
    gpu, rss = [], {k: [] for k in procs}
    steady = max(args.seconds - args.warmup - 6, 1)
    while time.monotonic() - t0 < steady:
        time.sleep(1)
        g = gpu_util()
        if g is not None:
            gpu.append(g)
        for k, p in procs.items():
            r = rss_mb(p)
            if r is not None:
                rss[k].append(r)
    elapsed = time.monotonic() - t0
    end = {k: cpu_seconds(p) for k, p in procs.items()}
    foot = {k: footprint_mb(p) for k, p in procs.items() if k in ("share", "watch")}

    share_out, _ = share.communicate(timeout=60)
    if watch:
        try:
            watch.wait(timeout=30)
        except subprocess.TimeoutExpired:
            watch.kill()
    result = {
        "scenario": vars(args),
        "steady_seconds": round(elapsed, 1),
        "cpu_percent_of_one_core": {k: round((end[k] - start[k]) / elapsed * 100, 1)
                                    for k in procs if start[k] is not None and end[k] is not None},
        "rss_mb_max": {k: round(max(v), 1) for k, v in rss.items() if v and k in ("share", "watch")},
        "footprint_mb_end": {k: (round(v, 1) if v else None) for k, v in foot.items() if k in ("share", "watch")},
        "livekit_container_cpu_percent_samples": lk,
        "load_average_1min": [round(load_start, 1), round(os.getloadavg()[0], 1)],
        "gpu_device_utilization_pct_system": {
            "mean": round(sum(gpu) / len(gpu), 1) if gpu else None,
            "max": max(gpu) if gpu else None,
        },
    }
    try:
        result["share"] = json.loads(share_out) if share_out.strip() else None
    except json.JSONDecodeError:
        result["share"] = share_out
    if watch and out_watch.exists():
        result["watch"] = json.loads(out_watch.read_text())
        out_watch.unlink()
    (RESULTS / f"{args.name}.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    sys.exit(main())
