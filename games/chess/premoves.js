// Where a piece could go some day, for a move that's made while the other still thinks. Only
// how each piece goes, not what stands in between, since that may change: whether it can be
// played is what the bot says when it's time.
"use strict";

const STRAIGHT = [[1, 0], [-1, 0], [0, 1], [0, -1]];
const SLANTED = [[1, 1], [1, -1], [-1, 1], [-1, -1]];
const JUMPS = [[1, 2], [2, 1], [2, -1], [1, -2], [-1, -2], [-2, -1], [-2, 1], [-1, 2]];

/** The names of the squares that the piece on `from` could reach. */
function reach(all, from) {
  const n = place(from);
  const piece = all[n];
  if (piece === ".") return [];
  const [file, row] = [n % 8, n >> 3];
  const found = [];
  const go = (across, down, far = 1) => {
    for (let k = 1; k <= far; k += 1) {
      const [f, r] = [file + across * k, row + down * k];
      if (f < 0 || f > 7 || r < 0 || r > 7) return;
      found.push(nameOf(r * 8 + f));
    }
  };
  const white = piece === piece.toUpperCase();
  const home = white ? 7 : 0;
  switch (piece.toLowerCase()) {
    case "p": {
      const on = white ? -1 : 1;
      go(0, on, row === home + on ? 2 : 1);
      go(1, on);
      go(-1, on);
      break;
    }
    case "n":
      for (const [across, down] of JUMPS) go(across, down);
      break;
    case "k":
      for (const [across, down] of [...STRAIGHT, ...SLANTED]) go(across, down);
      // Castling.
      if (file === 4 && row === home) found.push(nameOf(n + 2), nameOf(n - 2));
      break;
    default:
      if (piece.toLowerCase() !== "b") for (const [across, down] of STRAIGHT) go(across, down, 7);
      if (piece.toLowerCase() !== "r") for (const [across, down] of SLANTED) go(across, down, 7);
  }
  return found;
}

/**
 * What `side` typed for later: {from, to, becomes}, or {which: moves}, or {no: why}. As the bot
 * reads it (crates/official-bots/src/chess/notation.rs): a small b is always the b file.
 */
function premoveTyped(all, side, typed) {
  const theirs = (piece) => piece !== "." && (piece === piece.toUpperCase()) === (side === "w");
  const text = typed.replace(/[+#]+$/, "");
  const castles = /^[oO0]-[oO0](-[oO0])?$/.exec(text);
  if (castles) {
    const from = side === "w" ? "e1" : "e8";
    const king = all[place(from)] === (side === "w" ? "K" : "k");
    return king ? { from, to: (castles[1] ? "c" : "g") + from[1] } : { no: "impossible" };
  }
  const [, kind = "", file = "", rank = "", takes, to, becomes] =
    /^([KkQqRrBNn])?([a-h])?([1-8])?([x-])?([a-h][1-8])(?:=?([QqRrBbNn]))?$/.exec(text) ?? [];
  if (!to) return { no: "not_a_move" };
  const bySquares = !kind && file && rank;
  const fits = all.flatMap((piece, n) => {
    const from = nameOf(n);
    if (!theirs(piece) || (file && from[0] !== file) || (rank && from[1] !== rank)) return [];
    if (!bySquares) {
      if (piece.toUpperCase() !== (kind.toUpperCase() || "P")) return [];
      // A pawn that goes to another file says which one it's from.
      if (!kind && from[0] !== to[0] && !file) return [];
      if (!kind && from[0] === to[0] && takes === "x") return [];
    }
    return reach(all, from).includes(to) ? [from] : [];
  });
  if (fits.length > 1) return { which: fits.map((from) => from + to) };
  if (!fits.length) return { no: "impossible" };
  const [from] = fits;
  return becomes ? { from, to, becomes: becomes.toLowerCase() } : { from, to };
}
