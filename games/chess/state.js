// What the page knows of the game, and what may be done with it now. It draws nothing and
// decides nothing: how the board stands is what the bot said last.
"use strict";

/** Nothing heard for so long: ask whether the bot is there. */
const ASK_AFTER = 3_000;
/** No answer to that: it isn't. */
const SILENT_AFTER = 3_000;
/** A move without an answer for so long may be lost. */
const LOST_AFTER = 3_000;
/** Settings are told so long after a change, with all others until then. */
const GATHERS = 1_000;
/** What a premove is has been read after so long. */
const READ_AFTER = 4_000;
/** A table is there sooner than this, if there's one at all. */
const COMES_IN = 5_000;
/** A line that broke is back sooner than this, mostly. */
const COMES_BACK = 30_000;
/** The bot away for so long: nobody has to go on. */
const LONG_AWAY = 10 * 60_000;

const other = (side) => (side === "w" ? "b" : "w");
const at = (side) => (side === "w" ? 0 : 1);

/** "rnbqkbnr/pppppppp/8/…" as 64 letters, a8 first, "." for nothing. */
const squares = (board) =>
  [...board.replaceAll("/", "").replace(/\d/g, (n) => ".".repeat(Number(n)))];
const START = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR";
/** "a8" is 0, "h1" is 63. */
const place = (name) => (8 - Number(name[1])) * 8 + "abcdefgh".indexOf(name[0]);
const nameOf = (n) => "abcdefgh"[n % 8] + (8 - (n >> 3));

/** Where ↑ and ↓ go from the button at `from` of `count`. Null for any other key, or from none. */
function nextOfFive(key, from, count) {
  const step = { ArrowUp: -1, ArrowDown: 1 }[key];
  return step && from >= 0 ? (from + step + count) % count : null;
}

class State {
  /** `say(m)` reaches the bot. `now()` is in milliseconds, and never goes back. */
  constructor(say, now) {
    Object.assign(this, { say, now });
    /** "coming", "waiting", "full", "busy", "over" or "game". */
    this.where = "coming";
    /** The table is full of somebody and a computer: {seat, name}, and the name is the computer's. */
    this.against = null;
    this.game = null;
    this.moves = [];
    /** A move on its way: {from, to, becomes}, or one that was typed. */
    this.sent = null;
    /** When it was sent, or asked about last. */
    this.sentAt = 0;
    /** What the bot says instead of the game whose end is still read. */
    this.then = null;
    /** Whom the player can play when nobody's around: {id, name}, the weakest first. None without an engine. */
    this.computers = [];
    /** Sentences for whoever listens, of the last word heard. */
    this.news = [];
    /** One sentence for the player, until something else happens. */
    this.note = "";
    this.typed = "";
    /** A pawn gets to the other end: {from, to}, or {typed}. */
    this.becomes = null;
    /** Give up? */
    this.asksToGiveUp = false;
    /** A move to be asked about first: {from, to, becomes, words}, or {typed, words}. */
    this.asksMove = null;
    /**
     * The next move, made while the other thinks: {from, to, becomes, words, ply, at}. It's only
     * here, and nobody hears of it before it's played.
     */
    this.premove = null;
    /** Its words, if the move on its way was one. */
    this.premoved = "";
    /** Taken back over a gap, and not said yet. */
    this.lostPremove = false;
    this.settings = { ...FIRST };
    /** Their page is open. */
    this.choosing = false;
    /** What was chosen that the bot wasn't told, and since when. */
    this.unsaved = {};
    this.unsavedAt = 0;
    /** "Wait" was pressed: the other is still gone, and that's fine. */
    this.waits = false;
    /** Who's there by seat, as YAPP says. */
    this.people = new Map();
    /** The number of the player's own seat. */
    this.me = null;
    /** Seats were given anew, and the bot didn't say yet who of the game has which. */
    this.seatsAnew = false;
    /** The table is full, and the game the player had here is no longer theirs. */
    this.wentOn = false;
    /** At a table, as YAPP says. */
    this.there = false;
    /** It was at one before. */
    this.wasThere = false;
    /** Since when it's at none. */
    this.goneAt = this.now();
    /** At none only as nobody was at this computer: YAPP sits the player down again. */
    this.leftAlone = false;
    this.heardAt = this.now();
    this.askedAt = null;
    this.silentSince = null;
    // Whoever listens was told that it's silent.
    this.saidSilent = false;
    this.callsOff = false;
  }

