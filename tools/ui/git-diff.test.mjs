// PR #61 QA P3.1: moving a pre-existing violation must NOT count as a new
// error. Re-indenting a line (--ignore-all-space) and renaming a file (-M) are
// not "changed lines". Verified against real git in an isolated temp repo so it
// never touches the working checkout. Also unit-tests the hunk parser.
//
//   node tools/ui/git-diff.test.mjs

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync, renameSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { parseAddedLines, changedLinesByFile } from "./git-diff.mjs";

// Lines added/changed for one file, from the whole-tree diff (so -M pairs).
const linesFor = (file, base, cwd) =>
  (changedLinesByFile(base, cwd, ["."])?.get(file)) ?? new Set();

// --- pure parser ---------------------------------------------------------
assert.deepEqual(
  [...parseAddedLines("@@ -1 +1 @@\n@@ -5,0 +6,2 @@")].sort((a, b) => a - b),
  [1, 6, 7],
  "parses single and multi-line added hunks",
);
assert.deepEqual([...parseAddedLines("@@ -3,2 +3,0 @@")], [], "a pure deletion adds no lines");

// --- real git in an isolated temp repo -----------------------------------
const dir = mkdtempSync(join(tmpdir(), "reelden-gitdiff-"));
const git = (...args) => execFileSync("git", args, { cwd: dir, encoding: "utf8" }).trim();

try {
  git("init", "-q");
  git("config", "user.email", "t@example.com");
  git("config", "user.name", "Test");
  git("config", "commit.gpgsign", "false");

  // C1: two files, each with a pre-existing colour violation on line 2
  // (indented with 2 spaces). `move-src.css` will later be renamed verbatim.
  writeFileSync(join(dir, "indent.css"), ".x {\n  color: #abcdef;\n}\n");
  writeFileSync(join(dir, "move-src.css"), ".y {\n  color: #abcdef;\n}\n");
  git("add", "-A");
  git("commit", "-qm", "c1");
  const base = git("rev-parse", "HEAD");

  // C2: re-indent the violation line of indent.css to 4 spaces (whitespace-only).
  writeFileSync(join(dir, "indent.css"), ".x {\n    color: #abcdef;\n}\n");
  git("add", "-A");
  git("commit", "-qm", "reindent");

  // C3: rename move-src.css verbatim (content byte-for-byte identical).
  renameSync(join(dir, "move-src.css"), join(dir, "dest.css"));
  git("add", "-A");
  git("commit", "-qm", "rename");

  // C4: append a genuinely new violating line (line 4) to indent.css.
  writeFileSync(join(dir, "indent.css"), ".x {\n    color: #abcdef;\n}\n.z { color: #123456; }\n");
  git("add", "-A");
  git("commit", "-qm", "real change");

  // -w: the re-indented line 2 is NOT a change; the new line 4 IS.
  const indent = linesFor("indent.css", base, dir);
  assert.ok(!indent.has(2), `re-indentation must not count (-w), got ${[...indent]}`);
  assert.ok(indent.has(4), `a genuinely added line must be reported, got ${[...indent]}`);

  // -M: a verbatim rename keeps no changed lines, so the renamed file's
  // pre-existing violation is not re-flagged as new.
  const dest = linesFor("dest.css", base, dir);
  assert.equal(dest.size, 0, `a verbatim rename must not count as changed (-M), got ${[...dest]}`);

  console.log("git-diff.test.mjs: PASS");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
