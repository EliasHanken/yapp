// Every sentence of the page, and a move in words.
"use strict";

const PIECES = { K: "king", Q: "queen", R: "rook", B: "bishop", N: "knight" };

/** "Nxe5+" as it's said aloud: "knight takes e5, check". */
function aloud(said) {
  const end = said.endsWith("#") ? ", checkmate" : said.endsWith("+") ? ", check" : "";
  const move = said.replace(/[+#]$/, "");
  if (move === "O-O") return `castles on the king's side${end}`;
  if (move === "O-O-O") return `castles on the queen's side${end}`;
  const [, piece, from, takes, to, , becomes] =
    /^([KQRBN]?)([a-h]?[1-8]?)(x?)([a-h][1-8])(=([QRBN]))?$/.exec(move) ?? [];
  if (!to) return said;
  const what = piece ? PIECES[piece] : "pawn";
  const where = from ? ` from ${from}` : "";
  const does = takes ? "takes" : "to";
  return `${what}${where} ${does} ${to}${becomes ? `, becomes a ${PIECES[becomes]}` : ""}${end}`;
}

/** The piece on `from` going to `to`, before anybody played it: "knight to f3". */
function moveInWords(all, from, to, becomes) {
  const piece = PIECES[all[place(from)].toUpperCase()] ?? "pawn";
  const wide = to.charCodeAt(0) - from.charCodeAt(0);
  if (piece === "king" && Math.abs(wide) === 2) return aloud(wide > 0 ? "O-O" : "O-O-O");
  return `${piece} to ${to}${becomes ? `, becomes a ${PIECES[becomes.toUpperCase()]}` : ""}`;
}

/** 402_000 as "6:42". The last second reads 0:01, and 0:00 is only what's over. */
function clock(ms) {
  const seconds = Math.ceil(Math.max(0, ms) / 1000);
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

/** A name in a sentence that needs its room for the rest. */
function brief(name) {
  const signs = [...name];
  return signs.length > 16 ? `${signs.slice(0, 15).join("").trimEnd()}…` : name;
}

/** How it ended, by the names of both. */
function ending({ why, winner, loser }, names) {
  const name = (side) => brief(names[side === "w" ? 0 : 1]);
  const other = loser && name(loser === "w" ? "b" : "w");
  if (loser && !winner) {
    const did = {
      gave_up: "gave up",
      left: "left",
      time: "ran out of time",
      claimed: "was gone",
    };
    return `A draw: ${name(loser)} ${did[why]}, but ${other} could never mate`;
  }
  switch (why) {
    case "mate":
      return `${name(winner)} won by checkmate`;
    case "gave_up":
      return `${name(winner)} won: ${name(loser)} gave up`;
    case "left":
      return `${name(winner)} won: ${name(loser)} left`;
    case "time":
      return `${name(winner)} won on time`;
    case "claimed":
      return `${name(winner)} won: ${name(loser)} was gone`;
    case "agreed":
      return "A draw, as you both agreed";
    case "no_move":
      return "A draw: no move left";
    case "three_times":
      return "A draw: the same position three times";
    case "fifty_moves":
      return "A draw: 50 moves without a capture or a pawn move";
    case "too_few":
      return "A draw: neither of you could mate any more";
    case "too_long":
      return "A draw: a thousand moves each";
    default:
      return "Called off. It counts for nothing";
  }
}

/** Why a move wasn't made. Nothing for what the board shows by itself. */
const NOT_DONE = {
  not_a_move: "That isn't a move. Try Nf3 or g1f3",
  impossible: "That can't be played here",
  not_your_turn: "It isn't your turn",
  still: "The clocks stand still. Try again in a moment",
  offered_already: "You've offered a draw already",
  computers_busy: "All five are busy. Try again soon",
  no_computers: "There are no computers to play on this server",
};

/** What each of the five says of itself. */
const LINES = {
  crumb: "Still learning. Misses a lot",
  pip: "Goes for your king, ready or not",
  moss: "Sees your threats, if they're simple",
  quill: "Gives a pawn for a good attack",
  granite: "Plans ahead, and seldom slips",
};

/** The app gave the seat up: nobody touched the computer for a while. */
const LEFT_ALONE = "You were away. Any key or the mouse brings you back";
/** The page is open, but YAPP has no table for it. */
const FOR_TWO = "Chess is for two. Play it in a channel";
/** Somebody came back to a table where two play, and isn't one of them any more. */
const NOT_FOUND = "Your earlier game can't be found again";
const WENT_ON = `${NOT_FOUND}, and two are playing here`;
/** Why a premove is gone. Nothing for whoever took it back. */
const PREMOVE_GONE = {
  impossible: "Your premove isn't possible any more",
  line: "The line was gone. Your premove is taken back",
  offer: "Your premove is taken back",
  asked: "The other moved first. No premove was made",
};
const PREMOVE_IS = "This is played as soon as it's your turn. Esc takes it back.";

function which(moves) {
  return `Which one? ${moves.join(" or ")}`;
}

/** A square for whoever listens: "g1: white knight". */
function onSquare(name, piece, goal) {
  const side = piece === piece.toUpperCase() ? "white" : "black";
  const what = piece === "." ? "empty" : `${side} ${PIECES[piece.toUpperCase()] ?? "pawn"}`;
  return `${name}: ${what}${goal ? ". The piece can go here" : ""}`;
}
