import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import { fileURLToPath } from "node:url";

const repoRoot = fileURLToPath(new URL("../..", import.meta.url));

// The page lives in web/; tokens come from docs/design/tokens.json at the repo root.
export default defineConfig({
  root: "web",
  plugins: [react()],
  clearScreen: false,
  build: { outDir: "../dist", emptyOutDir: true, target: "safari16" },
  server: {
    port: 1420,
    strictPort: true,
    host: false,
    fs: { allow: [repoRoot] },
    watch: { ignored: ["**/src-tauri/**"] },
  },
  test: { root: "." },
});
