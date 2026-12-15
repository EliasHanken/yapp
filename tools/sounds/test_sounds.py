"""Tests for the sound generator: `python3 -m unittest discover tools/sounds`.

Nothing here plays audio; every check is arithmetic on samples.
"""

import io
import math
import unittest
import wave

import analysis
import synth
from sound_set import SOUNDS, render


def sine(freq, seconds, amp=0.5, sr=analysis.SAMPLE_RATE):
    return [amp * math.sin(2 * math.pi * freq * i / sr) for i in range(int(seconds * sr))]


class Loudness(unittest.TestCase):
    def test_a_full_scale_1khz_sine_reads_about_minus_3_lufs(self):
        # BS.1770 is calibrated so a 0 dBFS 997 Hz sine on one channel reads -3.01 LUFS.
        lufs = analysis.loudness(sine(997, 1.0, amp=1.0))
        self.assertAlmostEqual(lufs, -3.01, delta=0.1)

    def test_halving_the_amplitude_lowers_loudness_by_six_db(self):
        loud = analysis.loudness(sine(1000, 0.5, amp=0.5))
        quiet = analysis.loudness(sine(1000, 0.5, amp=0.25))
        self.assertAlmostEqual(loud - quiet, 6.02, delta=0.05)

    def test_silence_before_and_after_barely_changes_loudness(self):
        tone = sine(800, 0.3)
        padded = [0.0] * 24000 + tone + [0.0] * 24000
        # A plain RMS would read 6 dB quieter; the gates keep it within 1 dB.
        self.assertAlmostEqual(analysis.loudness(padded), analysis.loudness(tone), delta=1.0)


class Peaks(unittest.TestCase):
    def test_true_peak_finds_the_overshoot_between_samples(self):
        # A sine at a quarter of the rate, sampled 45 degrees off its crests, has sample
        # peaks of 0.707 but a real peak of 1.0.
        sr = analysis.SAMPLE_RATE
        x = [math.sin(2 * math.pi * (sr / 4) * i / sr + math.pi / 4) for i in range(4800)]
        self.assertAlmostEqual(analysis.sample_peak(x), 0.7071, delta=0.001)
        self.assertGreater(analysis.true_peak(x), 0.95)


class Clicks(unittest.TestCase):
    def test_a_tone_cut_mid_wave_clicks(self):
        self.assertTrue(analysis.has_click(sine(440, 0.1)[100:]))

    def test_a_faded_tone_does_not_click(self):
        self.assertFalse(analysis.has_click(synth.fade_edges(sine(440, 0.1), 0.005)))


class Synthesis(unittest.TestCase):
    def test_a_note_starts_and_ends_at_silence(self):
        note = synth.note(587.33, 0.3)
        self.assertEqual(note[0], 0.0)
        self.assertLess(abs(note[-1]), 1e-4)

    def test_the_attack_is_soft(self):
        # Reaching full level takes milliseconds, not one sample: no startle transient.
        note = synth.note(587.33, 0.3, attack=0.01)
        peak = max(abs(s) for s in note)
        first_loud = next(i for i, s in enumerate(note) if abs(s) > 0.5 * peak)
        self.assertGreater(first_loud, int(0.004 * analysis.SAMPLE_RATE))


class TheSet(unittest.TestCase):
    def test_every_sound_meets_its_targets(self):
        for sound in SOUNDS:
            with self.subTest(sound.name):
                samples = render(sound)
                seconds = len(samples) / analysis.SAMPLE_RATE
                self.assertLessEqual(seconds, sound.max_seconds)
                self.assertAlmostEqual(analysis.loudness(samples), sound.lufs, delta=0.3)
                self.assertLessEqual(analysis.true_peak(samples), analysis.PEAK_CEILING)
                self.assertFalse(analysis.has_click(samples))

    def test_wav_files_are_48_khz_16_bit_mono(self):
        buf = io.BytesIO()
        analysis.write_wav(buf, [0.0, 0.5, -0.5, 0.0])
        buf.seek(0)
        with wave.open(buf) as w:
            self.assertEqual(
                (w.getframerate(), w.getsampwidth(), w.getnchannels(), w.getnframes()),
                (48000, 2, 1, 4),
            )

    def test_rendering_is_reproducible(self):
        a = io.BytesIO()
        b = io.BytesIO()
        analysis.write_wav(a, render(SOUNDS[0]))
        analysis.write_wav(b, render(SOUNDS[0]))
        self.assertEqual(a.getvalue(), b.getvalue())


if __name__ == "__main__":
    unittest.main()
