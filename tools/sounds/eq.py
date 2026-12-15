"""The family EQ: one chain of RBJ-cookbook biquads (filters.py) for every sound.

It is a list of named stages with plain parameters (type, frequency, gain, Q), so a set made
in a DAW can match it with any parametric EQ: see docs/design/sounds.md, "EQ".
"""

from dataclasses import dataclass, replace

from filters import biquad, high_shelf, highpass, peaking, response_db


@dataclass(frozen=True)
class Eq:
    """The family EQ's stages, in the order they run. Gains in dB, frequencies in Hz."""

    # Low cut: a 12 dB/octave high-pass, against rumble only; the body stays.
    low_cut_hz: float = 80.0
    # Body: a broad lift for the low-mid weight a small speaker loses first.
    body_hz: float = 250.0
    body_db: float = 1.5
    body_q: float = 0.8
    # Presence: a gentle lift where the ear is most sensitive, for crispness.
    presence_hz: float = 3200.0
    presence_db: float = 4.0
    presence_q: float = 0.9
    # De-harsh: a dip where synthesized overtones pierce.
    harsh_hz: float = 7500.0
    harsh_db: float = -3.0
    harsh_q: float = 1.4
    # Air: a soft high shelf down, so nothing sizzles.
    air_hz: float = 10000.0
    air_db: float = -2.0

    def stages(self):
        """(name, coefficients) for each stage."""
        return [
            ("low cut", highpass(self.low_cut_hz)),
            ("body", peaking(self.body_hz, self.body_db, self.body_q)),
            ("presence", peaking(self.presence_hz, self.presence_db, self.presence_q)),
            ("de-harsh", peaking(self.harsh_hz, self.harsh_db, self.harsh_q)),
            ("air", high_shelf(self.air_hz, self.air_db)),
        ]

    def tweak(self, **changes):
        """This EQ with some stages changed, for one sound."""
        return replace(self, **changes)

    def apply(self, samples):
        for _, coeffs in self.stages():
            samples = biquad(samples, coeffs)
        return samples

    def response_db(self, freq):
        return sum(response_db(c, freq) for _, c in self.stages())


FAMILY = Eq()
