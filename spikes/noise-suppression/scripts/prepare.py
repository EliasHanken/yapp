"""Builds the spike's test sets from the downloaded corpora (see README.md).

Usage: python -I prepare.py <data_dir>

<data_dir>/vbd        VoiceBank-DEMAND test set, unpacked (Valentini-Botinhao 2017, CC BY 4.0)
<data_dir>/download/mssnsd   MS-SNSD noise clips (Freesound CC0 / DEMAND CC BY-SA 3.0), 16 kHz

Writes, all 48 kHz mono 16-bit:
<data_dir>/sets/mix/{noisy,clean}/<category>_<utt>.wav
    VoiceBank clean test speech + one noise category at 5 dB SNR, with 1.0 s of noise
    alone before the speech and 0.5 s after, so the noise left in speech pauses is
    measured exactly. Categories: keyboard, babble, fan, street.
<data_dir>/sets/vbd/{noisy,clean}/<utt>.wav
    The VoiceBank-DEMAND test set as published (824 clips), for numbers comparable
    with the literature.
<data_dir>/sets/echo/{mic,render,near}/<n>.wav
    A far-end talker played into a synthetic room and picked up again, plus a near-end
    talker and fan noise, for the AEC -> ML NS -> AGC pipeline.
"""

import os
import shutil
import sys

import numpy as np
import soundfile as sf
from scipy.signal import resample_poly

RATE = 48_000
SNR_DB = 5.0
LEAD_S, TAIL_S = 1.0, 0.5
PER_CATEGORY = 24
NOISES = {
    "keyboard": ["Typing_1.wav", "Typing_2.wav", "Typing_3.wav"],
    "babble": ["Babble_1.wav", "Babble_2.wav"],
    "fan": ["AirConditioner_1.wav", "AirConditioner_2.wav"],
    "street": ["Traffic_1.wav", "Square_1.wav"],
}


def read(path):
    x, rate = sf.read(path, dtype="float32", always_2d=True)
    x = x.mean(axis=1)
    if rate != RATE:
        assert RATE % rate == 0, (path, rate)
        x = resample_poly(x, RATE // rate, 1).astype(np.float32)
    return x


def write(path, x):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    sf.write(path, np.clip(x, -1, 1), RATE, subtype="PCM_16")


def active_rms(x):
    """RMS over 20 ms frames within 40 dB of the loudest: the speech, not its pauses."""
    n = RATE // 50
    frames = x[: len(x) // n * n].reshape(-1, n)
    energy = (frames**2).mean(axis=1)
    return np.sqrt(energy[energy > energy.max() * 1e-4].mean())


def mix_set(data, rng):
    clean_dir = os.path.join(data, "vbd", "clean_testset_wav")
    utts = sorted(f for f in os.listdir(clean_dir) if f.endswith(".wav"))
    out = os.path.join(data, "sets", "mix")
    shutil.rmtree(out, ignore_errors=True)
    for category, files in NOISES.items():
        noise = np.concatenate([read(os.path.join(data, "download", "mssnsd", f)) for f in files])
        for utt in rng.choice(utts, PER_CATEGORY, replace=False):
            speech = read(os.path.join(clean_dir, utt))
            clean = np.concatenate(
                [np.zeros(int(LEAD_S * RATE)), speech, np.zeros(int(TAIL_S * RATE))]
            ).astype(np.float32)
            start = rng.integers(0, len(noise) - len(clean))
            n = noise[start : start + len(clean)]
            n = n * active_rms(speech) / np.sqrt((n**2).mean()) / 10 ** (SNR_DB / 20)
            name = f"{category}_{utt}"
            write(os.path.join(out, "clean", name), clean)
            write(os.path.join(out, "noisy", name), clean + n)


def vbd_set(data):
    out = os.path.join(data, "sets", "vbd")
    for part, src in (("clean", "clean_testset_wav"), ("noisy", "noisy_testset_wav")):
        dst = os.path.join(out, part)
        if not os.path.isdir(dst):
            shutil.copytree(os.path.join(data, "vbd", src), dst)


def room(rng, delay_s=0.03, rt60_s=0.25, gain_db=-6.0):
    """A synthetic echo path: a delay, then exponentially decaying noise."""
    n = int(0.4 * RATE)
    t = np.arange(n) / RATE
    h = rng.standard_normal(n) * np.exp(-6.9 * t / rt60_s)
    h = np.concatenate([np.zeros(int(delay_s * RATE)), h])
    return h / np.sqrt((h**2).sum()) * 10 ** (gain_db / 20)


def echo_set(data, rng):
    """Far end alone, then near end alone, then both (double talk), over fan noise."""
    clean_dir = os.path.join(data, "vbd", "clean_testset_wav")
    utts = sorted(f for f in os.listdir(clean_dir) if f.endswith(".wav"))
    fan = read(os.path.join(data, "download", "mssnsd", "AirConditioner_1.wav"))
    out = os.path.join(data, "sets", "echo")
    shutil.rmtree(out, ignore_errors=True)
    for k in range(4):
        far1, far2, near1, near2 = (read(os.path.join(clean_dir, u)) for u in rng.choice(utts, 4, replace=False))
        gap = np.zeros(RATE // 2, dtype=np.float32)
        lead = np.zeros(RATE, dtype=np.float32)
        # Timeline: lead | far1 | gap | near1 | gap | far2 + near2 (double talk) | gap
        render = np.concatenate([lead, far1, gap, np.zeros_like(near1), gap, far2, gap])
        near = np.concatenate([lead, np.zeros_like(far1), gap, near1, gap, near2, gap])
        dt = len(far2) - len(near2)
        if dt < 0:
            render = np.concatenate([render, np.zeros(-dt, dtype=np.float32)])
        else:
            near = np.concatenate([near, np.zeros(dt, dtype=np.float32)])
        n = len(render)
        near = near[:n]
        echo = np.convolve(render, room(rng))[:n]
        noise = fan[:n] if len(fan) >= n else np.resize(fan, n)
        noise = noise * active_rms(near1) / np.sqrt((noise**2).mean()) / 10 ** (10 / 20)
        name = f"{k}.wav"
        write(os.path.join(out, "render", name), render)
        write(os.path.join(out, "near", name), near)
        write(os.path.join(out, "mic", name), near + echo + noise)
        # Where each part is, for the metrics (in samples).
        a = len(lead)
        b = a + len(far1)
        c = b + len(gap)
        d = c + len(near1)
        with open(os.path.join(out, f"{k}.segments"), "w") as f:
            f.write(f"noise 0 {a}\nfar {a} {b}\nnear {c} {d}\ndouble {d + len(gap)} {n}\n")


def main():
    data = sys.argv[1]
    rng = np.random.default_rng(20261215)
    mix_set(data, rng)
    vbd_set(data)
    echo_set(data, rng)
    for s in ("mix", "vbd"):
        print(s, len(os.listdir(os.path.join(data, "sets", s, "noisy"))), "clips")


if __name__ == "__main__":
    main()
