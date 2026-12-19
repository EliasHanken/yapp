#!/usr/bin/env python3
"""Turn results (results/<machine>/*.jsonl) into the Markdown tables of
docs/research/play-runtime.md.

    scripts/table.py results/mac-m5pro                 every table of one machine
    scripts/table.py --summary results/mac-m5pro results/ci-windows-x64 results/ci-linux-x64
                                                       the one-page table, a column each
"""
import json, os, re, sys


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


def cpu_share(usage):
    """CPU as a share of one core. An early version of sample.py could read a process
    that had just ended and report less than nothing: such a reading is no reading."""
    share = usage.get("cpu_percent_of_one_core")
    return "–" if share is None or share < 0 else num(share)


def table(header, rows):
    print("| " + " | ".join(header) + " |")
    print("|" + "|".join("---" for _ in header) + "|")
    for row in rows:
        print("| " + " | ".join(str(c) for c in row) + " |")
    print()


def game(process):
    """Which game a stand-in's run started, from the sampled command line."""
    command = process.get("command", "")
    engine = re.search(r"--play \S*yapp-play-spike-([\w+-]+)", command)
    if not engine:
        return "–"
    sprites = re.search(r"--sprites (\d+)", command)
    return f'{engine.group(1).replace("+window", "")}, {int(sprites.group(1)) if sprites else 2000:,} sprites'


def groups_of(windowed):
    """A `process` or `failed` line follows the result lines of the command it is about."""
    groups, current = [], []
    for r in windowed:
        current.append(r)
        if r["kind"] in ("process", "failed"):
            groups.append(current)
            current = []
    if current:
        groups.append(current)
    return groups


