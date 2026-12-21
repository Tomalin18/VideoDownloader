// Regression test for the download-failure presentation in static/app.js, run
// with plain Node (no browser, no test framework):
//
//   node crates/engine/web/tests/failure-reason.test.mjs
//
// It extracts the real `failureText` and `retryText` helpers from app.js (so it
// always tests the shipped code) and checks that:
//  - a new host's plain-language `reason` is shown as-is;
//  - an older host (no `reason`) falls back to the local code→text map;
//  - an unknown code with no reason degrades to empty (not "undefined");
//  - a retrying job renders "重試中 done/total".

import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";
import assert from "node:assert/strict";

const here = dirname(fileURLToPath(import.meta.url));
const source = readFileSync(join(here, "../static/app.js"), "utf8");
const labels = JSON.parse(readFileSync(join(here, "../zh-TW.json"), "utf8"));

// Pull out the two contiguous helper functions and evaluate them in isolation.
const start = source.indexOf("function failureText");
const endMarker = "function updateJob(job) {";
const end = source.indexOf(endMarker);
assert.ok(start >= 0 && end > start, "could not locate the failure helpers");
const code = source.slice(start, end);

const factory = new Function(`${code}\nreturn { failureText, retryText };`);
const { failureText, retryText } = factory();

// New host: plain-language reason wins.
assert.equal(
  failureText({ error: "temporary", reason: "網站暫時拒絕連線，請稍後重試。" }, labels),
  "網站暫時拒絕連線，請稍後重試。",
  "a host-provided reason is shown directly",
);

// Older host: no reason, so fall back to the local code map.
assert.equal(
  failureText({ error: "unavailable", reason: null }, labels),
  labels.unavailable,
  "an older host's code still maps to text",
);

// Unknown code, no reason: degrades to the generic "download failed, open the
// diagnostics" copy (never empty, never "undefined"), matching the other
// platforms' generic fallback.
assert.equal(
  failureText({ error: "brand_new_code" }, labels),
  labels.download_failed,
  "an unknown code falls back to the generic download-failed copy",
);
assert.equal(labels.download_failed, "下載失敗，點開查看診斷。", "the generic copy is shared across platforms");

// New code the host localises for us even if this client's map lacks it.
assert.equal(
  failureText({ error: "disk_full", reason: labels.disk_full }, labels),
  "磁碟空間不足。",
  "host reason covers codes the client map may not know",
);

// Retry badge.
assert.equal(retryText({ done: 1, total: 3 }, labels), "重試中 1/3", "retry badge formats done/total");
assert.equal(retryText({ done: 2, total: 3 }, labels), "重試中 2/3");

console.log("failure-reason.test.mjs: PASS");
