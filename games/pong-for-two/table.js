// The game at YAPP's table: who plays, who watches, and whose page runs the ball.
//
// No program keeps this game. One page leads: it moves the ball and says 20 times a second how
// the whole game stands. The others show that, and a player's page says where its paddle is. A
// leader can go at any moment, so every page always has the whole game, and the next one in line
// goes on from there. That's all it takes to lose nobody's points.
//
// People at the table are friends: whoever leads is believed, and could cheat.
"use strict";

/** Seconds between two words of a page, and the longest it says nothing while nothing changes. */
const EVERY = 0.045, AT_LEAST = 0.5;
/** Who says nothing for so long counts as away, before YAPP has noticed: no point is made then. */
const SILENT = 1.5;
/** For so long a page moves the ball on by itself until it hears from the leader. */
const GUESSES = 0.15;
/** How long the leader's answer takes at most, when I ask for a place. */
const ANSWERS = 1;

// What others send is looked at before it's used: one page with a fault would stop all the others.
const is = (least, most) => (n) => Number.isFinite(n) && n >= least && n <= most;
const isText = (text, longest) => typeof text === "string" && text !== "" && text.length <= longest;
const areTwo = (two, fits) => Array.isArray(two) && two.length === 2 && two.every(fits);
const isPlace = (one) => one === null || (isText(one?.id, 40) && isText(one.name, 128) && is(0, KEPT)(one.gone));

/** The game in what somebody sent, with nothing else in it, or `null` if that's no game. */
function gameIn(sent) {
  const { round, on, wait, points, paddles, ball, speed, places } = sent ?? {};
  const fits = Number.isSafeInteger(round) && round > 0 && typeof on === "boolean" && is(0, BREATH)(wait)
    && areTwo(points, (n) => Number.isInteger(n) && is(0, TO_WIN)(n)) && areTwo(paddles, is(0, HIGH - PADDLE))
    && areTwo(ball, is(0, WIDE)) && ball[1] <= HIGH && areTwo(speed, is(-FASTEST, FASTEST)) && areTwo(places, isPlace);
  return fits ? { round, on, wait, points, paddles, ball, speed, places } : null;
}
/** The same for what a page says of itself. Who can't say that leads nobody. */
function meIn(sent) {
  const { id, plays, ready, away, knows } = sent ?? {};
  const fits = isText(id, 40) && Number.isFinite(ready) && [plays, away, knows].every((one) => typeof one === "boolean");
  return fits ? { id, plays, ready, away, knows } : null;
}

class Table {
  /** `yapp`: what YAPP puts into every game's page. `clock`: seconds. */
  constructor(yapp, clock) {
    Object.assign(this, { yapp, clock, last: clock(), said: 0, heard: clock(), asked: clock(), text: "" });
    /** The whole game, the same on every page. A place is {id, name, gone}, or `null` while free. */
    this.game = { ...begins(), round: 1, places: [null, null] };
    /** What the others should know of this page. Seats change when somebody is away for long or
     * the server starts anew, so each page has an `id` of its own. `ready` is for a round. */
    this.i = { id: Math.random().toString(36).slice(2), plays: true, ready: 0, away: false, knows: false };
    /** What the others said of themselves, by seat. */
    this.others = new Map();
    /** My paddle, and where it should go: `way` by the keys, `target` by the mouse. */
    Object.assign(this, { paddle: this.game.paddles[0], way: 0, target: null });
    yapp.hear((m, from) => (from === "yapp" ? this.told(m) : this.hears(m, from)));
  }

  /** My side, or -1 if I watch. */
  get side() { return this.game.places.findIndex((place) => place?.id === this.i.id); }

  /** Whose page leads: the first in line that knows the game and is on a screen, as a hidden page
   * stands still. YAPP puts people in the order they came, and `yapp.lead` is the first of them.
   * Whoever comes back after a lost line is the last. Who hasn't said a word yet may well lead. */
  get leader() {
    const { me, people } = this.yapp;
    const of = ({ seat }) => (seat === me?.seat ? this.i : this.others.get(seat)) ?? { knows: true };
    const know = people.filter((one) => of(one).knows ?? true);
    return know.find((one) => !of(one).away) ?? know[0] ?? null;
  }
  get leads() { return !!this.yapp.me && this.leader?.seat === this.yapp.me.seat; }

  /** Something about me changes: everybody hears it. Said twice, it's still only true once. */
  is(change) {
    Object.assign(this.i, change);
    if ("plays" in change) this.asked = change.plays ? this.clock() : -ANSWERS;
    if (!this.yapp.me) return;
    this.yapp.say({ me: this.i });
    if (this.leads) this.settles(this.i, this.yapp.me.name);
  }

