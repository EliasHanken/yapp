"""Runs one test program again and again while one side is stopped for short moments, as on a
machine that gives it no time, and says what was red. Not for main.

  listen-again.py <program> <minutes>
"""
import collections, os, re, signal, subprocess, sys, tempfile, time

# Whose source, and for how long the test is stopped, how often (ms).
WAYS = [(source, stop, every) for stop, every in ((30, 50), (40, 50), (90, 100)) for source in ("old", "new")]


def signal_to(who, test, sig):
    if who == "the test":
        test.send_signal(sig)
    else:
        for pid in livekit:
            os.kill(int(pid), sig)


if __name__ == "__main__":
    program, until = sys.argv[1], time.time() + 60 * float(sys.argv[2])
    livekit = subprocess.run(["pgrep", "-f", "livekit-server"], capture_output=True, text=True).stdout.split()
    print("LiveKit is", livekit, flush=True)
    assert livekit
    counts, n = collections.Counter(), 0
    while time.time() < until:
        source, stop, every = way = WAYS[n % len(WAYS)]
        n, who = n + 1, "the test"
        with tempfile.TemporaryFile("w+", errors="replace") as out:
            start, longest = time.time(), 0
            test = subprocess.Popen([f"{program}-{source}"], cwd="crates/media-livekit", stdout=out, stderr=subprocess.STDOUT)
            while test.poll() is None and time.time() - start < 300:
                time.sleep((every - stop) / 1000)
                if who != "nobody" and test.poll() is None:
                    at = time.time()
                    signal_to(who, test, signal.SIGSTOP)
                    try:
                        time.sleep(stop / 1000)
                    finally:
                        signal_to(who, test, signal.SIGCONT)
                    longest = max(longest, time.time() - at)
            if test.poll() is None:
                test.kill()
            code = test.wait()
            out.seek(0)
            text = out.read()
        ok = code == 0 and "1 passed" in text
        counts[way, ok] += 1
        print(f"run {n}, {source} source, stopped {stop} of {every} ms (longest {longest * 1000:.0f}): {'green' if ok else 'RED'}, {time.time() - start:.0f} s", flush=True)
        if not ok:
            print(text[-5000:], flush=True)
    for way in WAYS:
        print(f"== {way[0]} source, stopped {way[1]} of {way[2]} ms: {counts[way, True]} green, {counts[way, False]} red")
