"""Runs one test program fifteen times, quiet or beside two busy programs a processor. Not for main."""
import multiprocessing, os, re, subprocess, sys, time


def spin():
    while True:
        pass


if __name__ == "__main__":
    program, busy = sys.argv[1], sys.argv[2] == "busy"
    spinners = [multiprocessing.Process(target=spin, daemon=True) for _ in range(2 * os.cpu_count() if busy else 0)]
    [p.start() for p in spinners]
    green = 0
    for n in range(1, 16):
        start = time.time()
        r = subprocess.run([program], cwd="crates/media-livekit", stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace", timeout=900,
                           env={**os.environ, "RUST_TEST_THREADS": "8"})
        result = re.findall(r"^test result: .*", r.stdout, re.M)
        green += r.returncode == 0
        print(f"== run {n}, {sys.argv[2]}: {'green' if r.returncode == 0 else 'RED'}, {time.time() - start:.0f} s, {result and result[0][13:80]}", flush=True)
        if r.returncode:
            print("\n".join("== " + l[:220] for l in re.findall(r"^test .*FAILED|panicked at .*\n.*", r.stdout, re.M)), flush=True)
            print(r.stdout[-5000:], flush=True)
    print(f"== {green} of 15 green, {sys.argv[2]}")
    sys.exit(green != 15)
