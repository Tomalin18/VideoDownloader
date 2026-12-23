// Shared, dependency-free recursive file walker for the UI guard CLIs. Using a
// glob of the web-surface directories (not a hand-maintained filename list)
// ensures a NEW front-end file is scanned automatically — a file the path
// filter would otherwise trigger the job for while scanning nothing (a false
// green). See PR #61 QA P2.

import { readdirSync } from "node:fs";
import { join } from "node:path";

const PRUNE = new Set(["node_modules", "target", ".git", "gen"]);

// Recursively collect files under `dir` for which keep(absolutePath) is true.
export function walk(dir, keep, out = []) {
  let entries;
  try {
    entries = readdirSync(dir, { withFileTypes: true });
  } catch {
    return out; // missing directory -> nothing
  }
  for (const e of entries.sort((a, b) => a.name.localeCompare(b.name))) {
    if (e.name.startsWith(".") && e.name !== ".") continue;
    const p = join(dir, e.name);
    if (e.isDirectory()) {
      if (!PRUNE.has(e.name)) walk(p, keep, out);
    } else if (keep(p)) {
      out.push(p);
    }
  }
  return out;
}

export const hasExt = (...exts) => (p) => exts.some((x) => p.endsWith(x));
