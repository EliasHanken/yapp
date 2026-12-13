import js from "@eslint/js";
import tseslint from "typescript-eslint";
import react from "eslint-plugin-react";

export default tseslint.config(
  js.configs.recommended,
  ...tseslint.configs.recommended,
  {
    files: ["web/src/**/*.{ts,tsx}"],
    plugins: { react },
    settings: { react: { version: "19" } },
    rules: {
      // Message bodies are untrusted; never render them as HTML.
      "react/no-danger": "error",
    },
  },
);