  /** Who's at the table changed. */
  here(me, people = [], program = false) {
    this.leftAlone = !me && program;
    this.people = new Map(people.map(({ seat, name }) => [seat, name]));
    if (!me || (this.me && me.seat !== this.me)) this.forgetsSeats();
    this.me = me?.seat ?? null;
    if (this.game) this.game = this.named(this.game);
    const was = this.there;
    this.there = Boolean(me);
    this.wasThere ||= this.there;
    if (was && !this.there) this.goneAt = this.now();
    if (this.there && !was) this.afresh();
    if (!this.there) {
      this.dropPremove("line");
      this.dropAsked();
      this.sent = null;
    }
  }

  /**
   * The line broke. After a restart of the server a seat's number may be somebody else's, so
   * the numbers the bot told before are nobody's. The names stay.
   */
  forgetsSeats() {
    this.seatsAnew = true;
    if (!this.game) return;
    const { guests } = this.game;
    this.game = { ...this.game, next_seat: null, guests: { ...guests, seats: [] } };
  }

  /** Whether what the bot tells is still the game that was here before the seats changed. */
  goesOn(told) {
    const { you, moves } = told;
    if (!this.seatsAnew || !moves || told === this.game) return true;
    // Before the first move any game would do. The bot waits for somebody who was in the one that
    // was here, unless it's over; one that began since has them at the table, or gone.
    const same = this.moves.length > 0 || (told.awaited && !this.game.over);
    const more = same && this.moves.every((move, i) => move === moves[i]);
    return more && you === this.game.you;
  }

  /**
   * The game with the names YAPP told this page. The bot knows only seats and is told no name,
   * so nothing that's said to it may have one.
   */
  named(game) {
    const { names, seats = [], next } = game.guests ?? game;
    const before = this.game && this.goesOn(game) ? this.game : null;
    const as = (guest, i) => {
      // Who isn't at the table is who they were here.
      const was = before?.guests.names[i] === guest ? before.names[i] : guest;
      return this.people.get(seats[i]) ?? was;
    };
    const guests = { names, seats, next };
    const again = before?.guests.next === next ? before.next : next;
    return { ...game, guests, names: names.map(as), next: next && (this.people.get(game.next_seat) ?? again) };
  }

  /** Ask for everything, as a page that has nothing. */
  afresh() {
    this.dropPremove("line");
    this.dropAsked();
    this.sent = null;
    this.heardAt = this.now();
    this.askedAt = this.now();
    this.say("hi");
  }

  /** A word of the bot's. What was said about: "move", "end", or nothing. */
  hear(m) {
    const wasSilent = this.silentSince !== null;
    const what = this.hears(m, wasSilent);
    // Whoever listens heard last that it isn't there.
    const said = this.saidSilent;
    this.saidSilent = false;
    if (said) this.news = ["Chess answers again.", ...this.news];
    return what;
  }

  hears(m, wasSilent) {
    this.heardAt = this.now();
    this.askedAt = null;
    this.silentSince = null;
    this.news = [];
    if (wasSilent) this.say("hi");
    if (m === "there") return "";
    if (m?.settings !== undefined) return this.hearSettings(m.settings);
    if (m?.computers) return void (this.computers = m.computers) ?? "";
    if (m?.no) return this.refused(m.no);
    if (m?.game) return this.stands(m.game);
    if (m?.against || ["waiting", "full", "busy", "over"].includes(m)) {
      // How it ended stays to be read, until the player has seen it.
      if (this.game?.end && !this.seen) this.then = m;
      else this.leaves(m);
    }
    return "";
  }

  hearSettings(told) {
    // It has none, or no room for them: what's chosen here lasts as long as the page.
    if (told) this.settings = known(this.unsaved, known(told));
    this.tellSettings();
    return "";
  }

