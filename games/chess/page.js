// Puts the game together: what `yapp` brings goes to the state, and the state is drawn.
"use strict";

const byId = (id) => document.getElementById(id);
const state = new State((m) => yapp.say(m, "program"), () => performance.now());

const board = new Board(
  {
    goals: (name) => state.goals(name),
    put: (from, to) => state.put(from, to),
  },
  () => draw(),
);

/** What was drawn last, by part: a part that didn't change keeps its focus. */
const drawn = new Map();

function fill(part, html) {
  if (drawn.get(part) === html) return;
  drawn.set(part, html);
  const had = part.contains(document.activeElement) && document.activeElement?.dataset.act;
  part.innerHTML = html;
  if (had) (part.querySelector(`[data-act="${had}"]`) ?? board.svg).focus();
}

const safe = (text) => text.replace(/[&<>"]/g, (sign) => `&#${sign.charCodeAt(0)};`);

const button = ({ id, label, main, off }) =>
  `<button data-act="${id}" class="${main ? "main" : ""}" ${off ? "disabled" : ""}>${label}</button>`;

/** A colour of their own, as YAPP gives one to whoever has no picture. */
function face(name) {
  let hue = 0;
  for (const sign of name) hue = (hue * 31 + sign.codePointAt(0)) % 360;
  const first = [...name][0]?.toUpperCase() ?? "?";
  return `<span class="face" style="--hue:${hue}" aria-hidden="true">${safe(first)}</span>`;
}

const ORDER = "qrbnp";

function player(side, actions) {
  const { game } = state;
  const name = game.names[at(side)];
  const took = [...game.took[at(side)]].sort((a, b) => ORDER.indexOf(a) - ORDER.indexOf(b));
  // What one took were the other's pieces.
  const pieces = took.map((p) => picture(side === "w" ? p : p.toUpperCase(), "8 5 29 34"));
  const beside = state.beside(side);
  const words = beside
    ? `<span class="beside ${beside.mark}">${safe(beside.text)}</span>`
    : "";
  const goes = game.turn === side && !game.over;
  return (
    `${face(name)}<div class="who"><b>${safe(name)}</b><div class="took">${pieces.join("")}</div></div>` +
    `<div class="says">${words}${actions.map(button).join("")}</div>` +
    `<time class="clock ${goes ? "on" : ""}" data-side="${side}">${clock(state.left(side))}</time>`
  );
}

function moveList(moves) {
  const all = moves.map((said, i) => {
    const number = i % 2 ? "" : `<i>${i / 2 + 1}.</i> `;
    return `${number}<b${i === moves.length - 1 ? ' class="now"' : ""}>${said}</b>`;
  });
  return `<span>${all.join(" ")}</span>`;
}

/** The choice of four, over the board. */
function choice() {
  if (!state.becomes) return "";
  const white = state.game.you === "w";
  const four = [..."qrbn"].map((p) => {
    const piece = white ? p.toUpperCase() : p;
    const name = PIECES[p.toUpperCase()];
    return `<button data-becomes="${p}" aria-label="${name}" title="${name}">${picture(piece)}</button>`;
  });
  return `<div class="choice" role="dialog" aria-label="What does the pawn become?">${four.join("")}</div>`;
}

const EMPTY = {
  coming: "Coming in…",
  waiting: "Waiting for somebody to play with",
  full: "Two are playing at this table already",
  over: "Ready for a game?",
  busy: "Too many games are going on. Yours begins as soon as there's room",
};

function draw() {
  const { game } = state;
  const you = game?.you ?? "w";
  const actions = state.actions();
  document.body.classList.toggle("away", state.away && state.where !== "coming");
  if (game) {
    fill(byId("them"), player(other(you), actions.them));
    fill(byId("you"), player(you, actions.you));
    const asks = "<strong>Give up this game?</strong>";
    fill(byId("moves"), state.asksToGiveUp ? asks : moveList(state.moves));
  } else {
    const silent = state.silentSince !== null;
    const says = !state.there
      ? "Trying to reach YAPP…"
      : silent
        ? "Chess isn't answering"
        : EMPTY[state.where];
    fill(byId("them"), "");
    fill(byId("you"), `<span class="beside alone">${says}</span>`);
    fill(byId("moves"), "");
  }
  fill(byId("actions"), actions.foot.map(button).join(""));
  // What doesn't fit fades out at the left.
  const moves = byId("moves");
  const wide = moves.firstElementChild?.offsetWidth > moves.clientWidth;
  moves.classList.toggle("more", wide && !state.asksToGiveUp);

  const last = game?.last ?? null;
  const all = state.shown();
  const king = game?.turn === "w" ? "K" : "k";
  board.draw({
    all,
    last: state.sent?.from ? state.sent.from + state.sent.to : last,
    still: Boolean(state.sent),
    check: game?.check && !state.sent?.from ? nameOf(all.indexOf(king)) : null,
    you,
    label: game ? `The board. ${state.moves.length ? `Last move: ${aloud(state.moves.at(-1))}` : ""}` : "An empty board",
  });
  showChoice();
}

let chooses = "";
function showChoice() {
  const html = choice();
  if (html === chooses) return;
  chooses = html;
  document.querySelector(".choice")?.remove();
  if (!html) return board.svg.focus();
  byId("middle").insertAdjacentHTML("beforeend", html);
  document.querySelector(".choice button").focus();
}

/** Only the clocks: every quarter of a second, without touching the rest. */
function tick() {
  if (!state.game) return;
  for (const shown of document.querySelectorAll(".clock")) {
    const left = state.left(shown.dataset.side);
    const text = clock(left);
    if (shown.textContent !== text) shown.textContent = text;
    shown.classList.toggle("soon", left < 20_000 && !state.game.over);
  }
}

/** One line for whoever listens instead of looking. */
function tell(text) {
  const line = byId("aloud");
  // The same words again are read again only if something is different.
  line.textContent = line.textContent === text ? `${text}\u00a0` : text;
}

function tellWhatHappened(what) {
  const { game } = state;
  const news = state.news.join(" ");
  if (what === "end") return tell(`${ending(game.end, game.names)}.`);
  if (what !== "move") return news && tell(news);
  const by = game.turn === game.you ? game.names[at(other(game.you))] : "You";
  const next = game.turn === game.you && !game.over ? ` Your turn, ${clock(state.left(game.you))}.` : "";
  tell(`${by}: ${aloud(game.said)}.${next}${news && ` ${news}`}`);
}

function act(id) {
  closeMenu();
  state.act(id);
  draw();
  if (id === "ask") document.querySelector('[data-act="go_on"]')?.focus();
  else if (!document.activeElement?.dataset?.act) board.svg.focus();
}

document.addEventListener("click", (event) => {
  const pressed = event.target.closest?.("button");
  if (pressed?.dataset.act) act(pressed.dataset.act);
  else if (pressed?.dataset.becomes) {
    state.choose(pressed.dataset.becomes);
    draw();
  }
  if (!event.target.closest?.(".menu")) closeMenu();
});
// A press beside the four leaves the pawn where it was, and does nothing else.
document.addEventListener(
  "pointerdown",
  (event) => {
    if (!state.becomes || event.target.closest?.(".choice")) return;
    event.stopPropagation();
    state.choose(null);
    draw();
  },
  true,
);

// The same actions by right-click, in the same words.
document.addEventListener("contextmenu", (event) => {
  event.preventDefault();
  closeMenu();
  const { them, you, foot } = state.actions();
  const all = [...them, ...you, ...foot].filter((action) => !action.off);
  if (!all.length) return;
  const menu = document.createElement("div");
  menu.className = "menu";
  menu.setAttribute("role", "menu");
  menu.innerHTML = all
    .map(({ id, label }) => `<button role="menuitem" data-act="${id}">${label}</button>`)
    .join("");
  document.body.append(menu);
  // A right-click by keyboard has no place of its own.
  const { width, height } = menu.getBoundingClientRect();
  const from = event.clientX || event.clientY ? event : middleOf(board.svg);
  menu.style.left = `${Math.max(4, Math.min(from.clientX, innerWidth - width - 4))}px`;
  menu.style.top = `${Math.max(4, Math.min(from.clientY, innerHeight - height - 4))}px`;
  menu.firstElementChild.focus();
});

function middleOf(element) {
  const box = element.getBoundingClientRect();
  return { clientX: box.x + box.width / 2, clientY: box.y + box.height / 2 };
}

function closeMenu() {
  const menu = document.querySelector(".menu");
  const had = menu?.contains(document.activeElement);
  menu?.remove();
  if (had) board.svg.focus();
}

// Where the arrows are is shown to whoever uses them.
document.addEventListener("pointerdown", () => document.body.classList.remove("keys"), true);

const STEPS = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] };

