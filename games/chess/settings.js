// How the reader wants their board: what there is to choose, and its page. Only this page uses
// it. The bot keeps it, tells it to nobody else, and it changes no rule.
"use strict";

/** As it is at first. The bot has the same (crates/official-bots/src/chess/settings.rs). */
const FIRST = Object.freeze({
  premoves: true,
  knows_premoves: false,
  queen: false,
  ask_to_give_up: true,
  ask_moves: false,
  goals: true,
  last: true,
  names: true,
  board: "calm",
});

const BOARDS = { calm: "Calm", strong: "Strong", warm: "Warm" };

/** What can be switched on and off, in this order. */
const ROWS = [
  { name: "premoves", label: "Premoves", more: "Your next move, made while the other thinks" },
  { name: "queen", label: "Always promote to a queen" },
  { name: "ask_to_give_up", label: "Ask before giving up" },
  { name: "ask_moves", label: "Ask before each move" },
  { name: "goals", label: "Show where a piece can go" },
  { name: "last", label: "Show the last move" },
  { name: "names", label: "Letters and numbers at the edge" },
];

/** What's known of `told`, and the rest as in `before`. */
function known(told, before = FIRST) {
  const all = { ...before };
  for (const [name, first] of Object.entries(FIRST)) {
    const is = told?.[name];
    if (name === "board" ? Object.hasOwn(BOARDS, is) : typeof is === typeof first) all[name] = is;
  }
  return all;
}

/** A knight on four squares of that board. */
function sample(board) {
  const use = '<use href="#p-n"/>';
  return (
    `<svg class="sample" data-board="${board}" viewBox="0 0 45 45" aria-hidden="true">` +
    '<path class="light" d="M0 0h45v45H0z"/><path class="dark" d="M22.5 0H45v22.5H0V45h22.5z"/>' +
    `<g class="piece w">${use}</g></svg>`
  );
}

function settingsPage(settings) {
  const boards = Object.entries(BOARDS).map(([board, label]) => {
    const is = settings.board === board;
    return (
      `<button role="radio" aria-checked="${is}" tabindex="${is ? 0 : -1}" data-act="board:${board}">` +
      `${sample(board)}${label}</button>`
    );
  });
  const rows = ROWS.map(
    ({ name, label, more }) =>
      `<button class="row" role="switch" aria-checked="${settings[name]}" data-act="turn:${name}">` +
      `<span>${label}${more ? `<small>${more}</small>` : ""}</span><i class="switch"></i></button>`,
  );
  return (
    '<header><h2>Settings</h2><button data-act="done">Done</button></header>' +
    `<div class="boards" role="radiogroup" aria-label="Board">${boards.join("")}</div>` +
    `${rows.join("")}<button class="first" data-act="first">Back to how it was</button>`
  );
}

/** One of them for whoever listens. */
function settingAloud(settings, act) {
  const [what, name] = act.split(":");
  if (what === "board") return `Board: ${BOARDS[name]}`;
  const row = ROWS.find((r) => r.name === name);
  if (!row) return "";
  const on = settings[name];
  const them = ["premoves", "names"].includes(name) ? "them" : "it";
  return `${row.label}, ${on ? "on" : "off"}. Space turns ${them} ${on ? "off" : "on"}.`;
}
