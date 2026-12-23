// Minimal, backend-free renderer for the engine's web templates, so Playwright
// can exercise real layout/CSS/JS without running the Rust engine or touching
// any real library. It mirrors crates/engine/src/http.rs `render()`:
// `{{ t.label }}` -> locale[label] (single level), other `{{ key }}` -> "".

import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const root = join(dirname(fileURLToPath(import.meta.url)), "../..");
const webDir = join(root, "crates/engine/web");

export const locale = JSON.parse(readFileSync(join(webDir, "zh-TW.json"), "utf8"));

const TOKEN_RE = /\{\{ ([a-z_]+(?:\.[a-z_]+)?) \}\}/g;

export function renderTemplate(name, vars = {}) {
  const tpl = readFileSync(join(webDir, "templates", name), "utf8");
  return tpl.replace(TOKEN_RE, (_, key) => {
    if (key.startsWith("t.")) {
      const v = locale[key.slice(2)];
      return typeof v === "string" ? v : "";
    }
    return vars[key] ?? "";
  });
}

export const staticDir = join(webDir, "static");
