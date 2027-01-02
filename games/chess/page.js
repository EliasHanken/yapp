// Puts the game together: what `yapp` brings goes to the state, and the state is drawn.
"use strict";

const byId = (id) => document.getElementById(id);
const state = new State((m) => yapp.say(m, "program"), () => performance.now());

const board = new Board(
  {
    goals: (name) => state.goals(name),
    put: (from, to) => state.put(from, to),
    takesBack: (name) => state.takesBack(name),
  },
  () => draw(),
);

/** What was drawn last, by part: a part that didn't change keeps its focus. */
const drawn = new Map();

const places = new Places();

/** The buttons in there may go, or go elsewhere. */
function remember(part) {
  const all = [...(part?.querySelectorAll("button") ?? [])];
  const stood = all.map((one) => {
    const { left, top, right, bottom } = one.getBoundingClientRect();
    return { id: idOf(one), left, top, right, bottom };
  });
  places.were(stood, performance.now());
}

const idOf = ({ dataset }) => dataset.act ?? `becomes:${dataset.becomes}`;

function fill(part, html) {
  if (drawn.get(part) === html) return;
  drawn.set(part, html);
  remember(part);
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

const TIMER =
  '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M10 2h4M12 14l3-3"/><circle cx="12" cy="14" r="8"/></svg>';

const ORDER = "qrbnp";

function player(side, actions) {
  const { game } = state;
  const name = game.names[at(side)];
  const took = [...game.took[at(side)]].sort((a, b) => ORDER.indexOf(a) - ORDER.indexOf(b));
  // What one took were the other's pieces.
  const pieces = took.map((p) => picture(side === "w" ? p : p.toUpperCase(), "8 5 29 34"));
  const beside = state.beside(side);
  const strong = beside?.strong ? ` <b>${safe(beside.strong)}</b>` : "";
  const words = beside
    ? `<span class="beside ${beside.mark}">${beside.mark === "next" ? TIMER : ""}<span>${safe(beside.text)}${strong}</span></span>`
    : "";
  const goes = game.turn === side && !game.over;
  return (
    `${face(name)}<div class="who"><b>${safe(name)}</b><div class="took">${pieces.join("")}</div></div>` +
    `<div class="says">${words}<div class="buttons">${actions.map(button).join("")}</div></div>` +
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

/** Whom to play when nobody's around, over the empty board. */
function fiveOf(computers) {
  const all = computers.map(({ id, name, rating }) => {
    const line = LINES[id] ?? "";
    const words = `<span class="who"><b>${safe(name)}</b><small>${line}</small></span>`;
    return `<button data-act="against:${id}">${face(name)}${words}<span class="rating">${rating}</span></button>`;
  });
  return `<h2>Play a computer</h2>${all.join("")}`;
}

const EMPTY = {
  coming: "Coming in…",
  waiting: "Waiting for somebody to play with",
  full: "Two are playing at this table already",
  over: "Ready for a game?",
  busy: "Too many games are going on. Yours begins as soon as there's room",
};

/** Whether a move was asked about when it was last drawn. */
let asked = false;
/** Whether it was told that there's no table. */
let toldForTwo = false;
/** The premove that was told of last. */
let premove = null;

function draw() {
  const { game } = state;
  const you = game?.you ?? "w";
  const actions = state.actions();
  document.body.classList.toggle("away", state.away && state.where !== "coming");
  if (game) {
    fill(byId("them"), player(other(you), actions.them));
    fill(byId("you"), player(you, actions.you));
    fill(byId("moves"), moveList(state.moves));
  } else {
    const silent = state.silentSince !== null;
    const says = !state.there
      ? state.noTable
      : silent
        ? "Chess isn't answering"
        : state.wentOn
          ? WENT_ON
          : state.note || EMPTY[state.where];
    fill(byId("them"), "");
    fill(byId("you"), `<span class="beside alone">${says}</span>`);
    fill(byId("moves"), "");
    if (says === FOR_TWO && !toldForTwo) tell(`${says}.`);
    toldForTwo = says === FOR_TWO;
  }
  const five = byId("five");
  const offers = state.five.length > 0;
  if (five.hidden === offers) remember(five);
  if (five.hidden && offers) tell("You can play a computer. Tab goes to the five.");
  const had = five.contains(document.activeElement);
  five.hidden = !offers;
  if (offers) fill(five, fiveOf(state.five));
  else if (had) board.svg.focus();
  const more = game
    ? '<button data-act="more" class="more" aria-label="More" aria-haspopup="menu" title="More">⋯</button>'
    : '<button data-act="settings">Settings</button>';
  fill(byId("actions"), `${game ? "" : more}${actions.foot.map(button).join("")}${game ? more : ""}`);
  fill(byId("asks"), actions.asks.map(button).join(""));
  // They take the place of the moves, where no other button ever stands.
  byId("asks").hidden = !actions.asks.length;
  byId("moves").hidden = Boolean(actions.asks.length);
  document.body.classList.toggle("explains", actions.asks[0]?.id === "got_it");
  document.body.dataset.board = state.settings.board;
  // What doesn't fit fades out at the left.
  const moves = byId("moves");
  const wide = moves.firstElementChild?.offsetWidth > moves.clientWidth;
  moves.classList.toggle("more", wide);

  const move = state.ahead;
  const last = game?.last ?? null;
  const all = state.shown();
  const king = game?.turn === "w" ? "K" : "k";
  board.draw({
    all,
    last: move?.from ? move.from + move.to : last,
    still: Boolean(move),
    settings: state.settings,
    next: state.nextSquares,
    check: game?.check && !move?.from ? nameOf(all.indexOf(king)) : null,
    you,
    label: game ? `The board. ${state.moves.length ? `Last move: ${aloud(state.moves.at(-1))}` : ""}` : "An empty board",
  });
  if (state.premove !== premove) {
    tell(state.premove ? `Premove: ${state.premove.words}. Esc takes it back.` : "Your premove is taken back.");
  }
  premove = state.premove;
  showChoice();
  if (state.asksMove && !asked) byId("asks").querySelector(".main").focus();
  asked = Boolean(state.asksMove);
  const settings = byId("settings");
  if (settings.hidden === state.choosing) remember(document);
  document.body.classList.toggle("choosing", state.choosing);
  settings.hidden = !state.choosing;
  if (state.choosing) fill(settings, settingsPage(state.settings));
}

function openSettings() {
  if (state.choosing) return;
  state.choosing = true;
  draw();
  byId("settings").querySelector('[aria-checked]:not([tabindex="-1"])').focus();
}

function closeSettings() {
  if (!state.choosing) return;
  state.closeSettings();
  draw();
  board.svg.focus();
}

/** Something on the settings' page was pressed. Whether it was. */
function chooses(id) {
  const [what, name] = id.split(":");
  if (what === "settings") openSettings();
  else if (what === "done") closeSettings();
  else if (what === "first") state.backToFirst();
  else if (what === "turn") state.set(name, !state.settings[name]);
  else if (what === "board") state.set("board", name);
  else return false;
  draw();
  const says = settingAloud(state.settings, id);
  if (says) tell(says);
  return true;
}

let chosen = "";
function showChoice() {
  const html = choice();
  if (html === chosen) return;
  chosen = html;
  remember(document.querySelector(".choice"));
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

let saidPremove = false;
function tellWhatHappened(what) {
  const { game } = state;
  // What it says of a premove is in there.
  premove = state.premove;
  const news = state.news.join(" ");
  if (what === "end") return tell(`${ending(game.end, game.names)}.`);
  if (what !== "move") return news && tell(news);
  const mine = game.turn !== game.you;
  // It was said already, with the move before it.
  if (mine && saidPremove) {
    saidPremove = false;
    return news && tell(news);
  }
  const by = game.turn === game.you ? game.names[at(other(game.you))] : "You";
  const next = game.turn === game.you && !game.over ? ` Your turn, ${clock(state.left(game.you))}.` : "";
  const also = news && ` ${news}`;
  saidPremove = Boolean(state.premoved);
  if (saidPremove) return tell(`${by}: ${aloud(game.said)}.${also} You: ${state.premoved}.`);
  tell(`${by}: ${aloud(game.said)}.${also}${next}`);
}

function act(id) {
  // Its places aren't remembered: whoever opened the menu sees it before they press again.
  if (id === "more") return openMenu(byId("actions").querySelector(".more"));
  closeMenu();
  if (chooses(id)) return;
  if (id.startsWith("against:")) state.against(id.slice(8));
  else state.act(id);
  draw();
  if (id === "ask") document.querySelector('[data-act="go_on"]')?.focus();
  else if (!document.activeElement?.dataset?.act) board.svg.focus();
}

document.addEventListener("click", (event) => {
  const pressed = event.target.closest?.("button");
  const { clientX, clientY, detail } = event;
  const id = pressed ? idOf(pressed) : null;
  // Meant for a button that isn't there any more.
  if (!places.press(id, clientX, clientY, detail, performance.now()) && pressed) return;
  if (pressed?.dataset.act) act(pressed.dataset.act);
  else if (pressed?.dataset.becomes) {
    state.choose(pressed.dataset.becomes);
    draw();
  }
  if (!event.target.closest?.(".menu, .more")) closeMenu();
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
  if (event.target.closest?.("#settings")) return;
  // It takes a premove back, and does nothing else.
  if (state.takesBack()) return draw();
  // A right-click by keyboard has no place of its own.
  openMenu(board.svg, event.clientX || event.clientY ? event : null);
});

function openMenu(from, at = null) {
  closeMenu();
  const { them, you, asks, foot } = state.actions();
  const all = [...them, ...you, ...asks, ...foot].filter((action) => !action.off);
  all.push({ id: "settings", label: "Settings" });
  const menu = document.createElement("div");
  menu.className = "menu";
  menu.setAttribute("role", "menu");
  menu.innerHTML = all
    .map(({ id, label }) => `<button role="menuitem" data-act="${id}">${label}</button>`)
    .join("");
  document.body.append(menu);
  const { width, height } = menu.getBoundingClientRect();
  // Above the button it's opened with, not under the pointer.
  const box = from.getBoundingClientRect();
  const above = { clientX: box.right - width, clientY: box.top - height - 4 };
  const { clientX, clientY } = at ?? (from === board.svg ? middleOf(from) : above);
  menu.style.left = `${Math.max(4, Math.min(clientX, innerWidth - width - 4))}px`;
  menu.style.top = `${Math.max(4, Math.min(clientY, innerHeight - height - 4))}px`;
  menu.firstElementChild.focus();
}

function middleOf(element) {
  const box = element.getBoundingClientRect();
  return { clientX: box.x + box.width / 2, clientY: box.y + box.height / 2 };
}

function closeMenu() {
  const menu = document.querySelector(".menu");
  const had = menu?.contains(document.activeElement);
  remember(menu);
  menu?.remove();
  if (had) board.svg.focus();
}

// Where the arrows are is shown to whoever uses them.
document.addEventListener("pointerdown", () => document.body.classList.remove("keys"), true);

const STEPS = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] };

document.addEventListener("keydown", (event) => {
  if (event.metaKey || event.ctrlKey || event.altKey) return;
  // A key that's held down isn't a second answer.
  if (event.repeat && (event.key === "Enter" || event.key === " ")) return event.preventDefault();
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
    } else if (["Backspace", "Tab", "Escape"].includes(key)) {
      state.choose(null);
      closeMenu();
      draw();
      event.preventDefault();
    }
    return;
  }
  // In YAPP this key never comes: it takes the keys from the game, and that's noticed below.
  if (key === "Escape") {
    if (state.takesBack()) draw();
    else if (document.querySelector(".menu")) closeMenu();
    else closeSettings();
    return event.preventDefault();
  }
  if (key === "s" || key === "S") {
    if (state.choosing) closeSettings();
    else openSettings();
    return event.preventDefault();
  }
  if (document.activeElement?.closest?.("#settings")) {
    if (step) {
      moveInSettings(...step);
      event.preventDefault();
    }
    return;
  }
  const onButton = document.activeElement?.tagName === "BUTTON";
  const five = [...byId("five").querySelectorAll("button")];
  const one = five.indexOf(document.activeElement);
  if (step?.[1] && one >= 0) {
    five[(one + step[1] + five.length) % five.length].focus();
  } else if (step) {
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
    else if (!state.takesBack()) board.putDown();
    draw();
  } else if (/^[a-hknqrox1-80=+#-]$/i.test(key)) {
    state.type(key);
    board.svg.focus();
    draw();
  } else return;
  event.preventDefault();
});

/** ↑ ↓ go from one to the next, ← → choose among several. */
function moveInSettings(across, down) {
  const page = byId("settings");
  const now = document.activeElement;
  const boards = [...page.querySelectorAll('[role="radio"]')];
  if (across && boards.includes(now)) {
    const next = boards[(boards.indexOf(now) + across + boards.length) % boards.length];
    chooses(next.dataset.act);
    page.querySelector('[role="radio"][tabindex="0"]').focus();
  } else if (down) {
    const all = [...page.querySelectorAll('button:not([tabindex="-1"])')];
    const next = all[(all.indexOf(now) + down + all.length) % all.length];
    next.focus();
    const says = settingAloud(state.settings, next.dataset.act);
    if (says) tell(says);
  }
}

// Nothing is played while somebody is busy elsewhere, and Esc takes the keys away too.
addEventListener("blur", () => {
  if (state.takesBack()) draw();
});

// Whoever leaves the table goes out of the page first, with the pointer or the keys: what was
// chosen last is told by then.
for (const leaves of ["pagehide", "blur"]) addEventListener(leaves, () => state.tellSettings());
document.documentElement.addEventListener("mouseleave", () => state.tellSettings());

// Another width: the list of moves may fit now, or no longer.
addEventListener("resize", draw);

function tellItsSilent() {
  // What became of a premove is said once the bot is back.
  premove = state.premove;
  tell("Chess isn't answering. The clocks stand still.");
}

function here(me, people, program) {
  state.here(me, people, program);
  if (state.program(program)) tellItsSilent();
}

yapp.hear((m, from) => {
  if (from === "yapp") {
    if (m.here) here(m.here.me, m.here.people, m.here.program);
    if (m.missed && state.there) state.afresh();
  } else if (from === "program") tellWhatHappened(state.hear(m));
  // Nobody else has a say here: another player's page is a stranger's.
  else return;
  draw();
});

byId("middle").prepend(board.svg);
here(yapp.me, yapp.people, yapp.program);
draw();
board.svg.focus({ preventScroll: true });

setInterval(tick, 250);
let seconds = 0;
setInterval(() => {
  seconds += 1;
  if (state.passes()) tellItsSilent();
  if (seconds % 5 === 0) state.asksAgain();
  // "First move within", and whatever else changes by itself.
  draw();
}, 1000);
