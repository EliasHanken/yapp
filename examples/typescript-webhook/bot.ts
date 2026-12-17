// A YAPP bot that takes its events by webhook, in TypeScript with nothing but Node
// (22.18 or newer runs .ts as it is). It checks each webhook's signature and answers
// `/roll 2d6` in the channel with "Roll again" and "Only me" buttons, as the Rust demo
// bot does (examples/demo-bot): Roll again changes its own message in place, with a
// quiet note of the rolls before; Only me answers just the person who pressed.
//
// Settings come from the environment, never from flags (flags show up in `ps`):
//   YAPP_SERVER              the server, e.g. http://127.0.0.1:7171
//   YAPP_BOT_TOKEN           the bot's token (yapp_b_…), or YAPP_BOT_TOKEN_FILE, a file
//                            only you can read (`yapp-cli app install` writes
//                            .yapp/bot-token, the default)
//   YAPP_WEBHOOK_SECRET      the app's webhook secret (yapp_whsec_…), or
//                            YAPP_WEBHOOK_SECRET_FILE (default .yapp/webhook-secret)
//   YAPP_WEBHOOK_SECRET_OLD  the previous secret, during a rotation (optional)
//   PORT                     where to listen (default 8787)
// Point the app's webhook at it: PUT /v1/apps/{id}/webhook {"url": "http://…:8787/"}
// (plain http and private addresses need the server's --dev-webhooks).

import { readFileSync, statSync } from "node:fs";
import { createServer } from "node:http";
import { Seen, verify } from "./verify.ts";

const server = process.env.YAPP_SERVER ?? "http://127.0.0.1:7171";
const token = secret("YAPP_BOT_TOKEN", ".yapp/bot-token");
const secrets = [secret("YAPP_WEBHOOK_SECRET", ".yapp/webhook-secret"), process.env.YAPP_WEBHOOK_SECRET_OLD].filter(
  (s): s is string => !!s,
);
const port = Number(process.env.PORT ?? 8787);
const seen = new Seen();

// The parts of the event envelope this bot reads (crates/protocol/src/events.rs).
type Interaction = {
  interaction_id: string;
  channel_id: string;
  expires_at: string;
  user: { display_name: string };
} & (
  | { kind: "command"; name: string; text: string }
  | { kind: "button"; message_id: string; custom_id: string }
  | { kind: "select" | "widget_button"; custom_id: string }
);
type Envelope = { delivery_id: string; type: string; data: unknown };

createServer(async (req, res) => {
  const chunks: Buffer[] = [];
  for await (const chunk of req) chunks.push(chunk as Buffer);
  const body = Buffer.concat(chunks);
  const header = (name: string) => req.headers[name.toLowerCase()] as string | undefined;

  const verdict = verify(header("YAPP-Timestamp"), header("YAPP-Signature"), body, secrets);
  if (!verdict.ok) {
    console.warn(`refused a webhook: ${verdict.why}`);
    res.writeHead(verdict.status).end();
    return;
  }
  const event = JSON.parse(body.toString("utf8")) as Envelope;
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
}).listen(port, () => console.log(`listening on :${port}`));

async function interaction(i: Interaction): Promise<void> {
  const who = i.user.display_name;
  if (i.kind === "command" && i.name === "roll") {
    const dice = parse(i.text);
    if (!dice) return answer(i, { body: "I roll dice like 2d6: up to 20 dice of 2 to 1000 sides.", ephemeral: true });
    return answer(i, rollMessage(who, dice, { count: 0, totals: [] }));
  }
  if (i.kind === "button") {
    const [route, data] = i.custom_id.split(":", 2);
    // `2d6`, or `2d6/3/7,12,2`: the dice, rolls so far, the latest totals (newest first).
    const [spec, count, totals] = (data ?? "").split("/", 3);
    const dice = parse(spec ?? "");
    if (!dice) return answer(i, {});
    if (route === "roll-again") {
      const before = { count: Number(count ?? 1) || 1, totals: (totals ?? "").split(",").filter(Boolean).map(Number) };
      // Change the message the button is on, then acknowledge without a word.
      await edit(i.channel_id, i.message_id, rollMessage(who, dice, before));
      return answer(i, {});
    }
    if (route === "roll-me") return answer(i, { body: `You rolled ${roll(dice).text}`, ephemeral: true });
  }
  return answer(i, { body: "Sorry, this bot doesn't know how to do that.", ephemeral: true });
}

