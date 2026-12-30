// The board and its pieces, by mouse, by finger and by keyboard. It knows no rules: which
// squares a piece may go to, it asks.
"use strict";

const SVG = "http://www.w3.org/2000/svg";
const SIZE = 45;

// Our own pieces, on a square of 45: one shape and its inner lines.
const FOOT =
  '<path d="M11 37.5h23a1.5 1.5 0 0 0 1.5-1.5v-1.2a2.3 2.3 0 0 0-2.3-2.3H11.8a2.3 2.3 0 0 0-2.3 2.3V36a1.5 1.5 0 0 0 1.5 1.5Z"/>';
const SHAPES = {
  p: '<path d="M22.5 9.5a5.6 5.6 0 0 1 3.7 9.8h1.8v2.7h-2.3c.4 4.6 2.3 7.5 4.8 10.5h-16c2.5-3 4.4-5.9 4.8-10.5H17v-2.7h1.8a5.6 5.6 0 0 1 3.7-9.8Z"/>',
  r: '<path d="M12.5 9h4.5v3.2h3.3V9h4.4v3.2H28V9h4.5v7.3l-3.3 2.9.9 13.3H14.9l.9-13.3-3.3-2.9Z"/><path class="n" d="M16 19.3h13"/>',
  n: '<path d="M13.3 32.5c0-6.3 5.6-8.2 6.7-12.7-2.3 1.9-4.6 3.9-7 4-2.7.1-3.9-2.7-2.3-4.7l6-7.9.6-4.7 4.7 3.5c8.3.7 12.2 9 11 22.5Z"/><circle class="e" cx="18.5" cy="15" r="1.3"/>',
  b: '<path d="M22.5 6.3a2.2 2.2 0 0 1 1.7 3.6c4.5 3.3 6.3 6.7 5.5 10.2-.4 1.8-1.7 3.3-3.3 4.3.5 3.3 1.7 5.6 3.6 8.1H15c1.9-2.5 3.1-4.8 3.6-8.1-1.6-1-2.9-2.5-3.3-4.3-.8-3.5 1-6.9 5.5-10.2a2.2 2.2 0 0 1 1.7-3.6Z"/><path class="n" d="M26.2 12.8 21.5 18.5M18.2 24.6h8.6"/>',
  q: '<path d="M8.3 11.5a2 2 0 1 1 2.8 1.7l4.2 7.8 3-10.6a2 2 0 1 1 2-.4l2.2 9.5 2.2-9.5a2 2 0 1 1 2 .4l3 10.6 4.2-7.8a2 2 0 1 1 1.7.3L31.6 28l.4 4.5H13L13.4 28 9.4 13.5a2 2 0 0 1-1.1-2Z"/><path class="n" d="M14 28h17"/>',
  k: '<path d="M21 4.5h3v2.7h2.7v3H24v2.7c4.5-1.5 9.8.8 9.8 6 0 3.7-2.6 5.5-3.3 8.6l.5 5H14l.5-5c-.7-3.1-3.3-4.9-3.3-8.6 0-5.2 5.3-7.5 9.8-6v-2.7h-2.7v-3H21Z"/><path class="n" d="M14.8 27.7h15.4"/>',
};
const SYMBOLS = `<defs>${Object.entries(SHAPES)
  .map(([k, shape]) => `<symbol id="p-${k}" viewBox="0 0 45 45">${shape}${FOOT}</symbol>`)
  .join("")}</defs>`;

/** A piece on its own, by its letter: "N" is White's knight. */
function picture(piece, box = "0 0 45 45") {
  const side = piece === piece.toUpperCase() ? "w" : "b";
  const use = `<use href="#p-${piece.toLowerCase()}"/>`;
  return `<svg class="piece ${side}" viewBox="${box}" aria-hidden="true">${use}</svg>`;
}

const frame = (x, y, m) => `M${x + m} ${y + m}H${x + SIZE - m}V${y + SIZE - m}H${x + m}Z`;

/** The move just made: a bracket in each corner, so it holds without colour. */
function corners(x, y) {
  const [a, l] = [2.2, 9];
  const [r, b] = [x + SIZE - a, y + SIZE - a];
  return (
    `M${x + a} ${y + a + l}V${y + a}H${x + a + l}M${r - l} ${y + a}H${r}V${y + a + l}` +
    `M${r} ${b - l}V${b}H${r - l}M${x + a + l} ${b}H${x + a}V${b - l}`
  );
}

/** Every mark has a thin edge in the other brightness, so it holds on both squares. */
const mark = (d, kind) =>
  `<path class="edge ${kind}" d="${d}"/><path class="mark ${kind}" d="${d}"/>`;

/** What differs between the boards but isn't a colour or a width: a dot's size. */
const LOOKS = {
  calm: { dot: 7 },
  strong: { dot: 7.4 },
  warm: { dot: 6.6 },
};