def summary(folders):
    """One column per machine: the numbers the slice-0 questions asked for."""
    data = []
    for folder in folders:
        windowed = read(folder, "windowed.jsonl")
        data.append({
            "sizes": {r["variant"]: r for r in read(folder, "sizes.jsonl")},
            "headless": read(folder, "headless.jsonl"),
            "windowed": windowed,
            "groups": groups_of(windowed),
        })

    def first(rows, **want):
        return next((r for r in rows if all(r.get(k) == v for k, v in want.items())), None)

    def size(variant):
        def cell(d):
            r = d["sizes"].get(variant)
            return f'{r["stripped_bytes"] / 1e6:.1f} ({r["gzip_bytes"] / 1e6:.1f})' if r else "–"
        return cell

    def launch(engine, key="total_ms_p50"):
        return lambda d: num((first(d["headless"], kind="launch", engine=engine) or {}).get(key))

    def window_launch(d):
        r = first(d["windowed"], kind="launch")
        return f'{num(r["total_ms_p50"])} ({num(r["first_total_ms"], 0)})' if r else "–"

    def compile_big(config):
        return lambda d: num((first(d["headless"], kind="load-1mib", config=config) or {}).get("compile_ms_p50"), 0)

    def frame(config, sprites=2000, draw="one list"):
        return lambda d: num((first(d["headless"], kind="sprites", config=config, sprites=sprites, draw=draw) or {}).get("frame_us_p50"), 0)

    def life(config):
        return lambda d: num((first(d["headless"], kind="life", config=config) or {}).get("step_ms_p50"), 2)

    def sandbox(well_behaved):
        def cell(d):
            rows = [r for r in d["headless"] if r["kind"] == "sandbox" and ("well-behaved" in r["test"]) == well_behaved]
            # A game that failed to load was never tried, whatever the row says.
            return f'{sum(r["stopped"] and r["stage"] != "load" for r in rows)} of {len(rows)}' if rows else "–"
        return cell

    def epoch_stop(d):
        rows = [r["ms"] for r in d["headless"] if r["kind"] == "sandbox" and "epoch" in r["test"]]
        return num(max(rows)) if rows else "–"

    def popout(key, digits=1, sprites=2000):
        def cell(d):
            for g in d["groups"]:
                r = first(g, kind="popout", sprites=sprites)
                if r and r["config"].startswith("wasmtime-native") and not first(g, kind="app-stand-in"):
                    if key in ("cpu", "memory"):
                        u = (first(g, kind="process") or {}).get("self") or {}
                        return cpu_share(u) if key == "cpu" else num(u.get("footprint_mb") or u.get("memory_mb"), digits)
                    return r[key] if isinstance(r.get(key), str) else num(r.get(key), digits)
            return "–"
        return cell

    def stand_in(mode, what, play="wasmtime-native, 2,000 sprites"):
        def cell(d):
            for g in d["groups"]:
                host = first(g, kind="app-stand-in", mode=mode)
                p = first(g, kind="process") or {}
                if not host or (mode != "alone" and game(p) != play):
                    continue
                if what == "fps":
                    return num(host["frames_per_second"])
                if what == "interval":
                    return f'{num(host["interval_ms_p50"])} / {num(host["interval_ms_p95"])} / {num(host["interval_ms_p99"])}'
                if what == "latency":
                    return f'{num(host["latency_ms_p50"])} / {num(host["latency_ms_p95"])}' if host["latency_ms_n"] else "–"
                if what == "copy":
                    return num(host["copy_ms_p50"], 2) if host["copy_ms_n"] else "–"
                if what == "game-side":
                    off = first(g, kind="offscreen")
                    return f'{num(off["render_and_read_back_ms_p50"], 2)} + {num(off["hand_over_ms_p50"], 2)}' if off else "–"
                if what == "missed":
                    return f'{host["game_frames_missed"]} of {host["game_frames_shown"] + host["game_frames_missed"]}'
                key = next((k for k in p if k.startswith("yapp-play")), None)
                u = p.get("self" if what.startswith("app") else key) or {}
                return cpu_share(u) if what.endswith("cpu") else num(u.get("footprint_mb") or u.get("memory_mb"))
            return "–"
        return cell

    rows = [
        ("**1. Size**, stripped (gzipped), MB", None),
        ("Wasmtime with Cranelift", size("wasmtime-native")),
        ("… compiling on all cores", size("wasmtime-parallel")),
        ("… with Pulley as well", size("wasmtime-pulley")),
        ("Wasmtime, Pulley only, no compiler", size("wasmtime-precompiled")),
        ("wasmi", size("wasmi")),
        ("Wasmtime with Cranelift, window and renderer", size("wasmtime-native+window")),
        ("wasmi, window and renderer", size("wasmi+window")),
        ("**2. Start**, process start to first frame, ms", None),
        ("Wasmtime, no window, p50", launch("wasmtime-native")),
        ("wasmi, no window, p50", launch("wasmi")),
        ("Wasmtime, in a window, p50 (first run)", window_launch),
        ("Compiling a 1 MiB game: Wasmtime, one core", compile_big("wasmtime-native epoch")),
        ("… on all cores", compile_big("wasmtime-parallel epoch")),
        ("… wasmi (translating)", compile_big("wasmi fuel")),
        ("**The game's own work per frame**, with its limits on", None),
        ("2,000 sprites, µs: Wasmtime native", frame("wasmtime-native epoch")),
        ("… wasmi", frame("wasmi fuel")),
        ("… Pulley", frame("wasmtime-pulley+pulley epoch")),
        ("A heavy step (Life, 256 × 256), ms: Wasmtime native", life("wasmtime-native epoch")),
        ("… wasmi", life("wasmi fuel")),
        ("… Pulley", life("wasmtime-pulley+pulley epoch")),
        ("**3. Pop-out**, 2,000 sprites, Wasmtime native", None),
        ("Drawn by", popout("adapter")),
        ("Frames a second", popout("frames_per_second")),
        ("All CPU work per frame, µs", popout("cpu_us_p50", 0)),
        ("GPU pass, ms", popout("gpu_pass_ms_p50", 2)),
        ("CPU, % of one core", popout("cpu")),
        ("Memory, MB (footprint on macOS, else resident)", popout("memory")),
        ("The app stand-in's frames a second, alone", stand_in("alone", "fps")),
        ("… beside the pop-out", stand_in("popout", "fps")),
        ("Its frame interval alone, ms p50 / p95 / p99", stand_in("alone", "interval")),
        ("… beside the pop-out", stand_in("popout", "interval")),
        ("**4. Embedded by frame copy**, 720p60 over shared memory", None),
        ("The app stand-in's frames a second", stand_in("shm", "fps")),
        ("Its frame interval, ms p50 / p95 / p99", stand_in("shm", "interval")),
        ("Game: draw and read back + hand over, ms", stand_in("shm", "game-side")),
        ("App: copy out of shared memory, ms", stand_in("shm", "copy")),
        ("Produced to picked up, ms p50 / p95", stand_in("shm", "latency")),
        ("Game frames never shown", stand_in("shm", "missed")),
        ("App / game memory, MB", lambda d: f'{stand_in("shm", "app-memory")(d)} / {stand_in("shm", "game-memory")(d)}'),
        ("**Embedded by draw list**, painted by the app (not in the plan)", None),
        ("The app stand-in's frames a second", stand_in("drawlist, quads", "fps")),
        ("Its frame interval, ms p50 / p95 / p99", stand_in("drawlist, quads", "interval")),
        ("Produced to picked up, ms p50 / p95", stand_in("drawlist, quads", "latency")),
        ("Game frames never shown", stand_in("drawlist, quads", "missed")),
        ("App / game memory, MB", lambda d: f'{stand_in("drawlist, quads", "app-memory")(d)} / {stand_in("drawlist, quads", "game-memory")(d)}'),
        ("**6. Sandbox**", None),
        ("Misbehaving games stopped", sandbox(False)),
        ("A well-behaved game ran afterwards", sandbox(True)),
        ("An endless loop stopped after, ms (16 ms budget)", epoch_stop),
    ]
    table(["", *[os.path.basename(f.rstrip("/")) for f in folders]],
          [[label, *([cell(d) for d in data] if cell else ["" for _ in data])] for label, cell in rows])


