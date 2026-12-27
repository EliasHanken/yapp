// The page of chess without a page: what it knows, what it says, and its colours. Run by
// chess_page.rs. The files are plain scripts, so they're read as the page reads them.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";

const read = (name) =>
  readFileSync(new URL(`../../../games/chess/${name}`, import.meta.url), "utf8");
const names = "{ FIRST, ROWS, State, Board, aloud, clock, ending, moveInWords, onSquare, squares, place, nameOf }";
const { FIRST, ROWS, State, Board, aloud, clock, ending, moveInWords, onSquare, squares, place, nameOf } = vm.runInThisContext(
  `(() => {${read("words.js")}\n${read("settings.js")}\n${read("state.js").replace('"use strict";', "")}\n${read("board.js")}\nreturn ${names};})()`,
);

const START = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR";
/** A word of the bot's to White, on White's first move. */
const game = (more) => ({
  game: {
    you: "w", names: ["Ada", "Bo"], minutes: 10, ply: 0, said: null, last: null, board: START,
    turn: "w", check: false, took: ["", ""], left: [600_000, 600_000], first: null, runs: true,
    waits: false, offer: null, may_offer: true, gone: false, claim: null, awaited: false, may_call_off: false,
    may: ["e2e4", "e2e3", "g1f3"], over: false, end: null, next: null, ...more,
  },
});

/** A page at a table, with its game. */
function page(more = {}) {
  const it = { now: 1_000_000, said: [] };
  it.state = new State((m) => it.said.push(m), () => it.now);
  it.state.here({ seat: 1, name: "Ada" });
  assert.deepEqual(it.said.splice(0), ["hi"]);
  it.state.hear(game({ moves: [], ...more }));
  return it;
}
const ids = (actions) => Object.values(actions).flat().map((a) => a.id);

