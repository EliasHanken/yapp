// Pure presentation rules shared with the GPUI prototype (message_list.rs, search.rs).
import type { Message } from "./api";

export const GROUP_GAP_MS = 5 * 60 * 1000;

const dayFmt = new Intl.DateTimeFormat(undefined, {
  weekday: "long",
  day: "numeric",
  month: "long",
  year: "numeric",
});
const timeFmt = new Intl.DateTimeFormat(undefined, { hour: "2-digit", minute: "2-digit", hour12: false });

function dayKey(ms: number, timeZone?: string): string {
  return new Date(ms).toLocaleDateString("en-CA", { timeZone });
}

export const dayLabel = (ms: number) => dayFmt.format(new Date(ms));
export const timeLabel = (ms: number) => timeFmt.format(new Date(ms));

export interface RowLayout {
  daySeparator: boolean;
  header: boolean;
}

/// Group consecutive messages by one author less than 5 minutes apart; a new day always
/// starts a group. `timeZone` is for tests (default: the system zone).
export function layoutFor(prev: Message | undefined, row: Message, timeZone?: string): RowLayout {
  const daySeparator = !prev || dayKey(prev.createdAtMs, timeZone) !== dayKey(row.createdAtMs, timeZone);
  const header =
    daySeparator ||
    !prev ||
    prev.authorId !== row.authorId ||
    row.createdAtMs - prev.createdAtMs >= GROUP_GAP_MS;
  return { daySeparator, header };
}

/// FTS snippet (match wrapped in `[` `]`) → text parts; only the first range is marked.
export function parseSnippet(snippet: string): { before: string; match: string; after: string } {
  const open = snippet.indexOf("[");
  const close = open >= 0 ? snippet.indexOf("]", open + 1) : -1;
  if (open < 0 || close < 0) return { before: snippet, match: "", after: "" };
  return {
    before: snippet.slice(0, open),
    match: snippet.slice(open + 1, close),
    after: snippet.slice(close + 1),
  };
}