  /** YAPP says who is here, each time that changes. Then everybody says how they are: so whoever
   * is new knows it, and so does a new leader, if the last one went without answering. */
  told({ here }) {
    if (!here) return;
    for (const seat of this.others.keys()) {
      if (!here.people.some((one) => one.seat === seat)) this.others.delete(seat);
    }
    this.is({});
  }

  hears(m, seat) {
    const me = meIn(m?.me), game = gameIn(m?.game), paddle = m?.paddle;
    const says = m?.me === undefined ? {} : me ? { ...me, fault: false } : { knows: false, fault: true };
    const one = { ...this.others.get(seat), ...says, heard: this.clock() };
    this.others.set(seat, one);
    const side = this.game.places.findIndex((place) => place && place.id === one.id);
    if (Number.isFinite(paddle) && side >= 0) this.game.paddles[side] = within(0, HIGH - PADDLE, paddle);
    if (me && this.leads) {
      this.settles(one, this.yapp.people.find((who) => who.seat === seat)?.name);
      if (!one.knows) this.yapp.say({ game: this.game }, seat);
    }
    if (game && !this.leads) {
      this.game = game;
      this.heard = this.clock();
      if (!this.i.knows) this.is({ knows: true });
    }
  }

  /** As the leader: somebody said how they are. They take a place, keep it or get up. */
  settles({ id, plays }, name = "Somebody") {
    const { places } = this.game;
    let has = places.findIndex((place) => place?.id === id);
    // Who closed the game and opens it again has another page, and is still the same person.
    if (has < 0 && plays) has = places.findIndex((place) => place && !this.who(place) && place.name === name);
    if (has >= 0) places[has].id = id;
    if (has >= 0 && !plays) this.gives(has, null);
    if (has >= 0 || !plays) return;
    const free = places.findIndex((place) => !place || place.gone >= KEPT);
    if (free >= 0) this.gives(free, { id, name, gone: 0 });
  }
  /** Somebody else plays, so the round is over. */
  gives(side, place) {
    const places = this.game.places.map((was, n) => (n === side ? place : was));
    this.game = { ...begins(), round: this.game.round + 1, places };
  }

  /** What a player last said of themselves. */
  who(place) {
    return place?.id === this.i.id ? this.i : [...this.others.values()].find((one) => one.id === place?.id);
  }

  /** Once for each picture, and so never while the page is hidden. */
  beat() {
    const now = this.clock(), seconds = Math.min(0.1, now - this.last);
    this.last = now;
    if (!this.yapp.me) return;
    // Nobody here knows of a game, and I'm the first in line who can say so: it begins with me.
    const first = this.yapp.people.find(({ seat }) => !this.others.get(seat)?.fault);
    if (!this.leader && first?.seat === this.yapp.me.seat) this.is({ knows: true });
    // No place for me: then I watch, until I ask for one.
    this.i.plays = this.side >= 0 || now - this.asked < ANSWERS;
    this.steers(seconds);
    if (this.leads) this.runs(seconds, now);
    else if (this.flies && now - this.heard < GUESSES) move(this.game, seconds);
    this.speaks(now);
  }
  get flies() { return this.game.on && !this.game.wait && this.game.places.every((place) => place && !place.gone); }

  steers(seconds) {
    const most = PADDLE_SPEED * seconds;
    const way = this.target === null ? this.way * most : this.target - PADDLE / 2 - this.paddle;
    this.paddle = within(0, HIGH - PADDLE, this.paddle + within(-most, most, way));
    if (this.side >= 0) this.game.paddles[this.side] = this.paddle;
  }

  /** As the leader: the game goes on, or waits for whoever is away. */
  runs(seconds, now) {
    const { game } = this, { places } = game;
    for (const place of places) {
      const one = this.who(place);
      const here = one && (one === this.i || (!one.away && now - one.heard < SILENT));
      if (place) place.gone = here ? 0 : Math.min(KEPT, place.gone + seconds);
    }
    if (places.some((place) => !place || place.gone)) return void (game.wait = BREATH);
    if (game.on) return play(game, seconds);
    if (places.some((place) => this.who(place).ready !== game.round)) return;
    Object.assign(game, { on: true, points: [0, 0] });
    serve(game, game.round % 2);
  }

  /** `now` is for what only counts when it's new: if a line is slow, YAPP leaves out the old ones. */
  speaks(now) {
    const mine = this.leads ? { game: this.game } : this.side >= 0 ? { paddle: this.paddle } : null;
    if (!mine || now - this.said < EVERY) return;
    const text = JSON.stringify(mine, (_, n) => (typeof n === "number" ? Math.round(n * 10) / 10 : n));
    if (text === this.text && now - this.said < AT_LEAST) return;
    Object.assign(this, { text, said: now });
    this.yapp.now(JSON.parse(text));
  }
}
