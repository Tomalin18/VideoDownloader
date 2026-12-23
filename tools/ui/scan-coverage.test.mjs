// PR #61 QA P2 regression: the lint/scanner must cover NEWLY ADDED front-end
// files, not a hand-maintained filename list. This test drops a brand-new file
// (one the old hard-coded TARGETS/HTML_GLOBS lists never mentioned) into each
// web surface, each containing a violation, and asserts the CLIs fail on it.
//
//   node tools/ui/scan-coverage.test.mjs
//
// Temp files are created inside the real web dirs (that is the point — proving
// the glob reaches them) and always removed via a finally + signal handlers.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { writeFileSync, rmSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const root = join(dirname(fileURLToPath(import.meta.url)), "../..");

// Unlikely-to-collide names in directories the old lists never enumerated.
const styleFile = join(root, "crates/engine/web/templates/__scan_cov_tmp__.html");
const jsonFile = join(root, "apps/host/ui/__scan_cov_tmp-zh-TW.json");
const created = [styleFile, jsonFile];

function cleanup() {
  for (const f of created) {
    try {
      rmSync(f, { force: true });
    } catch {
      /* ignore */
    }
  }
}
for (const sig of ["SIGINT", "SIGTERM"]) {
  process.on(sig, () => {
    cleanup();
    process.exit(1);
  });
}

// Run a CLI and return { code, output }. execFileSync throws on non-zero exit.
function run(script, args) {
  try {
    const out = execFileSync("node", [script, ...args], { cwd: root, encoding: "utf8" });
    return { code: 0, output: out };
  } catch (e) {
    return { code: e.status ?? 1, output: `${e.stdout ?? ""}${e.stderr ?? ""}` };
  }
}

try {
  // A new template outside the old list, with an inline style AND dev text.
  writeFileSync(styleFile, '<p style="color:red">TODO coming soon</p>\n');
  // A new *zh-TW.json outside the old list, with a dev phrase in a value.
  writeFileSync(jsonFile, JSON.stringify({ greeting: "尚未實作" }, null, 2));

  // Hard-coded-style lint must flag the inline style in the new file.
  const style = run("tools/check-hardcoded-style.mjs", ["--all-errors"]);
  assert.equal(style.code, 1, "style lint must fail on the new file");
  assert.match(style.output, /__scan_cov_tmp__\.html/, "style lint must name the new file");
  assert.match(style.output, /inline-style/, "style lint must report the inline-style kind");

  // Dev-text scan must flag both the new HTML text and the new JSON value.
  const dev = run("tools/check-dev-text.mjs", []);
  assert.equal(dev.code, 1, "dev-text must fail on the new files");
  assert.match(dev.output, /__scan_cov_tmp__\.html/, "dev-text must name the new HTML file");
  assert.match(dev.output, /__scan_cov_tmp-zh-TW\.json/, "dev-text must name the new JSON file");

  console.log("scan-coverage.test.mjs: PASS");
} finally {
  cleanup();
}
