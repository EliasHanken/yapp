// A table as YAPP's server has it (apps/server/src/games/tables.rs), without a server and with a
// clock of its own, so an hour of Pong takes a moment. Each page has the real yapp.js.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";

const read = (name) => readFileSync(new URL(`../../../${name}`, import.meta.url), "utf8");
const pong = (name) => read(`games/pong-for-two/${name}`);

/** The game's own scripts, as its page reads them: one after the other, in one place. */
export function scripts(globals, names) {
  const files = ["rules.js", "table.js", "words.js"].map((name) => pong(name).replace('"use strict";', ""));
  return vm.runInNewContext(`(() => { "use strict"; ${files.join("\n")}\nreturn { ${names} }; })()`, globals);
}
export const style = () => pong("style.css");

// As in crates/web-game/src/link/talk.rs, and how long the server and the app take to notice.
const LONGEST_NOW = 1024, LONGEST_SAY = 16 * 1024, MESSAGES_A_SECOND = 30;
const NOTICED = 15, SEAT_WAITS = 30;

export class Pretend {
  constructor({ slow = 0.06 } = {}) {
    Object.assign(this, { now: 0, slow, seats: 0, wrong: [], line: [], pages: [], post: [] });
  }

  /** Somebody opens the game. */
  comes(name) {
    const page = { name, seat: null, hidden: false, plugged: true, left: 0, said: [], keen: false };
    const posts = (text) => this.#posted(page, JSON.parse(text));
    page.window = { webkit: { messageHandlers: { yapp: { postMessage: posts } } } };
    // An ear that throws is only written down by yapp.js, so it ends the test here.
    page.window.console = { error: (error) => this.wrong.push(error) };
    page.window.window = page.window.top = page.window;
    vm.runInNewContext(read("apps/game-window/src/yapp.js"), page.window);
    const { Table, words } = scripts({ Math }, "Table, words");
    page.table = new Table(page.window.yapp, () => this.now);
    page.words = () => words(page.table);
    page.presses = (label) => {
      const button = page.words().buttons.find((one) => one.label === label);
      assert.ok(button, `${name} has no "${label}": ${JSON.stringify(page.words())}`);
      page.table.is(button.is);
    };
    this.pages.push(page);
    this.#sits(page);
    return page;
  }
  /** Closes the game: the server knows at once. */
  leaves(page) {
    this.pages = this.pages.filter((one) => one !== page);
    this.#gone(page);
  }
  /** Puts it behind another window, or back: a page that isn't seen draws nothing. */
  hides(page, hidden) {
    page.hidden = hidden;
    page.table.is({ away: hidden });
  }
  /** The plug is out. Nothing goes either way, and nobody is told: server and app find out. */
  unplugs(page) {
    Object.assign(page, { plugged: false, since: this.now });
  }
  plugsIn(page) {
    page.plugged = true;
    if (this.line.includes(page)) return;
    if (this.now - page.left > SEAT_WAITS) page.seat = null;
    this.#hears(page, "missed");
    this.#sits(page);
  }
  /** Everybody is out at once, and back in another order with other seats. */
  restarts(order) {
    for (const page of this.line.splice(0)) this.#nobody(page);
    this.post = [];
    this.seats = 0;
    for (const page of order) {
      page.seat = null;
      this.#hears(page, "missed");
      this.#sits(page);
    }
  }

  /** Time goes on by `seconds`, 60 pictures each, or until `stop` says so. */
  runs(seconds, stop = () => false) {
    for (const end = this.now + seconds; this.now < end; this.now += 1 / 60) {
      for (const page of this.pages) {
        const out = !page.plugged && this.now - page.since > NOTICED;
        if (out && this.line.includes(page)) this.#gone(page), this.#nobody(page);
      }
      const due = this.post.filter((one) => one.at <= this.now);
      this.post = this.post.filter((one) => one.at > this.now);
      for (const one of due) one.go();
      for (const page of this.pages.filter((one) => !one.hidden)) {
        // Who is keen is always where the ball comes, and hits it with an end of the paddle.
        if (page.keen) page.table.target = page.table.game.ball[1] + 25;
        page.table.beat();
      }
      if (this.wrong.length) throw this.wrong[0];
      if (stop()) return true;
    }
    return false;
  }

  #sits(page) {
    page.seat ??= ++this.seats;
    this.line.push(page);
    this.#here();
  }
  #gone(page) {
    page.left = this.now;
    this.line = this.line.filter((one) => one !== page);
    this.#here();
  }
  #nobody(page) {
    this.#hears(page, { here: { me: null, lead: null, people: [], program: false } });
  }
  #here() {
    const people = this.line.map(({ seat, name }) => ({ seat, name }));
    for (const page of [...this.line]) {
      this.#sends(page, { here: { me: page.seat, lead: people[0].seat, people, program: false } });
    }
  }
  #hears(page, word) {
    page.window.__yapp(JSON.stringify(word));
  }
  /** In order, and only while the line holds as it arrives. */
  #sends(page, word) {
    const go = () => page.plugged && this.line.includes(page) && this.#hears(page, word);
    this.post.push({ at: this.now + this.slow / 2, go });
  }
  #posted(page, word) {
    if (typeof word === "string") return;
    const { m, to = "all" } = word.say ?? word.now;
    const longest = word.say ? LONGEST_SAY : LONGEST_NOW;
    assert.ok(Buffer.byteLength(JSON.stringify(m)) <= longest, `too long: ${JSON.stringify(m)}`);
    page.said = [...page.said.filter((at) => at > this.now - 1), this.now];
    assert.ok(page.said.length <= MESSAGES_A_SECOND, `${page.name} says too much`);
    if (!page.plugged) return;
    const go = () => {
      if (!this.line.includes(page)) return;
      const hear = this.line.filter((one) => (to === "all" ? one !== page : one.seat === to.seat));
      const from = { seat: page.seat };
      for (const one of hear) this.#sends(one, word.say ? { say: { from, m } } : { now: { from, m } });
    };
    this.post.push({ at: this.now + this.slow / 2, go });
  }
}
