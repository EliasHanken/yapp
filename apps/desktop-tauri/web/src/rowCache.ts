// Row windows fetched over IPC in 128-row chunks and cached per channel view.
import { api, type Message } from "./api";

export const CHUNK = 128;
const MAX_CHUNKS = 64;

export class RowCache {
  private chunks = new Map<number, Message[]>();
  private inflight = new Map<number, Promise<void>>();

  constructor(
    readonly channelId: string,
    readonly len: number,
  ) {}

  get(i: number): Message | undefined {
    return this.chunks.get(Math.floor(i / CHUNK))?.[i % CHUNK];
  }

  has(i: number): boolean {
    return this.chunks.has(Math.floor(i / CHUNK));
  }

  /// Fetch every chunk overlapping [start, end) that isn't cached yet.
  ensure(start: number, end: number): Promise<void> {
    const jobs: Promise<void>[] = [];
    const last = Math.min(end, this.len) - 1;
    for (let c = Math.floor(Math.max(start, 0) / CHUNK); c <= Math.floor(last / CHUNK); c++) {
      if (this.chunks.has(c)) continue;
      let job = this.inflight.get(c);
      if (!job) {
        job = api.channelRows(this.channelId, c * CHUNK, (c + 1) * CHUNK).then((rows) => {
          if (this.chunks.size >= MAX_CHUNKS) this.chunks.clear();
          this.chunks.set(c, rows);
          this.inflight.delete(c);
        });
        this.inflight.set(c, job);
      }
      jobs.push(job);
    }
    return Promise.all(jobs).then(() => undefined);
  }

  /// A cache for a grown index that keeps chunks before `from` (rows only change at
  /// the tail: new messages, pending rows becoming sent).
  extend(len: number, from: number): RowCache {
    const next = new RowCache(this.channelId, len);
    for (const [c, rows] of this.chunks) if ((c + 1) * CHUNK <= from) next.chunks.set(c, rows);
    return next;
  }
}
