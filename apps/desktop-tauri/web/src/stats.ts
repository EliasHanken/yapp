// Nearest-rank percentiles, the same definition as yapp-bench and yapp-gpui.
export function summarize(prefix: string, samples: number[]): Record<string, number> {
  if (samples.length === 0) return {};
  const s = [...samples].sort((a, b) => a - b);
  const rank = (p: number) => s[Math.min(Math.max(Math.ceil((p / 100) * s.length), 1), s.length) - 1];
  return {
    [`${prefix}n`]: s.length,
    [`${prefix}p50_ms`]: rank(50),
    [`${prefix}p95_ms`]: rank(95),
    [`${prefix}p99_ms`]: rank(99),
    [`${prefix}max_ms`]: s[s.length - 1],
    [`${prefix}over_16_7`]: s.filter((x) => x > 16.7).length,
    [`${prefix}over_33_4`]: s.filter((x) => x > 33.4).length,
  };
}
