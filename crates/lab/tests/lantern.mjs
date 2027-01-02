// Lantern's rules (examples/lantern/rules.js), run by lantern.rs. They're a plain script, as
// the page loads them, so they're read here the same way.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";

const read = (name) =>
  readFileSync(new URL(`../../../examples/lantern/${name}`, import.meta.url), "utf8");
const names = "{ WORDS, TRIES, judge, dayOf, dateOf, wordOf, result, goes, known, Round, Memory }";
const load = (rules) =>
  vm.runInThisContext(`(() => {${read("words.js")}\n${rules}\nreturn ${names};})()`);
const { WORDS, TRIES, judge, dayOf, dateOf, wordOf, result, goes, known, Round, Memory } = load(
  read("rules.js"),
);

const marks = (guess, word) => judge(guess, word).map((mark) => mark[0]).join("");

// The words are what the rules need.
assert.ok(WORDS.length > 300);
assert.equal(new Set(WORDS).size, WORDS.length, "a word is there twice");
assert.deepEqual(WORDS.filter((word) => !/^[a-z]{5}$/.test(word)), []);

// l: right place, n: another place, d: not in it. A letter the word has once is marked once,
// and the right place comes before an earlier wrong one.
assert.equal(marks("crane", "crane"), "lllll");
assert.equal(marks("eerie", "crane"), "ddndl");
assert.equal(marks("apple", "piano"), "nnddd");
assert.equal(marks("sleep", "steel"), "lnlld");
assert.equal(marks("llama", "small"), "nnlnd");
assert.deepEqual({ ...known(["eerie", "crane"], "crate") }, {
  c: "lit", r: "lit", a: "lit", n: "dark", e: "lit", i: "dark",
});

// A date has one word, late and early that day, and every word comes up before any is back.
const morning = dayOf(new Date(2027, 0, 9, 0, 1));
assert.equal(morning, dayOf(new Date(2027, 0, 9, 23, 59)));
assert.equal(morning + 1, dayOf(new Date(2027, 0, 10, 12, 0)));
assert.equal(wordOf(20_000, ["a", "b", "c", "d", "e"]), wordOf(20_005, ["a", "b", "c", "d", "e"]));
// The page says which day's word it is, also after midnight.
assert.equal(dateOf(morning), "9 January");
const once = new Set(WORDS.map((_, i) => wordOf(morning + i, WORDS)));
assert.equal(once.size, WORDS.length);
// lantern.rs runs this in several zones, where it must be the same.
console.log(`word of 9 January 2027: ${wordOf(morning, WORDS)}`);

// A round is over with the word or the last try, and takes only five letters.
const round = new Round("crane", morning);
assert.equal(round.guess("cran"), false);
for (let i = 0; i < TRIES; i += 1) assert.equal(round.guess("stone"), true);
assert.deepEqual([round.over, round.found, round.guess("crane")], [true, false, false]);

// Longer words are one number away, as README.md says.
const longer = load(read("rules.js").replace("const LENGTH = 5", "const LENGTH = 6"));
const six = new longer.Round("lantern".slice(0, 6), morning);
assert.deepEqual([six.guess("crane"), six.guess("candle")], [false, true]);

assert.equal(result(round), "Lantern 16 X/6");
const quick = new Round("crane", morning, ["stone", "crane"]);
assert.equal(result(quick), "Lantern 16 2/6");

// What friends read of it: how far, and nothing of the word or of practice.
assert.equal(goes(new Round("crane", morning)), "");
assert.equal(goes(new Round("crane", null, ["stone"])), "");
assert.equal(goes(new Round("crane", morning, ["stone"])), "1 of 6 tries");
assert.equal(goes(quick), "Found in 2 of 6");
assert.equal(goes(round), "Not found today");

// What's kept comes back, the day's beside the practice one.
const kept = new Map();
const storage = { getItem: (key) => kept.get(key) ?? null, setItem: (key, v) => kept.set(key, v) };
const memory = new Memory(() => storage);
const today = memory.daily(morning, WORDS);
today.guess("stone");
memory.save(today);
const practice = new Round("piano");
practice.guess("crane");
memory.save(practice);
assert.deepEqual(memory.daily(morning, WORDS).guesses, ["stone"]);
assert.deepEqual(memory.practice().guesses, ["crane"]);
assert.deepEqual(memory.daily(morning + 1, WORDS).guesses, []);
practice.guess("piano");
memory.save(practice);
assert.equal(memory.practice(), null);

// Nothing kept, nonsense kept, or nowhere to keep: a new round.
kept.set("daily", '{"word":"crane","guesses":["<b>"]}');
assert.deepEqual(memory.daily(morning, WORDS).guesses, []);
const nowhere = new Memory(() => {
  throw new Error("this page may keep nothing");
});
nowhere.save(today);
assert.deepEqual(nowhere.daily(morning, WORDS).guesses, []);
