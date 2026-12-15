"""Measuring sounds without listening to them: loudness, peaks, clicks, and WAV output.

Samples are lists of floats in [-1, 1], mono, at SAMPLE_RATE.
"""

import math
import random
import struct
import wave

from filters import SAMPLE_RATE, biquad, highpass, lowpass

# Highest allowed true peak: -1 dBTP, the usual ceiling that leaves room for the
# overshoot a resampler or lossy codec adds.
PEAK_CEILING = 10 ** (-1 / 20)

# ITU-R BS.1770 K-weighting at 48 kHz: a high shelf (the head's effect) then a high
# pass (the "RLB" curve). Coefficients are the standard's own for this rate.
_SHELF = ((1.53512485958697, -2.69169618940638, 1.19839281085285), (-1.69065929318241, 0.73248077421585))
_HIGH_PASS = ((1.0, -2.0, 1.0), (-1.99004745483398, 0.99007225036621))

# BS.1770 measures programme loudness in 400 ms blocks; our sounds are often shorter
# than one block, so we use 100 ms blocks (75 % overlap) with the standard's gates.
_BLOCK = SAMPLE_RATE // 10
_STEP = _BLOCK // 4
_ABSOLUTE_GATE = -70.0
_RELATIVE_GATE = -10.0


def _block_loudness(power):
    return -0.691 + 10 * math.log10(power) if power > 0 else -math.inf


def loudness(samples):
    """Gated loudness in LUFS: BS.1770 K-weighting and gates, over 100 ms blocks.

    Silence before or after a sound barely changes the result, unlike a plain RMS.
    """
    k = biquad(biquad(samples, _SHELF), _HIGH_PASS)
    squares = [s * s for s in k]
    # Pad so a sound shorter than a block still makes one block.
    squares += [0.0] * max(0, _BLOCK - len(squares))
    powers = []
    running = sum(squares[:_BLOCK])
    start = 0
    while True:
        powers.append(running / _BLOCK)
        nxt = start + _STEP
        if nxt + _BLOCK > len(squares):
            break
        running += sum(squares[start + _BLOCK : nxt + _BLOCK]) - sum(squares[start:nxt])
        start = nxt
    above = [p for p in powers if _block_loudness(p) > _ABSOLUTE_GATE]
    if not above:
        return -math.inf
    relative = _block_loudness(sum(above) / len(above)) + _RELATIVE_GATE
    gated = [p for p in above if _block_loudness(p) > relative]
    return _block_loudness(sum(gated) / len(gated))


def sample_peak(samples):
    return max((abs(s) for s in samples), default=0.0)


# 4x oversampling with a Hann-windowed sinc, as BS.1770 Annex 2 suggests for true peak.
_OVERSAMPLE = 4
_TAPS = 16


def _interpolate(samples, i, frac):
    total = 0.0
    for k in range(-_TAPS + 1, _TAPS + 1):
        j = i + k
        if 0 <= j < len(samples):
            t = frac - k
            sinc = 1.0 if t == 0 else math.sin(math.pi * t) / (math.pi * t)
            window = 0.5 + 0.5 * math.cos(math.pi * t / _TAPS)
            total += samples[j] * sinc * window
    return total


def true_peak(samples):
    """The peak of the waveform between samples too, estimated by 4x oversampling."""
    peak = sample_peak(samples)
    best = peak
    # Overshoot between samples is at most a few dB, so only look near the loud parts.
    for i, s in enumerate(samples):
        if abs(s) >= 0.5 * peak:
            for step in range(1, _OVERSAMPLE):
                best = max(best, abs(_interpolate(samples, i, step / _OVERSAMPLE)))
    return best


def has_click(samples):
    """Whether the sound starts or stops abruptly: not at silence, or jumping to a
    loud level within the first or last half millisecond (a mallet's hit takes a few
    milliseconds; a click takes one sample)."""
    if not samples:
        return False
    edge = SAMPLE_RATE // 2000
    peak = sample_peak(samples) or 1.0
    if abs(samples[0]) > 1e-3 or abs(samples[-1]) > 1e-3:
        return True
    return sample_peak(samples[:edge]) > 0.1 * peak or sample_peak(samples[-edge:]) > 0.1 * peak


# Bands for the spectral balance check: where "thin" (no body), "harsh" and "sizzle"
# show up as numbers. Edges in Hz.
BANDS = (
    ("rumble", None, 80),
    ("low", 80, 150),
    ("body", 150, 400),
    ("mid", 400, 2000),
    ("presence", 2000, 5000),
    ("harsh", 5000, 10000),
    ("air", 10000, None),
)


# The two stages' Qs of a 4th-order Butterworth filter (flat passband).
_BUTTER4 = (0.5412, 1.3066)


def _energy(samples):
    return sum(s * s for s in samples)


def bands(samples):
    """Each band's share of the sound's energy, in dB (0 = all of it). Bands are cut
    with 4th-order Butterworth filters each side, so edges overlap a little."""
    total = _energy(samples) or 1e-30
    out = {}
    for name, lo, hi in BANDS:
        x = samples
        if lo is not None:
            x = biquad(biquad(x, highpass(lo, _BUTTER4[0])), highpass(lo, _BUTTER4[1]))
        if hi is not None:
            x = biquad(biquad(x, lowpass(hi, _BUTTER4[0])), lowpass(hi, _BUTTER4[1]))
        out[name] = 10 * math.log10(max(_energy(x), 1e-30) / total)
    return out


def db(x):
    return 20 * math.log10(x) if x > 0 else -math.inf


def write_wav(file, samples):
    """Write 48 kHz 16-bit mono PCM, with seeded TPDF dither so output is reproducible."""
    rng = random.Random(0)
    frames = bytearray()
    for s in samples:
        # Digital silence stays exactly zero, so files start and end at rest.
        dither = (rng.random() - rng.random()) / 32768 if s else 0.0
        v = max(-32768, min(32767, round((s + dither) * 32767)))
        frames += struct.pack("<h", v)
    with wave.open(file, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(SAMPLE_RATE)
        w.writeframes(bytes(frames))


def read_wav(path):
    with wave.open(str(path), "rb") as w:
        assert (w.getnchannels(), w.getsampwidth(), w.getframerate()) == (1, 2, SAMPLE_RATE)
        raw = w.readframes(w.getnframes())
    return [v / 32767 for (v,) in struct.iter_unpack("<h", raw)]
