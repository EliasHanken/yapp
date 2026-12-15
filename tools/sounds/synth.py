"""YAPP's one timbre: a soft mallet on a glass bar, built from a few decaying partials.

Every sound in the set is a few of these notes, so the set sounds like one family.
"""

import math

from analysis import SAMPLE_RATE

# (frequency ratio, level, decay as a share of the note's decay). The fundamental and a
# copy 4 cents sharp give a slow shimmer; the 2nd and 4th partials give the "glass" and
# spread energy up to 2-5 kHz, so the sound survives high-frequency hearing loss and small
# laptop speakers, but they die away fast so the tail is round, not shrill.
_PARTIALS = (
    (1.0, 1.0, 1.0),
    (1.0023, 0.35, 1.0),
    (2.0, 0.20, 0.5),
    (4.0, 0.16, 0.18),
)

# Every note fades out over its last few milliseconds, so it ends at silence.
_RELEASE = 0.012


def note(freq, seconds, attack=0.008, decay=None, brightness=1.0):
    """One note: raised-cosine attack, exponential decay, faded to silence at the end.

    `decay` is the time constant in seconds (default: a quarter of the note).
    `brightness` scales the upper partials (below 1 is darker, as for "mute").
    """
    n = int(seconds * SAMPLE_RATE)
    tau = decay if decay is not None else seconds / 4
    attack_n = max(1, int(attack * SAMPLE_RATE))
    release_n = int(_RELEASE * SAMPLE_RATE)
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
        remaining = n - 1 - i
        if remaining < release_n:
            env *= 0.5 - 0.5 * math.cos(math.pi * remaining / release_n)
        out.append(v * env)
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
