// docs/design/tokens.json is the single source of truth; it becomes CSS variables.
import tokens from "../../../../docs/design/tokens.json";

type Palette = typeof tokens.color.light;

function apply(palette: Palette) {
  const s = document.documentElement.style;
  for (const [k, v] of Object.entries(palette)) s.setProperty(`--${k.replace(/_/g, "-")}`, v);
}

export function installTheme() {
  const s = document.documentElement.style;
  for (const [k, v] of Object.entries(tokens.space)) s.setProperty(`--space-${k}`, `${v}px`);
  for (const [k, v] of Object.entries(tokens.radius)) s.setProperty(`--radius-${k}`, `${v}px`);
  for (const [k, v] of Object.entries(tokens.font.size)) s.setProperty(`--font-${k}`, `${v}px`);
  for (const [k, v] of Object.entries(tokens.layout)) s.setProperty(`--${k.replace(/_/g, "-")}`, `${v}px`);
  s.setProperty("--font-ui", tokens.font.family_ui.join(", "));
  s.setProperty("--line-body", String(tokens.font.line_height.body));
  const reduced = window.matchMedia("(prefers-reduced-motion: reduce)");
  const motion = () =>
    s.setProperty("--motion-fast", `${reduced.matches ? tokens.motion.reduced_ms : tokens.motion.fast_ms}ms`);
  motion();
  reduced.addEventListener("change", motion);
  const dark = window.matchMedia("(prefers-color-scheme: dark)");
  const scheme = () => apply(dark.matches ? tokens.color.dark : tokens.color.light);
  scheme();
  dark.addEventListener("change", scheme);
}