type Dice = { count: number; sides: number };

/** `2d6`, `d20` or nothing (one six-sided die). */
function parse(text: string): Dice | null {
  const t = text.trim().toLowerCase();
  if (t === "") return { count: 1, sides: 6 };
  const m = t.match(/^(\d*)d(\d+)$/);
  if (!m) return null;
  const count = m[1] === "" ? 1 : Number(m[1]);
  const sides = Number(m[2]);
  return count >= 1 && count <= 20 && sides >= 2 && sides <= 1000 ? { count, sides } : null;
}

/** `2d6: 3 + 5 = 8`, or `1d20: 17`, and the total. */
function roll({ count, sides }: Dice): { text: string; total: number } {
  const faces = Array.from({ length: count }, () => 1 + Math.floor(Math.random() * sides));
  const total = faces.reduce((a, b) => a + b, 0);
  const text = `${count}d${sides}: ` + (count === 1 ? `${total}` : `${faces.join(" + ")} = ${total}`);
  return { text, total };
}

/** A new roll by `who`, after `before` (the rolls so far on this message). */
function rollMessage(who: string, dice: Dice, before: { count: number; totals: number[] }) {
  const spec = `${dice.count}d${dice.sides}`;
  const { text, total } = roll(dice);
  const count = before.count + 1;
  const earlier = before.totals.slice(0, 3);
  const totals = [total, ...earlier].join(",");
  const note = earlier.length > 0 ? [{ type: "note", text: `Rolled ${count} times · earlier ${earlier.join(", ")}` }] : [];
  return {
    body: `${who} rolled ${text}`,
    components: [
      ...note,
      { type: "button", custom_id: `roll-again:${spec}/${count}/${totals}`, label: "Roll again", style: "primary" },
      { type: "button", custom_id: `roll-me:${spec}`, label: "Only me" },
    ],
  };
}

/** Replace one of the bot's own messages' text and components (`messages:write`). */
async function edit(channel: string, message: string, next: object): Promise<void> {
  const r = await fetch(`${server}/v1/bot/channels/${channel}/messages/${message}`, {
    method: "PATCH",
    headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
    body: JSON.stringify(next),
    signal: AbortSignal.timeout(2000),
  });
  if (!r.ok) throw new Error(`edit refused: HTTP ${r.status}`);
}

/** Answer once, before the interaction expires (3 s after it was used). */
async function answer(i: Interaction, reply: object): Promise<void> {
  const left = Date.parse(i.expires_at) - Date.now();
  if (left <= 0) throw new Error("too late to answer");
  const r = await fetch(`${server}/v1/bot/interactions/${i.interaction_id}/answer`, {
    method: "POST",
    headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
    body: JSON.stringify(reply),
    signal: AbortSignal.timeout(left),
  });
  if (!r.ok) throw new Error(`answer refused: HTTP ${r.status}`);
}

/** `name` from the environment, else from the file `${name}_FILE` names (or `file`),
 * which must be readable by its owner alone. Never printed. */
function secret(name: string, file: string): string {
  const value = process.env[name];
  if (value) return value.trim();
  const path = process.env[`${name}_FILE`] ?? file;
  try {
    if (process.platform !== "win32" && (statSync(path).mode & 0o077) !== 0) {
      console.error(`${path} can be read by others; run \`chmod 600 ${path}\``);
      process.exit(1);
    }
    return readFileSync(path, "utf8").trim();
  } catch {
    console.error(`set ${name}, or ${name}_FILE to a file only you can read`);
    process.exit(1);
  }
}
