// Chess for two without a server: the real page (games/chess), YAPP's own part of every page
// (apps/game-window/src/yapp.js) and the real bot, on this computer alone.
//
//   node scripts/chess-trial.mjs            then open the two addresses it prints
//   YAPP_CHESS_ENGINE=out/chess/patricia node scripts/chess-trial.mjs
//                                           the same, and the five computers can be played
//                                           (scripts/build-chess-engine.sh makes the engine)
//
// The page has the same rule as in YAPP that nothing comes from elsewhere. What's different:
// it's a browser, and there's no YAPP round it. Type into the terminal:
//   stop    the bot is gone, as when it crashes       start   and back
//   away    the bot loses its line to the tables      there   and back
//   2 e5    seat 2 plays e5 in five seconds: time to click back into the other page, since a
//           premove is taken back as soon as its page loses the keys
import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { extname, join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";

const ROOT = fileURLToPath(new URL("..", import.meta.url));
const FILES = [
  "index.html", "style.css", "words.js", "settings.js", "premoves.js", "state.js", "grain.js", "places.js", "board.js", "page.js",
];
const KINDS = { ".html": "text/html", ".css": "text/css", ".js": "text/javascript" };
const POLICY =
  "default-src 'none'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; " +
  "img-src 'self' data:; connect-src 'self'";

/** `keep`: the file the games are in. `program`: the example, if it's built. `log` hears who
 * sits there each time that's said. Answers {port, stop, start, tell, there, plays, close}. */
export async function trial({ port = 0, keep, program, log = () => {} } = {}) {
  const pages = new Map();
  let bot = null;

  const tell = (line) => bot?.stdin.write(`${JSON.stringify(line)}\n`);
  const people = () => {
    const sits = [...pages].map(([seat, { name }]) => ({ seat, name }));
    log(sits);
    tell({ people: sits });
  };
  /** The line to the tables is back: who sits there comes anew, as a server has to say it. */
  const there = () => {
    tell("there");
    people();
  };
  /** How many half moves were played, as a page heard it last. */
  let ply = 0;
  const hears = (seat, line) => {
    ply = Number(/"ply":(\d+)/.exec(line)?.[1] ?? ply);
    pages.get(seat)?.answer.write(`data: ${line}\n\n`);
  };
  /** A move as that seat's page would send it. */
  const plays = (seat, typed) => {
    const line = JSON.stringify({ say: { to: "program", m: { move: { typed, ply } } } });
    tell({ posted: { seat, line } });
  };

  function start() {
    if (bot) return;
    const cargo = ["run", "-q", "-p", "yapp-official-bots", "--example", "chess_table", "--"];
    // Its last word: a chess engine, if there's one.
    const engine = process.env.YAPP_CHESS_ENGINE ? [resolve(process.env.YAPP_CHESS_ENGINE)] : [];
    const stdio = ["pipe", "pipe", "inherit"];
    const mine = program
      ? spawn(program, [keep, ...engine], { stdio })
      : spawn("cargo", [...cargo, keep, ...engine], { cwd: ROOT, stdio });
    mine.stdin.on("error", () => {});
    createInterface({ input: mine.stdout }).on("line", (line) => {
      const { seat, line: heard } = JSON.parse(line);
      hears(seat, heard);
    });
    bot = mine;
    people();
  }
  /** At once and without a word, as in a crash. */
  function stop() {
    const was = bot;
    bot = null;
    // Under cargo the bot itself is a child of its own, and ends with its input.
    was?.stdin.destroy();
    was?.kill("SIGKILL");
  }

  const door = (seat, name) => `<script>
    const line = new EventSource("/hears?seat=${seat}&name=${encodeURIComponent(name)}");
    let posts = Promise.resolve();
    window.webkit = { messageHandlers: { yapp: { postMessage: (text) => {
      posts = posts.then(() => fetch("/posts?seat=${seat}", { method: "POST", body: text, keepalive: true }));
    } } } };
    line.onmessage = ({ data }) => window.__yapp(data);
  </script><script src="yapp.js"></script>`;

  const server = createServer(async (asked, answer) => {
    const url = new URL(asked.url, "http://127.0.0.1");
    const seat = Number(url.searchParams.get("seat"));
    const name = url.searchParams.get("name");
    if (url.pathname === "/hears") {
      answer.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-store" });
      answer.write("\n");
      pages.get(seat)?.answer.end();
      pages.set(seat, { name, answer });
      people();
      asked.on("close", () => {
        if (pages.get(seat)?.answer !== answer) return;
        pages.delete(seat);
        people();
      });
      return;
    }
    if (url.pathname === "/posts" && asked.method === "POST") {
      let line = "";
      for await (const part of asked) line += part;
      tell({ posted: { seat, line } });
      return answer.writeHead(204).end();
    }
    const file = url.pathname === "/" ? "index.html" : url.pathname.slice(1);
    if (file !== "yapp.js" && !FILES.includes(file)) return answer.writeHead(404).end();
    const from = file === "yapp.js" ? "apps/game-window/src/yapp.js" : `games/chess/${file}`;
    let body = readFileSync(join(ROOT, from), "utf8");
    if (file === "index.html") {
      body = body.replace("<head>", () => `<head>${door(seat || 1, name || "Ada")}`);
    }
    const type = `${KINDS[extname(file)]}; charset=utf-8`;
    answer.writeHead(200, { "content-type": type, "content-security-policy": POLICY });
    answer.end(body);
  });
  await new Promise((ready) => server.listen(port, "127.0.0.1", ready));
  start();
  const close = () => {
    stop();
    server.closeAllConnections();
    server.close();
  };
  return { port: server.address().port, start, stop, tell, there, plays, close };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const keep = process.argv[2] ?? join(tmpdir(), `chess-trial-${process.pid}.json`);
  const runs = await trial({ keep });
  const at = (seat, name) => `http://127.0.0.1:${runs.port}/?seat=${seat}&name=${name}`;
  console.log(`Ada: ${at(1, "Ada")}\nBo:  ${at(2, "Bo")}\nThen: stop, start, away, there, or "2 e5"`);
  createInterface({ input: process.stdin }).on("line", (line) => {
    if (line === "stop") runs.stop();
    else if (line === "start") runs.start();
    else if (line === "away") runs.tell(line);
    else if (line === "there") runs.there();
    const [, seat, typed] = /^([12]) (\S+)$/.exec(line) ?? [];
    if (seat) setTimeout(() => runs.plays(Number(seat), typed), 5_000);
  });
}
