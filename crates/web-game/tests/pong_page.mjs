// Pong for two (games/pong-for-two) without a page: the rules, and what happens at the table when
// people come, go and lose the internet. Run by pong_page.rs.
import assert from "node:assert/strict";
import { Pretend, scripts, style } from "./pretend_table.mjs";

const { WIDE, HIGH, BALL, PADDLE, TO_WIN, KEPT, begins, move, play } = scripts(
  { Math }, "WIDE, HIGH, BALL, PADDLE, TO_WIN, KEPT, begins, move, play",
);
/** What another realm made, as plain data. */
const plain = (one) => JSON.parse(JSON.stringify(one));

/** Ada came first, then Bo. Both pressed Start, and both play well. */
function two(more = {}) {
  const at = new Pretend(more);
  const ada = at.comes("Ada"), bo = at.comes("Bo");
  at.runs(1);
  for (const one of [ada, bo]) one.presses("Start"), (one.keen = true);
  at.runs(0.5);
  assert.ok(bo.table.game.on, "they play");
  return { at, ada, bo };
}
/** Until somebody has a point. */
function aPoint({ at, ada, bo }) {
  bo.keen = false;
  assert.ok(at.runs(600, () => Math.max(...ada.table.game.points) === 2), "a point");
  bo.keen = true;
  at.runs(3);
  const points = plain(ada.table.game.points);
  assert.deepEqual(plain(bo.table.game.points), points);
  return points;
}
const points = (page) => plain(page.table.game.points);
const players = (page) => plain(page.table.game.places.map((one) => one?.name ?? null));
const leads = (at) => at.pages.filter((one) => one.table.leads).map((one) => one.name);
const goesOn = (at, page) => {
  const was = plain(page.table.game.ball);
  return at.runs(3, () => Math.hypot(...page.table.game.ball.map((one, n) => one - was[n])) > 50);
};

