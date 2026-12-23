#!/usr/bin/env node
// Front-end rule 3: fail CI when development / placeholder / leaked-value text
// reaches a user-visible string. Scans the i18n dictionary values and the HTML
// template captions/text of both web surfaces. Code, comments and object keys
// are never scanned. Run from the repo root:
//
//   node tools/check-dev-text.mjs
//
// Exit 0 = clean, 1 = at least one non-allowlisted finding. Known, accepted
// product strings live in tools/ui/dev-text-allowlist.json (with a reason).

import { readFileSync, existsSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join, relative } from "node:path";
import { scanString, jsonStrings, invalidAllowlistEntries } from "./ui/dev-text.mjs";
import { walk } from "./ui/files.mjs";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const rel = (p) => relative(root, p);

// --- targets -------------------------------------------------------------
// Glob every *.html and *zh-TW.json under the two web surfaces, so a new file
// is scanned automatically (PR #61 QA P2) instead of silently skipped.
const WEB_DIRS = ["crates/engine/web", "apps/host/ui"];
const JSON_FILES = WEB_DIRS.flatMap((d) => walk(join(root, d), (p) => p.endsWith("zh-TW.json")))
  .map(rel)
  .sort();
const HTML_GLOBS = WEB_DIRS.flatMap((d) => walk(join(root, d), (p) => p.endsWith(".html")))
  .map(rel)
  .sort();

// --- allowlist -----------------------------------------------------------
const allowPath = join(root, "tools/ui/dev-text-allowlist.json");
const allow = existsSync(allowPath)
  ? JSON.parse(readFileSync(allowPath, "utf8"))
  : [];
// Every allowlist entry must carry a non-empty `match` and `reason` (PR #61 QA
// P3.6), so an exception can never be added silently.
const badAllow = invalidAllowlistEntries(allow);
if (badAllow.length > 0) {
  console.error(
    `check-dev-text: ${badAllow.length} allowlist entry/entries missing a non-empty "match" and "reason". ` +
      `Each entry in tools/ui/dev-text-allowlist.json needs { "match": "...", "reason": "why this visible string is intentional", "source"?: "file:loc" }.`,
  );
  console.error(JSON.stringify(badAllow, null, 2));
  process.exit(2);
}
// An entry { match, source?, reason } suppresses a finding whose match (case-
// insensitive) equals `match` and, if `source` is given, whose location
// contains it.
function allowed(matchText, source) {
  return allow.some(
    (a) =>
      a.match.toLowerCase() === matchText.toLowerCase() &&
      (!a.source || source.includes(a.source)),
  );
}

const findings = [];
function record(source, value, hit) {
  if (allowed(hit.match, source)) return;
  findings.push({ source, match: hit.match, kind: hit.kind, value });
}

// --- JSON dictionaries ---------------------------------------------------
for (const f of JSON_FILES) {
  const abs = join(root, f);
  if (!existsSync(abs)) continue;
  const data = JSON.parse(readFileSync(abs, "utf8"));
  for (const { path, value } of jsonStrings(data)) {
    for (const hit of scanString(value)) record(`${f}:${path}`, value, hit);
  }
}

// --- HTML templates ------------------------------------------------------
// Remove <script>/<style> blocks and comments across the whole file, then scan
// per line (so we can report line numbers) both the visible text and the
// caption attributes title/aria-label/alt/placeholder.
const CAPTION_ATTRS = /\b(?:title|aria-label|alt|placeholder)\s*=\s*"([^"]*)"/gi;
function scanHtml(file, src) {
  const cleaned = src
    .replace(/<script[\s\S]*?<\/script>/gi, (m) => m.replace(/[^\n]/g, " "))
    .replace(/<style[\s\S]*?<\/style>/gi, (m) => m.replace(/[^\n]/g, " "))
    .replace(/<!--[\s\S]*?-->/g, (m) => m.replace(/[^\n]/g, " "));
  cleaned.split("\n").forEach((line, i) => {
    const lineNo = i + 1;
    // Caption attribute values.
    let m;
    CAPTION_ATTRS.lastIndex = 0;
    while ((m = CAPTION_ATTRS.exec(line)) !== null) {
      for (const hit of scanString(m[1])) record(`${file}:${lineNo}`, m[1], hit);
    }
    // Visible text: drop all tags, scan what remains.
    const text = line.replace(/<[^>]*>/g, " ").trim();
    if (text) {
      for (const hit of scanString(text)) record(`${file}:${lineNo}`, text, hit);
    }
  });
}

for (const f of HTML_GLOBS) {
  const abs = join(root, f);
  if (!existsSync(abs)) continue;
  scanHtml(f, readFileSync(abs, "utf8"));
}

// --- report --------------------------------------------------------------
if (findings.length === 0) {
  console.log("check-dev-text: clean (no development text in user-visible strings)");
  process.exit(0);
}

console.error(`check-dev-text: ${findings.length} finding(s)\n`);
for (const f of findings) {
  console.error(`  ${f.source}  [${f.kind}] "${f.match}"  in: ${JSON.stringify(f.value)}`);
}
console.error(
  "\nFix the string, or add a justified entry to tools/ui/dev-text-allowlist.json.",
);
process.exit(1);