document.addEventListener("keydown", (event) => {
  if (event.metaKey || event.ctrlKey || event.altKey) return;
  document.body.classList.add("keys");
  const { key } = event;
  const step = STEPS[key];
  const group = document.activeElement?.closest?.(".choice, .menu");
  if (group) {
    if (step) {
      const all = [...group.querySelectorAll("button")];
      const next = all.indexOf(document.activeElement) + (step[0] || step[1]);
      all[(next + all.length) % all.length].focus();
      event.preventDefault();
    } else if (key === "Backspace" || key === "Tab") {
      state.choose(null);
      closeMenu();
      draw();
      event.preventDefault();
    }
    return;
  }
  const onButton = document.activeElement?.tagName === "BUTTON";
  if (step) {
    board.svg.focus();
    board.step(...step);
    const name = nameOf(board.cursor);
    const goal = Boolean(board.picked) && state.goals(board.picked).includes(name);
    tell(onSquare(name, state.shown()[board.cursor], goal));
  } else if (key === "Enter" && state.typed) {
    state.playTyped();
    if (state.note) tell(`${state.note}.`);
    draw();
  } else if ((key === "Enter" || key === " ") && !onButton) {
    board.svg.focus();
    board.enter();
  } else if (key === "Backspace") {
    if (state.typed) state.takeBackLetter();
    else board.putDown();
    draw();
  } else if (/^[a-hknqrox1-80=+#-]$/i.test(key)) {
    state.type(key);
    board.svg.focus();
    draw();
  } else return;
  event.preventDefault();
});

// Another width: the list of moves may fit now, or no longer.
addEventListener("resize", draw);

yapp.hear((m, from) => {
  if (from === "yapp") {
    if (m.here) state.here(m.here.me);
    if (m.missed && state.there) state.afresh();
  } else if (from === "program") tellWhatHappened(state.hear(m));
  // Nobody else has a say here: another player's page is a stranger's.
  else return;
  draw();
});

byId("middle").append(board.svg);
state.here(yapp.me);
draw();
board.svg.focus({ preventScroll: true });

setInterval(tick, 250);
let seconds = 0;
setInterval(() => {
  seconds += 1;
  if (state.passes()) tell("Chess isn't answering. The clocks stand still.");
  if (seconds % 5 === 0) state.asksAgain();
  // "First move within", and whatever else changes by itself.
  draw();
}, 1000);
