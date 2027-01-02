// The page: shows what the game's program says you have, and tells it what you press. It never
// says how much you have: the program counts.
"use strict";

const WIRE = 20;
// How long presses are gathered before they go to the program, in milliseconds.
const GATHER = 250;

const at = (id) => document.getElementById(id);
const number = (n) => Math.floor(n).toLocaleString("en");
const lamps = (n) => `${number(n)} ${n === 1 ? "lamp" : "lamps"}`;

// What the program said last, `null` until it has, and whether it's still there to say it.
let mine = null;
let answers = false;
// Presses it hasn't been told of, and those it hasn't answered.
let untold = 0;
let unheard = 0;
// Set while presses are gathered. Nothing wakes the page when nobody presses.
let gathering = null;

/** Whether what you press counts: you sit at a table, and the program is there. */
const counts = () => Boolean(window.yapp?.me && window.yapp.program && answers);

/** Why it doesn't, for whoever looks. */
function why() {
  if (!window.yapp) return "Lamp Factory counts with a program of its own. Play it in YAPP.";
  if (!window.yapp.me && window.yapp.program) return "Move or press a key to go on.";
  if (!window.yapp.me) return "Nothing counts until you sit down to play in a channel.";
  if (!window.yapp.program)
    return "The factory is closed: its program is off. What was saved is there again when it's back.";
  return "Opening the factory…";
}

/** It can't be pressed now. The keyboard can still come to it, so it doesn't lose its place. */
function dim(button, off) {
  button.setAttribute("aria-disabled", String(off));
}

function draw() {
  const open = counts();
  // Shown at once, and the program's own count comes a moment later.
  const ahead = open ? (untold + unheard) * mine.hands : 0;
  const has = (mine?.lamps ?? 0) + ahead;
  const lit = (mine?.lit ?? 0) + ahead;
  at("lit").textContent = number(lit);
  at("lit-words").textContent = lit === 1 ? "lamp lit" : "lamps lit";
  at("lamps").textContent = lamps(has);
  dim(at("light"), !open);
  at("who").textContent =
    mine?.guest
      ? "You're a guest, so this is gone when you get up or the factory closes, and you're not on the list."
      : "";
  const shop = [
    ["hands", mine?.hands_cost, `${lamps((mine?.hands ?? 1) + 1)} with each press`],
    ["machines", mine?.machine_costs, `Lights ${lamps((mine?.machines ?? 0) + 1)} a second while you're here`],
  ];
  for (const [what, cost, does] of shop) {
    dim(at(what), !open || mine.lamps < cost);
    at(what).querySelector(".does").textContent = does;
    at(what).querySelector(".cost").textContent = cost === undefined ? "" : lamps(cost);
  }
  const next = Math.min(...shop.map(([, cost]) => cost ?? Infinity));
  const on = Math.min(WIRE, Math.floor((has / next) * WIRE));
  [...at("wire").children].forEach((lamp, i) => lamp.classList.toggle("on", i < on));
}

/** Say it once, so that a screen reader doesn't read it again each second. */
function say(text) {
  if (at("say").textContent !== text) at("say").textContent = text;
}

function tell() {
  clearTimeout(gathering);
  gathering = null;
  if (!untold || !counts()) return;
  window.yapp.say({ press: untold }, "program");
  unheard += untold;
  untold = 0;
}

function hear(message, from) {
  if (from === "yapp") {
    // What was on its way may be lost. The program says how things are each time somebody comes
    // or goes, and when it's back.
    untold = unheard = 0;
    if (!window.yapp.me) mine = null;
    if (!window.yapp.me || !window.yapp.program) answers = false;
    say(counts() ? "" : why());
  } else if (from === "program") {
    if (!answers) say("");
    answers = true;
    unheard = Math.max(0, unheard - message.heard);
    mine = message;
    window.yapp.score(mine.lit ? `${lamps(mine.lit)} lit` : "");
  }
  draw();
}

at("light").addEventListener("click", () => {
  if (!counts()) return;
  untold += 1;
  gathering ??= setTimeout(tell, GATHER);
  at("light").classList.add("on");
  setTimeout(() => at("light").classList.remove("on"), 120);
  draw();
});
// A key that's held down is one press.
at("light").addEventListener("keydown", (event) => {
  if (event.repeat) event.preventDefault();
});

for (const [what, got] of [
  ["hands", "Quicker hands. Each press lights more."],
  ["machines", "A machine. It lights lamps while you're here."],
]) {
  at(what).addEventListener("click", () => {
    if (!counts()) return;
    if (at(what).getAttribute("aria-disabled") === "true") return say("You need more lamps for that.");
    tell();
    window.yapp.say({ buy: what }, "program");
    say(got);
  });
}

at("wire").append(...Array.from({ length: WIRE }, () => document.createElement("li")));
window.yapp?.hear(hear);
say(counts() ? "" : why());
draw();
