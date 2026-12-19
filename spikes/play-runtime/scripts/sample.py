#!/usr/bin/env python3
"""Run a command and sample its process tree's CPU time and memory while it runs.

    scripts/sample.py [--settle 3] -- <command> [args...]

Prints the command's own output, then one JSON line: CPU as a share of one core between
the first sample (after --settle seconds) and the last, and the largest memory seen, for
the command and for each child process by name. On macOS memory is the physical
footprint (what Activity Monitor shows), read with `footprint`, next to RSS; on Linux it
is RSS from /proc; on Windows the working set.

`footprint` stops the process while it looks (about 0.1 s for a process with a GPU), so
it is asked only every five seconds: a frame or two of each run are late because of it.
"""
import json, os, platform, re, subprocess, sys, time

SYSTEM = platform.system()


def children(pid):
    if SYSTEM == "Windows":
        out = subprocess.run(["powershell", "-NoProfile", "-Command",
                              f"(Get-CimInstance Win32_Process -Filter \"ParentProcessId={pid}\").ProcessId"],
                             capture_output=True, text=True).stdout
        return [int(x) for x in out.split()]
    out = subprocess.run(["pgrep", "-P", str(pid)], capture_output=True, text=True).stdout
    return [int(x) for x in out.split()]


def sample(pid):
    """(cpu seconds, memory bytes, name) or None when the process is gone."""
    try:
        if SYSTEM == "Linux":
            with open(f"/proc/{pid}/stat") as f:
                stat = f.read()
            name = stat[stat.index("(") + 1:stat.rindex(")")]
            fields = stat[stat.rindex(")") + 2:].split()
            ticks = os.sysconf("SC_CLK_TCK")
            cpu = (int(fields[11]) + int(fields[12])) / ticks
            rss = int(fields[21]) * os.sysconf("SC_PAGE_SIZE")
            return cpu, rss, name
        if SYSTEM == "Windows":
            out = subprocess.run(["powershell", "-NoProfile", "-Command",
                                  f"$p = Get-Process -Id {pid}; $p.TotalProcessorTime.TotalSeconds; $p.WorkingSet64; $p.ProcessName"],
                                 capture_output=True, text=True).stdout.split()
            return float(out[0].replace(",", ".")), int(out[1]), out[2]
        out = subprocess.run(["ps", "-o", "cputime=,rss=,comm=", "-p", str(pid)],
                             capture_output=True, text=True).stdout.split(None, 2)
        if len(out) < 3:
            return None
        parts = [float(x) for x in out[0].replace("-", ":").split(":")]
        cpu = 0.0
        for part in parts:
            cpu = cpu * 60 + part
        # A process that has ended but isn't reaped yet shows no memory and no CPU time.
        if int(out[1]) == 0:
            return None
        return cpu, int(out[1]) * 1024, os.path.basename(out[2].strip())
    except (OSError, ValueError, IndexError):
        return None


def footprint(pid):
    """macOS physical footprint in bytes, or None."""
    if SYSTEM != "Darwin":
        return None
    out = subprocess.run(["footprint", str(pid)], capture_output=True, text=True).stdout
    m = re.search(r"Footprint:\s*([\d.]+)\s*(B|KB|MB|GB)", out)
    if not m:
        return None
    return int(float(m.group(1)) * {"B": 1, "KB": 1 << 10, "MB": 1 << 20, "GB": 1 << 30}[m.group(2)])


def main():
    args = sys.argv[1:]
    settle = 3.0
    if args and args[0] == "--settle":
        settle = float(args[1])
        args = args[2:]
    if args and args[0] == "--":
        args = args[1:]
    proc = subprocess.Popen(args)
    seen = {}  # pid -> {name, first (t, cpu), last (t, cpu), memory, footprint}
    begun = time.time()
    footprint_at = 0.0
    while proc.poll() is None:
        time.sleep(0.5)
        if proc.poll() is not None:
            break
        now = time.time()
        if now - begun < settle:
            continue
        with_footprint = now >= footprint_at
        if with_footprint:
            footprint_at = now + 5.0
        for pid in [proc.pid] + children(proc.pid):
            got = sample(pid)
            if got is None:
                continue
            cpu, memory, name = got
            entry = seen.setdefault(pid, {"name": name, "first": (now, cpu), "memory": 0, "footprint": 0})
            entry["last"] = (now, cpu)
            entry["memory"] = max(entry["memory"], memory)
            fp = footprint(pid) if with_footprint else None
            if fp:
                entry["footprint"] = max(entry["footprint"], fp)
    line = {"kind": "process", "command": " ".join(os.path.basename(a) if i == 0 else a for i, a in enumerate(args))}
    for pid, entry in seen.items():
        (t0, c0), (t1, c1) = entry["first"], entry.get("last", entry["first"])
        key = "self" if pid == proc.pid else entry["name"]
        line[key] = {
            "cpu_percent_of_one_core": round(100 * (c1 - c0) / (t1 - t0), 1) if t1 > t0 else None,
            "memory_mb": round(entry["memory"] / (1 << 20), 1),
            "footprint_mb": round(entry["footprint"] / (1 << 20), 1) if entry["footprint"] else None,
            "seconds_sampled": round(t1 - t0, 1),
        }
    print(json.dumps(line))
    sys.exit(proc.returncode)


if __name__ == "__main__":
    main()
