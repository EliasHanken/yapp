// Typed wrappers over the Tauri commands (src-tauri/src/commands.rs).
import { invoke } from "@tauri-apps/api/core";

export type Connection =
  | { kind: "connecting" }
  | { kind: "online" }
  | { kind: "offline"; retryInMs: number }
  | { kind: "authExpired" };

export type Status =
  | { state: "loading" }
  | { state: "ready" }
  | { state: "signed_out"; server: string }
  | { state: "error"; detail: string };

export interface AppState {
  status: Status;
  fixture: boolean;
  bench: "scroll" | "switch" | null;
  userName: string | null;
  connection: Connection | null;
}

export interface Channel {
  id: string;
  name: string;
  kind: string;
  latestSeq: number;
}

export interface Workspace {
  id: string;
  name: string;
  channels: Channel[];
}

export interface Message {
  localId: number;
  seq: number | null;
  authorId: string;
  authorName: string;
  body: string;
  createdAtMs: number;
  state: "pending" | "sent" | "failed";
  failReason: string | null;
}

export interface SearchHit {
  channelId: string;
  localId: number;
  snippet: string;
}

export type ClientEvent =
  | { type: "messagesChanged"; channelId: string }
  | { type: "channelsChanged" }
  | { type: "connection"; connection: Connection }
  | { type: "lagged" };

export const api = {
  appState: () => invoke<AppState>("app_state"),
  workspaces: () => invoke<Workspace[]>("workspaces"),
  channelOpen: (channelId: string) => invoke<{ len: number }>("channel_open", { channelId }),
  channelRows: (channelId: string, start: number, end: number) =>
    invoke<Message[]>("channel_rows", { channelId, start, end }),
  positionOf: (channelId: string, localId: number) =>
    invoke<number | null>("position_of", { channelId, localId }),
  sendMessage: (channelId: string, body: string) => invoke<void>("send_message", { channelId, body }),
  retry: (localId: number) => invoke<void>("retry", { localId }),
  loadOlder: (channelId: string) => invoke<number>("load_older", { channelId }),
  search: (query: string) => invoke<SearchHit[]>("search", { query }),
  benchReport: (report: Record<string, number>) => invoke<void>("bench_report", { report }),
  mark: (name: "first_frame" | "interactive", agoMs: number) => invoke<void>("mark", { name, agoMs }),
};

/// Resolves after the next frame has painted: `painted` is a timestamp just after the
/// frame that follows the current commit (rAF runs before paint; a message posted from
/// it runs after), `nextFrame` the following rAF callback (a conservative bound).
export function afterPaint(): Promise<{ painted: number; nextFrame: number }> {
  return new Promise((resolve) => {
    requestAnimationFrame(() => {
      const ch = new MessageChannel();
      ch.port1.onmessage = () => {
        const painted = performance.now();
        requestAnimationFrame(() => resolve({ painted, nextFrame: performance.now() }));
      };
      ch.port2.postMessage(0);
    });
  });
}
