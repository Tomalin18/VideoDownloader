// Unit tests for the dev-text scanner. Plain Node, no framework:
//
//   node tools/ui/dev-text.test.mjs

import assert from "node:assert/strict";
import { scanString, stripPlaceholders, jsonStrings, invalidAllowlistEntries } from "./dev-text.mjs";

const matches = (s) => scanString(s).map((f) => f.match.toLowerCase()).sort();

// Real Chinese UI copy is clean.
assert.deepEqual(scanString("貼上網址，每行一個").length, 0, "clean copy has no findings");
assert.deepEqual(scanString("目前沒有下載項目").length, 0, "empty-state copy is clean");

// English dev words / phrases.
assert.deepEqual(matches("常用行程 TODO"), ["todo"], "TODO is caught");
assert.deepEqual(matches("Coming Soon!"), ["coming soon"], "phrase, case-insensitive");
assert.deepEqual(matches("Not Implemented"), ["not implemented"], "not implemented phrase");
assert.deepEqual(matches("尚未實作"), ["尚未實作"], "Chinese dev phrase");
assert.deepEqual(matches("開發中，敬請期待"), ["開發中"], "Chinese 開發中");
assert.deepEqual(matches("lorem ipsum dolor"), ["lorem"], "lorem");
assert.deepEqual(matches("值為 undefined"), ["undefined"], "undefined leak");
assert.deepEqual(matches("[object Object]"), ["[object object]"], "object Object leak");
assert.deepEqual(matches("結果 NaN"), ["nan"], "NaN leak");

// snake_case identifiers leaking into visible text.
assert.deepEqual(matches("價格 sales_price"), ["sales_price"], "snake_case leak");
assert.deepEqual(
  scanString("device_name 欄位").map((f) => f.kind),
  ["snake_case"],
  "snake_case kind",
);

// Interpolation tokens are stripped, not flagged.
assert.equal(stripPlaceholders("狀態：{status}").includes("status"), false, "{} stripped");
assert.deepEqual(scanString("狀態：{status}").length, 0, "runtime {token} not flagged");
assert.deepEqual(scanString("{{ t.placeholder }}").length, 0, "{{ i18n ref }} not flagged");
assert.deepEqual(scanString("{device_name}").length, 0, "interpolation token with _ not flagged");

// "placeholder" as a visible word is still caught (outside interpolation).
assert.deepEqual(matches("這是 placeholder 文字"), ["placeholder"], "placeholder word caught");

// jsonStrings walks nested objects/arrays, yielding only string leaves + paths.
const walked = [...jsonStrings({ a: "x", b: { c: "y" }, d: [1, "z"] })];
assert.deepEqual(
  walked,
  [
    { path: "a", value: "x" },
    { path: "b.c", value: "y" },
    { path: "d[1]", value: "z" },
  ],
  "jsonStrings yields string leaves with dotted paths",
);

// Allowlist entries must carry a non-empty match AND reason (PR #61 QA P3.6).
assert.deepEqual(
  invalidAllowlistEntries([{ match: "待老闆確認", reason: "product copy, not a dev string" }]),
  [],
  "a valid entry with a reason is accepted",
);
assert.equal(
  invalidAllowlistEntries([{ match: "x" }]).length,
  1,
  "an entry without a reason is rejected",
);
assert.equal(
  invalidAllowlistEntries([{ match: "x", reason: "  " }]).length,
  1,
  "a blank reason is rejected",
);
assert.equal(
  invalidAllowlistEntries([{ reason: "no match" }]).length,
  1,
  "an entry without a match is rejected",
);
assert.equal(invalidAllowlistEntries("nope").length, 1, "a non-array allowlist is rejected");

console.log("dev-text.test.mjs: PASS");
