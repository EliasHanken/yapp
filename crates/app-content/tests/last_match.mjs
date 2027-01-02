// Last Match (examples/last-match), played by made-up pages at a made-up table. Run by
// game_guide.rs.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";

const page = readFileSync(new URL("../../../examples/last-match/index.html", import.meta.url), "utf8");
const script = page.match(/<script>([\s\S]*)<\/script>/)[1];

// Just what the game asks of a page.
const element = () => ({
  children: [],
  dataset: {},
  append(one) { this.children.push(one); },
  replaceChildren(...all) { this.children = all; },
});

// Whoever has been there the longest comes first, and leads.
const table = [];
const people = () => table.map(({ seat }) => ({ seat, name: `P${seat}` }));
const here = () => table.forEach((one) => one.ear({ here: {} }, "yapp"));

function sit(seat) {
  const parts = {};
  const one = { seat, ear: null, later: null, score: null };
  const heard = (m, to) => structuredClone(m) && to.ear(structuredClone(m), seat);
  const yapp = {
    me: { seat, name: `P${seat}` },
    get people() { return people(); },
    get lead() { return table[0]?.seat ?? null; },
    say(m, to = "all") {
      const all = table.filter((other) => other !== one);
      const whom = to === "all" ? all : to === "lead" ? [table[0]] : table.filter((o) => o.seat === to);
      whom.forEach((other) => heard(m, other));
    },
    score(text) { one.score = text; },
    hear(ear) { one.ear = ear; },
  };
  const document = {
    createElement: element,
    getElementById: (id) => (parts[id] ??= element()),
  };
  vm.runInNewContext(script, {
    yapp,
    document,
    setTimeout: (what) => { one.later = what; return 1; },
    clearTimeout: () => { one.later = null; },
  });
  one.says = () => parts.says.textContent.trim();
  one.left = () => parts.matches.children.length;
  one.press = (count) => {
    const button = parts.buttons.children.find((b) => b.dataset.count === count);
    if (!button.disabled && !button.hidden) button.onclick();
  };
  table.push(one);
  here();
  return one;
}

function goes(one) {
  table.splice(table.indexOf(one), 1);
  here();
}

const a = sit(1);
assert.equal(a.says(), "Waiting for somebody to play with.");
const b = sit(2);
const c = sit(3);

a.press(3);
assert.deepEqual([a, b, c].map((one) => one.left()), [18, 18, 18]);
a.press(3);
assert.equal(c.left(), 18, "it isn't their turn any more");
b.press(2);
assert.equal(c.says(), "P2 took 2. Your turn.");

// Whoever leads goes, and the next one knows the whole game.
goes(a);
assert.equal(c.says(), "P2 took 2. Your turn.");
c.press(1);
assert.equal(b.left(), 15);

// A page can say anything to the one that leads.
for (const take of [{ count: 3, move: 0 }, { count: -4, move: 1e9 }, { count: "3" }, 7]) {
  b.ear({ take }, 3);
}
assert.equal(b.left(), 15);

// Nor is the one that leads believed in everything.
const fine = { move: 99, left: 5, turn: 3, lost: null, says: "" };
for (const wrong of [{ left: -1 }, { left: 3e7 }, { left: 1.5 }, { move: "1" }, { says: null }]) {
  c.ear({ game: { ...fine, ...wrong } }, 2);
}
for (const message of [null, 7, { game: 7 }, { game: {} }]) {
  c.ear(message, 2);
  b.ear(message, 3);
}
assert.equal(c.left(), 15);

// Somebody who says nothing is passed over.
b.later();
assert.equal(c.says(), "P2 took too long. Your turn.");

// Somebody who comes late sees it as it is, and plays too.
const d = sit(4);
assert.equal(d.left(), 15);

for (let turns = 0; d.left() > 0; turns += 1) {
  assert.ok(turns < 40, "it ends");
  for (const one of [b, c, d]) one.press(1);
}
const lost = d.says().match(/^P(\d) took the last one and lost\.$/)[1];
for (const one of [b, c, d]) {
  assert.equal(one.score, String(one.seat) === lost ? null : "won 1");
}

// Whoever comes after the end has won nothing.
const e = sit(5);
assert.equal(e.left(), 0);
assert.equal(e.score, null);

c.press(0);
assert.equal(d.left(), 21);
