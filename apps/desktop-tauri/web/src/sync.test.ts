import { describe, expect, it } from "vitest";
import { revealFor, singleFlight } from "./sync";

describe("revealFor", () => {
  it("applies a reveal only to the channel it was made for", () => {
    const r = { channelId: "a", index: 500, nonce: 1 };
    expect(revealFor(r, "a")).toEqual({ index: 500, nonce: 1 });
    // Switching to another channel must not inherit the old reveal (it would leave the
    // newest messages and stop following the tail).
    expect(revealFor(r, "b")).toBeNull();
    expect(revealFor(null, "a")).toBeNull();
    expect(revealFor(r, null)).toBeNull();
  });
});

describe("singleFlight", () => {
  it("never runs concurrently and reruns once if triggered while running", async () => {
    let running = 0;
    let maxRunning = 0;
    let runs = 0;
    const gates: Array<() => void> = [];
    const run = singleFlight(async () => {
      running++;
      maxRunning = Math.max(maxRunning, running);
      runs++;
      await new Promise<void>((resolve) => gates.push(resolve));
      running--;
    });
    const a = run();
    const b = run(); // arrives during the first run: must not be dropped
    const c = run(); // coalesces with b
    expect(runs).toBe(1);
    gates.shift()!();
    await Promise.resolve();
    await new Promise((r) => setTimeout(r, 0));
    expect(runs).toBe(2); // the rerun saw the latest state
    gates.shift()!();
    await Promise.all([a, b, c]);
    expect(maxRunning).toBe(1);
    expect(runs).toBe(2);
  });
});
