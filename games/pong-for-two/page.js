// The page: it draws the game 60 times a second, and passes on what hands do.
"use strict";

const all = (what) => [...document.querySelectorAll(what)];
const [field, status, buttons, circle] = ["svg", "footer p", "#buttons", "circle"].map((what) => all(what)[0]);
const names = all(".name"), points = all(".points"), paddles = all(".paddle");

const table = new Table(yapp, () => performance.now() / 1000);

/** Only what changed is written: a button keeps its focus, and nothing is read aloud twice. */
const put = (one, text) => one.textContent === text || (one.textContent = text);
let drawn = "";
/** Where the paddles were drawn last. */
const at = [...table.game.paddles];

function draw() {
  const { game, side } = table, { says, buttons: offers } = words(table);
  for (const n of [0, 1]) {
    // The other's paddle comes in 20 places a second. It glides from one to the next.
    at[n] += (game.paddles[n] - at[n]) * (n === side ? 1 : 0.35);
    paddles[n].setAttribute("y", at[n].toFixed(1));
    const { name = "", gone } = game.places[n] ?? {};
    put(names[n], n === side ? `${name} (you)` : name);
    put(points[n], String(game.points[n]));
    for (const one of [names[n], paddles[n]]) one.classList.toggle("yours", n === side);
    paddles[n].classList.toggle("off", !name || gone > 0);
  }
  circle.setAttribute("cx", game.ball[0].toFixed(1));
  circle.setAttribute("cy", game.ball[1].toFixed(1));
  circle.classList.toggle("off", !table.flies);
  put(status, says);
  if (drawn === JSON.stringify(offers)) return;
  drawn = JSON.stringify(offers);
  buttons.replaceChildren(...offers.map(({ label, is }) => {
    const button = document.createElement("button");
    button.textContent = label;
    button.className = is.plays === false ? "" : "main";
    button.onclick = () => table.is(is);
    return button;
  }));
}

/** The pictures stop while nobody sees the page. So the others hear that I'm away. */
function picture() {
  table.beat();
  draw();
  requestAnimationFrame(picture);
}
document.addEventListener("visibilitychange", () => table.is({ away: document.hidden }));
table.is({ away: document.hidden });
requestAnimationFrame(picture);

const WAYS = { arrowup: -1, w: -1, arrowdown: 1, s: 1 };
const held = new Set();
const steer = () => {
  table.way = Math.sign([...held].reduce((all, key) => all + WAYS[key], 0));
};
addEventListener("keydown", (event) => {
  const key = event.key.toLowerCase();
  if (event.ctrlKey || event.metaKey || event.altKey) return;
  if (key in WAYS) {
    held.add(key);
    table.target = null;
    steer();
  } else if (key === " " && !event.repeat && event.target.tagName !== "BUTTON") {
    buttons.querySelector(".main")?.click();
  } else return;
  event.preventDefault();
});
addEventListener("keyup", (event) => {
  held.delete(event.key.toLowerCase());
  steer();
});
// A key that's let go in another window is never heard of here.
addEventListener("blur", () => {
  held.clear();
  steer();
});
field.addEventListener("pointermove", (event) => {
  const { top, height } = field.getBoundingClientRect();
  table.target = ((event.clientY - top) / height) * HIGH;
});
