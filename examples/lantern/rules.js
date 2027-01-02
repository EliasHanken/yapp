// The rules, and what's remembered. Nothing here knows of the page, so the tests run it as it
// is (crates/lab/tests/lantern.mjs).
"use strict";

const LENGTH = 5;
const TRIES = 6;

const isWord = (letters) => new RegExp(`^[a-z]{${LENGTH}}$`).test(letters);

/** How a letter turned out. */
const LIT = "lit"; // in the word, in this place
const NEAR = "near"; // in the word, in another place
const DARK = "dark"; // not in the word, or not once more

/** The marks for `guess` when the word is `word`, a letter at a time. */
function judge(guess, word) {
  const marks = Array(guess.length).fill(DARK);
  // Every letter of the word lights one letter of the guess at most. Those in the right place
  // go first, or an earlier one would take their light.
  const left = [...word];
  [...guess].forEach((letter, i) => {
    if (letter === word[i]) {
      marks[i] = LIT;
      left[i] = null;
    }
  });
  [...guess].forEach((letter, i) => {
    const at = left.indexOf(letter);
    if (marks[i] === DARK && at >= 0) {
      marks[i] = NEAR;
      left[at] = null;
    }
  });
  return marks;
}

/** The number of `date`'s day, by the calendar on the wall there: the same for everyone who
 *  has that date, whatever their time zone. */
function dayOf(date) {
  return Date.UTC(date.getFullYear(), date.getMonth(), date.getDate()) / 86_400_000;
}

/** That day as people write it, "25 December". */
function dateOf(day) {
  const date = new Date(day * 86_400_000);
  return date.toLocaleDateString("en-GB", { day: "numeric", month: "long", timeZone: "UTC" });
}

/** The word of a day. The list is in alphabetical order, so take long steps through it: every
 *  word comes up once before any comes back, as the step shares no divisor with the length. */
function wordOf(day, words) {
  let step = Math.floor(words.length * 0.618);
  const shared = (a, b) => (b === 0 ? a : shared(b, a % b));
  while (shared(step, words.length) > 1) step += 1;
  return words[(day * step) % words.length];
}

/** The day before the first word. */
const START = Date.UTC(2026, 11, 24) / 86_400_000;

/** A day's round in one line, "Lantern 12 3/6", as people tell each other. `/daily` in a channel
 *  with YAPP's Game night bot takes it, and Scores counts it. */
function result(round) {
  const tries = round.found ? round.guesses.length : "X";
  return `Lantern ${round.day - START} ${tries}/${TRIES}`;
}

/** How the day's round goes, for the player's line in YAPP: never the word or a guess. Nothing of
 *  practice, or before the first try. */
function goes(round) {
  const tries = round.guesses.length;
  if (round.day === null || tries === 0) return "";
  if (round.found) return `Found in ${tries} of ${TRIES}`;
  return round.over ? "Not found today" : `${tries} of ${TRIES} tries`;
}

/** What's known of each letter after these guesses: the best mark it had. */
function known(guesses, word) {
  const best = {};
  const worth = [DARK, NEAR, LIT];
  for (const guess of guesses) {
    judge(guess, word).forEach((mark, i) => {
      const before = worth.indexOf(best[guess[i]]);
      if (worth.indexOf(mark) > before) best[guess[i]] = mark;
    });
  }
  return best;
}

/** One word to guess: the day's, or one for practice. */
class Round {
  /** `day` is null for practice. */
  constructor(word, day = null, guesses = []) {
    this.word = word;
    this.day = day;
    this.guesses = guesses;
  }

  get found() {
    return this.guesses.at(-1) === this.word;
  }

  get over() {
    return this.found || this.guesses.length >= TRIES;
  }

  /** Take a guess; false if it isn't a word's length or the round is over. */
  guess(letters) {
    if (this.over || !isWord(letters)) return false;
    this.guesses.push(letters);
    return true;
  }
}

/** Where rounds are kept: the window gives a page `localStorage`, and it stays until the game
 *  is taken off the server. Without it a round is only forgotten. `storage` answers it: where
 *  a page may keep nothing, asking for it already fails. */
class Memory {
  constructor(storage) {
    this.storage = storage;
  }

  save(round) {
    const kept = JSON.stringify({ word: round.word, day: round.day, guesses: round.guesses });
    try {
      this.storage().setItem(round.day === null ? "practice" : "daily", kept);
    } catch {
      // Full, or not there.
    }
  }

  /** The round of `day` as it was left, or a new one. */
  daily(day, words) {
    const kept = this.read("daily");
    const word = wordOf(day, words);
    // Another word that day is a list that changed since.
    return kept?.day === day && kept.word === word ? kept : new Round(word, day);
  }

  /** The practice round that isn't over, or null. */
  practice() {
    const kept = this.read("practice");
    return kept && !kept.over ? kept : null;
  }

  read(key) {
    try {
      const { word, day, guesses } = JSON.parse(this.storage().getItem(key));
      const fine = [word, ...guesses].every(isWord);
      return fine && guesses.length <= TRIES ? new Round(word, day, guesses) : null;
    } catch {
      return null;
    }
  }
}
