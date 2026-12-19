#!/usr/bin/env python3
"""Turn one machine's results (results/<machine>/*.jsonl) into the Markdown tables of
docs/research/play-runtime.md.

    scripts/table.py results/mac-m5pro
"""
import json, os, sys


def read(folder, name):
    path = os.path.join(folder, name)
    if not os.path.exists(path):
        return []
    rows = []
    with open(path) as f:
        for line in f:
            line = line.strip()
            if line.startswith("{"):
                rows.append(json.loads(line))
    return rows


def mb(n):
    return f"{n / 1e6:.1f} MB"


def num(x, digits=1):
    return "–" if x is None else f"{x:.{digits}f}"


def table(header, rows):
    print("| " + " | ".join(header) + " |")
    print("|" + "|".join("---" for _ in header) + "|")
    for row in rows:
        print("| " + " | ".join(str(c) for c in row) + " |")
    print()


def main():
    folder = sys.argv[1]
    machine = os.path.join(folder, "machine.txt")
    if os.path.exists(machine):
        print("```")
        print(open(machine).read().strip())
        print("```\n")

    sizes = read(folder, "sizes.jsonl")
    if sizes:
        print("### Size\n")
        table(["Build", "As built", "Stripped", "Stripped, gzip"],
              [[s["variant"], mb(s["bytes"]), mb(s["stripped_bytes"]), mb(s["gzip_bytes"])] for s in sizes])

    headless = read(folder, "headless.jsonl")
    by = lambda kind: [r for r in headless if r["kind"] == kind]
    if headless:
        print("### Start, without a window\n")
        table(["Engine", "Start to first frame, p50 (ms)", "p95", "first run", "of which process start"],
              [[r["engine"], num(r["total_ms_p50"]), num(r["total_ms_p95"]), num(r["first_total_ms"]),
                num(r["spawn_to_main_ms_p50"])] for r in by("launch")])

        print("### Loading a game (ms)\n")
        big = {r["config"]: r for r in by("load-1mib")}
        table(["Configuration", "Tiny game: compile, first", "later (p50)", "instantiate", "1 MiB game: compile", "its first run"],
              [[r["config"], num(r["first_compile_ms"], 2), num(r["compile_ms_p50"], 2), num(r["instantiate_ms_p50"], 3),
                num(big.get(r["config"], {}).get("compile_ms_p50")),
                num(big.get(r["config"], {}).get("instantiate_and_first_run_ms_p50"), 2)] for r in by("load")])

        print("### The game's own time per frame\n")
        sprites = {}
        for r in by("sprites"):
            sprites[(r["config"], r["sprites"], r["draw"])] = r
        life = {r["config"]: r for r in by("life")}
        configs = [r["config"] for r in by("load")]
        cell = lambda c, n, d: (lambda r: f'{num(r["frame_us_p50"])} / {num(r["frame_us_p99"])}' if r else "–")(sprites.get((c, n, d)))
        table(["Configuration", "2,000 sprites, one list (µs p50 / p99)", "2,000, a call each", "20,000, one list",
               "20,000, a call each", "Life step (ms p50 / p99)"],
              [[c, cell(c, 2000, "one list"), cell(c, 2000, "one call per sprite"), cell(c, 20000, "one list"),
                cell(c, 20000, "one call per sprite"),
                f'{num(life[c]["step_ms_p50"], 2)} / {num(life[c]["step_ms_p99"], 2)}' if c in life else "–"] for c in configs])

        print("### Misbehaving games\n")
        table(["Engine", "Game", "Stopped", "Where", "After (ms)", "How"],
              [[r["engine"] + (" (Pulley)" if r["pulley"] and "pulley" not in r["engine"] and "precompiled" not in r["engine"] else ""),
                r["test"], "yes" if r["stopped"] else "**no**", r["stage"], num(r["ms"], 2), r["detail"][:90]]
               for r in by("sandbox")])

    windowed = read(folder, "windowed.jsonl")
    if windowed:
        # A `process` line follows the result lines of the command it sampled.
        groups, current = [], []
        for r in windowed:
            current.append(r)
            if r["kind"] in ("process", "failed"):
                groups.append(current)
                current = []
        if current:
            groups.append(current)

        def process(group):
            return next((r for r in group if r["kind"] == "process"), {})

        def usage(p, key):
            u = p.get(key)
            if not u:
                return "–", "–"
            memory = u.get("footprint_mb") or u.get("memory_mb")
            return num(u.get("cpu_percent_of_one_core")), num(memory)

        print("### Start, with a window\n")
        table(["Engine", "Start to first frame shown, p50 (ms)", "p95", "first run"],
              [[r["engine"], num(r["total_ms_p50"]), num(r["total_ms_p95"]), num(r["first_total_ms"])]
               for r in windowed if r["kind"] == "launch"])
        starts = [r for r in windowed if r["kind"] == "window-start"]
        if starts:
            s = starts[-1]
            print(f'Stages of one start ({s["config"]}, {s["adapter"]}): game ready at {num(s["game_ready_ms"])} ms, '
                  f'window at {num(s["window_ms"])} ms, GPU at {num(s["gpu_ms"])} ms.\n')

        print("### Pop-out window\n")
        rows = []
        for g in groups:
            for r in g:
                if r["kind"] == "popout" and not any(x["kind"] == "app-stand-in" for x in g):
                    cpu, memory = usage(process(g), "self")
                    gpu = r["gpu_pass_ms_p50"] if "gpu_pass_ms_p50" in r else None
                    rows.append([r["config"], r["sprites"], r.get("display_hz", "–"), num(r["frames_per_second"]),
                                 f'{num(r["interval_ms_p50"], 2)} / {num(r["interval_ms_p95"], 2)} / {num(r["interval_ms_p99"], 2)}',
                                 num(r["guest_us_p50"]), num(r["cpu_us_p50"]), num(gpu, 2), cpu, memory, r["adapter"]])
        table(["Configuration", "Sprites", "Display (Hz)", "Frames/s", "Frame interval (ms p50 / p95 / p99)", "Game (µs)",
               "All CPU work per frame (µs)", "GPU pass (ms)", "CPU (% of a core)", "Memory (MB)", "Adapter"], rows)

        print("### The app stand-in, alone, beside the pop-out, and with the game embedded\n")
        rows = []
        for g in groups:
            host = next((r for r in g if r["kind"] == "app-stand-in"), None)
            if not host:
                continue
            p = process(g)
            cpu, memory = usage(p, "self")
            game_key = next((k for k in p if k.startswith("yapp-play")), None)
            game_cpu, game_memory = usage(p, game_key) if game_key else ("–", "–")
            off = next((r for r in g if r["kind"] == "offscreen"), None)
            rows.append([host["mode"], num(host["frames_per_second"]),
                         f'{num(host["interval_ms_p50"], 2)} / {num(host["interval_ms_p95"], 2)} / {num(host["interval_ms_p99"], 2)} / {num(host["interval_ms_max"], 2)}',
                         host["game_frames_shown"], host["game_frames_missed"],
                         f'{num(host["latency_ms_p50"], 2)} / {num(host["latency_ms_p95"], 2)}' if host["latency_ms_n"] else "–",
                         num(host["copy_ms_p50"], 2) if host["copy_ms_n"] else "–",
                         f'{num(off["render_and_read_back_ms_p50"], 2)} + {num(off["hand_over_ms_p50"], 2)}' if off else "–",
                         cpu, memory, game_cpu, game_memory])
        table(["Mode", "App frames/s", "App frame interval (ms p50 / p95 / p99 / max)", "Game frames shown", "missed",
               "Produced to picked up (ms p50 / p95)", "App's copy (ms)", "Game: draw and read back + hand over (ms)",
               "App CPU (%)", "App memory (MB)", "Game CPU (%)", "Game memory (MB)"], rows)

        failed = [r for r in windowed if r["kind"] == "failed"]
        for r in failed:
            print(f'- **Failed** (exit {r["exit"]}): `{r["command"]}`')


if __name__ == "__main__":
    main()