class Board {
  /** `ask` is what it needs to know: goals(from), put(from, to), takesBack(from). */
  constructor(ask, changed) {
    Object.assign(this, { ask, changed });
    this.picked = null;
    this.cursor = 52;
    this.flipped = false;
    this.last = null;
    /** What was drawn last: the squares, and all that stands on them. */
    this.squares = "";
    this.html = "";
    this.svg = document.createElementNS(SVG, "svg");
    this.svg.setAttribute("class", "board");
    this.svg.setAttribute("tabindex", "0");
    this.svg.setAttribute("role", "application");
    [this.ground, this.wood, this.top] = ["g", "image", "g"].map((kind) => {
      const part = document.createElementNS(SVG, kind);
      this.svg.append(part);
      return part;
    });
    this.svg.addEventListener("pointerdown", (event) => this.down(event));
    this.svg.addEventListener("pointermove", (event) => this.move(event));
    this.svg.addEventListener("pointerup", (event) => this.up(event));
    this.svg.addEventListener("pointercancel", () => this.drop());
  }

  /** `game`: {all, last, check, you, label, still, settings, next}. */
  draw(game) {
    this.game = game;
    const { settings } = game;
    const warm = settings.board === "warm";
    if (this.flipped !== (game.you === "b")) {
      this.flipped = !this.flipped;
      this.cursor = 63 - this.cursor;
    }
    if (this.picked && !this.ask.goals(this.picked).length) this.picked = null;
    const goals = this.picked ? this.ask.goals(this.picked) : [];
    const { dot } = LOOKS[settings.board];
    const [under, pieces, over] = [[], [], []];
    for (let seen = 0; seen < 64; seen += 1) {
      const n = this.flipped ? 63 - seen : seen;
      const [x, y] = [(seen % 8) * SIZE, (seen >> 3) * SIZE];
      const name = nameOf(n);
      const shade = ((seen % 8) + (seen >> 3)) % 2 ? "dark" : "light";
      const was = settings.last && game.last && [game.last.slice(0, 2), game.last.slice(2, 4)].includes(name);
      under.push(
        `<rect x="${x}" y="${y}" width="45" height="45" class="${shade}${was ? " was" : ""}"/>`,
      );
      if (was) over.push(mark(corners(x, y), "ink"));
      const piece = game.all[n];
      if (piece !== ".") {
        const side = piece === piece.toUpperCase() ? "w" : "b";
        const use = `href="#p-${piece.toLowerCase()}" x="${x}" y="${y}" width="45" height="45"`;
        const rim = side === "b" ? `<use ${use} class="rim"/>` : "";
        pieces.push(`<g data-at="${name}" class="piece ${side}">${rim}<use ${use}/></g>`);
      }
      if (name === this.picked) over.push(mark(frame(x, y, 2.6), "ink picked"));
      if (settings.goals && goals.includes(name)) {
        const [cx, cy] = [x + SIZE / 2, y + SIZE / 2];
        over.push(
          piece === "."
            ? `<circle class="dot" cx="${cx}" cy="${cy}" r="${dot}"/>`
            : `<circle class="edge ring" cx="${cx}" cy="${cy}" r="19.4"/>` +
                `<circle class="mark ring" cx="${cx}" cy="${cy}" r="19.4"/>`,
        );
      }
      // Check: a full frame, and a sign on its corner.
      if (name === game.check) {
        over.push(
          mark(frame(x, y, 2.8), "check") +
            `<circle class="sign" cx="${x + 38.5}" cy="${y + 6.5}" r="7.6"/>` +
            `<path class="bang" d="M${x + 38.5} ${y + 2.6}v4.6M${x + 38.5} ${y + 10}v.1"/>`,
        );
      }
      if (game.next?.includes(name)) over.push(mark(frame(x, y, 3), "next"));
      if (n === this.cursor) over.push(mark(frame(x, y, 5.5), "cursor"));
    }
    const names = settings.names && [...Array(8).keys()].map((i) => {
      const n = this.flipped ? 7 - i : i;
      const [across, down] = [i * SIZE + SIZE / 2, i * SIZE + 25.7];
      return (
        `<text x="${across}" y="370">${"abcdefgh"[n]}</text>` +
        `<text x="-7" y="${down}">${8 - n}</text>`
      );
    });
    this.svg.setAttribute("aria-label", game.label);
    const around = warm
      ? '<rect class="around" x="-13" y="-13" width="386" height="386" rx="5"/>'
      : '<rect class="around" x="-2" y="-2" width="364" height="364" rx="2"/>';
    const ground = [around, ...under, ...(names || [])].join("");
    if (ground !== this.squares) {
      this.squares = ground;
      this.svg.setAttribute("viewBox", warm ? "-13 -13 386 386" : "-13 -2 386 375");
      this.ground.innerHTML = ground;
      this.grain(warm);
    }
    const html = SYMBOLS + [...pieces, ...over].join("");
    // As it was: a piece in the hand or on its way isn't disturbed.
    if (html !== this.html) {
      this.html = html;
      this.top.innerHTML = html;
      this.hold();
    }
    this.glide(game);
  }

