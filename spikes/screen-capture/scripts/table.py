#!/usr/bin/env python3
"""Print the results in results/*.json as the Markdown table in the research doc."""

import json
import pathlib

RESULTS = pathlib.Path(__file__).resolve().parent.parent / "results"


def f(v, digits=0):
    return "–" if v is None else f"{v:.{digits}f}"


rows = []
for path in sorted(RESULTS.glob("*.json")):
    if path.name.endswith(".watch.json"):
        continue
    d = json.loads(path.read_text())
    s, w = d.get("share") or {}, d.get("watch") or {}
    cpu, foot, gpu = d["cpu_percent_of_one_core"], d["footprint_mb_end"], d["gpu_device_utilization_pct_system"]
    delay = w.get("arrive_delay_ms") or {}
    rows.append([
        path.stem,
        f(s.get("captured_fps"), 1),
        s.get("encoder", "–"),
        f(s.get("encode_ms_per_frame"), 1),
        f(s.get("bitrate_kbps_avg") and s["bitrate_kbps_avg"] / 1000, 2),
        f(w.get("received_fps"), 1),
        str(w.get("missing_vs_target", "–")),
        f(delay.get("p50")),
        f(delay.get("p95")),
        f(delay.get("p99")),
        w.get("decoder", "–"),
        f(w.get("decode_ms_per_frame"), 1),
        f(cpu.get("share"), 1),
        f(cpu.get("watch"), 1),
        f(cpu.get("WindowServer"), 1),
        f(cpu.get("replayd"), 1),
        f(foot.get("share")),
        f(foot.get("watch")),
        f(gpu.get("mean")),
        f(w.get("convert_to_bgra_ms_per_frame"), 2),
        "/".join(str(x) for x in d.get("load_average_1min", [])) or "–",
    ])

head = ["run", "captured fps", "encoder", "encode ms/frame", "Mbit/s", "received fps", "missing frames",
        "delay p50 ms", "p95", "p99", "decoder", "decode ms/frame", "sharer CPU %", "watcher CPU %", "WindowServer CPU %", "replayd CPU %",
        "sharer MB", "watcher MB", "GPU % (system)", "to BGRA ms/frame", "load avg"]
print("| " + " | ".join(head) + " |")
print("|" + "---|" * len(head))
for r in rows:
    print("| " + " | ".join(r) + " |")
