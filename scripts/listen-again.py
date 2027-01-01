"""Runs one test program again and again on a busy machine and says what was red.

  listen-again.py <program> <minutes> [the program's arguments…]
"""
import collections, multiprocessing, os, re, subprocess, sys, time


def spin(end):
    while not end.is_set():
        for _ in range(100_000):
            pass


if __name__ == "__main__":
    program, until, rest = sys.argv[1], time.time() + 60 * float(sys.argv[2]), sys.argv[3:]
    counts, n = collections.Counter(), 0
    while time.time() < until:
        each = (1, 2, 4)[n % 3]
        n += 1
        end = multiprocessing.Event()
        busy = [multiprocessing.Process(target=spin, args=(end,), daemon=True) for _ in range(each * os.cpu_count())]
        [p.start() for p in busy]
        start = time.time()
        r = subprocess.run([program, *rest], cwd="crates/media-livekit", stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                           text=True, errors="replace", timeout=600)
        end.set()
        [p.join() for p in busy]
        ok = r.returncode == 0 and "1 passed" in r.stdout
        counts[each, ok] += 1
        print(f"run {n}, {each} busy for each processor: {'green' if ok else 'RED'}, {time.time() - start:.0f} s, load {os.getloadavg()[0]:.0f}", flush=True)
        if not ok:
            print(r.stdout[-6000:], flush=True)
    for each in (1, 2, 4):
        print(f"== {each} busy for each processor: {counts[each, True]} green, {counts[each, False]} red")
