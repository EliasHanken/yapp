"""Scores processed clips against their clean references. Never plays audio.

Usage: python -I evaluate.py <set_dir> <out_root> <candidate>...

<set_dir>/{clean,noisy}/*.wav     references and inputs (prepare.py)
<out_root>/<candidate>/*.wav      what `ns process` wrote for each candidate

Per clip: the candidate's delay (cross-correlation with the clean reference, 0-100 ms),
then, after removing that delay:
  PESQ   wide-band (ITU-T P.862.2), on 16 kHz copies; 1.0-4.6, higher is better
  STOI   short-time objective intelligibility; 0-1, higher is better
  SI-SDR scale-invariant signal-to-distortion ratio at 48 kHz, dB
  NR     noise reduction where nobody speaks: input minus output level, in dB, over
         20 ms frames where the clean reference is more than 50 dB below its peak;
         capped at 60 dB per clip (60 means the pauses come out silent)
Prints one row per candidate and noise category (the file name's prefix before "_",
or the VoiceBank-DEMAND log's noise type) and writes <out_root>/<set>.csv.
"""

import csv
import os
import sys

import numpy as np
import soundfile as sf
from pesq import pesq
from pystoi import stoi
from scipy.signal import resample_poly

RATE = 48_000
MAX_LAG = RATE // 10
NR_CAP_DB = 60.0


def read(path):
    x, rate = sf.read(path, dtype="float64")
    assert rate == RATE, path
    return x


def delay(ref, out):
    """Samples by which `out` lags `ref`, from 0 to MAX_LAG."""
    n = len(ref) + len(out)
    size = 1 << (n - 1).bit_length()
    xc = np.fft.irfft(np.fft.rfft(out, size) * np.conj(np.fft.rfft(ref, size)), size)
    return int(np.argmax(xc[: MAX_LAG + 1]))


def si_sdr(ref, est):
    ref = ref - ref.mean()
    est = est - est.mean()
    target = (est @ ref) / (ref @ ref + 1e-12) * ref
    return 10 * np.log10((target @ target) / ((est - target) @ (est - target) + 1e-12))


def noise_reduction(ref, noisy, out):
    n = RATE // 50
    m = min(len(ref), len(noisy), len(out)) // n * n
    e = lambda x: (x[:m].reshape(-1, n) ** 2).mean(axis=1)
    er, en, eo = e(ref), e(noisy), e(out)
    quiet = er < er.max() * 1e-5
    if quiet.sum() < 10:
        return float("nan")
    return min(NR_CAP_DB, 10 * np.log10(en[quiet].sum() / (eo[quiet].sum() + 1e-20)))


def category(name, vbd_log):
    stem = name[:-4]
    return vbd_log.get(stem) or stem.split("_")[0]


def main():
    set_dir, out_root, candidates = sys.argv[1], sys.argv[2], sys.argv[3:]
    set_name = os.path.basename(os.path.normpath(set_dir))
    vbd_log = {}
    log = os.path.join(set_dir, "..", "..", "vbd", "log_testset.txt")
    if set_name == "vbd" and os.path.exists(log):
        vbd_log = {line.split()[0]: line.split()[1] for line in open(log)}
    names = sorted(f for f in os.listdir(os.path.join(set_dir, "noisy")) if f.endswith(".wav"))
    rows = []
    for cand in ["noisy"] + candidates:
        for name in names:
            ref = read(os.path.join(set_dir, "clean", name))
            noisy = read(os.path.join(set_dir, "noisy", name))
            out = noisy if cand == "noisy" else read(os.path.join(out_root, cand, name))
            lag = 0 if cand == "noisy" else delay(ref, out)
            out = out[lag:]
            m = min(len(ref), len(out))
            r, o, nz = ref[:m], out[:m], noisy[:m]
            r16, o16 = resample_poly(r, 1, 3), resample_poly(o, 1, 3)
            try:
                p = pesq(16_000, r16, o16, "wb")
            except Exception:
                p = float("nan")
            rows.append(
                {
                    "candidate": cand,
                    "clip": name,
                    "category": category(name, vbd_log),
                    "delay_ms": lag / RATE * 1000,
                    "pesq": p,
                    "stoi": stoi(r, o, RATE, extended=False),
                    "si_sdr": si_sdr(r, o),
                    "nr_db": noise_reduction(r, nz, o),
                }
            )
        print(f"scored {cand}", file=sys.stderr)
    with open(os.path.join(out_root, f"{set_name}.csv"), "w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0]))
        w.writeheader()
        w.writerows(rows)
    cats = sorted({r["category"] for r in rows})
    print(f"| {set_name} | category | PESQ | STOI | SI-SDR dB | NR dB | delay ms (median) |")
    print("|---|---|---|---|---|---|---|")
    for cand in ["noisy"] + candidates:
        for cat in cats + ["all"]:
            sel = [r for r in rows if r["candidate"] == cand and (cat == "all" or r["category"] == cat)]
            mean = lambda k: np.nanmean([r[k] for r in sel])
            print(
                f"| {cand} | {cat} | {mean('pesq'):.2f} | {mean('stoi'):.3f} | {mean('si_sdr'):.1f} "
                f"| {mean('nr_db'):.1f} | {np.median([r['delay_ms'] for r in sel]):.1f} |"
            )


if __name__ == "__main__":
    main()
