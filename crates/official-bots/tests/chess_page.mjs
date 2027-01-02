// The page of chess without a page: what it knows, what it says, and its colours. Run by
// chess_page.rs. The files are plain scripts, so they're read as the page reads them.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";

const read = (name) =>
  readFileSync(new URL(`../../../games/chess/${name}`, import.meta.url), "utf8");
const names = "{ LINES, PREMOVE_IS, PREMOVE_GONE, WENT_ON, LEFT_ALONE, FOR_TWO, FIRST, ROWS, State, Board, aloud, clock, ending, moveInWords, onSquare, squares, place, nameOf, nextOfFive, reach, premoveTyped, Places, grainPicture }";
const { LINES, PREMOVE_IS, PREMOVE_GONE, WENT_ON, LEFT_ALONE, FOR_TWO, FIRST, ROWS, State, Board, aloud, clock, ending, moveInWords, onSquare, squares, place, nameOf, nextOfFive, reach, premoveTyped, Places, grainPicture } = vm.runInThisContext(
  `(() => {${read("words.js")}\n${read("settings.js")}\n${read("premoves.js")}\n${read("state.js").replace('"use strict";', "")}\n${read("grain.js")}\n${read("places.js")}\n${read("board.js")}\nreturn ${names};})()`,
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

/** You, as yapp.js says it: another object each time. */
const at = (seat) => ({ seat, name: "" });
const PEOPLE = [{ seat: 1, name: "Ada" }, { seat: 2, name: "Bo" }, { seat: 4, name: "Cleo" }];

/** A page at a table, with its game. */
function page(more = {}) {
  const it = { now: 1_000_000, said: [] };
  // YAPP tells the page who sits there. Its program is never told, whatever happens here.
  const says = (m) => {
    assert.doesNotMatch(JSON.stringify(m), /Ada|Bo\b|Cleo|Eve\b/, "a name for the program");
    it.said.push(m);
  };
  it.state = new State(says, () => it.now);
  it.state.here(at(1), PEOPLE);
  assert.deepEqual(it.said.splice(0), ["hi"]);
  it.state.hear(game({ moves: [], ...more }));
  return it;
}
/** Ada has played e4 and Bo thinks: the time for a premove. */
const AFTER_E4 = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR";
const AFTER_E5 = "rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR";
function thinks(more = {}) {
  const it = page({ ply: 1, moves: ["e4"], said: "e4", last: "e2e4", turn: "b", board: AFTER_E4, may: [], ...more });
  /** Bo's move arrives. */
  it.moves = (now = {}) => it.state.hear(game({
    ply: it.state.game.ply + 1, said: "e5", last: "e7e5", board: AFTER_E5, may: ["g1f3", "f1c4", "d1h5"], ...now,
  }));
  return it;
}
const ids = (actions) => Object.values(actions).flat().map((a) => a.id);

const tests = {
  "the bot knows seats, and only this page knows the names"() {
    const { state } = page({ names: ["Guest 1", "Guest 2"], seats: [1, 2] });
    assert.deepEqual(state.game.names, ["Ada", "Bo"]);
    // Who isn't at the table is still who they were here.
    const goes = (more) => state.hear(game({ ply: 0, names: ["Guest 1", "Guest 2"], ...more }));
    state.here(at(1), [PEOPLE[0], { seat: 5, name: "Eve" }]);
    goes({ seats: [1, null], gone: true });
    assert.deepEqual(state.game.names, ["Ada", "Bo"]);
    assert.match(state.news.join(), /Bo lost the connection/);
    // Told of nobody, as in a game YAPP doesn't vouch for, it says what the bot does.
    const alone = page({ names: ["Guest 1", "Guest 3"], seats: [1, 3] }).state;
    assert.deepEqual(alone.game.names, ["Ada", "Guest 3"]);
    alone.here(at(1), [PEOPLE[0], { seat: 3, name: "Bo" }]);
    assert.deepEqual(alone.game.names, ["Ada", "Bo"], "a name that comes later");
    // Another game with somebody else, before they're heard of.
    alone.hear(game({ ply: 0, moves: [], names: ["Guest 1", "Guest 9"], seats: [1, null] }));
    assert.deepEqual(alone.game.names, ["Ada", "Guest 9"]);
    alone.hear(game({
      moves: [], over: true, end: { why: "mate", winner: "w", loser: "b" }, seats: [1, 3], next: "Guest 4", next_seat: 4,
    }));
    alone.here(at(1), PEOPLE);
    assert.equal(alone.game.next, "Cleo");
  },
  "a computer can be played where nobody else is"() {
    const it = { now: 0, said: [] };
    const state = new State((m) => it.said.push(m), () => it.now);
    const five = [{ id: "crumb", name: "Crumb" }, { id: "pip", name: "Pip" }];
    state.here(at(1), PEOPLE.slice(0, 1));
    it.said.length = 0;
    state.hear("waiting");
    assert.deepEqual(state.five, [], "a server without an engine");
    state.hear({ computers: five });
    assert.deepEqual(state.five, five);
    state.playsOne("nobody");
    state.playsOne("pip");
    assert.deepEqual(it.said.splice(0), [{ computer: "pip" }]);
    state.hear({ no: { why: "computers_busy" } });
    assert.equal(state.note, "All five are busy. Try again soon");

    const against = { computer: "pip", names: ["Guest 1", "Pip"], seats: [1, null], may_offer: false };
    state.hear(game({ moves: [], ...against }));
    assert.deepEqual(state.game.names, ["Ada", "Pip"]);
    assert.deepEqual([state.five, ids(state.actions())], [[], ["ask"]], "no draw to offer");
    const end = { why: "mate", winner: "b", loser: "w" };
    const over = game({ moves: [], over: true, end, ...against });
    state.hear(over);
    assert.deepEqual(ids(state.actions()), ["others", "again"]);
    it.said.length = 0;
    state.act("again");
    assert.deepEqual(it.said.splice(0), [{ computer: "pip" }]);
    state.hear({ no: { why: "computers_busy" } });
    assert.match(state.beside("w").text, /All five are busy/);
    state.act("others");
    state.hear("waiting");
    assert.deepEqual([it.said, state.where, state.five], [["again"], "waiting", five]);
    // Nobody answers now.
    state.program(false);
    assert.deepEqual(state.five, []);
  },
  "each of the five has a line"() {
    for (const id of ["crumb", "pip", "moss", "quill", "granite"]) assert.ok(LINES[id], id);
  },
  "somebody who comes or goes gives nobody another seat"() {
    const guests = { names: ["Guest 1", "Guest 2"], seats: [1, 2] };
    const it = new State(() => {}, () => 0);
    it.here(at(1), [PEOPLE[0]]);
    it.hear(game({ ...guests, moves: [] }));
    assert.deepEqual(it.game.names, ["Ada", "Guest 2"], "the bot was first");
    it.here(at(1), PEOPLE);
    assert.deepEqual(it.game.names, ["Ada", "Bo"]);
    // Bo leaves before the first move, and comes back to another seat.
    it.here(at(1), [PEOPLE[0]]);
    assert.deepEqual(it.game.names, ["Ada", "Bo"]);
    it.hear(game({ ...guests, seats: [1, null], moves: [], gone: true }));
    assert.deepEqual(it.game.names, ["Ada", "Bo"]);
    assert.match(it.news.join(), /Bo lost the connection/);
    it.here(at(1), [PEOPLE[0], { seat: 3, name: "Bo" }]);
    it.hear(game({ names: ["Guest 1", "Guest 3"], seats: [1, 3], moves: [] }));
    assert.deepEqual(it.game.names, ["Ada", "Bo"]);
    assert.match(it.news.join(), /Bo is back/);
    it.hear("full");
    assert.equal(it.wentOn, false, "no line broke");
  },
  "after a restart of the server a name stays with who had it, whatever the seats are now"() {
    // Ada is Black at seat 1, and Bo, a guest, White at seat 2.
    const begins = { you: "b", names: ["Guest 2", "Guest 1"], seats: [2, 1], ply: 3, moves: ["e4", "e5", "Nf3"] };
    const restart = (it, people, me) => {
      it.state.here(null);
      it.state.here(at(me), people);
    };
    const bo = { seat: 1, name: "Bo" };
    const ada = { seat: 2, name: "Ada" };
    const now = { ...begins, names: ["Guest 2", "Guest 2"], seats: [null, 2], awaited: true };
    const it = page(begins);
    assert.deepEqual(it.state.game.names, ["Bo", "Ada"]);
    restart(it, [bo, ada], 2);
    assert.deepEqual(it.state.game.names, ["Bo", "Ada"], "before the bot says who sits where");
    it.state.hear(game(now));
    assert.deepEqual(it.state.game.names, ["Bo", "Ada"]);
    assert.match(it.state.news.join(), /Bo isn't back yet/);
    const end = { why: "claimed", winner: "b", loser: "w" };
    it.state.hear(game({ ...now, awaited: false, over: true, end, next: "Guest 1", next_seat: 1 }));
    assert.deepEqual([...it.state.game.names, it.state.game.next], ["Bo", "Ada", "Bo"]);
    // The page may hear only of the new seats, if it was slow.
    const slow = page(begins);
    slow.state.here(at(2), [bo, ada]);
    slow.state.hear(game(now));
    assert.deepEqual(slow.state.game.names, ["Bo", "Ada"]);
    // Both are known to the bot.
    const both = page(begins);
    restart(both, [bo, ada], 2);
    both.state.hear(game({ ...begins, names: ["Guest 1", "Guest 2"], seats: [1, 2] }));
    assert.deepEqual(both.state.game.names, ["Bo", "Ada"]);
    const nobodyMoved = page({ ...begins, ply: 0, moves: [] });
    restart(nobodyMoved, [bo, ada], 2);
    assert.deepEqual(nobodyMoved.state.game.names, ["Bo", "Ada"]);
    // Another game than before: who has no seat there is nobody this page knows.
    const another = page(begins);
    restart(another, [bo, ada], 2);
    another.state.hear(game({ ...now, moves: ["d4"], ply: 1 }));
    assert.deepEqual(another.state.game.names, ["Guest 2", "Ada"]);
  },
  "a guest who was away in the restart keeps their name, though nobody had moved"() {
    const begins = { you: "b", names: ["Guest 2", "Guest 1"], seats: [2, 1], moves: [] };
    const now = { ...begins, names: ["Guest 2", "Guest 2"], seats: [null, 2], awaited: true };
    const restarts = (before) => {
      const { state } = before;
      state.here(null);
      state.here(at(2), [{ seat: 1, name: "Bo" }, { seat: 2, name: "Ada" }]);
      return state;
    };
    const state = restarts(page(begins));
    state.hear(game(now));
    assert.deepEqual(state.game.names, ["Bo", "Ada"]);
    assert.match(state.news.join(), /Bo isn't back yet/);
    // The first move was made as the server stopped, and this page missed it.
    const missed = restarts(page(begins));
    missed.hear(game({ ...now, ply: 1, moves: ["e4"], said: "e4" }));
    assert.deepEqual(missed.game.names, ["Bo", "Ada"]);
    // One that was called off is over: the next is another, with nobody this page knows.
    const over = restarts(page({ ...begins, over: true, end: { why: "called_off" } }));
    over.hear(game(now));
    assert.deepEqual(over.game.names, ["Guest 2", "Ada"]);
    // As is one that began since, which the bot wasn't away from: only the colour is the same.
    const later = restarts(page(begins));
    later.hear(game({ ...now, awaited: false, gone: true }));
    assert.deepEqual(later.game.names, ["Guest 2", "Ada"]);
    // What's known of this one stays, once the bot doesn't wait for him any more.
    state.hear(game({ ...now, awaited: false, gone: true }));
    assert.deepEqual(state.game.names, ["Bo", "Ada"]);
  },
  "whoever was away from the computer reads that, and not that the line is gone"() {
    const { state, said } = page();
    const words = () => state.beside("w").text;
    state.here(null, [], true);
    assert.deepEqual([state.leftAlone, words()], [true, LEFT_ALONE]);
    assert.equal(state.program(true), false);
    assert.deepEqual([state.away, said], [true, []], "nothing can be played or said meanwhile");
    // The line breaks as well.
    state.here(null, [], false);
    assert.deepEqual([state.leftAlone, words()], [false, "Trying to reach YAPP…"]);
    state.here(null, [], true);
    state.here(at(1), PEOPLE, true);
    assert.equal(state.leftAlone, false);
    assert.deepEqual(said, ["hi"], "back, it asks how the game is");
    state.hear(game({ moves: [] }));
    assert.equal(state.beside("w"), null);
  },
  "a guest who isn't found again hears that the game went on"() {
    const plays = () => page({ ply: 2, moves: ["e4", "e5"] }).state;
    const back = (state, ...words) => {
      state.here(null);
      state.here(at(2), PEOPLE);
      for (const word of words) state.hear(word);
      return state;
    };
    const guest = back(plays(), "full");
    assert.deepEqual([guest.where, guest.wentOn, guest.news], ["full", true, [`${WENT_ON}.`]]);
    guest.hear("full");
    assert.deepEqual([guest.wentOn, guest.news], [true, []], "it's said once, and stays to be read");
    guest.hear("waiting");
    assert.equal(guest.wentOn, false);
    guest.hear("full");
    assert.equal(guest.wentOn, false, "that's another game");
    // Whoever only came to a full table had no game.
    const late = new State(() => {}, () => 0);
    late.here(at(3), PEOPLE);
    late.hear("full");
    assert.equal(late.wentOn, false);
  },
  "whoever comes to a table where a computer is played reads who plays which"() {
    const late = new State(() => {}, () => 0);
    const five = [{ id: "pip", name: "Pip" }];
    late.here(at(2), PEOPLE);
    late.hear({ computers: five });
    late.hear({ against: { seat: 1, name: "Pip" } });
    assert.deepEqual([late.where, late.taken], ["full", "Ada plays Pip at this table already"]);
    assert.deepEqual(late.five, five, "and can play one too");
    late.hear({ against: { seat: 9, name: "Moss" } });
    assert.equal(late.taken, "Somebody plays Moss at this table already", "before they're heard of");
    late.hear("full");
    assert.equal(late.taken, "Two are playing at this table already");
    assert.deepEqual(late.five, five);

    // Their own game isn't theirs any more, and it isn't two who play now.
    const { state } = page({ ply: 2, moves: ["e4", "e5"] });
    state.here(null);
    state.here(at(2), PEOPLE);
    state.hear({ against: { seat: 1, name: "Pip" } });
    const words = "Your earlier game can't be found again, and Ada plays Pip here";
    assert.deepEqual([state.wentOn, state.taken, state.news], [true, words, [`${words}.`]]);
    // How a game ended is read first.
    const over = page({ over: true, end: { why: "mate", winner: "w", loser: "b" } }).state;
    over.hear({ against: { seat: 2, name: "Pip" } });
    assert.ok(over.game);
    over.act("again");
    assert.deepEqual([over.game, over.taken], [null, "Bo plays Pip at this table already"]);
  },
  "up and down go through the five, and all else is the board's"() {
    assert.deepEqual([0, 1, 4].map((one) => nextOfFive("ArrowDown", one, 5)), [1, 2, 0]);
    assert.deepEqual([0, 1, 4].map((one) => nextOfFive("ArrowUp", one, 5)), [4, 0, 3]);
    for (const key of ["ArrowLeft", "ArrowRight", "Enter", "e"]) assert.equal(nextOfFive(key, 1, 5), null, key);
    assert.equal(nextOfFive("ArrowDown", -1, 5), null, "none of them has the keys");
    assert.equal(nextOfFive("ArrowDown", -1, 0), null);
  },
  "the page says things in one place, and gives its state no other way out"() {
    assert.equal(read("page.js").match(/yapp\.(say|now)\(/g).length, 1);
    for (const file of ["state.js", "board.js", "places.js", "settings.js", "words.js", "premoves.js"]) {
      assert.doesNotMatch(read(file), /yapp\.(say|now)\(/, file);
    }
  },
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
  "once YAPP says that the bot is gone nothing is played, until it's back"() {
    const { state, said } = page();
    state.put("e2", "e4");
    assert.equal(state.program(true), false);
    assert.equal(state.program(false), true);
    assert.equal(state.program(false), false, "it's said once");
    // What was on its way may be lost: the move goes back to the hand.
    assert.deepEqual([state.away, state.sent, state.myTurn], [true, null, false]);
    said.length = 0;
    assert.equal(state.program(true), false);
    assert.deepEqual(said, ["there"]);
    state.hear("there");
    assert.deepEqual([state.away, said.at(-1)], [false, "hi"]);
    state.here(null);
    assert.equal(state.program(false), false, "nobody is there");
  },
  "that the bot answers again is said, whatever it says first"() {
    // Whoever listens would go on hearing that it doesn't.
    for (const first of ["there", "waiting", game({ moves: [], ply: 0 })]) {
      const it = page();
      it.state.hear(game({ moves: ["e4"], ply: 1 }));
      assert.equal(it.state.program(false), true, "it left");
      it.state.hear(first);
      assert.equal(it.state.news[0], "Chess answers again.");
      it.state.hear("there");
      assert.deepEqual(it.state.news, [], "once");
    }
    // Its bot wasn't there yet as the page came, and nobody was told.
    const early = page();
    early.state.hear("waiting");
    early.state.program(false);
    early.state.hear("waiting");
    assert.deepEqual(early.state.news, []);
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
  "what depends on the place's size is written so that every web view reads it"() {
    // Safari's drops a whole rule for a comma between two conditions: with the settings open
    // the opponent's name and clock were then out of sight.
    const sizes = read("style.css").match(/@container[^{]*/g);
    assert.ok(sizes.length > 3);
    for (const size of sizes) assert.doesNotMatch(size, /,/);
  },
  "a page that never was at a table says that it needs one, not that YAPP is out of reach"() {
    const it = { now: 1_000_000, said: [] };
    const state = new State((m) => it.said.push(m), () => it.now);
    // As yapp.js says it, then again as the page listens: YAPP has no table for it.
    state.here(null);
    state.here(null);
    assert.equal(state.noTable, "Coming in…");
    it.now += 5_000;
    assert.equal(state.noTable, FOR_TWO);
    assert.match(FOR_TWO, /for two\. Play it in a channel/);
    assert.deepEqual([it.said, state.beside("w"), ids(state.actions())], [[], null, []]);
    state.here(null, [], true);
    assert.equal(state.noTable, LEFT_ALONE);
    // It may only have been slow.
    state.here(at(1), PEOPLE, true);
    assert.deepEqual([state.there, it.said], [true, ["hi"]]);
  },
  "at no table any more it says so after a while, unless there's a game to go on with"() {
    const it = { now: 1_000_000 };
    it.state = new State(() => {}, () => it.now);
    it.state.here(at(1), PEOPLE, true);
    it.state.hear("waiting");
    it.state.here(null);
    assert.equal(it.state.noTable, "Trying to reach YAPP…");
    it.now += 30_000;
    assert.equal(it.state.noTable, FOR_TWO);
    const going = page();
    going.state.here(null);
    going.now += 60 * 60_000;
    assert.equal(going.state.noTable, "Trying to reach YAPP…");
  },
  "giving up is asked first, and Go on is the one that Enter presses"() {
    const { state, said } = page();
    state.act("give_up");
    assert.deepEqual(said, [], "not without the question");
    state.act("ask");
    assert.deepEqual(ids({ asks: state.actions().asks }), ["go_on", "give_up"]);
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
    const board = new Board({ goals: () => ["e4"], put: () => false, takesBack: () => false }, () => {});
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
  "settings show at once, and are told a moment later, only what was chosen"() {
    const it = page();
    const { state, said } = it;
    assert.deepEqual(state.settings, FIRST);
    assert.deepEqual([FIRST.premoves, FIRST.queen, FIRST.ask_moves, FIRST.board], [true, false, false, "calm"]);
    state.choosing = true;
    state.set("board", "strong");
    state.set("board", "warm");
    state.set("goals", false);
    state.passes();
    assert.deepEqual([state.settings.board, said], ["warm", []]);
    // The bot's come late: what was just chosen stands, and the rest is the bot's.
    state.hear({ settings: { ...FIRST, board: "strong", queen: true } });
    assert.deepEqual([state.settings.board, state.settings.queen], ["warm", true]);
    said.length = 0;
    state.set("names", false);
    it.now += 1_000;
    state.passes();
    assert.deepEqual(said.splice(0), [{ settings: { names: false } }], "still open");
    state.set("last", false);
    state.closeSettings();
    assert.deepEqual(said.splice(0), [{ settings: { last: false } }]);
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
  "settings that the bot has no room for stay as long as the page"() {
    const { state, said } = page();
    state.hear({ settings: null });
    assert.deepEqual(state.settings, FIRST);
    state.set("premoves", false);
    state.closeSettings();
    said.length = 0;
    state.afresh();
    state.hear({ settings: null });
    assert.deepEqual([state.settings.premoves, said], [false, ["hi"]], "and it isn't asked again and again");
  },
  "settings chosen while the bot is away are told once it's back"() {
    const it = page();
    it.state.silentSince = it.now;
    it.state.set("last", false);
    it.now += 5_000;
    it.state.passes();
    it.state.closeSettings();
    assert.deepEqual(it.said, []);
    it.state.hear("there");
    it.state.hear({ settings: { ...FIRST, board: "warm" } });
    assert.deepEqual(it.said, ["hi", { settings: { last: false } }]);
    assert.deepEqual([it.state.settings.last, it.state.settings.board], [false, "warm"]);
    // The page goes with something open.
    it.state.set("goals", false);
    it.state.tellSettings();
    assert.deepEqual(it.said.at(-1), { settings: { goals: false } });
  },
  "a button for the game never takes another one's place"() {
    const foot = ["offer", "ask"];
    const { state, said, moves } = thinks();
    const at = () => { const { foot, asks } = state.actions(); return [ids({ foot }), ids({ asks })]; };
    assert.deepEqual(at(), [foot, []]);
    state.put("g1", "f3");
    assert.deepEqual(at(), [foot, ["got_it", "no_premoves"]]);
    moves();
    assert.deepEqual(at(), [foot, []]);
    const other = page();
    other.state.set("ask_moves", true);
    other.state.put("g1", "f3");
    assert.deepEqual([ids({ a: other.state.actions().foot }), ids({ a: other.state.actions().asks })], [foot, ["play", "not"]]);
    // Give up, twice in a row: it's asked, and the second press does nothing.
    other.said.length = 0;
    other.state.act("ask");
    other.state.act("ask");
    assert.deepEqual([other.state.asksToGiveUp, other.state.asksMove, other.said], [true, null, []]);
    assert.deepEqual(ids({ a: other.state.actions().asks }), ["go_on", "give_up"]);
    assert.equal(other.state.beside("w").text, "Give up this game?");
    // Take back goes, and Call it off stays where it is, at the end.
    const off = thinks({ may_call_off: true });
    off.state.put("g1", "f3");
    assert.deepEqual(ids({ a: off.state.actions().you }), ["back", "call_off"]);
    off.state.act("back");
    assert.deepEqual(ids({ a: off.state.actions().you }), ["call_off"]);
    assert.deepEqual(said.length, 1);
  },
  "a click meant for a button that just went does nothing"() {
    const places = new Places();
    const box = { left: 100, top: 10, right: 160, bottom: 42 };
    places.were([{ id: "back", ...box }], 1_000);
    assert.equal(places.another("claim", 120, 20, 1_300), true);
    assert.equal(places.another("back", 120, 20, 1_300), false, "the same one, drawn anew");
    assert.equal(places.another("claim", 170, 20, 1_300), false, "beside it");
    assert.equal(places.another("claim", 120, 20, 1_600), false, "long enough to see it");
    // The second click of a double click is for what the first was for, however slow it is.
    assert.equal(places.press("back", 120, 20, 1, 3_000), true);
    assert.equal(places.press("call_off", 120, 20, 2, 3_700), false);
    assert.equal(places.press("call_off", 120, 20, 1, 4_500), true);
    assert.equal(places.press("call_off", 120, 20, 2, 4_700), true);
    // By keyboard there's no place.
    places.were([{ id: "back", left: 0, top: 0, right: 9, bottom: 9 }], 5_000);
    assert.equal(places.press("claim", 0, 0, 0, 5_100), true);
  },
  "a premove that's still asked about says why it went"() {
    const { state, said, moves } = thinks();
    state.set("ask_moves", true);
    state.put("g1", "f3");
    moves();
    assert.deepEqual([said, state.asksMove, state.note], [[], null, PREMOVE_GONE.asked]);
    assert.ok(state.news.includes(`${PREMOVE_GONE.asked}.`));
    // The choice of four as well.
    const it = thinks({ board: "7k/4P3/8/8/8/8/8/4K3" });
    it.state.put("e7", "e8");
    it.moves({ may: ["e1e2"] });
    assert.deepEqual([it.state.becomes, it.state.note], [null, PREMOVE_GONE.asked]);
    // Over a gap.
    const gap = thinks();
    gap.state.set("ask_moves", true);
    gap.state.put("g1", "f3");
    for (let n = 0; n < 8; n += 1) { gap.now += 1_000; gap.state.passes(); }
    gap.state.hear("there");
    gap.state.hear(game({ ply: 2, moves: ["e4", "e5"], board: AFTER_E5 }));
    assert.equal(gap.state.note, PREMOVE_GONE.line);
    // One's own move that was asked about, and played by no one, needs no word.
    const own = page();
    own.state.set("ask_moves", true);
    own.state.put("g1", "f3");
    own.state.hear(game({ over: true, end: { why: "gave_up", winner: "w", loser: "b" } }));
    assert.equal(own.state.note, "");
  },
  "an older premove isn't played while another is asked about"() {
    const both = (more) => {
      const it = thinks();
      it.state.put("b1", "c3");
      it.state.set("ask_moves", true);
      it.state.put("g1", "f3");
      assert.ok(it.state.asksMove);
      it.said.length = 0;
      more?.(it.state);
      return it;
    };
    const { state, said, moves } = both();
    state.act("not");
    state.put("g1", "f3");
    moves({ may: ["b1c3", "g1f3"] });
    assert.deepEqual([said, state.premove, state.news], [[], null, [`${PREMOVE_GONE.asked}.`]]);
    // The question taken back, the older one counts again.
    const again = both((it) => it.act("not"));
    again.moves({ may: ["b1c3", "g1f3"] });
    assert.deepEqual(again.said.map((m) => m.move?.typed), ["b1c3"]);
    // An offer comes with the move: it's said once.
    const offer = both();
    offer.moves({ offer: "b", may: ["b1c3"] });
    assert.deepEqual([offer.state.premove, offer.state.news.filter((n) => /remove/.test(n))], [null, [`${PREMOVE_GONE.asked}.`]]);
  },
  "without its grain the wood is plain"() {
    const was = globalThis.document;
    globalThis.ImageData = class {};
    for (const canvas of [
      () => { throw Error("no canvas"); },
      () => ({ getContext: () => null }),
      () => ({ getContext: () => ({ putImageData() { throw Error("no room"); } }) }),
    ]) {
      globalThis.document = { createElement: canvas };
      assert.equal(grainPicture(), null);
    }
    globalThis.document = was;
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
    assert.deepEqual(state.actions().asks.map((a) => a.label), ["Play it", "Take back"]);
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
  "a premove is played on the other's move, and nothing goes out before"() {
    const { state, said, moves } = thinks();
    assert.ok(state.goals("g1").includes("f3"));
    assert.equal(state.put("g1", "f3"), true);
    assert.deepEqual([said, state.premove.words], [[], "knight to f3"]);
    assert.equal(state.shown()[place("g1")], "N", "the board shows only what happened");
    state.set("knows_premoves", true);
    assert.deepEqual(state.beside("w"), { text: "Next:", strong: "knight to f3", mark: "next" });
    assert.ok(ids(state.actions()).includes("back"));
    // The other's page and the bot's other words change nothing.
    state.hear(game({ ply: 1, turn: "b", board: AFTER_E4, may: [], gone: true }));
    assert.deepEqual([said, state.premove.to], [[], "f3"]);
    assert.equal(moves(), "move");
    assert.deepEqual(said, [{ move: { typed: "g1f3", ply: 2 } }]);
    assert.deepEqual([state.premove, state.premoved, state.shown()[place("f3")]], [null, "knight to f3", "N"]);
  },
  "a premove that isn't possible any more is dropped with a word"() {
    const { state, said, moves } = thinks();
    state.put("g1", "f3");
    moves({ may: ["f1b5"] });
    assert.deepEqual([said, state.premove, state.note], [[], null, "Your premove isn't possible any more"]);
    assert.ok(state.news.includes("Your premove isn't possible any more."));
    // And one is only for the board it was meant for.
    const late = thinks();
    late.state.put("g1", "f3");
    late.moves({ ply: 4, moves: ["e4", "e5", "d4", "d5"] });
    assert.deepEqual([late.said, late.state.premove], [[], null]);
    assert.match(late.state.note, /premove is taken back/);
  },
  "one premove at a time, and taken back in every way there is"() {
    const { state, said, moves } = thinks();
    state.put("g1", "f3");
    state.put("f1", "c4");
    assert.deepEqual([state.premove.from, state.premove.to], ["f1", "c4"]);
    state.act("back");
    assert.equal(state.premove, null);
    // A press on its piece; on any other it isn't.
    state.put("f1", "c4");
    assert.equal(state.takesBack("g1"), false);
    assert.equal(state.takesBack("f1"), true);
    state.put("f1", "c4");
    state.set("premoves", false);
    assert.deepEqual([state.premove, state.goals("g1")], [null, []]);
    moves();
    assert.deepEqual(said, []);
  },
  "an offered draw takes a premove back, before the move and with it"() {
    for (const more of [{ ply: 1, turn: "b", board: AFTER_E4, may: [], offer: "b" }, { ply: 2, offer: "b" }]) {
      const { state, said, moves } = thinks();
      state.put("g1", "f3");
      state.hear(game({ said: "e5", ...more }));
      assert.deepEqual([said, state.premove], [[], null]);
      assert.deepEqual(state.news, ["Bo offers a draw.", "Your premove is taken back."]);
      // Whoever saw the offer may make another.
      if (more.ply === 1) {
        state.put("g1", "f3");
        moves({ offer: "b" });
        assert.equal(said.length, 1);
      }
    }
  },
  "a premove doesn't outlast a gap in any line"() {
    const gaps = {
      "the bot is silent": (it) => { for (let n = 0; n < 8; n += 1) { it.now += 1_000; it.state.passes(); } it.state.hear("there"); },
      "our own line": (it) => { it.state.here(null); it.state.here(at(1)); },
      "something was missed": (it) => it.state.afresh(),
    };
    for (const [name, gap] of Object.entries(gaps)) {
      const it = thinks();
      it.state.put("g1", "f3");
      gap(it);
      assert.equal(it.state.premove, null, name);
      it.state.hear(game({ ply: 2, moves: ["e4", "e5"], board: AFTER_E5 }));
      assert.ok(!it.said.some((m) => m.move), name);
      assert.equal(it.state.note, "The line was gone. Your premove is taken back", name);
    }
    // It had gone out: then it's a move like any other, and the bot says whether it has it.
    const it = thinks();
    it.state.put("g1", "f3");
    it.moves();
    for (let n = 0; n < 8; n += 1) { it.now += 1_000; it.state.passes(); }
    it.state.hear(game({ ply: 3, moves: ["e4", "e5", "Nf3"], turn: "b", may: [] }));
    assert.deepEqual([it.said.filter((m) => m.move).length, it.state.note], [1, ""]);
  },
  "a premove goes as its piece goes, whatever stands between"() {
    const all = squares("r3k2r/pppppppp/8/8/4n3/8/PPPPPPPP/R3K2R");
    const from = (name) => reach(all, name).sort().join(" ");
    assert.equal(from("e2"), "d3 e3 e4 f3");
    assert.equal(from("e1"), "c1 d1 d2 e2 f1 f2 g1");
    assert.equal(from("e8"), "c8 d7 d8 e7 f7 f8 g8");
    assert.equal(from("e7"), "d6 e5 e6 f6");
    assert.equal(reach(all, "a1").length, 14);
    assert.equal(from("e4"), "c3 c5 d2 d6 f2 f6 g3 g5");
    assert.deepEqual([reach(all, "e5"), reach(squares("8/8/8/8/3K4/8/8/8"), "d4").length], [[], 8]);
    // Only one's own.
    assert.deepEqual(thinks().state.goals("e7"), []);
    // En passant, and onto one's own piece.
    const { state, said, moves } = thinks({ board: "rnbqkbnr/pppppppp/8/4P3/8/8/PPPP1PPP/RNBQKBNR" });
    state.put("e5", "d6");
    moves({ may: ["e5d6"] });
    assert.equal(state.put("f1", "g2"), false, "it's on its way");
    assert.equal(said[0].move.typed, "e5d6");
    const own = thinks();
    assert.equal(own.state.put("f1", "g2"), true);
  },
  "a premove of a pawn says at once what it becomes"() {
    const it = () => thinks({ board: "7k/4P3/8/8/8/8/8/4K3" });
    for (const piece of "qrbn") {
      const { state, said, moves } = it();
      state.put("e7", "e8");
      assert.deepEqual([state.premove, state.becomes], [null, { from: "e7", to: "e8" }]);
      state.choose(piece);
      moves({ may: ["e7e8q", "e7e8r", "e7e8b", "e7e8n"] });
      assert.deepEqual(said, [{ move: { typed: `e7e8${piece}`, ply: 2 } }]);
    }
    const { state } = it();
    state.set("queen", true);
    state.put("e7", "e8");
    assert.equal(state.premove.words, "pawn to e8, becomes a queen");
  },
  "a premove typed is one piece's, or asks which"() {
    const type = (it, text) => { for (const letter of text) it.state.type(letter); it.state.playTyped(); };
    const it = thinks();
    type(it, "Nf3");
    assert.deepEqual([it.state.premove.from, it.state.premove.to, it.said], ["g1", "f3", []]);
    const two = thinks({ board: "4k3/8/8/8/8/5N2/8/1N2K2R" });
    type(two, "Nd2");
    assert.deepEqual([two.state.premove, two.state.note], [null, "Which one? f3d2 or b1d2"]);
    type(two, "f3d2");
    assert.equal(two.state.premove.from, "f3");
    type(two, "O-O");
    assert.deepEqual([two.state.premove.from, two.state.premove.to], ["e1", "g1"]);
    type(two, "Qd5");
    assert.equal(two.state.note, "That can't be played here");
    type(two, "zz");
    const all = squares("4k3/P7/8/3p4/4P3/8/1P6/4K3");
    const typed = (text) => premoveTyped(all, "w", text);
    assert.deepEqual(typed("exd5"), { from: "e4", to: "d5" });
    assert.deepEqual(typed("e5"), { from: "e4", to: "e5" });
    assert.deepEqual(typed("b4"), { from: "b2", to: "b4" });
    assert.deepEqual(typed("a8=N"), { from: "a7", to: "a8", becomes: "n" });
    assert.deepEqual(typed("a8"), { from: "a7", to: "a8" });
    assert.deepEqual(typed("ke2"), { from: "e1", to: "e2" });
    assert.deepEqual([typed("d5"), typed("hello")], [{ no: "impossible" }, { no: "not_a_move" }]);
    // Turned off, it isn't one's turn.
    const off = thinks();
    off.state.set("premoves", false);
    type(off, "Nf3");
    assert.equal(off.state.note, "It isn't your turn");
  },
  "the first premove explains itself, once"() {
    const it = thinks();
    it.state.put("g1", "f3");
    assert.deepEqual(it.state.actions().asks.map((a) => a.label), ["Got it", "Turn off premoves"]);
    assert.deepEqual(it.state.beside("w"), { text: PREMOVE_IS, mark: "next" });
    it.state.act("got_it");
    assert.deepEqual(it.said, [{ settings: { knows_premoves: true } }]);
    assert.deepEqual(it.state.actions().foot.map((a) => a.id), ["offer", "ask"]);
    assert.equal(it.state.premove.to, "f3");
    // Played before anybody could read it, it comes again; after a while it was read.
    const quick = thinks();
    quick.state.put("g1", "f3");
    quick.moves();
    assert.equal(quick.state.settings.knows_premoves, false);
    const slow = thinks();
    slow.state.put("g1", "f3");
    slow.now += 5_000;
    slow.moves();
    assert.equal(slow.state.settings.knows_premoves, true);
    const off = thinks();
    off.state.put("g1", "f3");
    off.state.act("no_premoves");
    assert.deepEqual([off.state.premove, off.state.settings.premoves], [null, false]);
  },
  "asked before each move, a premove is asked about as it's made"() {
    const { state, said, moves } = thinks();
    state.set("ask_moves", true);
    state.put("g1", "f3");
    assert.deepEqual([state.premove, state.asksMove.words, state.shown()[place("g1")]], [null, "knight to f3", "N"]);
    state.act("play");
    assert.equal(state.premove.to, "f3");
    moves();
    assert.deepEqual([said, state.asksMove], [[{ move: { typed: "g1f3", ply: 2 } }], null]);
    // Not answered before the other moved: it's gone, and nothing is played.
    const it = thinks();
    it.state.set("ask_moves", true);
    it.state.put("g1", "f3");
    it.moves();
    assert.deepEqual([it.said, it.state.asksMove], [[], null]);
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