const tests = {
  "a move goes out once, with the board it's meant for"() {
    const { state, said } = page();
    assert.deepEqual(state.goals("e2"), ["e4", "e3"]);
    assert.equal(state.put("e2", "e5"), false);
    assert.equal(state.put("e2", "e4"), true);
    assert.equal(state.put("g1", "f3"), false, "one is on its way");
    assert.deepEqual(said, [{ move: { typed: "e2e4", ply: 0 } }]);
    // It's on the board already, and stays when the bot says so.
    assert.equal(state.shown()[place("e4")], "P");
    assert.equal(state.shown()[place("e2")], ".");
    const next = { ply: 1, said: "e4", last: "e2e4", turn: "b", may: [] };
    assert.equal(state.hear(game({ ...next, board: "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR" })), "move");
    assert.deepEqual([state.moves, state.sent, state.myTurn], [["e4"], null, false]);
  },
  "what the bot says no to goes back to the hand"() {
    const { state } = page();
    state.put("e2", "e4");
    state.hear({ no: { why: "impossible" } });
    assert.equal(state.shown()[place("e2")], "P");
    assert.equal(state.beside("w").text, "That can't be played here");
    assert.equal(state.put("g1", "f3"), true);
  },
  "a word that's missing is noticed, and everything asked for again"() {
    const { state, said } = page();
    state.hear(game({ ply: 2, said: "e5", turn: "w" }));
    assert.deepEqual(said, ["hi"]);
    state.hear(game({ ply: 2, said: "e5", moves: ["e4", "e5"] }));
    assert.deepEqual(state.moves, ["e4", "e5"]);
  },
  "a move that was lost as the bot stopped goes back to the hand"() {
    const { state, said } = page();
    state.put("e2", "e4");
    // Back so soon that nobody noticed: the whole game, without the move.
    state.hear(game({ moves: [] }));
    assert.deepEqual([state.sent, state.myTurn, state.shown()[place("e2")]], [null, true, "P"]);
    assert.equal(state.put("e2", "e4"), true);
    assert.equal(said.length, 2);
  },
  "a move without an answer is asked about, and never sent twice"() {
    const it = page();
    it.state.put("e2", "e4");
    // The bot speaks, but not of the move.
    for (let n = 0; n < 5; n += 1) {
      it.now += 1_000;
      it.state.hear("there");
      it.state.passes();
    }
    assert.deepEqual(it.said.splice(0), [{ move: { typed: "e2e4", ply: 0 } }, "hi"]);
    assert.equal(it.state.put("g1", "f3"), false, "not before the answer");
    // It had arrived after all.
    const next = { ply: 1, said: "e4", last: "e2e4", turn: "b", may: [], moves: ["e4"] };
    it.state.hear(game(next));
    assert.deepEqual([it.state.sent, it.state.myTurn, it.said], [null, false, []]);
    it.now += 60_000;
    it.state.hear("there");
    it.state.passes();
    assert.deepEqual(it.said, []);
  },
  "after a stop of the bot's a move may be gone again"() {
    const { state } = page({ ply: 1, moves: ["e4"], turn: "b" });
    state.hear(game({ ply: 0, moves: [] }));
    assert.deepEqual([state.moves, state.myTurn], [[], true]);
  },
  "a pawn asks what it becomes, by mouse and typed"() {
    const board = "8/4P2k/8/8/8/8/8/4K3";
    const may = ["e7e8q", "e7e8r", "e7e8b", "e7e8n"];
    const { state, said } = page({ board, may, ply: 90, moves: Array(90).fill("x") });
    state.put("e7", "e8");
    assert.deepEqual([said.length, state.becomes], [0, { from: "e7", to: "e8" }]);
    state.choose(null);
    assert.deepEqual([said.length, state.becomes], [0, null]);
    state.put("e7", "e8");
    state.choose("n");
    assert.deepEqual(said.splice(0), [{ move: { typed: "e7e8n", ply: 90 } }]);
    assert.equal(state.shown()[place("e8")], "N");
    state.hear({ no: { why: "still" } });
    for (const letter of "e8") state.type(letter);
    state.playTyped();
    state.hear({ no: { why: "becomes" } });
    state.choose("q");
    assert.deepEqual(said.at(-1), { move: { typed: "e8=q", ply: 90 } });
  },
  "typed letters are a move only at Enter, and which one is asked"() {
    const { state, said } = page();
    for (const letter of "Nd22") state.type(letter);
    state.takeBackLetter();
    assert.deepEqual([state.beside("w").text, said], ["Nd2", []]);
    state.playTyped();
    assert.deepEqual(said, [{ move: { typed: "Nd2", ply: 0 } }]);
    state.hear({ no: { why: "which", which: ["b1d2", "f3d2"] } });
    assert.equal(state.beside("w").text, "Which one? b1d2 or f3d2");
  },
  "the clock of whoever moves goes by itself, and stands while the bot is silent"() {
    const it = page();
    it.now += 2_500;
    assert.deepEqual([it.state.left("w"), it.state.left("b")], [597_500, 600_000]);
    assert.equal(it.state.passes(), false);
    it.now += 500;
    it.state.passes();
    assert.deepEqual(it.said.splice(0), ["there"]);
    it.state.hear("there");
    it.now += 3_000;
    it.state.passes();
    it.state.put("e2", "e4");
    it.now += 3_000;
    assert.equal(it.state.passes(), true);
    assert.equal(it.state.sent, null, "back in the hand");
    assert.deepEqual([it.state.myTurn, ids(it.state.actions())], [false, []]);
    // The bot was there for certain when it spoke last, three seconds in.
    const then = it.state.left("w");
    assert.equal(then, 597_000);
    it.now += 60_000;
    assert.equal(it.state.left("w"), then);
    assert.match(it.state.beside("w").text, /isn't answering\. The clocks stand still/);
    // Back: it asks how things are before anything is done.
    it.said.length = 0;
    it.state.hear("waiting");
    assert.deepEqual(it.said, ["hi"]);
  },
  "after ten minutes of silence it can be called off, once the bot is back"() {
    const it = page();
    it.now += 3_000;
    it.state.passes();
    it.now += 3_000;
    it.state.passes();
    it.now += 9 * 60_000;
    assert.deepEqual(ids(it.state.actions()), []);
    it.now += 60_000;
    assert.deepEqual(ids(it.state.actions()), ["later"]);
    it.state.act("later");
    it.said.length = 0;
    it.state.hear(game({ moves: [], may_call_off: true }));
    assert.ok(it.said.includes("call_off"));
  },
  "away from the table nothing can be done"() {
    const { state } = page();
    state.here(null);
    assert.equal(state.beside("w").text, "Trying to reach YAPP…");
    assert.deepEqual([state.put("e2", "e4"), ids(state.actions())], [false, []]);
  },
  "giving up is asked first, and Go on is the one that Enter presses"() {
    const { state, said } = page();
    state.act("give_up");
    assert.deepEqual(said, [], "not without the question");
    state.act("ask");
    assert.deepEqual(ids(state.actions()), ["go_on", "give_up"]);
    state.act("go_on");
    assert.deepEqual([ids(state.actions()), said], [["offer", "ask"], []]);
    state.act("ask");
    state.act("give_up");
    assert.deepEqual(said, ["give_up"]);
  },
  "a draw is offered once, and the other's is answered"() {
    const { state, said } = page();
    state.act("offer");
    state.hear(game({ offer: "w", may_offer: false }));
    state.act("offer");
    assert.deepEqual(said, ["offer"]);
    assert.equal(state.beside("w").text, "You offered a draw");
    state.hear(game({ offer: "b" }));
    assert.equal(state.beside("b").text, "Offers a draw");
    assert.deepEqual(ids(state.actions()), ["refuse", "accept", "offer", "ask"]);
    state.act("offer");
    assert.equal(said.length, 1);
  },
  "whoever is gone can be claimed against, or waited for"() {
    const { state } = page({ gone: true });
    assert.equal(state.beside("b").text, "Lost the connection");
    assert.deepEqual(ids(state.actions()), ["offer", "ask"]);
    state.hear(game({ gone: true, claim: "draw" }));
    assert.deepEqual(state.actions().them.map((a) => a.label), ["Wait", "End it as a draw"]);
    state.act("wait");
    assert.deepEqual(ids(state.actions()), ["offer", "ask"]);
    // Gone another time, it's asked again.
    state.hear(game({}));
    state.hear(game({ gone: true, claim: "win" }));
    assert.deepEqual(state.actions().them.map((a) => a.label), ["Wait", "Claim the win"]);
  },
  "who isn't back yet is said at once"() {
    const { state } = page({ awaited: true, runs: false, waits: true, turn: "b" });
    assert.equal(state.beside("b").text, "Not back yet");
    state.hear(game({ awaited: true, runs: false, waits: true }));
    assert.equal(state.beside("b").text, "Not back yet");
  },
  "whoever listens hears what others see"() {
    const { state } = page();
    const hears = (more) => (state.hear(game(more)), state.news.join(" "));
    assert.equal(hears({ offer: "b" }), "Bo offers a draw.");
    assert.equal(hears({ offer: "b" }), "", "once");
    assert.equal(hears({ offer: "w" }), "");
    assert.equal(hears({ gone: true }), "Bo lost the connection.");
    assert.equal(hears({ gone: true, claim: "win" }), "You may claim the win now.");
    assert.equal(hears({}), "Bo is back.");
    assert.equal(hears({ awaited: true }), "Bo isn't back yet.");
    assert.equal(hears({ gone: true, claim: "draw" }), "Bo lost the connection. You may end it as a draw now.");
    state.hear({ no: { why: "impossible" } });
    assert.deepEqual(state.news, ["That can't be played here."]);
    assert.equal(onSquare("g1", "N", false), "g1: white knight");
    assert.equal(onSquare("e4", ".", true), "e4: empty. The piece can go here");
    assert.equal(onSquare("d5", "p", true), "d5: black pawn. The piece can go here");
  },
  "a piece in the hand stays there while the page is drawn anew"() {
    let written = 0;
    const pieces = [];
    globalThis.DOMPoint = class {
      constructor(x, y) { Object.assign(this, { x, y }); }
      matrixTransform() { return this; }
    };
    globalThis.matchMedia = () => ({ matches: true });
    globalThis.document = {
      createElementNS: () => ({
        setAttribute() {}, addEventListener() {}, setPointerCapture() {}, append() {}, style: {},
        getScreenCTM: () => ({ inverse() {} }),
        set innerHTML(html) { written += 1; pieces.length = 0; },
        querySelector() { return (pieces[0] ??= { style: {} }); },
      }),
    };
    const board = new Board({ goals: () => ["e4"], put: () => false }, () => {});
    const looks = { all: squares(START), last: null, check: null, you: "w", label: "", settings: FIRST };
    board.draw({ ...looks });
    board.draw({ ...looks });
    assert.equal(written, 2, "the squares and what stands on them, and nothing changed since");
    const spot = (x, y) => ({ button: 0, pointerId: 1, clientX: x, clientY: y });
    board.down(spot(200, 290));
    board.move(spot(200, 200));
    const held = pieces[0].style.transform;
    assert.match(held, /translate/);
    board.draw({ ...looks });
    assert.equal(pieces[0]?.style.transform, held);
    // Something else changed on the board.
    board.draw({ ...looks, label: "x", last: "a7a6" });
    assert.equal(pieces[0]?.style.transform, held);
    board.up(spot(-50, -50));
    assert.equal(pieces[0]?.style.transform, undefined, "back where it was");
  },
  "who may have had a game is asked before the next"() {
    const { state, said } = page();
    state.hear(game({ over: true, end: { why: "mate", winner: "b", loser: "w" } }));
    state.hear("over");
    assert.equal(state.beside("w")?.text, "Bo won by checkmate", "read on");
    // A page that knows of no game.
    const other = page().state;
    other.hear("over");
    assert.deepEqual([other.where, other.game], ["over", null]);
    assert.deepEqual(other.actions().foot, [{ id: "again", label: "Play", main: true }]);
    state.act("again");
    assert.deepEqual([said, state.where], [["again"], "over"]);
    state.hear("waiting");
    assert.deepEqual([state.where, ids(state.actions())], ["waiting", []]);
  },
  "a full house takes no result from who reads it"() {
    const end = { why: "mate", winner: "b", loser: "w" };
    const { state, said } = page();
    state.hear(game({ over: true, end }));
    for (const word of ["busy", "full", "waiting"]) {
      state.hear(word);
      assert.equal(state.beside("w")?.text, "Bo won by checkmate", word);
    }
    state.act("again");
    assert.deepEqual([said, state.where, state.game], [["again"], "waiting", null]);
  },
  "how it ended stays until it was seen"() {
    const end = { why: "mate", winner: "b", loser: "w" };
    const { state, said } = page();
    state.hear(game({ over: true, check: true }));
    assert.deepEqual([state.beside("w").text, ids(state.actions())], ["Check", []]);
    assert.equal(state.hear(game({ over: true, end })), "end");
    assert.equal(state.beside("w").text, "Bo won by checkmate");
    assert.equal(state.beside("b"), null);
    state.hear(game({ over: true, end, next: "Cleo" }));
    assert.equal(state.beside("b").text, "Cleo wants to play");
    state.hear("waiting");
    assert.equal(state.where, "game");
    state.act("again");
    assert.deepEqual(said, ["again"]);
    state.hear("waiting");
    assert.deepEqual([state.where, state.game], ["waiting", null]);
  },
  "every end has its words, and no word is left out"() {
    const names = ["Ada", "Bo"];
    const all = ["mate", "gave_up", "left", "time", "claimed", "agreed", "no_move",
      "three_times", "fifty_moves", "too_few", "too_long", "called_off"];
    const lost = new Set(["mate", "gave_up", "left", "time", "claimed"]);
    const texts = all.map((why) =>
      ending({ why, loser: lost.has(why) ? "w" : null, winner: lost.has(why) ? "b" : null }, names));
    assert.equal(new Set(texts).size, all.length);
    assert.ok(texts.every((text) => !text.includes("undefined")), texts.join("\n"));
    for (const why of ["gave_up", "left", "time", "claimed"]) {
      const text = ending({ why, loser: "w", winner: null }, names);
      assert.match(text, /^A draw: Ada .* but Bo could never mate$/);
      assert.ok(!text.includes("undefined"), text);
    }
  },
  "a long name leaves room for how it ended"() {
    const names = ["A".repeat(32), "B".repeat(32)];
    const text = ending({ why: "time", loser: "w", winner: null }, names);
    assert.ok(text.length < 85, text);
    assert.match(text, /A{12,}… ran out of time, but B{12,}… could never mate$/);
  },
  "settings show at once, and are told once they're closed"() {
    const { state, said } = page();
    assert.deepEqual(state.settings, FIRST);
    assert.deepEqual([FIRST.premoves, FIRST.queen, FIRST.ask_moves, FIRST.board], [true, false, false, "calm"]);
    state.choosing = true;
    state.set("board", "warm");
    state.set("goals", false);
    assert.deepEqual([state.settings.board, said], ["warm", []]);
    // The bot's come late: what was just chosen stands.
    state.hear({ settings: { ...FIRST, board: "strong" } });
    assert.equal(state.settings.board, "warm");
    state.closeSettings();
    assert.deepEqual(said.splice(0), [{ settings: { ...FIRST, board: "warm", goals: false } }]);
    state.choosing = true;
    state.closeSettings();
    assert.deepEqual(said, [], "nothing new");
    state.set("knows_premoves", true);
    state.backToFirst();
    assert.deepEqual(state.settings, { ...FIRST, knows_premoves: true });
  },
  "settings of the bot's are taken as far as they're known"() {
    const { state } = page();
    state.hear({ settings: { ...FIRST, board: "glass", last: "no", names: false, later: 1 } });
    assert.deepEqual(state.settings, { ...FIRST, names: false });
    for (const { name } of ROWS) assert.equal(typeof FIRST[name], "boolean", name);
  },
  "settings chosen while the bot is away are told once it's back"() {
    const it = page();
    it.state.silentSince = it.now;
    it.state.choosing = true;
    it.state.set("last", false);
    it.state.closeSettings();
    assert.deepEqual(it.said, []);
    it.state.hear("there");
    it.state.hear({ settings: FIRST });
    assert.deepEqual(it.said, ["hi", { settings: { ...FIRST, last: false } }]);
    assert.equal(it.state.settings.last, false);
  },
  "always a queen asks nothing, by mouse and typed"() {
    const board = "8/4P2k/8/8/8/8/8/4K3";
    const may = ["e7e8q", "e7e8r", "e7e8b", "e7e8n"];
    const { state, said } = page({ board, may, ply: 90, moves: Array(90).fill("x") });
    state.set("queen", true);
    state.put("e7", "e8");
    assert.deepEqual([said.splice(0), state.becomes], [[{ move: { typed: "e7e8q", ply: 90 } }], null]);
    state.hear({ no: { why: "still" } });
    for (const letter of "e8") state.type(letter);
    state.playTyped();
    state.hear({ no: { why: "becomes" } });
    assert.deepEqual(said.at(-1), { move: { typed: "e8=q", ply: 90 } });
  },
  "giving up without a question, if that's wished for"() {
    const { state, said } = page();
    state.set("ask_to_give_up", false);
    state.act("ask");
    assert.deepEqual([said, state.asksToGiveUp], [["give_up"], false]);
  },
  "each move is asked about, if that's wished for"() {
    const { state, said } = page();
    state.set("ask_moves", true);
    state.put("g1", "f3");
    assert.deepEqual([said, state.asksMove.words], [[], "knight to f3"]);
    assert.equal(state.shown()[place("f3")], "N", "seen before it's played");
    assert.deepEqual(state.actions().foot.map((a) => a.label), ["Play it", "Take back"]);
    state.act("not");
    assert.deepEqual([state.asksMove, state.shown()[place("g1")]], [null, "N"]);
    // Another piece in place of the first.
    state.put("g1", "f3");
    state.put("e2", "e4");
    state.act("play");
    assert.deepEqual(said.splice(0), [{ move: { typed: "e2e4", ply: 0 } }]);
    state.hear({ no: { why: "still" } });
    for (const letter of "Nf3") state.type(letter);
    state.playTyped();
    assert.deepEqual([said, state.asksMove.words], [[], "Nf3"]);
    state.hear(game({ ply: 1, said: "e4", turn: "b", may: [] }));
    assert.equal(state.asksMove, null, "the board has moved on");
    // Nobody is there to hear it.
    const it = page();
    it.state.set("ask_moves", true);
    it.state.put("g1", "f3");
    for (let n = 0; n < 7; n += 1) { it.now += 1_000; it.state.passes(); }
    assert.equal(it.state.asksMove, null);
  },
  "a move that is only meant, in words"() {
    const all = squares("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR");
    assert.equal(moveInWords(all, "g1", "f3"), "knight to f3");
    assert.equal(moveInWords(all, "e2", "e4"), "pawn to e4");
    assert.equal(moveInWords(all, "e1", "c1"), "castles on the queen's side");
    assert.equal(moveInWords(all, "a7", "a8", "n"), "pawn to a8, becomes a knight");
  },
  "a move in words"() {
    const said = {
      e4: "pawn to e4", "Nxe5+": "knight takes e5, check", "Nbd2": "knight from b to d2",
      "exd6": "pawn from e takes d6", "O-O": "castles on the king's side",
      "O-O-O#": "castles on the queen's side, checkmate", "e8=Q#": "pawn to e8, becomes a queen, checkmate",
      "R1xa3": "rook from 1 takes a3",
    };
    for (const [short, long] of Object.entries(said)) assert.equal(aloud(short), long);
    assert.deepEqual([600_000, 402_000, 59_001, 1, 0].map(clock), ["10:00", "6:42", "1:00", "0:01", "0:00"]);
    assert.equal(squares(START).length, 64);
    assert.deepEqual([place("a8"), place("h1"), nameOf(52)], [0, 63, "e2"]);
  },
  "pieces and marks stand out from every square of every board, in dark and light"() {
    const css = read("style.css");
    const [day, rest] = css.split("@media (prefers-color-scheme: dark) {");
    const night = rest.split("\n}\n")[0];
    const colours = (part) =>
      Object.fromEntries([...part.matchAll(/--([\w-]+): (#[0-9a-f]{6}|transparent);/g)].map((m) => [m[1], m[2]]));
    /** What `[data-board="…"]` says, or `:root`. */
    const rule = (part, name) => colours(part.split(`${name} {`)[1].split("}")[0]);
    const luminance = (hex) => {
      const part = (n) => {
        const v = parseInt(hex.slice(n, n + 2), 16) / 255;
        return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
      };
      return 0.2126 * part(1) + 0.7152 * part(3) + 0.0722 * part(5);
    };
    const ratio = (a, b) => {
      const [low, high] = [luminance(a), luminance(b)].sort((x, y) => x - y);
      return (high + 0.05) / (low + 0.05);
    };
    // Wood counts twice: as it is, and where its grain is darkest.
    const grain = (hex, much) =>
      `#${[71, 36, 13].map((g, n) => {
        const was = parseInt(hex.slice(1 + 2 * n, 3 + 2 * n), 16);
        return Math.round(was * (1 - much) + g * much).toString(16).padStart(2, "0");
      }).join("")}`;
    for (const board of ["calm", "strong", "warm"]) {
      const at = `[data-board="${board}"]`;
      const light = { ...rule(day, ":root"), ...rule(day, at) };
      const dark = { ...light, ...rule(night, ":root"), ...rule(night, at) };
      for (const [mode, c] of [["light", light], ["dark", dark]]) {
        const all = [c.light, c.dark, c["light-was"], c["dark-was"]];
        if (board === "warm") all.push(...all.map((s, n) => grain(s, [0.11, 0.24][n % 2])));
        const stands = (what, ...inks) => {
          const seen = inks.filter((ink) => ink !== "transparent");
          const worst = Math.min(...all.map((s) => Math.max(...seen.map((ink) => ratio(ink, s)))));
          assert.ok(worst >= 3, `${board}, ${mode}: ${what} is ${worst.toFixed(2)}`);
        };
        stands("a white piece", c.white, c["white-line"]);
        stands("a black piece", c.black, c["black-line"], c.rim);
        stands("a dot, a frame", c.ink, c.edge);
        stands("check", c.check, c.edge);
        stands("a premove", c.next, c.edge);
        assert.ok(ratio(c.light, c.dark) >= 1.6, `${board}, ${mode}: the squares differ in brightness`);
        assert.ok(ratio(c.letters, board === "warm" ? c.around : c.bg) >= 4.5, `${board}, ${mode}: letters`);
        for (const ink of ["text", "soft", "muted", "danger", "warning"]) {
          assert.ok(ratio(c[ink], c.bg) >= 4.5, `${mode}: ${ink} as words`);
        }
      }
    }
  },
};

let failed = 0;
for (const [name, test] of Object.entries(tests)) {
  try {
    test();
  } catch (error) {
    failed += 1;
    console.error(`${name}:\n${error.message}\n${error.stack.split("\n").filter((l) => l.includes("chess_page")).join("\n")}\n`);
  }
}
console.log(`${Object.keys(tests).length - failed} passed, ${failed} failed`);
process.exitCode = failed ? 1 : 0;
