"""Scores the echo set (prepare.py) after a capture chain. Never plays audio.

Usage: python -I echo_eval.py <echo_set_dir> <label>=<out_dir>...

Per chain, averaged over the clips, by segment of each clip's timeline:
  far end alone                 mic level minus output level, dB: echo and the fan
                                noise under it, so AEC alone is held down by the noise
  noise removed (nobody talks)  mic level minus output level, dB
  (both capped at 60 dB: 60 means the output is silent there)
  PESQ / STOI near end alone    of the output against the near talker's clean speech
  PESQ / STOI double talk       the same while both talk
Levels are compared before the gain stage (pass those files), or AGC's gain counts as
"removed". PESQ and STOI, not SI-SDR: the APM's band-splitting filters shift phase, which
SI-SDR punishes and listeners don't hear. The output's delay against the near talker is
found by cross-correlation first.
"""

import os
import sys

import numpy as np
import soundfile as sf
from pesq import pesq
from pystoi import stoi
from scipy.signal import resample_poly

RATE = 48_000


def read(path):
    x, rate = sf.read(path, dtype="float64")
    assert rate == RATE
    return x


def lag(ref, out, max_lag=RATE // 10):
    size = 1 << (len(ref) + len(out) - 1).bit_length()
    xc = np.fft.irfft(np.fft.rfft(out, size) * np.conj(np.fft.rfft(ref, size)), size)
    return int(np.argmax(xc[: max_lag + 1]))


def quality(ref, est):
    return pesq(16_000, resample_poly(ref, 1, 3), resample_poly(est, 1, 3), "wb"), stoi(ref, est, RATE)


def level(x):
    return 10 * np.log10((x**2).mean() + 1e-20)


def main():
    set_dir = sys.argv[1]
    chains = [a.split("=", 1) for a in sys.argv[2:]]
    clips = sorted(f[:-9] for f in os.listdir(set_dir) if f.endswith(".segments"))
    print("| chain | removed, far end alone (dB) | noise removed (dB) | near end alone PESQ / STOI | double talk PESQ / STOI |")
    print("|---|---|---|---|---|")
    for label, out_dir in [("mic (unprocessed)", os.path.join(set_dir, "mic"))] + chains:
        erle, nr, near_sdr, dt_sdr = [], [], [], []
        for clip in clips:
            seg = {}
            for line in open(os.path.join(set_dir, f"{clip}.segments")):
                name, a, b = line.split()
                seg[name] = (int(a), int(b))
            mic = read(os.path.join(set_dir, "mic", f"{clip}.wav"))
            near = read(os.path.join(set_dir, "near", f"{clip}.wav"))
            out = read(os.path.join(out_dir, f"{clip}.wav"))
            d = lag(near, out)
            out = out[d:]
            # Processing stops at the last whole 10 ms frame: pad to the mic's length.
            out = np.concatenate([out, np.zeros(max(0, len(mic) - len(out)))])[: len(mic)]
            cut = lambda x, s: x[seg[s][0] : seg[s][1]]
            # Skip the first 0.3 s of the noise-only lead: adaptive parts settle there.
            n0 = (seg["noise"][0] + int(0.3 * RATE), seg["noise"][1])
            erle.append(min(60.0, level(cut(mic, "far")) - level(cut(out, "far"))))
            nr.append(min(60.0, level(mic[n0[0] : n0[1]]) - level(out[n0[0] : n0[1]])))
            near_sdr.append(quality(cut(near, "near"), cut(out, "near")))
            dt_sdr.append(quality(cut(near, "double"), cut(out, "double")))
        print(
            f"| {label} | {np.mean(erle):.1f} | {np.mean(nr):.1f} "
            f"| {np.mean([q[0] for q in near_sdr]):.2f} / {np.mean([q[1] for q in near_sdr]):.3f} "
            f"| {np.mean([q[0] for q in dt_sdr]):.2f} / {np.mean([q[1] for q in dt_sdr]):.3f} |"
        )


if __name__ == "__main__":
    main()
