import { useEffect, useRef, useState } from "react";
import { api, type SearchHit, type Workspace } from "./api";
import { parseSnippet } from "./layout";

export const MIN_QUERY_CHARS = 3;
const MAX_CHANNELS = 8;

type Hit =
  | { kind: "channel"; channelId: string; name: string; workspace: string }
  | { kind: "message"; channelId: string; name: string; localId: number; snippet: string };

interface Props {
  workspaces: Workspace[];
  onOpen: (channelId: string, localId: number | null) => void;
  onDismiss: () => void;
}

export function Search({ workspaces, onOpen, onDismiss }: Props) {
  const [query, setQuery] = useState("");
  const [hits, setHits] = useState<Hit[]>([]);
  const [selected, setSelected] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const seq = useRef(0);

  useEffect(() => {
    const q = query.trim();
    const needle = q.toLowerCase();
    const channels = workspaces.flatMap((w) => w.channels.map((c) => ({ c, w })));
    const byName: Hit[] = channels
      .filter(({ c }) => c.name.toLowerCase().includes(needle))
      .slice(0, MAX_CHANNELS)
      .map(({ c, w }) => ({ kind: "channel", channelId: c.id, name: c.name, workspace: w.name }));
    const mine = ++seq.current;
    setError(null);
    if ([...q].length < MIN_QUERY_CHARS) {
      setHits(byName);
      setSelected(0);
      return;
    }
    api.search(q).then(
      (found: SearchHit[]) => {
        if (mine !== seq.current) return; // a newer query won
        const names = new Map(channels.map(({ c }) => [c.id, c.name]));
        setHits([
          ...byName,
          ...found.flatMap((h): Hit[] => {
            const name = names.get(h.channelId);
            return name ? [{ kind: "message", channelId: h.channelId, name, localId: h.localId, snippet: h.snippet }] : [];
          }),
        ]);
        setSelected(0);
      },
      (e) => mine === seq.current && setError(`Search failed: ${e}`),
    );
  }, [query, workspaces]);

  const open = (h: Hit | undefined) => h && onOpen(h.channelId, h.kind === "message" ? h.localId : null);
  const hint = error
    ? error
    : hits.length === 0
      ? [...query.trim()].length < MIN_QUERY_CHARS
        ? `Type at least ${MIN_QUERY_CHARS} characters to search messages`
        : "No matches in cached messages"
      : null;

  return (
    <div className="scrim" onMouseDown={onDismiss}>
      <div className="search" role="dialog" aria-modal="true" aria-label="Search" onMouseDown={(e) => e.stopPropagation()}>
        <input
          autoFocus
          className="search-input"
          aria-label="Search channels and messages"
          placeholder="Search channels and messages"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape") onDismiss();
            else if (e.key === "ArrowDown") {
              e.preventDefault();
              setSelected((s) => (hits.length ? (s + 1) % hits.length : 0));
            } else if (e.key === "ArrowUp") {
              e.preventDefault();
              setSelected((s) => (hits.length ? (s + hits.length - 1) % hits.length : 0));
            } else if (e.key === "Enter" && !e.nativeEvent.isComposing) open(hits[selected]);
          }}
        />
        <div className="search-results" role="listbox" aria-label="Results">
          {hits.map((h, i) => {
            const s = h.kind === "message" ? parseSnippet(h.snippet.replace(/\n/g, " ")) : null;
            return (
              <div
                key={h.kind === "message" ? `m${h.localId}` : `c${h.channelId}`}
                role="option"
                aria-selected={i === selected}
                className={`hit ${i === selected ? "selected" : ""}`}
                onClick={() => open(h)}
              >
                <div className="hit-title"># {h.name}</div>
                <div className="hit-detail">
                  {h.kind === "channel" ? (
                    h.workspace
                  ) : (
                    <>
                      {s?.before}
                      <mark>{s?.match}</mark>
                      {s?.after}
                    </>
                  )}
                </div>
              </div>
            );
          })}
          {hint && <div className="search-hint">{hint}</div>}
        </div>
      </div>
    </div>
  );
}
