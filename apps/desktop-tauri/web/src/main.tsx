import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { afterPaint, api } from "./api";
import { App } from "./App";
import { installTheme } from "./theme";
import "./styles.css";

installTheme();
const root = document.getElementById("root");
if (root) {
  createRoot(root).render(
    <StrictMode>
      <App />
    </StrictMode>,
  );
  // First painted frame of page content (the native window may show a blank frame earlier).
  afterPaint().then(({ painted }) => api.mark("first_frame", performance.now() - painted));
}