  set(name, value) {
    if (this.settings[name] === value) return;
    this.settings = { ...this.settings, [name]: value };
    if (!Object.keys(this.unsaved).length) this.unsavedAt = this.now();
    this.unsaved = { ...this.unsaved, [name]: value };
    if (!this.settings.premoves) this.dropPremove();
  }

  backToFirst() {
    const { knows_premoves } = this.settings;
    for (const [name, value] of Object.entries({ ...FIRST, knows_premoves })) this.set(name, value);
  }

  closeSettings() {
    this.choosing = false;
    this.tellSettings();
  }

  /** The bot keeps them. If it's away, it's told as soon as it's back. */
  tellSettings() {
    if (!Object.keys(this.unsaved).length || this.away) return;
    this.say({ settings: this.unsaved });
    this.unsaved = {};
  }

  /** The computers that can be played now. */
  get five() {
    return this.game || this.away || !["waiting", "full", "over"].includes(this.where) ? [] : this.computers;
  }

  /** Who plays at the table, where the player has no game and it's full. */
  get taken() {
    const { against } = this;
    const who = against ? `${this.people.get(against.seat) ?? "Somebody"} plays ${against.name}` : null;
    if (this.wentOn) return who ? `${NOT_FOUND}, and ${who} here` : WENT_ON;
    return `${who ?? "Two are playing"} at this table already`;
  }

  /** A game against one of them, please. */
  playsOne(id) {
    this.note = "";
    if (this.five.some((one) => one.id === id)) this.say({ computer: id });
  }

  /** No game any more, but what the bot said instead. */
  leaves(said) {
    this.dropPremove();
    this.against = said.against ?? null;
    const where = this.against ? "full" : said;
    const { game } = this;
    const before = this.wentOn;
    this.wentOn = where === "full" && (before || (this.seatsAnew && Boolean(game) && !game.over));
    if (this.wentOn && !before) this.news.push(`${this.taken}.`);
    this.seatsAnew = false;
    Object.assign(this, { where, game: null, moves: [], sent: null, asksMove: null, then: null });
  }

  stands(told) {
    const before = this.game;
    const game = this.named(told);
    const { asksPremove: asked } = this;
    // It's only played on a move that arrives as it happens.
    const next = !game.moves && before && game.ply === before.ply + 1;
    const same = !game.moves && before && game.ply === before.ply && game.board === before.board;
    if (game.moves) this.moves = game.moves;
    else if (game.ply === this.moves.length + 1) this.moves = [...this.moves, game.said];
    else if (game.ply !== this.moves.length) return void this.afresh() ?? "";
    this.game = game;
    this.wentOn = false;
    if (game.moves) this.seatsAnew = false;
    this.gameAt = this.now();
    this.where = "game";
    this.seen = false;
    this.then = null;
    this.news = this.changes(before, game);
    this.premoved = "";
    const moved = !before || before.ply !== game.ply || before.board !== game.board;
    // While another is asked about, an older one waits for the answer, and goes with it.
    if (asked && moved) this.dropPremove();
    const { premove } = this;
    if (moved) {
      this.note = "";
      Object.assign(this, { sent: null, becomes: null, asksMove: null });
    }
    if (this.lostPremove) this.saysPremoveGone("line");
    else if (asked && moved && !game.over) this.saysPremoveGone(next ? "asked" : "line");
    if (premove && game.over) this.dropPremove();
    else if (premove && game.offer === other(game.you) && before.offer !== game.offer) {
      this.dropPremove("offer");
    } else if (premove && next) this.playsPremove();
    else if (premove && !same) {
      this.dropPremove("line");
      this.saysPremoveGone("line");
    }
    // The whole game, and the move isn't in it: it was lost. If it's only late, the bot takes
    // no second one for the same board.
    if (game.moves) this.sent = null;
    if (!game.gone) this.waits = false;
    if (game.over) Object.assign(this, { sent: null, asksToGiveUp: false, becomes: null, asksMove: null, typed: "" });
    if (this.callsOff) {
      this.callsOff = false;
      if (game.may_call_off) this.say("call_off");
    }
    if (game.end && !before?.end) return "end";
    return moved && before && game.ply === before.ply + 1 ? "move" : "";
  }