const tests = {
  "the ball stays on the field, and a hit sends it back faster"() {
    const game = begins();
    Object.assign(game, { on: true, ball: [60, 100], speed: [-260, 0], paddles: [100 - PADDLE / 2, 0] });
    assert.equal(move(game, 0.1), null);
    assert.ok(game.speed[0] > 260, "back, and faster");
    Object.assign(game, { ball: [300, 10], speed: [100, -300] });
    move(game, 0.1);
    assert.ok(game.speed[1] > 0 && game.ball[1] >= BALL / 2, "off the edge");
    // The further from the paddle's middle, the steeper.
    const slope = (off) => {
      Object.assign(game, { ball: [60, 180 + off], speed: [-260, 0], paddles: [180 - PADDLE / 2, 0] });
      move(game, 0.1);
      return game.speed[1];
    };
    assert.ok(slope(-30) < slope(-10) && slope(-10) < 0 && slope(30) > slope(10));
  },
  "no picture is so late that the ball flies through a paddle"() {
    for (const seconds of [1 / 240, 1 / 60, 1 / 30, 0.1]) {
      const game = begins();
      Object.assign(game, { ball: [WIDE / 2, 180], speed: [-560, 0], paddles: [180 - PADDLE / 2, 0] });
      for (let all = 0; all < 0.7; all += seconds) assert.equal(move(game, seconds), null);
      assert.ok(game.speed[0] > 0, `${seconds}`);
    }
  },
  "whoever misses gives the other a point and gets the next ball, and five points win"() {
    const game = begins();
    Object.assign(game, { on: true, round: 7, paddles: [0, 0] });
    Object.assign(game, { ball: [20, 300], speed: [-300, 0], wait: 0 });
    play(game, 0.1);
    assert.deepEqual(plain(game.points), [0, 1]);
    assert.ok(game.speed[0] < 0 && game.wait > 0 && game.ball[0] === WIDE / 2, "to them, after a breath");
    for (let n = 2; n <= TO_WIN; n++) {
      assert.ok(game.on);
      Object.assign(game, { ball: [20, 300], speed: [-300, 0], wait: 0 });
      play(game, 0.1);
    }
    assert.deepEqual([game.on, game.round, game.points[1]], [false, 8, TO_WIN]);
  },

  "a ball that's out stays at the edge, however long nobody gives the point"() {
    const game = begins();
    Object.assign(game, { ball: [20, 300], speed: [-300, 0], paddles: [0, 0] });
    for (let n = 0; n < 5; n++) move(game, 0.1);
    assert.deepEqual([game.ball[0], move(game, 0.01)], [0, 0], "whoever leads next still knows who missed");
  },

  "two friends play to the end, and a third sees the same"() {
    const { at, ada, bo } = two();
    const cleo = at.comes("Cleo");
    bo.keen = false;
    assert.ok(at.runs(900, () => !ada.table.game.on), "a round has an end");
    at.runs(1);
    for (const one of at.pages) {
      assert.deepEqual(points(one), points(ada));
      assert.deepEqual(players(one), ["Ada", "Bo"]);
      assert.match(one.words().says, /won \d to \d/);
    }
    assert.ok(points(ada).includes(TO_WIN));
    assert.equal(cleo.words().buttons.length, 0, "nothing to press for who watches");
    // Another round takes both of them.
    ada.presses("Play again");
    at.runs(1);
    assert.ok(!ada.table.game.on);
    assert.match(ada.words().says, /Bo/);
    bo.presses("Play again");
    at.runs(1);
    assert.deepEqual([ada.table.game.on, points(cleo)], [true, [0, 0]]);
  },
  "alone you wait, and without a table you're told what it takes"() {
    const at = new Pretend();
    const ada = at.comes("Ada");
    at.runs(5);
    assert.deepEqual(players(ada), ["Ada", null]);
    assert.ok(!ada.table.game.on);
    assert.match(ada.words().says, /Waiting for somebody/);
    const just = scripts({ Math }, "Table, words");
    const nobody = { me: null, people: [], hear() {}, say() {}, now() {} };
    const table = new just.Table(nobody, () => 0);
    table.beat();
    assert.match(just.words(table).says, /for two/);
  },

  "whoever leads loses the internet: the next one leads, and the game goes on where it was"() {
    const played = two();
    const { at, ada, bo } = played;
    const had = aPoint(played);
    assert.deepEqual(leads(at), ["Ada"]);
    at.unplugs(ada);
    at.runs(5);
    // Nobody knows yet that she's gone. Nothing moves, and neither of them loses a point by it.
    assert.match(bo.words().says, /Ada/);
    assert.deepEqual([points(bo), points(ada)], [had, had]);
    at.runs(15);
    assert.deepEqual(leads(at), ["Bo"], "and Ada, without a line, leads nobody");
    assert.match(bo.words().says, /Ada is away/);
    assert.match(ada.words().says, /bringing you back/);
    assert.deepEqual([points(bo), bo.table.game.on], [had, true]);
    at.plugsIn(ada);
    at.runs(0.5);
    assert.deepEqual(leads(at), ["Bo"], "who comes back doesn't lead");
    assert.ok(goesOn(at, ada) && goesOn(at, bo));
    assert.deepEqual([points(ada), players(ada)], [had, ["Ada", "Bo"]]);
    ada.keen = bo.keen = false;
    assert.ok(at.runs(900, () => !bo.table.game.on), "to the end");
  },
  "whoever leads is gone for good: somebody who watches takes the place"() {
    const { at, ada, bo } = two();
    const cleo = at.comes("Cleo");
    at.runs(1);
    at.unplugs(ada);
    at.runs(15 + KEPT - 2);
    assert.equal(cleo.words().buttons.length, 0, "the place is still kept");
    at.runs(5);
    cleo.presses("Play");
    cleo.keen = true;
    at.runs(1);
    assert.deepEqual(players(bo), ["Cleo", "Bo"]);
    assert.ok(!bo.table.game.on, "both say when they're ready");
    for (const one of [cleo, bo]) one.presses("Start");
    at.runs(1);
    assert.ok(goesOn(at, cleo));
    // Ada comes back to another seat, and watches.
    at.plugsIn(ada);
    at.runs(1);
    assert.deepEqual(players(ada), ["Cleo", "Bo"]);
    assert.equal(ada.table.side, -1);
    assert.ok(cleo.table.game.on);
  },
  "a leader who only watched loses it: the same round goes on with the next"() {
    const at = new Pretend();
    const [ada, bo, cleo] = ["Ada", "Bo", "Cleo"].map((name) => at.comes(name));
    at.runs(1);
    ada.presses("Only watch");
    at.runs(1);
    cleo.presses("Play");
    at.runs(1);
    for (const one of [bo, cleo]) one.presses("Start"), (one.keen = true);
    at.runs(2);
    assert.deepEqual([leads(at), players(bo)], [["Ada"], ["Cleo", "Bo"]]);
    const had = points(bo);
    at.unplugs(ada);
    at.runs(5);
    assert.match(bo.words().says, /Ada/, "it says who everybody waits for");
    at.runs(12);
    assert.deepEqual(leads(at), ["Bo"]);
    assert.ok(goesOn(at, cleo) && goesOn(at, bo));
    assert.deepEqual([points(cleo), cleo.table.game.on], [had, true]);
  },
  "a leader who watches and puts the game away holds up nobody"() {
    const at = new Pretend();
    const [ada, bo, cleo] = ["Ada", "Bo", "Cleo"].map((name) => at.comes(name));
    at.runs(1);
    ada.presses("Only watch");
    at.runs(1);
    cleo.presses("Play");
    at.runs(1);
    for (const one of [bo, cleo]) one.presses("Start"), (one.keen = true);
    at.runs(2);
    at.hides(ada, true);
    at.runs(0.3);
    assert.deepEqual(leads(at), ["Bo"]);
    assert.ok(goesOn(at, cleo));
    at.hides(ada, false);
    at.runs(0.3);
    assert.deepEqual(leads(at), ["Ada"]);
    assert.ok(goesOn(at, cleo) && cleo.table.game.on);
  },

  "a friend with a dead line loses no point by it"() {
    const played = two();
    const { at, ada, bo } = played;
    const had = aPoint(played);
    at.unplugs(bo);
    at.runs(10);
    assert.match(ada.words().says, /Bo is away/);
    at.plugsIn(bo);
    at.runs(1);
    assert.deepEqual([points(ada), points(bo)], [had, had]);
    assert.ok(goesOn(at, bo), "it was only a moment, so nobody sat down anew");
  },
  "away from the game, the other waits; back again, it goes on"() {
    const played = two();
    const { at, ada, bo } = played;
    const had = aPoint(played);
    for (const [goes, stays] of [[bo, ada], [ada, bo]]) {
      at.hides(goes, true);
      at.runs(20);
      assert.match(stays.words().says, new RegExp(`${goes.name} is away`));
      assert.ok(!goesOn(at, stays));
      at.hides(goes, false);
      at.runs(0.2);
      assert.ok(goesOn(at, stays) && goesOn(at, goes));
      assert.deepEqual([points(ada), points(bo)], [had, had]);
    }
  },
  "who comes late sees the whole game and changes nothing"() {
    const played = two();
    const { at, ada } = played;
    const had = aPoint(played);
    const cleo = at.comes("Cleo");
    at.runs(0.3);
    assert.deepEqual([points(cleo), players(cleo), cleo.table.game.on], [had, ["Ada", "Bo"], true]);
    assert.equal(cleo.table.side, -1);
    const was = plain(ada.table.game.paddles);
    Object.assign(ada, { keen: false }), (ada.table.target = null);
    cleo.table.way = -1;
    at.runs(1);
    assert.equal(ada.table.game.paddles[0], was[0], "a watcher's keys move no paddle");
    assert.match(cleo.words().says, /You're watching/);
    at.leaves(cleo);
    at.runs(0.3);
    assert.ok(ada.table.game.on);
  },
  "who comes while everybody else is away still learns how the game stands"() {
    const played = two();
    const { at, ada, bo } = played;
    const had = aPoint(played);
    at.hides(ada, true), at.hides(bo, true);
    at.runs(1);
    const cleo = at.comes("Cleo");
    at.runs(1);
    assert.deepEqual([points(cleo), players(cleo)], [had, ["Ada", "Bo"]]);
    at.hides(ada, false), at.hides(bo, false);
    at.runs(1);
    assert.ok(goesOn(at, cleo));
    assert.deepEqual(points(cleo), had);
  },
  "the server starts anew: other seats, and the same game"() {
    const played = two();
    const { at, ada, bo } = played;
    const had = aPoint(played);
    at.restarts([bo, ada]);
    assert.deepEqual([bo.seat, ada.seat], [1, 2]);
    at.runs(1);
    assert.deepEqual([leads(at), points(ada), players(ada)], [["Bo"], had, ["Ada", "Bo"]]);
    assert.ok(goesOn(at, ada));
  },
  "a page with a fault stops nobody's picture"() {
    const { at, ada, bo } = two();
    const cleo = at.comes("Cleo");
    at.runs(1);
    const good = plain(cleo.table.game), [place] = good.places;
    const broken = [
      null, 7, "game", [], {}, { ...good, places: undefined }, { ...good, places: [] }, { ...good, places: [place, 7] },
      ...[{ id: 1 }, { id: "" }, { name: null }, { name: "x".repeat(200) }, { gone: null }, { gone: -1 }, { gone: 99 }]
        .map((more) => ({ ...good, places: [place, { ...place, ...more }] })),
      ...[{ ball: null }, { ball: [1] }, { ball: [1, 2, 3] }, { ball: [null, 5] }, { ball: [-9, 5] }, { ball: [5, 999] },
        { speed: [1e9, 0] }, { speed: ["1", 0] }, { paddles: [0, HIGH] }, { points: [0, 1.5] }, { points: [0, 6] },
        { round: 0 }, { round: "2" }, { on: 1 }, { wait: -1 }, { wait: null }].map((more) => ({ ...good, ...more })),
    ];
    for (const game of broken) {
      const { heard } = cleo.table, was = cleo.table.game;
      at.now += 0.001;
      cleo.table.hears({ game }, bo.seat);
      assert.ok(cleo.table.game === was && cleo.table.heard === heard, JSON.stringify(game));
    }
    // What's right is taken, and nothing else that came with it.
    cleo.table.hears({ game: { ...good, points: [3, 2], more: "!" } }, ada.seat);
    assert.deepEqual(plain(cleo.table.game), { ...good, points: [3, 2] });
    // The same over the line, with all else that isn't what it should be.
    const { yapp } = bo.window;
    const mes = [null, 7, "me", {}, { id: 5 }, { ...bo.table.i, ready: "1" }, { ...bo.table.i, away: 0 }, { ...bo.table.i, knows: null }];
    for (const m of [null, 7, "?", [], { paddle: "low" }, { game: {} }, ...mes.map((me) => ({ me }))]) {
      yapp.say(m);
      at.runs(0.1);
      for (const one of at.pages) assert.ok(one.words().says);
    }
    at.runs(1);
    assert.deepEqual(players(cleo), ["Ada", "Bo"]);
    assert.ok(goesOn(at, cleo) && goesOn(at, ada));
  },
  "the first in line has a fault: the others play without it"() {
    for (const me of [null, "?", { id: 5, knows: "yes" }]) {
      const at = new Pretend();
      const [ada, bo, cleo] = ["Ada", "Bo", "Cleo"].map((name) => at.comes(name));
      ada.table.is = () => ada.window.yapp.say({ me });
      ada.table.beat = () => {};
      at.runs(1);
      assert.deepEqual([bo.table.leads, players(cleo)], [true, ["Bo", "Cleo"]]);
      for (const one of [bo, cleo]) one.presses("Start"), (one.keen = true);
      at.runs(1);
      assert.ok(goesOn(at, cleo));
    }
  },
  "two who come in the same moment find each other"() {
    const at = new Pretend();
    // Each of them hears of both at once, and of nobody alone.
    const pages = ["Ada", "Bo"].map((name) => at.comes(name));
    at.post.shift();
    at.runs(1);
    for (const one of pages) assert.deepEqual(players(one), ["Ada", "Bo"]);
  },
  "who gets up lets somebody else play"() {
    const at = new Pretend();
    const [ada, bo, cleo] = ["Ada", "Bo", "Cleo"].map((name) => at.comes(name));
    at.runs(2);
    bo.presses("Only watch");
    at.runs(0.5);
    assert.deepEqual(players(ada), ["Ada", null]);
    cleo.presses("Play");
    at.runs(2);
    // Somebody comes, so everybody says how they are: that gives nobody another place.
    at.comes("Di");
    at.runs(2);
    for (const one of at.pages) assert.deepEqual(players(one), ["Ada", "Cleo"]);
    assert.match(ada.words().says, /Press Start/);
  },
  "who watches gets no place without asking for it"() {
    const at = new Pretend();
    const [ada, bo, cleo, di] = ["Ada", "Bo", "Cleo", "Di"].map((name) => at.comes(name));
    at.runs(2);
    bo.presses("Only watch");
    at.runs(1);
    // Somebody goes, so everybody says how they are.
    at.leaves(di);
    at.runs(1);
    assert.deepEqual(players(cleo), ["Ada", null]);
    assert.match(cleo.words().says, /free place/);
    assert.match(ada.words().says, /Waiting for somebody/);
  },
  "closed by accident and opened again, the place and the points are still yours"() {
    const played = two();
    const { at, ada, bo } = played;
    const had = aPoint(played);
    for (const one of [bo, ada]) {
      const stays = one === bo ? ada : at.pages.find((page) => page.name === "Bo");
      at.leaves(one);
      at.runs(10);
      assert.match(stays.words().says, new RegExp(`${one.name} is away`));
      one.seat = null;
      const again = at.comes(one.name);
      again.keen = true;
      at.runs(2);
      assert.deepEqual([points(again), players(again)], [had, ["Ada", "Bo"]]);
      assert.ok(goesOn(at, again) && goesOn(at, stays));
    }
  },
  "sixteen with the longest names say no more than they may"() {
    // A name has at most 64 signs, and a `now` 1 KB: the pretend table counts.
    const at = new Pretend();
    const all = Array.from({ length: 16 }, (_, n) => at.comes(`${n}${"🚀".repeat(62)}`));
    at.runs(1);
    for (const one of all.slice(0, 2)) one.presses("Start"), (one.keen = true);
    at.runs(20);
    assert.ok(all[15].table.game.on);
  },
  "everything can be read, in light and in dark"() {
    const [light, dark] = style().split("prefers-color-scheme: dark");
    const named = (css) => Object.fromEntries([...css.matchAll(/--(\w+): (#\w{6})/g)].map((m) => [m[1], m[2]]));
    const bright = (hex) => {
      const part = (n) => {
        const c = parseInt(hex.slice(n, n + 2), 16) / 255;
        return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
      };
      return 0.2126 * part(1) + 0.7152 * part(3) + 0.0722 * part(5);
    };
    const contrast = (a, b) => {
      const [low, high] = [bright(a), bright(b)].sort((x, y) => x - y);
      return (high + 0.05) / (low + 0.05);
    };
    for (const c of [named(light), { ...named(light), ...named(dark) }]) {
      for (const on of [c.bg, c.raised]) {
        for (const text of [c.text, c.muted]) assert.ok(contrast(text, on) >= 4.5, `${text} on ${on}`);
        assert.ok(contrast(c.yours, on) >= 3, `your paddle on ${on}`);
        assert.ok(contrast(c.focus, on) >= 3, `the focus on ${on}`);
      }
      assert.ok(contrast("#ffffff", c.strong) >= 4.5);
    }
  },
};

let failed = 0;
for (const [name, test] of Object.entries(tests)) {
  try {
    test();
    console.log(`ok    ${name}`);
  } catch (error) {
    failed += 1;
    console.log(`FAILS ${name}\n${error.stack}`);
  }
}
console.log(`${Object.keys(tests).length - failed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
