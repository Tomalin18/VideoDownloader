// Git "changed lines" helper for the hard-coded-style lint, extracted so it can
// be unit-tested in an isolated temp repo (PR #61 QA P3.1).

import { execSync } from "node:child_process";

// Parse `git diff --unified=0` output into a Map<path, Set<lineNo>> of the
// new-file lines each file adds or changes. Attribution is by the `+++ b/path`
// header, so a single whole-tree diff keeps rename pairing intact (per-file
// pathspec diffs would defeat `-M`).
export function parseDiffByFile(diffText) {
  const map = new Map();
  let current = null;
  for (const line of diffText.split("\n")) {
    if (line.startsWith("+++ ")) {
      const raw = line.slice(4).trim();
      current = raw === "/dev/null" ? null : raw.replace(/^b\//, "");
      if (current && !map.has(current)) map.set(current, new Set());
      continue;
    }
    if (!current) continue;
    const m = line.match(/^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@/);
    if (!m) continue;
    const start = Number(m[1]);
    const count = m[2] === undefined ? 1 : Number(m[2]);
    for (let n = start; n < start + count; n++) map.get(current).add(n);
  }
  return map;
}

// Single-file convenience over parseDiffByFile, kept for the parser unit test.
export function parseAddedLines(diffText) {
  const byFile = parseDiffByFile(`+++ b/x\n${diffText}`);
  return byFile.get("x") ?? new Set();
}

// One whole-tree diff for all `pathspecs`, so renames pair correctly. Returns a
// Map<path, Set<lineNo>>, or null when `base` is falsy (report-only mode).
//
//   --ignore-all-space (-w): re-indenting a pre-existing violation is not a
//     "changed" line, so moving code does not turn an old finding into a new
//     error.
//   -M: detect renames, so a file renamed into the web dirs keeps its history
//     instead of every line counting as freshly added.
export function changedLinesByFile(base, cwd, pathspecs = []) {
  if (!base) return null;
  const specs = pathspecs.map((p) => `"${p}"`).join(" ");
  let out;
  try {
    out = execSync(
      `git diff --unified=0 --ignore-all-space -M ${base}...HEAD${specs ? ` -- ${specs}` : ""}`,
      { cwd, encoding: "utf8" },
    );
  } catch {
    return new Map();
  }
  return parseDiffByFile(out);
}
