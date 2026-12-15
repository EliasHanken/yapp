"""The sound set: what each sound is for and the notes it is made of.

Everything is in D major pentatonic (D E F# A B), which has no semitone clashes, so any
two sounds that overlap still agree. The motif is the rising A-D-F# ("5-1-3"): the ring
states it, joining plays it up, leaving plays it down. See docs/design/sounds.md.
"""

from dataclasses import dataclass

import analysis
import synth

# Note frequencies (equal temperament, A4 = 440 Hz).
E4 = 329.63
F_SHARP4 = 369.99
A4 = 440.00
B4 = 493.88
D5 = 587.33
E5 = 659.26
F_SHARP5 = 739.99
A5 = 880.00
D6 = 1174.66


@dataclass(frozen=True)
class Sound:
    name: str
    purpose: str
    character: str
    # Loudness target in LUFS (gated, 100 ms blocks; see analysis.loudness).
    lufs: float
    max_seconds: float
    # (start seconds, level, freq, note seconds, note options)
    notes: tuple


def _n(start, freq, seconds, level=1.0, **options):
    return (start, level, freq, seconds, options)


# UI blips sit at -20 LUFS; the incoming ring a little louder, because it has to be
# noticed from across the room; the caller's ringback and message softer, because the
# person is already looking at the app or didn't ask to be interrupted.
UI = -20.0

SOUNDS = (
    Sound(
        name="ring_incoming",
        purpose="Someone is calling you. Loops while it rings; the app spaces it out and softens it over time.",
        character="The motif, stated twice: up A-D-F#, then an answering D-F#. Slow attack on the first note so it never jolts.",
        lufs=-18.0,
        max_seconds=2.0,
        notes=(
            _n(0.00, A4, 0.30, 0.8, attack=0.030),
            _n(0.15, D5, 0.30, 0.9, attack=0.012),
            _n(0.30, F_SHARP5, 0.60, 1.0, attack=0.012),
            _n(0.75, D5, 0.30, 0.75, attack=0.012),
            _n(0.90, F_SHARP5, 0.55, 0.85, attack=0.012),
        ),
    ),
    Sound(
        name="ring_outgoing",
        purpose="You are calling someone and it is ringing on their side. Loops until they answer or you hang up.",
        character="One soft, low A+D chord, struck once per loop: patient, clearly not the incoming ring.",
        lufs=-23.0,
        max_seconds=1.0,
        notes=(
            _n(0.00, A4, 0.70, 0.8, attack=0.020, brightness=0.6),
            _n(0.00, D5, 0.70, 0.7, attack=0.020, brightness=0.6),
        ),
    ),
    Sound(
        name="join_self",
        purpose="You joined a voice channel or call.",
        character="The motif going up, quick: A-D-F#.",
        lufs=UI,
        max_seconds=0.5,
        notes=(
            _n(0.00, A4, 0.16, 0.85),
            _n(0.07, D5, 0.16, 0.9),
            _n(0.14, F_SHARP5, 0.30, 1.0),
        ),
    ),
    Sound(
        name="leave_self",
        purpose="You left voice, or your call ended.",
        character="The motif going down: F#-D-A, a little slower and darker.",
        lufs=UI,
        max_seconds=0.5,
        notes=(
            _n(0.00, F_SHARP5, 0.18, 0.9, brightness=0.8),
            _n(0.08, D5, 0.18, 0.9, brightness=0.8),
            _n(0.16, A4, 0.30, 1.0, brightness=0.8),
        ),
    ),
    Sound(
        name="join_other",
        purpose="Someone joined your call. One sound for a burst of joins.",
        character="Two notes up, D-F#: the tail of the motif, lighter than your own join.",
        lufs=UI - 2,
        max_seconds=0.35,
        notes=(
            _n(0.00, D5, 0.14, 0.9),
            _n(0.08, F_SHARP5, 0.24, 1.0),
        ),
    ),
    Sound(
        name="leave_other",
        purpose="Someone left your call.",
        character="Two notes down, F#-D.",
        lufs=UI - 2,
        max_seconds=0.35,
        notes=(
            _n(0.00, F_SHARP5, 0.14, 0.9, brightness=0.8),
            _n(0.08, D5, 0.24, 1.0, brightness=0.8),
        ),
    ),
    Sound(
        name="mute",
        purpose="You muted your microphone.",
        character="A short, damped step down a fourth (E-B): a door closing softly.",
        lufs=UI,
        max_seconds=0.25,
        notes=(
            _n(0.00, E5, 0.08, 0.9, decay=0.03, brightness=0.5),
            _n(0.06, B4, 0.14, 1.0, decay=0.04, brightness=0.5),
        ),
    ),
    Sound(
        name="unmute",
        purpose="You unmuted your microphone.",
        character="The same step going up (B-E), a little brighter: the door opening.",
        lufs=UI,
        max_seconds=0.25,
        notes=(
            _n(0.00, B4, 0.08, 0.9, decay=0.03),
            _n(0.06, E5, 0.14, 1.0, decay=0.04),
        ),
    ),
    Sound(
        name="deafen",
        purpose="You deafened (muted what you hear as well).",
        character="Mute's step with a third note an octave down (E-B-E): the same gesture, further.",
        lufs=UI,
        max_seconds=0.35,
        notes=(
            _n(0.00, E5, 0.08, 0.9, decay=0.03, brightness=0.5),
            _n(0.06, B4, 0.08, 0.9, decay=0.03, brightness=0.5),
            _n(0.12, E4, 0.18, 1.0, decay=0.05, brightness=0.5),
        ),
    ),
    Sound(
        name="undeafen",
        purpose="You undeafened.",
        character="Deafen reversed (E-B-E going up).",
        lufs=UI,
        max_seconds=0.35,
        notes=(
            _n(0.00, E4, 0.08, 0.9, decay=0.03),
            _n(0.06, B4, 0.08, 0.9, decay=0.03),
            _n(0.12, E5, 0.18, 1.0, decay=0.05),
        ),
    ),
    Sound(
        name="call_ended",
        purpose="Someone declined your call, or a call you were ringing for stopped unanswered.",
        character="Two low, slow notes down (B-F#), outside the motif's register: final, not alarming.",
        lufs=UI - 1,
        max_seconds=0.6,
        notes=(
            _n(0.00, B4, 0.22, 0.9, attack=0.012, brightness=0.6),
            _n(0.16, F_SHARP4, 0.40, 1.0, attack=0.012, brightness=0.6),
        ),
    ),
    Sound(
        name="message",
        purpose="A mention or direct message while YAPP isn't the focused window.",
        character="A quiet high A-D pair, close together, like a glass tapped twice.",
        lufs=-26.0,
        max_seconds=0.35,
        notes=(
            _n(0.00, A5, 0.10, 0.8, decay=0.04),
            _n(0.05, D6, 0.26, 1.0, decay=0.07),
        ),
    ),
)


def render(sound):
    """The sound's samples, normalized to its loudness target."""
    placed = [
        (start, level, synth.note(freq, seconds, **options))
        for start, level, freq, seconds, options in sound.notes
    ]
    samples = synth.mix(placed)
    gain_db = sound.lufs - analysis.loudness(samples)
    return synth.scale(samples, 10 ** (gain_db / 20))
