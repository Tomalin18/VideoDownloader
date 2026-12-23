#!/usr/bin/env node
// Front-end rules 1 & 4: no raw colours / inline styles, and no ad-hoc
// size/spacing/radius numbers in the web stylesheets and templates.
//
//   node tools/check-hardcoded-style.mjs [--base <ref>] [--all-errors] [--baseline]
//
// Severity policy (see tools/ui/style-rules.mjs and docs/ui-guards.md):
//   * color / inline-style  -> ERROR, but only fails on lines this branch
//                              added or changed (git diff against --base).
//                              Pre-existing ones are listed as the baseline.
//   * font-size / spacing /  -> WARNING only, always just reported (no token
//     radius                    scale exists yet; we do not invent one here).
//
// Flags:
//   --base <ref>   diff base for "changed lines" (default: origin/main, HEAD~1,
//                  then report-only if neither resolves).
//   --all-errors   fail on every error finding regardless of diff (used by the
//                  mutation self-test and for a full local sweep).
//   --baseline     print the complete baseline inventory and exit 0 (used to
//                  regenerate docs/ui-style-baseline.md).

import { readFileSync, existsSync } from "node:fs";
import { execSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { dirname, join, extname, relative } from "node:path";
import { classifyLine, ERROR_KINDS } from "./ui/style-rules.mjs";
import { walk, hasExt } from "./ui/files.mjs";
import { changedLinesByFile } from "./ui/git-diff.mjs";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const argv = process.argv.slice(2);
const flag = (name) => argv.includes(name);
const opt = (name) => {
  const i = argv.indexOf(name);
  return i !== -1 ? argv[i + 1] : undefined;
};

// Glob every .css / .html under the two web surfaces, so a newly added file is
// scanned automatically (PR #61 QA P2) rather than silently skipped.
const WEB_DIRS = ["crates/engine/web", "apps/host/ui"];
const isStyleFile = hasExt(".css", ".html", ".htm");
const TARGETS = WEB_DIRS.flatMap((d) => walk(join(root, d), isStyleFile))
  .map((p) => relative(root, p))
  .sort();

// --- changed-line map (git diff) ----------------------------------------
function resolveRef(ref) {
  try {
    execSync(`git rev-parse --verify --quiet ${ref}`, { cwd: root, stdio: "ignore" });
    return true;
  } catch {
    return false;
  }
}

function pickBase() {
  const explicit = opt("--base");
  if (explicit) return resolveRef(explicit) ? explicit : null;
  for (const c of ["origin/main", "main", "HEAD~1"]) if (resolveRef(c)) return c;
  return null;
}

// Stateful comment stripping that preserves line numbers: replace commented
// spans with spaces so `<!-- style="x" -->` / `/* #fff */` are never flagged.
function stripSpans(lines, open, close) {
  let inside = false;
  return lines.map((line) => {
    let out = "";
    let i = 0;
    while (i < line.length) {
      if (inside) {
        const end = line.indexOf(close, i);
        if (end === -1) {
          i = line.length;
        } else {
          inside = false;
          i = end + close.length;
        }
      } else {
        const start = line.indexOf(open, i);
        if (start === -1) {
          out += line.slice(i);
          i = line.length;
        } else {
          out += line.slice(i, start);
          inside = true;
          i = start + open.length;
        }
      }
    }
    return out;
  });
}

// --- scan ----------------------------------------------------------------
const base = flag("--all-errors") || flag("--baseline") ? null : pickBase();
const baseKnown = Boolean(base);

const errorsOnChanged = []; // failing
const baselineErrors = []; // pre-existing errors (not failing)
const warnings = []; // font-size / spacing / radius

// One whole-tree diff keeps rename pairing intact (PR #61 QA P3.1).
const changedMap = changedLinesByFile(base, root, WEB_DIRS);

for (const file of TARGETS) {
  const abs = join(root, file);
  if (!existsSync(abs)) continue;
  const ext = extname(file);
  let lines = readFileSync(abs, "utf8").split("\n");
  if (ext === ".css") lines = stripSpans(lines, "/*", "*/");
  else if (ext === ".html" || ext === ".htm") lines = stripSpans(lines, "<!--", "-->");
  const changed = changedMap ? changedMap.get(file) ?? new Set() : null;

  lines.forEach((line, i) => {
    const lineNo = i + 1;
    for (const finding of classifyLine(line, ext)) {
      const loc = { file, line: lineNo, kind: finding.kind, text: line.trim() };
      if (ERROR_KINDS.has(finding.kind)) {
        const isChanged = changed ? changed.has(lineNo) : false;
        if (flag("--all-errors") || isChanged) errorsOnChanged.push(loc);
        else baselineErrors.push(loc);
      } else {
        warnings.push(loc);
      }
    }
  });
}

// --- baseline inventory mode --------------------------------------------
function tally(list) {
  const by = {};
  for (const x of list) by[x.kind] = (by[x.kind] || 0) + 1;
  return by;
}

if (flag("--baseline")) {
  const all = [...baselineErrors, ...warnings].sort(
    (a, b) => a.file.localeCompare(b.file) || a.line - b.line,
  );
  console.log(JSON.stringify({ total: all.length, byKind: tally(all), items: all }, null, 2));
  process.exit(0);
}

// --- report --------------------------------------------------------------
console.log(
  `check-hardcoded-style: base=${base ?? "(none, report-only)"}  ` +
    `errors-on-changed=${errorsOnChanged.length}  ` +
    `baseline-errors=${baselineErrors.length}  warnings=${warnings.length}`,
);
console.log(`  baseline errors by kind: ${JSON.stringify(tally(baselineErrors))}`);
console.log(`  warnings by kind:        ${JSON.stringify(tally(warnings))}`);

if (!baseKnown && !flag("--all-errors")) {
  console.log(
    "  note: no diff base resolved; running report-only. Pass --base <ref> in CI to enforce colours/inline-styles on changed lines.",
  );
}

if (errorsOnChanged.length > 0) {
  console.error("\nNew/changed lines introduce banned hard-coded styles:");
  for (const e of errorsOnChanged) {
    console.error(`  ${e.file}:${e.line}  [${e.kind}]  ${e.text}`);
  }
  console.error(
    "\nUse a design token (var(--…)) instead of a raw colour, and move inline styles into app.css.",
  );
  process.exit(1);
}

console.log("check-hardcoded-style: OK (no banned styles on changed lines)");
process.exit(0);
