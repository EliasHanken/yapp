# Design

The interface is original, premium and calm: compact spacing, neutral surfaces, clear
type hierarchy, minimal accent color, no gratuitous cards or gradients. It follows native
desktop conventions; it is not a mobile layout enlarged.

[`ui-concepts.html`](../../ui-concepts.html) is a **reference**, not a mandate or a
prototype.

## Tokens

[`tokens.json`](tokens.json) is the single source of truth. Both M0 prototypes load it
directly: GPUI via `include_str!` plus serde.
No codegen. Spacing scale: 4 / 8 / 12 / 16 / 24.

### Accessibility adjustments from the concepts

WCAG AA requires 4.5:1 for body text. In the concepts, the muted text color failed this:

| Pair | Concept | Ratio | Token | Ratio |
|---|---|---|---|---|
| Light muted on base | `#767b85` | 4.25 | `#60656f` | 5.85 |
| Light muted on hover | `#767b85` | 3.46 | `#60656f` | 4.76 |
| Dark muted on hover | `#9399a4` | 4.36 | `#a3a9b3` | 5.28 |

Ink, accent and focus ring already pass on every surface (≥ 4.75:1 text, ≥ 3:1 non-text).
The state colors (`state_*`) are unverified placeholders. Check them before using them
as text.

## Shell anatomy (M0 workload)

```
┌──────┬────────────┬──────────────────────────────────┬─────────────┐
│ rail │ sidebar    │ header: # channel · search       │ inspector   │
│ 64px │ 220px      ├──────────────────────────────────┤ (optional,  │
│      │ workspace  │ virtualized message list          │  toggled)   │
│ ws1  │ channels   │  grouped by author + 5 min        │ members     │
│ ws2  │            │  day separators                   │             │
│ +    │ status     ├──────────────────────────────────┤             │
│      │ profile    │ composer (delivery state visible) │             │
└──────┴────────────┴──────────────────────────────────┴─────────────┘
          ⌘K / Ctrl+K: search overlay (channels + local messages)
```

## Interaction rules

- Every interactive element is reachable by keyboard and has a visible focus ring.
- `⌘K` / `Ctrl+K` opens the search overlay. `⌥↑/⌥↓` (`Alt+↑/↓`) moves between channels. `⌥⇧↑/⌥⇧↓` (`Alt+Shift+↑/↓`) jumps to the previous or next channel or conversation with something unread (muted ones only for mentions).
  `⌘1…9` / `Ctrl+1…9` switches workspace. `Esc` closes the overlay and returns focus.
- Messages are grouped by author when consecutive and less than 5 minutes apart, with day
  separators.
- Delivery states are visible: _pending_ (muted, clock), _sent_ (normal), _failed_
  (danger color, with a retry action).
- Themes: light, dark and system. Honor reduced-motion (`motion.reduced_ms`).
- No constant idle animation. Render on demand.
- Every view has empty, loading, error, offline and permission-denied states. No
  misleading disabled controls in demos.

## Sound

[`sounds.md`](sounds.md): the principles, the set and its loudness targets. Listen in
[`sounds-preview.html`](sounds-preview.html); rebuild with `tools/sounds/generate.py`.
