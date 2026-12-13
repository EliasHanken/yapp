import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { listen } from "@tauri-apps/api/event";
import type { Virtualizer } from "@tanstack/react-virtual";
import { afterPaint, api, type AppState, type ClientEvent, type Connection, type Workspace } from "./api";
import { Composer } from "./Composer";
import { MessageList } from "./MessageList";
import { CHUNK, RowCache } from "./rowCache";
import { Search } from "./Search";
import { summarize } from "./stats";
import { type Reveal, revealFor, singleFlight } from "./sync";

const SCROLL_PX_PER_S = 3000;
const SCROLL_SECONDS = 20;
const SWITCH_CHANNELS = 10;
const SWITCHES = 200;
const TAIL_REMEASURE = 50;
const isMac = navigator.platform.toLowerCase().includes("mac");

/// Index the channel and fetch its newest rows before showing it, so the first frame of
/// a switch shows messages rather than placeholders.
async function openChannel(id: string): Promise<RowCache> {
  const { len } = await api.channelOpen(id);
  const cache = new RowCache(id, len);
  await cache.ensure(Math.max(len - CHUNK, 0), len);
  return cache;
}

export function App() {
  const [app, setApp] = useState<AppState | null>(null);
  const [connection, setConnection] = useState<Connection | null>(null);
  const [workspaces, setWorkspaces] = useState<Workspace[]>([]);
  const [wsIx, setWsIx] = useState(0);
  const [cache, setCache] = useState<RowCache | null>(null);
  const [listError, setListError] = useState<string | null>(null);
  const [selected, setSelected] = useState<number | null>(null);
  // Tied to its channel: a reveal never follows a switch (it would leave the tail).
  const [reveal, setReveal] = useState<Reveal | null>(null);
  const [searchOpen, setSearchOpen] = useState(false);
  const [inspector, setInspector] = useState(true);
  const [composerError, setComposerError] = useState<string | null>(null);
  const [announce, setAnnounce] = useState("");
  const composer = useRef<HTMLTextAreaElement>(null);
  const scroller = useRef<{ el: HTMLDivElement | null; v: Virtualizer<HTMLDivElement, Element> | null }>({ el: null, v: null });
  const cacheRef = useRef<RowCache | null>(null);
  cacheRef.current = cache;
  const started = useRef(false);
  const loadingOlder = useRef(false);
  const historyComplete = useRef(new Set<string>());

  const channelId = cache?.channelId ?? null;
  const channels = workspaces[wsIx]?.channels ?? [];
  const current = workspaces.flatMap((w) => w.channels).find((c) => c.id === channelId);

  const show = useCallback(
    (next: RowCache) => {
      const ws = workspaces.findIndex((w) => w.channels.some((c) => c.id === next.channelId));
      flushSync(() => {
        if (ws >= 0) setWsIx(ws);
        setCache(next);
        setSelected(null);
        setReveal(null); // opening a channel lands on the newest messages; search reveals after
        setListError(null);
      });
    },
    [workspaces],
  );

  const select = useCallback(
    async (id: string) => {
      try {
        show(await openChannel(id));
      } catch (e) {
        setCache(null);
        setListError(`Could not open this channel: ${e}`);
      }
    },
    [show],
  );

  // One refresh at a time; a trigger during a refresh causes one more full refresh, so
  // the newest length is never lost to two overlapping refreshes.
  const refreshOnce = useCallback(async () => {
    const old = cacheRef.current;
    if (!old) return;
    const switched = () => cacheRef.current?.channelId !== old.channelId;
    const { len } = await api.channelOpen(old.channelId);
    const oldFirst = old.get(0)?.localId;
    const prepended =
      len > old.len && oldFirst !== undefined ? ((await api.positionOf(old.channelId, oldFirst)) ?? 0) : 0;
    if (switched()) return;
    if (prepended > 0) {
      const first = scroller.current.v?.getVirtualItems()[0]?.index ?? 0;
      setCache(new RowCache(old.channelId, len));
      setReveal({ channelId: old.channelId, index: first + prepended, nonce: Date.now() });
      return;
    }
    const next = old.extend(len, Math.max(old.len - TAIL_REMEASURE, 0));
    await next.ensure(len - 1, len);
    if (switched()) return;
    setCache(next);
    const newest = next.get(len - 1);
    if (len > old.len && newest && newest.state === "sent") setAnnounce(`${newest.authorName}: ${newest.body.slice(0, 200)}`);
  }, []);
  const refreshCurrent = useMemo(() => singleFlight(refreshOnce), [refreshOnce]);
  const listReveal = useMemo(() => revealFor(reveal, channelId), [reveal, channelId]);

  const loadOlder = useCallback(async () => {
    const c = cacheRef.current;
    if (!c || loadingOlder.current || historyComplete.current.has(c.channelId) || connection?.kind !== "online") return;
    loadingOlder.current = true;
    try {
      if ((await api.loadOlder(c.channelId)) === 0) historyComplete.current.add(c.channelId);
      else await refreshCurrent();
    } catch {
      /* logged by the core; retried on the next scroll to the top */
    } finally {
      loadingOlder.current = false;
    }
  }, [connection, refreshCurrent]);

  // App state, workspaces and the first channel; then `interactive` and benches.
  const refreshApp = useCallback(async () => {
    const s = await api.appState();
    setApp(s);
    setConnection(s.connection);
    if (s.status.state !== "ready" || started.current) return;
    started.current = true;
    const ws = await api.workspaces();
    setWorkspaces(ws);
    const all = ws.flatMap((w, i) => w.channels.map((c) => ({ c, i })));
    const first = all.find(({ c }) => c.name === "general") ?? all[0];
    if (first) {
      const c = await openChannel(first.c.id);
      flushSync(() => {
        setWsIx(first.i);
        setCache(c);
      });
    }
    composer.current?.focus();
    const { painted } = await afterPaint();
    await api.mark("interactive", performance.now() - painted);
    if (s.bench === "scroll") runScrollBench();
    if (s.bench === "switch") runSwitchBench(ws);
  }, []);

  const runScrollBench = () => {
    const el = scroller.current.el;
    if (!el) return;
    const startIndex = scroller.current.v?.getVirtualItems()[0]?.index ?? 0;
    const start = performance.now();
    let last = start;
    let scrolled = 0;
    let blankFrames = 0;
    const intervals: number[] = [];
    const tick = () => {
      const now = performance.now();
      const dt = now - last;
      intervals.push(dt);
      // Rows arrive asynchronously over IPC; a frame showing a placeholder is smooth but
      // blank. GPUI fetches rows synchronously in render, so it has none (ADR-0008 parity).
      const visible = scroller.current.v?.getVirtualItems() ?? [];
      if (visible.some((it) => !cacheRef.current?.get(it.index))) blankFrames++;
      const dist = (SCROLL_PX_PER_S * dt) / 1000;
      el.scrollTop -= dist;
      scrolled += dist;
      last = now;
      if ((now - start) / 1000 < SCROLL_SECONDS) {
        requestAnimationFrame(tick);
        return;
      }
      const endIndex = scroller.current.v?.getVirtualItems()[0]?.index ?? 0;
      api.benchReport({
        ...summarize("frame_", intervals),
        scrolled_px: scrolled,
        blank_frames: blankFrames,
        rows_passed: Math.max(startIndex - endIndex, 0),
        duration_s: (now - start) / 1000,
      });
    };
    requestAnimationFrame(tick);
  };

  const runSwitchBench = async (ws: Workspace[]) => {
    const targets = ws.flatMap((w) => w.channels).filter((c) => c.latestSeq > 0).slice(0, SWITCH_CHANNELS).map((c) => c.id);
    if (targets.length < SWITCH_CHANNELS) return;
    const painted: number[] = [];
    const nextFrame: number[] = [];
    for (let i = 0; i < SWITCHES; i++) {
      const target = targets[(i + 1) % targets.length];
      const t0 = performance.now();
      const c = await openChannel(target);
      flushSync(() => setCache(c));
      const t = await afterPaint();
      painted.push(t.painted - t0);
      nextFrame.push(t.nextFrame - t0);
    }
    await api.benchReport({ ...summarize("painted_", painted), ...summarize("next_frame_", nextFrame), channels: targets.length });
  };

  useEffect(() => {
    const unlisten = [
      listen("app-state-changed", () => refreshApp()),
      listen<ClientEvent>("client-event", ({ payload }) => {
        if (payload.type === "connection") setConnection(payload.connection);
        else if (payload.type === "messagesChanged") {
          if (payload.channelId === cacheRef.current?.channelId) refreshCurrent();
        } else {
          api.workspaces().then(setWorkspaces);
          refreshCurrent();
        }
      }),
    ];
    refreshApp();
    return () => unlisten.forEach((u) => u.then((f) => f()));
  }, [refreshApp, refreshCurrent]);

  const step = (delta: number) => {
    if (!channels.length) return;
    const cur = Math.max(channels.findIndex((c) => c.id === channelId), 0);
    select(channels[(cur + delta + channels.length) % channels.length].id);
  };

  // Keyboard map (docs/design/README.md).
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const mod = isMac ? e.metaKey : e.ctrlKey;
      if (mod && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setSearchOpen((o) => !o);
      } else if (e.altKey && (e.key === "ArrowUp" || e.key === "ArrowDown")) {
        e.preventDefault();
        step(e.key === "ArrowUp" ? -1 : 1);
      } else if (mod && /^[1-9]$/.test(e.key)) {
        const i = Number(e.key) - 1;
        const first = workspaces[i]?.channels[0];
        if (first && i !== wsIx) {
          e.preventDefault();
          select(first.id);
        }
      } else if (mod && e.key.toLowerCase() === "i") {
        e.preventDefault();
        setInspector((x) => !x);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  const closeSearch = () => {
    setSearchOpen(false);
    composer.current?.focus();
  };

  const scrollerRef = useCallback((el: HTMLDivElement | null, v: Virtualizer<HTMLDivElement, Element> | null) => {
    scroller.current = { el, v };
  }, []);

  if (!app || app.status.state === "loading") return <Centered text="Opening cache…" />;
  if (app.status.state === "signed_out")
    return <Centered text={`Not signed in to ${app.status.server}. Run \`yapp-cli login\`, then reopen YAPP.`} />;
  if (app.status.state === "error") return <Centered text={app.status.detail} />;

  const status = app.fixture
    ? { text: "Offline fixture", cls: "" }
    : connection?.kind === "online"
      ? { text: "Online", cls: "" }
      : connection?.kind === "offline"
        ? { text: `Offline · retrying in ${Math.ceil(connection.retryInMs / 1000)} s`, cls: "warning" }
        : connection?.kind === "authExpired"
          ? { text: "Session expired", cls: "danger" }
          : { text: "Connecting…", cls: "" };
  const banner = app.fixture
    ? "Offline fixture: nothing is sent; new messages stay pending."
    : connection?.kind === "offline"
      ? "You're offline. Showing cached messages; sends will go out when reconnected."
      : connection?.kind === "authExpired"
        ? "Your session expired. Run `yapp-cli login` and reopen YAPP."
        : null;

  return (
    <div className="app">
      <nav className="rail" aria-label="Workspaces">
        {workspaces.map((w, i) => (
          <button
            key={w.id}
            type="button"
            className={`ws ${i === wsIx ? "active" : ""}`}
            aria-label={`Workspace ${w.name}`}
            aria-current={i === wsIx}
            onClick={() => w.channels[0] && i !== wsIx && select(w.channels[0].id)}
          >
            {w.name.split(/\s+/).map((p) => p[0]).slice(0, 2).join("")}
          </button>
        ))}
      </nav>
      <aside className="sidebar">
        <div className="sidebar-head">{workspaces[wsIx]?.name}</div>
        <ul className="channels" aria-label="Channels">
          {channels.map((c) => (
            <li key={c.id}>
              <button
                type="button"
                className={`channel ${c.id === channelId ? "active" : ""}`}
                aria-current={c.id === channelId}
                onClick={() => select(c.id)}
              >
                # {c.name}
              </button>
            </li>
          ))}
        </ul>
        <div className="me">
          <div className="me-name">{app.userName}</div>
          <div className={`me-status ${status.cls}`}>{status.text}</div>
        </div>
      </aside>
      <main className="main">
        <header className="channel-header">
          <h1># {current?.name}</h1>
          <span className="count">{cache?.len ?? 0} cached messages</span>
          <span className="spacer" />
          <button type="button" className="search-button" onClick={() => setSearchOpen(true)}>
            Search {isMac ? "⌘K" : "Ctrl+K"}
          </button>
        </header>
        {banner && (
          <div className="banner" role="status">
            {banner}
          </div>
        )}
        {listError ? (
          <Centered text={listError} />
        ) : !cache ? (
          <Centered text="No channel selected" />
        ) : cache.len === 0 ? (
          <Centered text={`No messages in #${current?.name ?? ""} yet`} />
        ) : (
          <MessageList
            key={cache.channelId}
            cache={cache}
            selected={selected}
            reveal={listReveal}
            onSelect={setSelected}
            onRetry={(id) => api.retry(id).then(refreshCurrent, (e) => setComposerError(`Retry failed: ${e}`))}
            onNearTop={loadOlder}
            scrollerRef={scrollerRef}
          />
        )}
        <Composer
          ref={composer}
          disabled={!cache}
          error={composerError}
          onSend={async (text) => {
            if (!channelId) return false;
            try {
              await api.sendMessage(channelId, text);
              setComposerError(null);
              return true;
            } catch (e) {
              setComposerError(`Can't send: ${e}`);
              return false;
            }
          }}
        />
        <div className="sr-only" role="log" aria-live="polite">
          {announce}
        </div>
      </main>
      {inspector && (
        <aside className="inspector" aria-label="Channel details">
          <div className="sidebar-head">Details</div>
          <dl>
            {current && (
              <>
                <dt>Channel</dt>
                <dd># {current.name}</dd>
                <dt>Type</dt>
                <dd>{current.kind}</dd>
                <dt>Newest message</dt>
                <dd>#{current.latestSeq}</dd>
                <dt>Cached</dt>
                <dd>{cache?.len ?? 0} messages</dd>
              </>
            )}
            <dt>Members</dt>
            <dd>Member lists are not in the M0 protocol</dd>
          </dl>
        </aside>
      )}
      {searchOpen && (
        <Search
          workspaces={workspaces}
          onDismiss={closeSearch}
          onOpen={async (id, localId) => {
            closeSearch();
            await select(id);
            if (localId !== null) {
              const ix = await api.positionOf(id, localId);
              if (ix !== null) {
                setSelected(localId);
                setReveal({ channelId: id, index: ix, nonce: Date.now() });
              }
            }
          }}
        />
      )}
    </div>
  );
}

function Centered({ text }: { text: string }) {
  return <div className="centered">{text}</div>;
}