  /** It's the player's turn. What the bot lets them play decides. */
  playsPremove() {
    const { premove, game } = this;
    const typed = premove.from + premove.to + (premove.becomes ?? "");
    if (game.ply !== premove.ply + 1 || !this.myTurn || !game.may.includes(typed)) {
      return this.dropPremove("impossible");
    }
    this.dropPremove();
    this.plays(premove);
    this.premoved = premove.words;
  }

  /** There's none any more. `why` is one of [`PREMOVE_GONE`], if nobody asked for that. */
  dropPremove(why) {
    const { premove } = this;
    this.premove = null;
    if (!premove) return;
    if (this.now() - premove.at >= READ_AFTER) this.knowsPremoves();
    if (why === "line") this.lostPremove = true;
    else if (why) this.saysPremoveGone(why);
  }

  /** One is still asked about: whether to make it, or what the pawn becomes. */
  get asksPremove() {
    const { game } = this;
    return Boolean(this.asksMove || this.becomes) && Boolean(game) && game.turn !== game.you;
  }

  /** The line is gone, and with it whatever wasn't answered yet. */
  dropAsked() {
    this.lostPremove ||= this.asksPremove;
    Object.assign(this, { asksMove: null, becomes: null });
  }

  saysPremoveGone(why) {
    this.lostPremove = false;
    this.note = PREMOVE_GONE[why];
    this.news.push(`${this.note}.`);
  }

  /** The player doesn't want it any more. Whether there was one. */
  takesBack(name = null) {
    if (!this.premove || (name && this.premove.from !== name)) return false;
    this.dropPremove();
    return true;
  }

  /** Nobody has to be told again. */
  knowsPremoves() {
    if (this.settings.knows_premoves) return;
    this.set("knows_premoves", true);
    this.tellSettings();
  }

  get mayPremove() {
    const { game } = this;
    const thinks = Boolean(game) && !game.over && !this.away && !this.sent && game.turn !== game.you;
    return thinks && this.settings.premoves;
  }

  /** What others see at a glance: an offer, and whether the other is there. */
  changes(before, game) {
    if (game.over) return [];
    const theirs = other(game.you);
    const name = game.names[at(theirs)];
    const news = [];
    if (game.offer === theirs && before?.offer !== theirs) news.push(`${name} offers a draw.`);
    if (game.awaited && !before?.awaited) news.push(`${name} isn't back yet.`);
    if (game.gone && !before?.gone) news.push(`${name} lost the connection.`);
    const here = !game.gone && !game.awaited;
    if (here && (before?.gone || before?.awaited)) news.push(`${name} is back.`);
    if (game.claim && !before?.claim) {
      news.push(`You may ${game.claim === "win" ? "claim the win" : "end it as a draw"} now.`);
    }
    return news;
  }

  refused({ why, which: moves }) {
    const { sent } = this;
    this.sent = null;
    if (why === "becomes" && sent?.typed) {
      this.becomes = { typed: sent.typed };
      if (this.settings.queen) this.choose("q");
    }
    else if (why === "which") this.note = which(moves);
    else this.note = NOT_DONE[why] ?? "";
    if (this.note) this.news = [`${this.note}.`];
    // The board has moved on, and this page doesn't know how.
    if (why === "other_board" || why === "over") this.afresh();
    return "";
  }

  /** Call it about every second. Whether the bot just fell silent. */
  passes() {
    if (!this.there || this.silentSince !== null) return false;
    const now = this.now();
    if (now - this.unsavedAt >= GATHERS) this.tellSettings();
    // The bot speaks, but not of the move: how is the game now?
    if (this.sent && now - this.sentAt >= LOST_AFTER) {
      this.sentAt = now;
      this.askedAt ??= now;
      this.say("hi");
    }
    if (this.askedAt !== null) {
      if (now - this.askedAt < SILENT_AFTER) return false;
      this.fallsSilent();
      this.saidSilent = true;
      return true;
    }
    if (now - this.heardAt >= ASK_AFTER) {
      this.askedAt = now;
      this.say("there");
    }
    return false;
  }

