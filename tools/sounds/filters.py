"""Biquad filters: running one, and designs from Robert Bristow-Johnson's "Audio EQ
Cookbook". Each design returns normalized coefficients ((b0, b1, b2), (a1, a2)).
"""

import cmath
import math

SAMPLE_RATE = 48000


def biquad(x, coeffs):
    """Run samples `x` through one biquad (direct form I), starting at rest."""
    (b0, b1, b2), (a1, a2) = coeffs
    y = []
    x1 = x2 = y1 = y2 = 0.0
    for s in x:
        out = b0 * s + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2
        x2, x1 = x1, s
        y2, y1 = y1, out
        y.append(out)
    return y


def _normalize(b, a):
    a0 = a[0]
    return (tuple(x / a0 for x in b), (a[1] / a0, a[2] / a0))


def _w0(freq):
    return 2 * math.pi * freq / SAMPLE_RATE


def highpass(freq, q=0.7071):
    w = _w0(freq)
    alpha = math.sin(w) / (2 * q)
    c = math.cos(w)
    return _normalize(((1 + c) / 2, -(1 + c), (1 + c) / 2), (1 + alpha, -2 * c, 1 - alpha))


def lowpass(freq, q=0.7071):
    w = _w0(freq)
    alpha = math.sin(w) / (2 * q)
    c = math.cos(w)
    return _normalize(((1 - c) / 2, 1 - c, (1 - c) / 2), (1 + alpha, -2 * c, 1 - alpha))


def peaking(freq, gain_db, q):
    w = _w0(freq)
    alpha = math.sin(w) / (2 * q)
    a = 10 ** (gain_db / 40)
    c = math.cos(w)
    return _normalize(
        (1 + alpha * a, -2 * c, 1 - alpha * a),
        (1 + alpha / a, -2 * c, 1 - alpha / a),
    )


def high_shelf(freq, gain_db, slope=0.7):
    w = _w0(freq)
    a = 10 ** (gain_db / 40)
    c = math.cos(w)
    alpha = math.sin(w) / 2 * math.sqrt((a + 1 / a) * (1 / slope - 1) + 2)
    root = 2 * math.sqrt(a) * alpha
    return _normalize(
        (
            a * ((a + 1) + (a - 1) * c + root),
            -2 * a * ((a - 1) + (a + 1) * c),
            a * ((a + 1) + (a - 1) * c - root),
        ),
        ((a + 1) - (a - 1) * c + root, 2 * ((a - 1) - (a + 1) * c), (a + 1) - (a - 1) * c - root),
    )


def response_db(coeffs, freq):
    """The filter's gain at `freq`, in dB."""
    (b0, b1, b2), (a1, a2) = coeffs
    z = cmath.exp(-1j * _w0(freq))
    h = (b0 + b1 * z + b2 * z * z) / (1 + a1 * z + a2 * z * z)
    return 20 * math.log10(abs(h))
