// {{title}}: a YAPP bot that takes its events by signed webhook, in TypeScript with
// nothing but Node (22.18 or newer runs .ts as it is). It checks each webhook's
// signature and answers `/hello` in the channel with a button; the button answers only
// whoever pressed it.
//
// Settings come from the environment, never from flags (flags show up in `ps`):
//   YAPP_SERVER              the server (default http://127.0.0.1:7171)
//   YAPP_BOT_TOKEN           the bot's token (yapp_b_…), or YAPP_BOT_TOKEN_FILE, a file
//                            only you can read (default .yapp/bot-token, which
//                            `yapp-cli app install` writes)
//   YAPP_WEBHOOK_SECRET      the app's webhook secret (yapp_whsec_…), or
//                            YAPP_WEBHOOK_SECRET_FILE (default .yapp/webhook-secret)
//   YAPP_WEBHOOK_SECRET_OLD  the previous secret, during a rotation (optional)
//   HOST, PORT               where to listen (default 127.0.0.1 and 8787)
//   YAPP_DEV_NONCE           set by `yapp-cli app dev`, which checks with it that the bot
//                            on this port is the one it started (see devCheck)

import { readFileSync, statSync } from "node:fs";
import { type IncomingMessage, type ServerResponse, createServer } from "node:http";
import { Seen, parseEvent, verify } from "./verify.ts";

const server = (process.env.YAPP_SERVER ?? "http://127.0.0.1:7171").replace(/\/+$/, "");
const token = secret("YAPP_BOT_TOKEN", ".yapp/bot-token");
const secrets = [secret("YAPP_WEBHOOK_SECRET", ".yapp/webhook-secret"), process.env.YAPP_WEBHOOK_SECRET_OLD?.trim()]
  .filter((s): s is string => !!s);
const host = process.env.HOST ?? "127.0.0.1";
const port = Number(process.env.PORT ?? 8787);
/** The biggest webhook body read; an event is far smaller. */
const MAX_BODY_BYTES = 1024 * 1024;
const seen = new Seen();

// The parts of an interaction this bot reads (crates/protocol/src/events.rs).
type Interaction = {
  interaction_id: string;
  expires_at: string;
  user: { display_name: string };
} & ({ kind: "command"; name: string } | { kind: "button"; custom_id: string } | { kind: string });

createServer((req, res) => {
  // A client that goes away mid-request is its own problem, never a crash of the bot.
  req.on("error", (e) => console.warn(`a request failed: ${e.message}`));
  if (req.method === "GET") return devCheck(req, res);
  webhook(req, res).catch((e) => {
    console.warn(`couldn't take a request: ${e instanceof Error ? e.message : e}`);
    if (!res.headersSent) res.writeHead(400);
    res.end();
  });
}).listen(port, host, () => console.log(`{{name}} is listening on ${host}:${port}: type /hello in a channel. Ctrl-C stops it.`));

/** `yapp-cli app dev` asks this before it sends the bot any event: only the bot it
 * started knows YAPP_DEV_NONCE, so nothing else that took the port gets events. */
function devCheck(req: IncomingMessage, res: ServerResponse): void {
  const nonce = process.env.YAPP_DEV_NONCE;
  if (nonce && req.url === "/yapp-dev") res.writeHead(200, { "YAPP-Dev-Nonce": nonce }).end();
  else res.writeHead(404).end();
}

/** One webhook: read it, check it, handle it once. */
async function webhook(req: IncomingMessage, res: ServerResponse): Promise<void> {
  const chunks: Buffer[] = [];
  let size = 0;
  for await (const chunk of req) {
    size += (chunk as Buffer).length;
    if (size > MAX_BODY_BYTES) {
      res.writeHead(413).end();
      req.destroy();
      return;
    }
    chunks.push(chunk as Buffer);
  }
  const body = Buffer.concat(chunks);
  const header = (name: string) => req.headers[name.toLowerCase()] as string | undefined;

  const verdict = verify(header("YAPP-Timestamp"), header("YAPP-Signature"), body, secrets);
  if (!verdict.ok) {
    console.warn(`refused a webhook: ${verdict.why}`);
    res.writeHead(verdict.status).end();
    return;
  }
  const event = parseEvent(body);
  if (!event) {
    res.writeHead(400).end();
    return;
  }
  if (!seen.firstTime(event.delivery_id)) {
    res.writeHead(200).end(); // A retry of one we handled.
    return;
  }
  try {
    if (event.type === "interaction") await interaction(event.data as Interaction);
    res.writeHead(200).end();
  } catch (e) {
    seen.forget(event.delivery_id); // Let the server's retry run it again.
    console.warn(`handler failed: ${e}`);
    res.writeHead(500).end();
  }
}

async function interaction(i: Interaction): Promise<void> {
  if (i.kind === "command" && "name" in i && i.name === "hello") {
    // Answer in the channel, with a button.
    return answer(i, {
      body: `Hello, ${i.user.display_name}!`,
      components: [{ type: "button", custom_id: "wave", label: "Wave back" }],
    });
  }
  if (i.kind === "button" && "custom_id" in i && i.custom_id === "wave") {
    // Answer only whoever pressed it.
    return answer(i, { body: "👋", ephemeral: true });
  }
  return answer(i, { body: "Sorry, this bot doesn't know how to do that.", ephemeral: true });
}

/** Answer once, before the interaction expires (3 s after it was used). If it takes longer,
 * answer `{ later: true }` first: the real answer then has two minutes from the use. */
async function answer(i: Interaction, reply: object): Promise<void> {
  const left = Date.parse(i.expires_at) - Date.now();
  if (!(left > 0)) throw new Error("too late to answer");
  const r = await fetch(`${server}/v1/bot/interactions/${i.interaction_id}/answer`, {
    method: "POST",
    headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
    body: JSON.stringify(reply),
    signal: AbortSignal.timeout(left),
  });
  if (!r.ok) throw new Error(`answer refused: HTTP ${r.status}`);
  const said = (await r.json()) as { expires_at?: string };
  i.expires_at = said.expires_at ?? i.expires_at; // After `later` there's more time.
}

/** `name` from the environment, else from the file `${name}_FILE` names (or `file`),
 * which must be readable by its owner alone. Never printed. */
function secret(name: string, file: string): string {
  const value = process.env[name]?.trim();
  if (value) return value;
  const path = process.env[`${name}_FILE`] ?? file;
  let read: string;
  try {
    if (process.platform !== "win32" && (statSync(path).mode & 0o077) !== 0) {
      console.error(`${path} can be read by others; run \`chmod 600 ${path}\``);
      process.exit(1);
    }
    read = readFileSync(path, "utf8").trim();
  } catch {
    console.error(`set ${name}, or ${name}_FILE to a file only you can read (\`yapp-cli app install\` writes ${file})`);
    process.exit(1);
  }
  if (!read) {
    // An empty webhook secret would let anyone sign a webhook.
    console.error(`${path} is empty`);
    process.exit(1);
  }
  return read;
}