  fallsSilent() {
    this.silentSince = this.now();
    this.dropPremove("line");
    this.dropAsked();
    // The move goes back to the hand.
    this.sent = null;
  }

  /** YAPP says whether the bot is at the table. Whether it just left a game. */
  program(is) {
    if (is) this.asksAgain();
    if (is || this.away) return false;
    this.fallsSilent();
    this.saidSilent = Boolean(this.game);
    return this.saidSilent;
  }

  /** While it's silent it's asked again now and then. */
  asksAgain() {
    if (this.there && this.silentSince !== null) this.say("there");
  }

  /** Why the player is at no table. */
  get noTable() {
    if (this.leftAlone) return LEFT_ALONE;
    const gone = this.now() - this.goneAt;
    if (!this.game && gone >= (this.wasThere ? COMES_BACK : COMES_IN)) return FOR_TWO;
    return this.wasThere ? "Trying to reach YAPP…" : "Coming in…";
  }

  get away() {
    return !this.there || this.silentSince !== null;
  }

  get mayCallOffLater() {
    const long = this.silentSince !== null && this.now() - this.silentSince >= LONG_AWAY;
    return long && Boolean(this.game) && !this.game.over && !this.callsOff;
  }

  /** What `side` has left now, in milliseconds. */
  left(side) {
    const { game } = this;
    const left = game.left[at(side)];
    const goes = game.runs && game.first === null && game.turn === side;
    return goes ? Math.max(0, left - this.gone()) : left;
  }

  /** What's left for a first move, if it's that. */
  first() {
    const { game } = this;
    if (game.first === null) return null;
    return game.runs ? Math.max(0, game.first - this.gone()) : game.first;
  }

  gone() {
    // Silent, it may have stopped right after its last word.
    const until = this.silentSince === null ? this.now() : this.heardAt;
    return Math.max(0, until - this.gameAt);
  }

  get myTurn() {
    const { game } = this;
    return Boolean(game) && !game.over && !this.away && !this.sent && game.turn === game.you;
  }

  /** Where the piece on `from` may go. */
  goals(from) {
    if (this.mayPremove) {
      const all = squares(this.game.board);
      const piece = all[place(from)];
      const mine = piece !== "." && (piece === piece.toUpperCase()) === (this.game.you === "w");
      return mine ? reach(all, from) : [];
    }
    if (!this.myTurn) return [];
    const mine = this.game.may.filter((mv) => mv.startsWith(from));
    return [...new Set(mine.map((mv) => mv.slice(2, 4)))];
  }

  /** The player puts the piece on `from` on `to`. Whether it goes. */
  put(from, to) {
    if (!this.goals(from).includes(to)) return false;
    if (this.isPromotion(from, to)) {
      this.becomes = { from, to };
      if (this.settings.queen) this.choose("q");
      return true;
    }
    this.means({ from, to });
    return true;
  }

  isPromotion(from, to) {
    if (this.myTurn) return this.game.may.some((mv) => mv.startsWith(from + to) && mv.length === 5);
    return squares(this.game.board)[place(from)].toLowerCase() === "p" && /[18]/.test(to[1]);
  }

  /** What the pawn becomes: "q", "r", "b" or "n". Nothing: it stays. */
  choose(piece) {
    const { becomes } = this;
    this.becomes = null;
    if (!becomes || !piece || !(this.myTurn || this.mayPremove)) return;
    if (becomes.typed) this.send(`${becomes.typed}=${piece}`, { typed: becomes.typed });
    else this.means({ ...becomes, becomes: piece });
  }

  /** Played now or as soon as it can be, or asked about first. */
  means(move) {
    this.note = "";
    if (!this.settings.ask_moves) return this.plays(move);
    const { from, to, becomes, typed } = move;
    const words = typed ?? moveInWords(squares(this.game.board), from, to, becomes);
    Object.assign(this, { asksMove: { ...move, words }, asksToGiveUp: false });
  }

