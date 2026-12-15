"""YAPP's one timbre: a soft wooden mallet, like a marimba bar, with a short hit.

Every sound in the set is a few of these notes, so the set sounds like one family.
"""

import math
import random

from filters import SAMPLE_RATE, biquad, highpass, lowpass

# (frequency ratio, level, decay as a share of the note's decay). All harmonic, so
# nothing beats or shimmers (that is what made the first set "chimy"). The fundamental
# carries the body; the 2nd and 3rd round it out like a wooden bar; the 4th is the
# marimba's tuned overtone, gone within a few tens of milliseconds, which reads as wood
# rather than metal.
_PARTIALS = (
    (1.0, 1.0, 1.0),
    (2.0, 0.30, 0.55),
    (3.0, 0.10, 0.35),
    (4.0, 0.18, 0.15),
    # An edge from the 6th and 8th: presence (1-5 kHz on our notes), dying away four to
    # five times faster than the body so the tail stays round.
    (6.0, 0.20, 0.25),
    (8.0, 0.12, 0.18),
)

# The mallet's hit: a few milliseconds of noise, band-limited to the presence range, so
# the note starts crisp instead of blooming. Seeded: rebuilds are identical.
_HIT_SECONDS = 0.006
_HIT_DECAY = 0.0016
_HIT_BAND = (1200.0, 4500.0)

# Every note fades out over its last few milliseconds, so it ends at silence.
_RELEASE = 0.012


def _hit(n, seed):
    rng = random.Random(seed)
    noise = [rng.uniform(-1.0, 1.0) for _ in range(n)]
    lo, hi = _HIT_BAND
    # Steeper above, so the hit stays out of the 6-10 kHz range that pierces.
    noise = biquad(biquad(biquad(noise, highpass(lo)), lowpass(hi)), lowpass(hi))
    # A 1.5 ms ramp: still a hit, but never a click.
    ramp = max(1, int(0.0015 * SAMPLE_RATE))
    out = []
    for i, x in enumerate(noise):
        t = i / SAMPLE_RATE
        env = math.exp(-t / _HIT_DECAY)
        if i < ramp:
            env *= 0.5 - 0.5 * math.cos(math.pi * i / ramp)
        out.append(x * env)
    return out


def note(freq, seconds, attack=0.0025, decay=None, brightness=1.0, hit=0.6):
    """One note: a short raised-cosine attack with a noise hit, exponential decay, faded
    to silence at the end.

    `decay` is the time constant in seconds (default: a fifth of the note).
    `brightness` scales the upper partials (below 1 is darker, as for "mute").
    `hit` is the level of the mallet's hit (0 for none).
    """
    n = int(seconds * SAMPLE_RATE)
    tau = decay if decay is not None else seconds / 5
    attack_n = max(1, int(attack * SAMPLE_RATE))
    release_n = int(_RELEASE * SAMPLE_RATE)
    hit_n = min(n, int(_HIT_SECONDS * SAMPLE_RATE))
    click = _hit(hit_n, seed=round(freq * 100)) if hit else []
    out = []
    for i in range(n):
        t = i / SAMPLE_RATE
        v = 0.0
        for ratio, level, tau_share in _PARTIALS:
            if ratio > 1.01:
                level *= brightness
            v += level * math.exp(-t / (tau * tau_share)) * math.sin(2 * math.pi * freq * ratio * t)
        env = 1.0
        if i < attack_n:
            env = 0.5 - 0.5 * math.cos(math.pi * i / attack_n)
        v *= env
        if i < len(click):
            v += hit * click[i]
        remaining = n - 1 - i
        if remaining < release_n:
            v *= 0.5 - 0.5 * math.cos(math.pi * remaining / release_n)
        out.append(v)
    return out


def fade_edges(samples, seconds):
    """Raised-cosine fade in and out over `seconds` at each end."""
    n = min(len(samples) // 2, int(seconds * SAMPLE_RATE))
    out = list(samples)
    for i in range(n):
        g = 0.5 - 0.5 * math.cos(math.pi * i / n)
        out[i] *= g
        out[-1 - i] *= g
    return out


def fade_out(samples, seconds):
    """Raised-cosine fade over the last `seconds`, ending on an exact zero."""
    n = min(len(samples), int(seconds * SAMPLE_RATE))
    out = list(samples)
    for i in range(n):
        out[-1 - i] *= 0.5 - 0.5 * math.cos(math.pi * i / n)
    return out


def mix(placed, extra_tail=0.0):
    """Lay notes out on a timeline: `placed` is a list of (start seconds, level, samples)."""
    end = max(int(start * SAMPLE_RATE) + len(s) for start, _, s in placed)
    out = [0.0] * (end + int(extra_tail * SAMPLE_RATE))
    for start, level, samples in placed:
        offset = int(start * SAMPLE_RATE)
        for i, s in enumerate(samples):
            out[offset + i] += level * s
    return out


def scale(samples, gain):
    return [s * gain for s in samples]
