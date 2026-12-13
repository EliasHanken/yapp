import { describe, expect, it } from "vitest";
import type { Message } from "./api";
import { GROUP_GAP_MS, layoutFor, parseSnippet } from "./layout";
import { summarize } from "./stats";

const T0 = Date.UTC(2025, 0, 6, 9, 0, 0);
const m = (authorId: string, ms: number): Message => ({
  localId: ms,
  seq: null,
  authorId,
  authorName: authorId,
  body: "b",
  createdAtMs: ms,
  state: "sent",
  failReason: null,
});

describe("layoutFor", () => {
  it("groups by author within five minutes and separates days", () => {
    expect(layoutFor(undefined, m("a", T0), "UTC")).toEqual({ daySeparator: true, header: true });
    expect(layoutFor(m("a", T0), m("a", T0 + GROUP_GAP_MS - 1), "UTC")).toEqual({ daySeparator: false, header: false });
    expect(layoutFor(m("a", T0), m("a", T0 + GROUP_GAP_MS), "UTC").header).toBe(true);
    expect(layoutFor(m("a", T0), m("b", T0 + 1000), "UTC").header).toBe(true);
    expect(layoutFor(m("a", T0), m("a", T0 + 15 * 3_600_000), "UTC")).toEqual({ daySeparator: true, header: true });
  });
});

describe("parseSnippet", () => {
  it("splits on the first marked range", () => {
    expect(parseSnippet("ab [cd] ef")).toEqual({ before: "ab ", match: "cd", after: " ef" });
    expect(parseSnippet("…今日は[良い天]気")).toEqual({ before: "…今日は", match: "良い天", after: "気" });
    expect(parseSnippet("open [only")).toEqual({ before: "open [only", match: "", after: "" });
  });
});

describe("summarize", () => {
  it("uses nearest-rank percentiles like the Rust tools", () => {
    const s = summarize("frame_", Array.from({ length: 100 }, (_, i) => i + 1));
    expect([s.frame_n, s.frame_p50_ms, s.frame_p95_ms, s.frame_p99_ms, s.frame_max_ms]).toEqual([100, 50, 95, 99, 100]);
    expect([s.frame_over_16_7, s.frame_over_33_4]).toEqual([84, 67]);
    expect(summarize("x_", [])).toEqual({});
  });
});