def main():
    if sys.argv[1] == "--summary":
        return summary(sys.argv[2:])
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
        groups = groups_of(windowed)

        def process(group):
            return next((r for r in group if r["kind"] == "process"), {})

        def usage(p, key):
            u = p.get(key)
            if not u:
                return "–", "–"
            memory = u.get("footprint_mb") or u.get("memory_mb")
            return cpu_share(u), num(memory)

        print("### Start, with a window\n")
        table(["Engine", "Start to first frame shown, p50 (ms)", "p95", "first run"],
              [[r["engine"], num(r["total_ms_p50"]), num(r["total_ms_p95"]), num(r["first_total_ms"])]
               for r in windowed if r["kind"] == "launch"])
        starts = [r for g in groups if not any(x["kind"] == "app-stand-in" for x in g)
                  for r in g if r["kind"] == "window-start"]
        if starts:
            s = starts[0]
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
            rows.append([host["mode"], "–" if host["mode"] == "alone" else game(p), num(host["frames_per_second"]),
                         f'{num(host["interval_ms_p50"], 2)} / {num(host["interval_ms_p95"], 2)} / {num(host["interval_ms_p99"], 2)} / {num(host["interval_ms_max"], 2)}',
                         host["game_frames_shown"], host["game_frames_missed"],
                         f'{num(host["latency_ms_p50"], 2)} / {num(host["latency_ms_p95"], 2)}' if host["latency_ms_n"] else "–",
                         num(host["copy_ms_p50"], 2) if host["copy_ms_n"] else "–",
                         f'{num(off["render_and_read_back_ms_p50"], 2)} + {num(off["hand_over_ms_p50"], 2)}' if off else "–",
                         cpu, memory, game_cpu, game_memory])
        table(["Mode", "Game", "App frames/s", "App frame interval (ms p50 / p95 / p99 / max)", "Game frames shown", "missed",
               "Produced to picked up (ms p50 / p95)", "App's copy (ms)", "Game: draw and read back + hand over (ms)",
               "App CPU (%)", "App memory (MB)", "Game CPU (%)", "Game memory (MB)"], rows)

        for r in windowed:
            if r["kind"] == "failed":
                print(f'- **Failed** ({r.get("reason") or "exit " + str(r.get("exit"))}): `{r["command"]}`')


if __name__ == "__main__":
    main()
