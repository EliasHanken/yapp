"""The sound set: what each sound is for, the notes it is made of, and its EQ.

Everything is in D major pentatonic (D E F# A B), which has no semitone clashes, so any
two sounds that overlap still agree. The motif is the rising A-D-F# ("5-1-3"): the ring
states it, joining plays it up, leaving plays it down. Notes sit mostly between 150 and
400 Hz, where the body is; the mallet's hit and the upper partials carry the crispness.
See docs/design/sounds.md.
"""

from dataclasses import dataclass, field

import analysis
import synth
from eq import FAMILY, Eq

# Note frequencies (equal temperament, A4 = 440 Hz).
E3 = 164.81
F_SHARP3 = 185.00
A3 = 220.00
B3 = 246.94
D4 = 293.66
E4 = 329.63
F_SHARP4 = 369.99
A4 = 440.00
D5 = 587.33

# After the notes end, filters ring on briefly; this much is kept, then faded.
_EQ_TAIL = 0.03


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
    # The family EQ, with this sound's tweaks.
    eq: Eq = field(default=FAMILY)
    # The least share of energy in the body band (150-400 Hz), in dB: below it the
    # sound is thin. High sounds (the message) carry less by design.
    min_body_db: float = -10.0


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
        character="The motif, stated twice on a wooden mallet: up A-D-F#, then an answering D-F#. Round, with a clear hit and a short ring-out.",
        lufs=-18.0,
        max_seconds=2.0,
        notes=(
            _n(0.00, A3, 0.26, 0.85),
            _n(0.15, D4, 0.26, 0.9),
            _n(0.30, F_SHARP4, 0.45, 1.0),
            _n(0.75, D4, 0.26, 0.8),
            _n(0.90, F_SHARP4, 0.42, 0.9),
        ),
        # It repeats, so a little less above the presence range.
        eq=FAMILY.tweak(harsh_db=-4.0),
    ),
    Sound(
        name="ring_outgoing",
        purpose="You are calling someone and it is ringing on their side. Loops until they answer or you hang up.",
        character="One soft, low A+D chord, struck once per loop: patient, clearly not the incoming ring.",
        lufs=-23.0,
        max_seconds=1.0,
        notes=(
            _n(0.00, A3, 0.55, 0.8, brightness=0.6, hit=0.2),
            _n(0.00, D4, 0.55, 0.7, brightness=0.6, hit=0.2),
        ),
    ),
    Sound(
        name="join_self",
        purpose="You joined a voice channel or call.",
        character="The motif going up, quick: A-D-F#.",
        lufs=UI,
        max_seconds=0.5,
        notes=(
            _n(0.00, A3, 0.14, 0.85),
            _n(0.07, D4, 0.14, 0.9),
            _n(0.14, F_SHARP4, 0.26, 1.0),
        ),
    ),
    Sound(
        name="leave_self",
        purpose="You left voice, or your call ended.",
        character="The motif going down: F#-D-A, a little slower and darker.",
        lufs=UI,
        max_seconds=0.5,
        notes=(
            _n(0.00, F_SHARP4, 0.16, 0.9, brightness=0.8),
            _n(0.08, D4, 0.16, 0.9, brightness=0.8),
            _n(0.16, A3, 0.28, 1.0, brightness=0.8),
        ),
    ),
    Sound(
        name="moved",
        purpose="Someone moved you to another voice room.",
        character="Out and in again: D-A down, a breath, then D-F# up into the new room.",
        # As loud as the ring: your microphone opens soon, and you may be looking at
        # something else.
        lufs=-18.0,
        max_seconds=0.75,
        notes=(
            _n(0.00, D4, 0.14, 0.9, brightness=0.8),
            _n(0.08, A3, 0.18, 0.9, brightness=0.8),
            _n(0.30, D4, 0.14, 0.9),
            _n(0.38, F_SHARP4, 0.28, 1.0),
        ),
    ),
    Sound(
        name="join_other",
        purpose="Someone joined your call. One sound for a burst of joins.",
        character="Two notes up, D-F#: the tail of the motif, lighter than your own join.",
        lufs=UI - 2,
        max_seconds=0.35,
        notes=(
            _n(0.00, D4, 0.13, 0.9),
            _n(0.08, F_SHARP4, 0.22, 1.0),
        ),
    ),
    Sound(
        name="leave_other",
        purpose="Someone left your call.",
        character="Two notes down, F#-D.",
        lufs=UI - 2,
        max_seconds=0.35,
        notes=(
            _n(0.00, F_SHARP4, 0.13, 0.9, brightness=0.8),
            _n(0.08, D4, 0.22, 1.0, brightness=0.8),
        ),
    ),
    Sound(
        name="mute",
        purpose="You muted your microphone.",
        character="A short, damped step down a fourth (E-B): a door closing softly.",
        lufs=UI,
        max_seconds=0.25,
        notes=(
            _n(0.00, E4, 0.08, 0.9, decay=0.03, brightness=0.5),
            _n(0.06, B3, 0.14, 1.0, decay=0.04, brightness=0.5),
        ),
    ),
    Sound(
        name="unmute",
        purpose="You unmuted your microphone.",
        character="The same step going up (B-E), a little brighter: the door opening.",
        lufs=UI,
        max_seconds=0.25,
        notes=(
            _n(0.00, B3, 0.08, 0.9, decay=0.03),
            _n(0.06, E4, 0.14, 1.0, decay=0.04),
        ),
    ),
    Sound(
        name="deafen",
        purpose="You deafened (muted what you hear as well).",
        character="Mute's step with a third note an octave down (E-B-E): the same gesture, further.",
        lufs=UI,
        max_seconds=0.35,
        notes=(
            _n(0.00, E4, 0.08, 0.9, decay=0.03, brightness=0.5),
            _n(0.06, B3, 0.08, 0.9, decay=0.03, brightness=0.5),
            _n(0.12, E3, 0.18, 1.0, decay=0.05, brightness=0.5),
        ),
    ),
    Sound(
        name="undeafen",
        purpose="You undeafened.",
        character="Deafen reversed (E-B-E going up).",
        lufs=UI,
        max_seconds=0.35,
        notes=(
            _n(0.00, E3, 0.08, 0.9, decay=0.03),
            _n(0.06, B3, 0.08, 0.9, decay=0.03),
            _n(0.12, E4, 0.18, 1.0, decay=0.05),
        ),
    ),
    Sound(
        name="call_ended",
        purpose="Someone declined your call, or nobody answered it.",
        character="Two low, slow notes down (B-F#), below the motif: final, not alarming.",
        lufs=UI - 1,
        max_seconds=0.6,
        notes=(
            _n(0.00, B3, 0.22, 0.9, brightness=0.6, hit=0.25),
            _n(0.16, F_SHARP3, 0.38, 1.0, brightness=0.6, hit=0.25),
        ),
    ),
    Sound(
        name="message",
        purpose="A mention or direct message while YAPP isn't the focused window.",
        character="A quiet A-D pair, close together, like a wooden bar tapped twice.",
        lufs=-26.0,
        max_seconds=0.35,
        notes=(
            _n(0.00, A4, 0.10, 0.8, decay=0.04, brightness=0.7),
            _n(0.05, D5, 0.26, 1.0, decay=0.07, brightness=0.7),
        ),
        # Higher than the rest, so it carries less body; its upper partials are softer
        # and the de-harsh dip deeper, as they reach the 6-10 kHz range.
        eq=FAMILY.tweak(harsh_db=-5.0),
        min_body_db=-20.0,
    ),
)


def render(sound):
    """The sound's samples: notes, then its EQ, normalized to its loudness target."""
    placed = [
        (start, level, synth.note(freq, seconds, **options))
        for start, level, freq, seconds, options in sound.notes
    ]
    samples = synth.mix(placed, extra_tail=_EQ_TAIL)
    samples = sound.eq.apply(samples)
    samples = synth.fade_out(samples, _EQ_TAIL)
    gain_db = sound.lufs - analysis.loudness(samples)
    return synth.scale(samples, 10 ** (gain_db / 20))