  plays({ from, to, becomes, typed }) {
    this.asksMove = null;
    if (this.mayPremove) {
      const words = moveInWords(squares(this.game.board), from, to, becomes);
      const move = becomes ? { from, to, becomes } : { from, to };
      this.dropPremove();
      this.premove = { ...move, words, ply: this.game.ply, at: this.now() };
      return;
    }
    if (!this.myTurn) return;
    if (typed) this.send(typed, { typed });
    else this.send(from + to + (becomes ?? ""), becomes ? { from, to, becomes } : { from, to });
  }

  send(typed, sent) {
    this.sent = sent;
    this.sentAt = this.now();
    this.note = "";
    this.say({ move: { typed, ply: this.game.ply } });
  }

  /** A letter of a move somebody types. */
  type(letter) {
    if (this.typed.length < 8 && this.game && !this.game.over) this.typed += letter;
    // Another move is meant than the one that's asked about.
    Object.assign(this, { note: "", asksMove: null, asksToGiveUp: false });
  }

  takeBackLetter() {
    this.typed = this.typed.slice(0, -1);
  }

  /** Enter after typing. */
  playTyped() {
    const { typed } = this;
    this.typed = "";
    if (!typed) return;
    if (this.myTurn) this.means({ typed });
    else if (this.mayPremove) {
      const read = premoveTyped(squares(this.game.board), this.game.you, typed);
      if (read.no) this.note = NOT_DONE[read.no];
      else if (read.which) this.note = which(read.which);
      else if (read.becomes) this.means(read);
      else this.put(read.from, read.to);
    }
    else this.note = NOT_DONE.not_your_turn;
  }

  /** The move that's on the board before the bot said so. A premove isn't. */
  get ahead() {
    return this.sent ?? (this.myTurn ? this.asksMove : null);
  }

  /** The two squares of the premove, also while it's asked about. */
  get nextSquares() {
    const next = this.premove ?? (this.mayPremove ? this.asksMove : null);
    return next ? [next.from, next.to] : [];
  }

  /** How the pieces stand for the player: a move on its way, or asked about, is on the board already. */
  shown() {
    const all = squares(this.game?.board ?? START);
    const move = this.ahead;
    if (move?.from) {
      const { from, to, becomes } = move;
      const piece = all[place(from)];
      const white = piece === piece.toUpperCase();
      all[place(to)] = !becomes ? piece : white ? becomes.toUpperCase() : becomes;
      all[place(from)] = ".";
    }
    return all;
  }

  /**
   * What can be done now, for the buttons and the right-click menu alike: {id, label, main}
   * by where it stands. `them` is beside the other player, `you` beside yourself, `foot` under
   * the board and `asks` the answers to a question, beside those. Each has its own place, also
   * while others come and go: no hand that reaches for one finds another there.
   */
  actions() {
    const { game } = this;
    const none = { them: [], you: [], asks: [], foot: [] };
    if (!game) {
      const may = this.where === "over" && !this.away;
      return may ? { ...none, foot: [{ id: "again", label: "Play", main: true }] } : none;
    }
    if (this.away) {
      return this.mayCallOffLater ? { ...none, you: [{ id: "later", label: "Call it off" }] } : none;
    }
    if (game.over) {
      const again = { id: "again", label: "Play again", main: true };
      const others = game.computer ? [{ id: "others", label: "Others" }] : [];
      return game.end ? { ...none, foot: [...others, again] } : none;
    }
    const them = [];
    const theirs = game.offer === other(game.you);
    if (theirs) them.push({ id: "refuse", label: "No thanks" }, { id: "accept", label: "Agree" });
    else if (game.claim && !this.waits) {
      const label = game.claim === "win" ? "Claim the win" : "End it as a draw";
      them.push({ id: "wait", label: "Wait" }, { id: "claim", label, main: true });
    }
    // From the right: what stays longest is outermost.
    const you = game.may_call_off ? [{ id: "call_off", label: "Call it off" }] : [];
    if (this.premove) you.unshift({ id: "back", label: "Take back" });
    // A computer never agrees.
    const draw = { id: "offer", label: "Offer a draw", off: !game.may_offer || theirs };
    const foot = [
      ...(game.computer ? [] : [draw]),
      { id: "ask", label: "Give up", off: this.asksToGiveUp },
    ];
    return { them, you, asks: this.answers(), foot };
  }

