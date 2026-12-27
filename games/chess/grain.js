// The grain of the board Warm, drawn once and kept: a filter would be reckoned anew each time
// the board is drawn, and not every window does that fast.
"use strict";

/** Points for one of the board's 360 units. */
const FINE = 2;
/** How much of its colour the grain gives at most, on light squares and on dark ones. */
const DEEP = [0.11, 0.24];
const GRAIN = [71, 36, 13];

/** 256 directions round a circle: across, then up. */
const WAYS = Float32Array.from({ length: 512 }, (_, n) =>
  (n % 2 ? Math.sin : Math.cos)(((n >> 1) * Math.PI) / 128),
);

/** The way the wood pulls at one corner, times how far off it is. */
function pull(cx, cy, dx, dy, seed) {
  let h = Math.imul(cx, 374761393) + Math.imul(cy, 668265263) + seed;
  h = Math.imul(h ^ (h >>> 13), 1274126177);
  const way = ((h ^ (h >>> 16)) & 255) * 2;
  return WAYS[way] * dx + WAYS[way + 1] * dy;
}

/** Smooth chance between -1 and 1: the same for the same place, whatever the computer. */
function noise(x, y, seed) {
  const left = Math.floor(x);
  const top = Math.floor(y);
  const dx = x - left;
  const dy = y - top;
  const u = dx * dx * (3 - 2 * dx);
  const v = dy * dy * (3 - 2 * dy);
  const upper = pull(left, top, dx, dy, seed) * (1 - u) + pull(left + 1, top, dx - 1, dy, seed) * u;
  const lower = pull(left, top + 1, dx, dy - 1, seed) * (1 - u) + pull(left + 1, top + 1, dx - 1, dy - 1, seed) * u;
  return upper * (1 - v) + lower * v;
}

/** How deep the grain is, 0 to 1, `along` the wood and `across` it. */
function grainAt(along, across) {
  let sum = 0;
  for (let n = 0, f = 1; n < 3; n += 1, f *= 2) {
    sum += noise(along * 0.012 * f, across * 0.32 * f, 7 + n) / f;
  }
  return Math.min(1, Math.max(0, 2.6 * (sum + 1) * 0.5 - 0.95));
}

/** All 64 squares as they're seen, a light one first: four numbers a point. */
function grainPoints() {
  const wide = 360 * FINE;
  const points = new Uint8ClampedArray(wide * wide * 4);
  let n = 0;
  for (let y = 0; y < wide; y += 1) {
    const row = Math.floor(y / (45 * FINE));
    for (let x = 0; x < wide; x += 1) {
      const dark = (Math.floor(x / (45 * FINE)) + row) % 2;
      const deep = dark ? grainAt(y / FINE, x / FINE) : grainAt(x / FINE, y / FINE);
      points[n] = GRAIN[0];
      points[n + 1] = GRAIN[1];
      points[n + 2] = GRAIN[2];
      points[n + 3] = 255 * DEEP[dark] * deep;
      n += 4;
    }
  }
  return points;
}

let grain = null;
/** As a picture's address. Nothing where it can't be drawn: the wood is plain then. */
function grainPicture() {
  if (grain) return grain;
  try {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 360 * FINE;
    const points = new ImageData(grainPoints(), 360 * FINE);
    canvas.getContext("2d").putImageData(points, 0, 0);
    grain = canvas.toDataURL();
  } catch {
    return null;
  }
  return grain;
}
