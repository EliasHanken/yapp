// Where buttons stood a moment ago. A move of the other's can take a button away just as it's
// reached for, and a second click can come after the first has done its work: neither may
// land on whatever stands there next.
"use strict";

/** For so long a click is still meant for the button that was there before, in milliseconds. */
const JUST_NOW = 500;

class Places {
  constructor() {
    /** {id, left, top, right, bottom, until} */
    this.gone = [];
    /** What the last click was for. */
    this.last = null;
  }

  /** These stood there until `now`. */
  were(buttons, now) {
    const lately = this.gone.filter(({ until }) => now - until < JUST_NOW);
    this.gone = [...lately, ...buttons.map((button) => ({ ...button, until: now }))];
  }

  /** Whether one other than `id` was at that point just now. */
  another(id, x, y, now) {
    return this.gone.some(
      (was) =>
        was.id !== id && now - was.until < JUST_NOW &&
        x >= was.left && x <= was.right && y >= was.top && y <= was.bottom,
    );
  }

  /** A click on `id`: the `nth` in a row there, or 0 by keyboard. Whether it counts. */
  press(id, x, y, nth, now) {
    if (nth > 1 && this.last !== id) return false;
    this.last = id;
    return nth === 0 || !this.another(id, x, y, now);
  }
}
