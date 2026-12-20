// Checking that a webhook came from the YAPP server (ADR-0016 section 5), as the Rust
// SDK does (crates/yapp-bot/src/webhook.rs in the YAPP repository).
//
// `YAPP-Signature` is `v1=<hex>`, or `v1=<hex>,v1=<hex>` while the app's secret is being
// rotated: lowercase hex HMAC-SHA256, keyed with the secret's UTF-8 bytes, over
// `v1:` + `YAPP-Timestamp` + `:` + the raw body. A request is genuine when any `v1` value
// matches any secret held (compared in constant time) and its timestamp is within five
// minutes of our clock. Replays inside the window are caught by delivery id.

import { createHmac, timingSafeEqual } from "node:crypto";

/** How far a webhook's timestamp may be from our clock, either way, in seconds. */
export const REPLAY_WINDOW_S = 300;

/** `v1=<hex>` for `body` signed at `timestamp` with `secret`: what the server sends. */
export function sign(secret: string, timestamp: number, body: Buffer): string {
  const mac = createHmac("sha256", Buffer.from(secret, "utf8"));
  mac.update(`v1:${timestamp}:`);
  mac.update(body);
  return `v1=${mac.digest("hex")}`;
}

export type Verdict =
  | { ok: true }
  | { ok: false; status: 401; why: string };

/**
 * Whether a webhook is genuine. `secrets` holds the app's secret and, for a day after a
 * rotation, the previous one. `nowS` is our clock in Unix seconds.
 */
export function verify(
  timestampHeader: string | undefined,
  signatureHeader: string | undefined,
  body: Buffer,
  secrets: string[],
  nowS: number = Math.floor(Date.now() / 1000),
): Verdict {
  if (!timestampHeader || !signatureHeader) {
    return { ok: false, status: 401, why: "missing YAPP-Timestamp or YAPP-Signature" };
  }
  // Unix seconds: twelve digits last until the year 33658, and a longer one isn't read.
  if (!/^\d{1,12}$/.test(timestampHeader.trim())) {
    return { ok: false, status: 401, why: "YAPP-Timestamp isn't a Unix time" };
  }
  const timestamp = Number(timestampHeader.trim());
  if (Math.abs(nowS - timestamp) > REPLAY_WINDOW_S) {
    return { ok: false, status: 401, why: "stale timestamp" };
  }
  let matched = false;
  // Two during a rotation, room for a future scheme beside them; no more.
  for (const value of signatureHeader.split(",").slice(0, 4)) {
    const hex = value.trim().match(/^v1=([0-9a-fA-F]{64})$/)?.[1];
    if (!hex) continue;
    const given = Buffer.from(hex, "hex");
    for (const secret of secrets) {
      const expected = Buffer.from(sign(secret, timestamp, body).slice(3), "hex");
      // No early exit: every pair is compared, in constant time.
      matched = timingSafeEqual(given, expected) || matched;
    }
  }
  return matched ? { ok: true } : { ok: false, status: 401, why: "no signature matches" };
}

/** The parts of the event envelope every webhook bot reads (crates/protocol/src/events.rs). */
export type Envelope = { delivery_id: string; type: string; data: unknown };

/** The event in a verified body, or null if it isn't a JSON object with a delivery id
 * (answer those 400). */
export function parseEvent(body: Buffer): Envelope | null {
  let event: unknown;
  try {
    event = JSON.parse(body.toString("utf8"));
  } catch {
    return null;
  }
  if (typeof event !== "object" || event === null || Array.isArray(event)) return null;
  return typeof (event as { delivery_id?: unknown }).delivery_id === "string" ? (event as Envelope) : null;
}

/** Delivery ids handled in the last ten minutes: delivery is at least once. */
export class Seen {
  #ids = new Map<string, number>();
  #keepMs: number;
  constructor(keepMs = 10 * 60 * 1000) {
    this.#keepMs = keepMs;
  }

  /** True the first time `id` is offered while remembered. */
  firstTime(id: string, nowMs: number = Date.now()): boolean {
    for (const [old, at] of this.#ids) {
      if (nowMs - at < this.#keepMs) break; // Insertion order is age order.
      this.#ids.delete(old);
    }
    if (this.#ids.has(id)) return false;
    this.#ids.set(id, nowMs);
    return true;
  }

  /** Forget `id`, so a retry after a failed handler runs it. */
  forget(id: string): void {
    this.#ids.delete(id);
  }
}
