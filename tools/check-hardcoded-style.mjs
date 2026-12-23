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
import { dirname, join, extname } from "node:path";
import { classifyLine, ERROR_KINDS } from "./ui/style-rules.mjs";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const argv = process.argv.slice(2);
const flag = (name) => argv.includes(name);
const opt = (name) => {
  const i = argv.indexOf(name);
  return i !== -1 ? argv[i + 1] : undefined;
};

const TARGETS = [
  "crates/engine/web/static/app.css",
  "crates/engine/web/templates/index.html",
  "crates/engine/web/templates/watch.html",
  "crates/engine/web/templates/pair.html",
  "crates/engine/web/templates/devices.html",
  "apps/host/ui/host.css",
  "apps/host/ui/devices.html",
  "apps/host/ui/pair.html",
  "apps/host/ui/setup.html",
];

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

// Returns a Set of line numbers (in the working tree) that the branch added or
// changed for `file`, or null when we have no diff base (report-only mode).
function changedLines(file, base) {
  if (!base) return null;
  const set = new Set();
  let out;
  try {
    out = execSync(`git diff --unified=0 ${base}...HEAD -- ${file}`, {
      cwd: root,
      encoding: "utf8",
    });
  } catch {
    return set; // file not in diff range -> nothing changed
  }
  for (const line of out.split("\n")) {
    const m = line.match(/^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@/);
    if (!m) continue;
    const start = Number(m[1]);
    const count = m[2] === undefined ? 1 : Number(m[2]);
    for (let n = start; n < start + count; n++) set.add(n);
  }
  return set;
}

// --- CSS comment stripping (stateful across lines) ----------------------
function stripCssComments(lines) {
  let inComment = false;
  return lines.map((line) => {
    let out = "";
    let i = 0;
    while (i < line.length) {
      if (inComment) {
        const end = line.indexOf("*/", i);
        if (end === -1) {
          i = line.length;
        } else {
          inComment = false;
          i = end + 2;
        }
      } else {
        const start = line.indexOf("/*", i);
        if (start === -1) {
          out += line.slice(i);
          i = line.length;
        } else {
          out += line.slice(i, start);
          inComment = true;
          i = start + 2;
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

for (const file of TARGETS) {
  const abs = join(root, file);
  if (!existsSync(abs)) continue;
  const ext = extname(file);
  let lines = readFileSync(abs, "utf8").split("\n");
  if (ext === ".css") lines = stripCssComments(lines);
  const changed = changedLines(file, base);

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