  answers() {
    if (this.asksToGiveUp) {
      return [
        { id: "go_on", label: "Go on", main: true },
        { id: "give_up", label: "Give up" },
      ];
    }
    if (this.asksMove) {
      return [
        { id: "play", label: "Play it", main: true },
        { id: "not", label: "Take back" },
      ];
    }
    if (!this.explains) return [];
    return [
      { id: "got_it", label: "Got it", main: true },
      { id: "no_premoves", label: "Turn off premoves" },
    ];
  }

  /** It's the first premove ever. */
  get explains() {
    return Boolean(this.premove) && !this.settings.knows_premoves;
  }

  /** One of [`actions`] was pressed. */
  act(id) {
    const all = Object.values(this.actions()).flat();
    if (!all.some((action) => action.id === id && !action.off)) return;
    this.note = "";
    if (id === "ask" && this.settings.ask_to_give_up) {
      Object.assign(this, { asksToGiveUp: true, asksMove: null });
    }
    else if (id === "ask") this.say("give_up");
    else if (id === "play") this.plays(this.asksMove);
    else if (id === "not") this.asksMove = null;
    else if (id === "back") this.takesBack();
    else if (id === "got_it") this.knowsPremoves();
    else if (id === "no_premoves") {
      this.set("premoves", false);
      this.knowsPremoves();
    }
    else if (id === "go_on") this.asksToGiveUp = false;
    else if (id === "wait") this.waits = true;
    else if (id === "later") this.callsOff = true;
    // The same one. If it's busy, how the last one ended stays.
    else if (id === "again" && this.game?.computer) this.say({ computer: this.game.computer });
    else {
      const again = id === "again" || id === "others";
      if (again) this.seen = true;
      this.asksToGiveUp = false;
      this.say(again ? "again" : id);
      if (again && this.then) this.leaves(this.then);
    }
  }

  /** The words beside a player: {text, mark}, where `mark` picks how it looks. */
  beside(side) {
    const { game } = this;
    if (!game) return null;
    const mine = side === game.you;
    if (mine && this.away) {
      if (!this.there) return { text: this.noTable, mark: "warn" };
      const text = this.callsOff
        ? "It's called off as soon as Chess is back"
        : "Chess isn't answering. The clocks stand still";
      return { text, mark: "warn" };
    }
    if (game.end) {
      if (mine && this.note) return { text: this.note, mark: "warn" };
      if (mine) return { text: ending(game.end, game.names), mark: "end" };
      return game.next ? { text: `${brief(game.next)} wants to play`, mark: "" } : null;
    }
    if (mine && this.typed) return { text: this.typed, mark: "typed" };
    if (mine && this.asksToGiveUp) return { text: "Give up this game?", mark: "asks" };
    if (mine && this.asksMove) {
      const text = this.mayPremove ? "Next:" : "Play";
      return { text, strong: `${this.asksMove.words}?`, mark: "asks" };
    }
    if (mine && this.note) return { text: this.note, mark: "warn" };
    if (mine && this.explains) return { text: PREMOVE_IS, mark: "next" };
    if (mine && this.premove) return { text: "Next:", strong: this.premove.words, mark: "next" };
    if (!mine && game.offer === side) return { text: "Offers a draw", mark: "" };
    if (!mine && game.awaited) return { text: "Not back yet", mark: "warn" };
    if (!mine && game.gone) return { text: "Lost the connection", mark: "warn" };
    if (game.check && game.turn === side) return { text: "Check", mark: "check" };
    if (game.over) return null;
    const first = this.first();
    if (first !== null && game.turn === side && game.runs) {
      return { text: `First move within ${clock(first)}`, mark: "" };
    }
    if (game.waits && game.turn === side) return { text: "The clocks wait", mark: "" };
    if (mine && game.offer === side) return { text: "You offered a draw", mark: "" };
    return null;
  }
}
