// The page: draws a round, takes keys and clicks, and says what happened.
"use strict";

const SAID = { [LIT]: "right place", [NEAR]: "another place", [DARK]: "not in it" };
const LETTERS = [..."abcdefghijklmnopqrstuvwxyz"];

const at = (id) => document.getElementById(id);
const memory = new Memory(() => window.localStorage);

let round = memory.daily(dayOf(new Date()), WORDS);
let typed = "";

function lamp(tag, letter, mark) {
  const lamp = document.createElement(tag);
  lamp.className = `lamp ${mark ?? "empty"}`;
  lamp.textContent = letter;
  return lamp;
}

/** "c right place, r not in it, …" for a screen reader. */
function inWords(guess) {
  const marks = judge(guess, round.word);
  return marks.map((mark, i) => `${guess[i]} ${SAID[mark]}`).join(", ");
}

function draw() {
  const daily = round.day !== null;
  at("which").textContent = daily ? `The word of ${dateOf(round.day)}` : "A word for practice";
  at("now").replaceChildren(
    ...Array.from({ length: LENGTH }, (_, i) =>
      round.over ? lamp("li", round.word[i], LIT) : lamp("li", typed[i] ?? ""),
    ),
  );

  // YAPP shows it on your line in the channel you play in. Anywhere else there's no `yapp`.
  window.yapp?.score?.(goes(round));

  const tries = TRIES - round.guesses.length;
  at("left").textContent = round.over ? "" : `${tries} ${tries === 1 ? "try" : "tries"} left`;
  at("guesses").replaceChildren(
    ...[...round.guesses].reverse().map((guess) => {
      const line = document.createElement("li");
      line.className = "string";
      line.setAttribute("aria-label", `${guess}: ${inWords(guess)}`);
      const marks = judge(guess, round.word);
      line.append(...marks.map((mark, i) => lamp("span", guess[i], mark)));
      return line;
    }),
  );

  const best = known(round.guesses, round.word);
  for (const button of at("alphabet").querySelectorAll("button")) {
    const letter = button.textContent;
    button.className = `lamp ${best[letter] ?? "empty"}`;
    button.setAttribute("aria-label", best[letter] ? `${letter}, ${SAID[best[letter]]}` : letter);
    button.disabled = round.over;
  }
  at("tell").hidden = !(daily && round.over);
  if (daily && round.over) at("tell").querySelector("code").textContent = `/daily ${result(round)}`;
  at("try").hidden = round.over && daily;
  at("try").disabled = !round.over && typed.length < LENGTH;
  at("try").textContent = round.over ? "Another one" : "Try it";
  at("other").textContent = daily ? "Practise with another word" : "Back to today's word";
}

function say(text) {
  at("say").textContent = text;
}

function type(letter) {
  if (round.over || typed.length >= LENGTH) return;
  typed += letter;
  say("");
  draw();
}

function erase() {
  typed = typed.slice(0, -1);
  draw();
}

function guess() {
  if (!round.guess(typed)) {
    say(`It has ${LENGTH} letters.`);
    return;
  }
  const last = typed;
  typed = "";
  memory.save(round);
  draw();
  const tries = round.guesses.length;
  if (round.found) say(tries === 1 ? "First try. How?" : `Found in ${tries} tries.`);
  else if (round.over) say(`It was "${round.word}".`);
  else say(inWords(last));
}

function play(next) {
  round = next;
  typed = "";
  say("");
  draw();
}

/** Enter, and the main button: try what's typed, or after practice another word. */
function go() {
  if (!round.over) guess();
  else if (round.day === null) play(practice());
}

/** The practice word that's under way, or a new one. */
function practice() {
  const random = WORDS[Math.floor(Math.random() * WORDS.length)];
  return memory.practice() ?? new Round(random);
}

function other() {
  play(round.day === null ? memory.daily(dayOf(new Date()), WORDS) : practice());
}

at("alphabet").append(
  ...LETTERS.map((letter) => {
    const button = document.createElement("button");
    button.textContent = letter;
    // Whoever has a keyboard types, and needn't pass 26 buttons on the way.
    button.tabIndex = -1;
    button.addEventListener("click", () => type(letter));
    const item = document.createElement("li");
    item.append(button);
    return item;
  }),
);
at("try").addEventListener("click", go);
at("other").addEventListener("click", (event) => {
  other();
  // So the next Enter is a guess and not another word.
  event.currentTarget.blur();
});

document.addEventListener("keydown", (event) => {
  if (event.metaKey || event.ctrlKey || event.altKey) return;
  const key = event.key.toLowerCase();
  if (LETTERS.includes(key)) type(key);
  else if (key === "backspace") erase();
  else if (key === "enter" && !(event.target instanceof HTMLButtonElement)) go();
});

// A new day while the window was open: a round that's over makes room for the next.
document.addEventListener("visibilitychange", () => {
  if (document.hidden || round.day === null || round.day === dayOf(new Date())) return;
  if (round.guesses.length > 0 && !round.over) return;
  play(memory.daily(dayOf(new Date()), WORDS));
});

draw();
