import { useEffect, useLayoutEffect, useReducer, useRef } from "react";
import { useVirtualizer, type Virtualizer } from "@tanstack/react-virtual";
import type { Message } from "./api";
import { dayLabel, layoutFor, timeLabel } from "./layout";
import type { RowCache } from "./rowCache";

const ESTIMATE = 52;

interface Props {
  cache: RowCache;
  selected: number | null;
  /// Row to reveal (search hit), with a nonce so the same row can be revealed again.
  reveal: { index: number; nonce: number } | null;
  onSelect: (localId: number) => void;
  onRetry: (localId: number) => void;
  onNearTop: () => void;
  scrollerRef: (el: HTMLDivElement | null, v: Virtualizer<HTMLDivElement, Element> | null) => void;
}

export function MessageList({ cache, selected, reveal, onSelect, onRetry, onNearTop, scrollerRef }: Props) {
  const parent = useRef<HTMLDivElement>(null);
  const atBottom = useRef(true);
  const [, rerender] = useReducer((n: number) => n + 1, 0);
  const v = useVirtualizer({
    count: cache.len,
    getScrollElement: () => parent.current,
    estimateSize: () => ESTIMATE,
    overscan: 8,
    initialOffset: () => cache.len * ESTIMATE,
    getItemKey: (i) => cache.get(i)?.localId ?? `i${i}`,
  });
  const items = v.getVirtualItems();
  const first = items[0]?.index ?? 0;
  const last = items[items.length - 1]?.index ?? 0;

  useEffect(() => scrollerRef(parent.current, v), [scrollerRef, v]);

  // Fetch rows the window needs; draw placeholders until they arrive.
  useEffect(() => {
    let live = true;
    const lo = Math.max(first - 1, 0);
    if (!cache.has(lo) || !cache.has(last)) {
      cache.ensure(lo, last + 1).then(() => live && rerender(), () => {});
    }
    if (first <= 10) onNearTop();
    return () => {
      live = false;
    };
  }, [cache, first, last, onNearTop]);

  // Follow the tail when already at the bottom.
  useLayoutEffect(() => {
    if (atBottom.current && cache.len > 0) v.scrollToIndex(cache.len - 1, { align: "end" });
  }, [cache, v]);

  useLayoutEffect(() => {
    if (reveal) v.scrollToIndex(reveal.index, { align: "center" });
  }, [reveal, v]);

  const onScroll = () => {
    const el = parent.current;
    if (el) atBottom.current = el.scrollTop + el.clientHeight >= el.scrollHeight - 48;
  };

  return (
    <div ref={parent} className="messages" onScroll={onScroll} role="list" aria-label="Messages" tabIndex={-1}>
      <div style={{ height: v.getTotalSize(), position: "relative" }}>
        {items.map((it) => {
          const row = cache.get(it.index);
          return (
            <div
              key={it.key}
              data-index={it.index}
              ref={v.measureElement}
              className="row-slot"
              style={{ transform: `translateY(${it.start}px)` }}
            >
              {row ? (
                <Row
                  row={row}
                  prev={it.index > 0 ? cache.get(it.index - 1) : undefined}
                  index={it.index}
                  count={cache.len}
                  selected={selected === row.localId}
                  onSelect={onSelect}
                  onRetry={onRetry}
                />
              ) : (
                <div className="row-placeholder" style={{ height: ESTIMATE }} />
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}

interface RowProps {
  row: Message;
  prev: Message | undefined;
  index: number;
  count: number;
  selected: boolean;
  onSelect: (localId: number) => void;
  onRetry: (localId: number) => void;
}

function Row({ row, prev, index, count, selected, onSelect, onRetry }: RowProps) {
  const { daySeparator, header } = layoutFor(prev, row);
  const time = timeLabel(row.createdAtMs);
  return (
    <>
      {daySeparator && (
        <div className="day-separator" role="separator">
          <span>{dayLabel(row.createdAtMs)}</span>
        </div>
      )}
      <div
        className={`row ${header ? "group-start" : ""} ${selected ? "selected" : ""} state-${row.state}`}
        role="listitem"
        aria-setsize={count}
        aria-posinset={index + 1}
        aria-label={`${row.authorName}, ${time}`}
        onClick={() => onSelect(row.localId)}
      >
        <div className="avatar" aria-hidden="true">
          {header ? row.authorName.slice(0, 2).toUpperCase() : null}
        </div>
        <div className="row-main">
          {header && (
            <div className="row-head">
              <span className="author">{row.authorName}</span>
              <time className="time" dateTime={new Date(row.createdAtMs).toISOString()}>
                {time}
              </time>
            </div>
          )}
          <div className="body">{row.body}</div>
          {row.state === "pending" && <div className="delivery pending">◷ Sending…</div>}
          {row.state === "failed" && (
            <div className="delivery failed">
              Not sent: {row.failReason}{" "}
              <button type="button" className="link" onClick={() => onRetry(row.localId)}>
                Retry
              </button>
            </div>
          )}
        </div>
      </div>
    </>
  );
}
