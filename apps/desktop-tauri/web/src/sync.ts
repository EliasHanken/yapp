// Small, tested pieces of the list's update logic.

export type Reveal = { channelId: string; index: number; nonce: number };

/** The reveal to apply in `channelId`, or null: a reveal never follows a channel switch. */
export function revealFor(reveal: Reveal | null, channelId: string | null): { index: number; nonce: number } | null {
  if (!reveal || channelId === null || reveal.channelId !== channelId) return null;
  return { index: reveal.index, nonce: reveal.nonce };
}

/**
 * Wrap an async task so that it never runs concurrently. A call that arrives while it runs
 * is not dropped: the task runs once more afterwards (calls during a run coalesce), so the
 * last trigger is always followed by a complete run that sees the latest state.
 */
export function singleFlight(task: () => Promise<void>): () => Promise<void> {
  let current: Promise<void> | null = null;
  let again = false;
  const loop = async () => {
    try {
      do {
        again = false;
        await task();
      } while (again);
    } finally {
      current = null;
    }
  };
  return () => {
    if (current) {
      again = true;
      return current;
    }
    current = loop();
    return current;
  };
}