  /** The wood's grain lies on the squares, under all that stands there. */
  grain(warm) {
    this.wood.style.display = warm ? "" : "none";
    if (!warm || this.hasGrain) return;
    this.hasGrain = true;
    const href = grainPicture();
    if (!href) return;
    const looks = { href, x: 0, y: 0, width: 360, height: 360 };
    for (const [name, value] of Object.entries(looks)) this.wood.setAttribute(name, value);
  }

  /** The piece that moved comes from where it was, unless less movement is wished for. */
  glide({ last, still }) {
    if (last === this.last) return;
    const first = this.last === null;
    this.last = last;
    if (!last || first || still || this.dropped === last.slice(2, 4)) return;
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    const piece = this.svg.querySelector(`[data-at="${last.slice(2, 4)}"]`);
    const [a, b] = [last.slice(0, 2), last.slice(2, 4)].map((name) => {
      const seen = this.flipped ? 63 - place(name) : place(name);
      return [(seen % 8) * SIZE, (seen >> 3) * SIZE];
    });
    piece?.animate(
      [{ transform: `translate(${a[0] - b[0]}px, ${a[1] - b[1]}px)` }, { transform: "none" }],
      { duration: 130, easing: "ease-out" },
    );
  }

  again() {
    this.draw(this.game);
    this.changed();
  }

  /** The square under the pointer, or nothing. */
  under(event) {
    const point = new DOMPoint(event.clientX, event.clientY);
    const { x, y } = point.matrixTransform(this.svg.getScreenCTM().inverse());
    const [file, row] = [Math.floor(x / SIZE), Math.floor(y / SIZE)];
    if (file < 0 || file > 7 || row < 0 || row > 7) return { x, y, name: null };
    const seen = row * 8 + file;
    return { x, y, name: nameOf(this.flipped ? 63 - seen : seen) };
  }

  /** A press on a square, or Enter there. */
  press(name) {
    this.dropped = null;
    if (this.picked && name !== this.picked && this.ask.put(this.picked, name)) this.picked = null;
    else if (this.ask.takesBack(name)) this.picked = null;
    else this.picked = name !== this.picked && this.ask.goals(name).length ? name : null;
  }

  down(event) {
    if (event.button !== 0) return;
    const { x, y, name } = this.under(event);
    if (!name) return;
    this.cursor = place(name);
    const had = this.picked;
    this.press(name);
    if (this.picked === name || had === name) {
      this.drag = { name, x, y, had: had === name, moved: false };
      this.svg.setPointerCapture(event.pointerId);
      // It's put down again only as the button comes up.
      this.picked = name;
    }
    this.again();
  }

  move(event) {
    const { drag } = this;
    if (!drag) return;
    const { x, y } = this.under(event);
    drag.moved ||= Math.hypot(x - drag.x, y - drag.y) > 5;
    if (!drag.moved) return;
    Object.assign(drag, { atX: x, atY: y });
    this.hold();
  }

  /** The piece that's dragged is in the hand. */
  hold() {
    const { drag } = this;
    if (!drag?.moved) return;
    const piece = this.svg.querySelector(`[data-at="${drag.name}"]`);
    if (!piece) return;
    // In the middle of the hand, and over all others.
    const seen = this.flipped ? 63 - place(drag.name) : place(drag.name);
    const [left, top] = [(seen % 8) * SIZE, (seen >> 3) * SIZE];
    piece.style.transform = `translate(${drag.atX - left - SIZE / 2}px, ${drag.atY - top - SIZE / 2}px)`;
    if (piece.nextSibling) this.top.append(piece);
  }

  up(event) {
    const { drag } = this;
    this.drag = null;
    if (!drag) return;
    this.html = "";
    const { name } = this.under(event);
    if (!drag.moved) {
      if (drag.had) this.picked = null;
    } else if (name && name !== drag.name && this.ask.put(drag.name, name)) {
      this.picked = null;
      this.dropped = name;
    }
    this.again();
  }

  drop() {
    this.drag = null;
    this.html = "";
    this.again();
  }

  /** ← ↑ ↓ → as they're seen. */
  step(across, down) {
    const seen = this.flipped ? 63 - this.cursor : this.cursor;
    const file = Math.min(7, Math.max(0, (seen % 8) + across));
    const row = Math.min(7, Math.max(0, (seen >> 3) + down));
    const next = row * 8 + file;
    this.cursor = this.flipped ? 63 - next : next;
    this.again();
  }

  enter() {
    this.press(nameOf(this.cursor));
    this.again();
  }

  putDown() {
    this.picked = null;
    this.again();
  }
}
