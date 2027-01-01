"""The tests that hold up the encoder, one at a time, with 2, 4 and 16 threads in turn: how often
red, and what the threads wait in when one takes too long. Not for main."""
import collections, multiprocessing, os, re, subprocess, sys, tempfile, time

ONE = "however_fast_the_key_goes_down_and_up_each_word_goes_where_it_was_meant_to"
HERE = os.getcwd()


def spin(end):
    while not end.is_set():
        for _ in range(100_000):
            pass


def stacks(pid):
    said = subprocess.run(["gdb", "-p", str(pid), "-batch", "-ex", "thread apply all bt 40"], capture_output=True, text=True, errors="replace").stdout
    threads = re.split(r"\n(?=Thread \d+ )", said)
    workers = [t for t in threads if "tokio" in t.split("\n")[0]]
    inside = [t for t in workers if "webrtc::" in t or "livekit_ffi::" in t or "livekit::" in t.split("tokio::runtime")[0] and "webrtc" in t]
    print(f"   {len(workers)} of tokio's threads, {len(inside)} of them inside libwebrtc", flush=True)
    for t in inside[:5]:
        names = re.findall(r"(?:in |#\d+ +)((?:webrtc|livekit|livekit_ffi|yapp_media_livekit|rtc)[\w:<>~{}]+)", t)
        print("     ", " < ".join(names[:7])[:400], flush=True)


if __name__ == "__main__":
    which, until = sys.argv[1], time.time() + 60 * float(sys.argv[2])
    listed = subprocess.run([f"{HERE}/threads-16", "--ignored", "--list"], capture_output=True, text=True).stdout
    tests = [t for t in re.findall(r"^(\S+): test$", listed, re.M) if "::held_up::" in t]
    tests = [t for t in tests if True]
    often = [t for t in tests if "whoever_is_let" in t]
    assert len(often) == 1
    print(len(tests), "tests", flush=True)
    assert tests
    counts, usual, n = collections.Counter(), {}, 0
    plan = [(t, 16, busy) for other in tests if other not in often for busy in (0, 2) for t in (often[0], other)]
    while time.time() < until:
        test, threads, busy = plan[n % len(plan)]
        n += 1
        end = multiprocessing.Event()
        spinners = [multiprocessing.Process(target=spin, args=(end,), daemon=True) for _ in range(busy * os.cpu_count())]
        [p.start() for p in spinners]
        start, looked = time.time(), False
        with tempfile.TemporaryFile("w+", errors="replace") as out:
            run = subprocess.Popen([f"{HERE}/threads-{threads}", "--ignored", "--nocapture", "--exact", test], cwd="crates/media-livekit", stdout=out, stderr=subprocess.STDOUT)
            while run.poll() is None and time.time() - start < 180:
                time.sleep(0.2)
                if not looked and time.time() - start > usual.get(test, 40) + 6:
                    looked = True
                    print(f"   {test.split('::')[-1]} with {threads} threads takes long:", flush=True)
                    stacks(run.pid)
            late = run.poll() is None
            if late:
                run.kill()
            code = run.wait()
            out.seek(0)
            text = out.read()
        end.set()
        [p.join() for p in spinners]
        took = time.time() - start
        ok = code == 0 and "1 passed" in text
        if ok and threads == 16:
            usual[test] = max(took, usual.get(test, 0))
        counts[test, threads, ok] += 1
        print(f"run {n}, {test.split('::')[-1]}, {threads} threads, busy {busy}: {'green' if ok else 'HUNG' if late else 'RED'}, {took:.0f} s", flush=True)
        if "STEP" in text:
            print("   ", " ".join(re.findall(r"STEP (\d+ [\d.]+m?s)", text)), flush=True)
        if not ok:
            print("\n".join("   " + l[:200] for l in re.findall(r"panicked at .*", text)), flush=True)
    for test in tests:
        print("==", test.split("::")[-1], "; ".join(f"{t} threads: {counts[test, t, True]} green, {counts[test, t, False]} red" for t in (2, 4, 16)))
