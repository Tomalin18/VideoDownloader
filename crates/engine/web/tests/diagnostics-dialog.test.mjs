// Regression test for the diagnostics dialog layout rules in static/app.css, run
// with plain Node (no browser, no test framework):
//
//   node crates/engine/web/tests/diagnostics-dialog.test.mjs
//
// A closed <dialog> is hidden by the user agent with `display: none`. Giving
// `#diagnostics-dialog` a `display: flex` rule unconditionally overrides that, so
// the dialog stays laid out and visible even when shut. The flex layout must be
// scoped to `#diagnostics-dialog[open]`. This test guards that scoping statically
// (a browser-level visibility check is covered locally with Playwright), and the
// long-line containment that keeps the dialog from scrolling sideways.

import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";
import assert from "node:assert/strict";

const here = dirname(fileURLToPath(import.meta.url));
const css = readFileSync(join(here, "../static/app.css"), "utf8");

// The flex layout is applied only to the open dialog.
assert.match(
  css,
  /#diagnostics-dialog\[open\]\s*\{[^}]*display:\s*flex/,
  "the diagnostics dialog's flex layout must be scoped to [open]",
);

// There must be no unscoped `#diagnostics-dialog { ... display: ... }` rule, which
// would override the user agent's `display: none` for the closed dialog.
const unscoped = css.match(/#diagnostics-dialog\s*\{([^}]*)\}/g) || [];
for (const block of unscoped) {
  assert.ok(
    !/display\s*:/.test(block),
    `an unscoped #diagnostics-dialog rule must not set display (would show it when closed): ${block}`,
  );
}

// The log is a bounded, wrapping, independently scrollable region so a 1000-char
// line can't push the dialog (and its copy/close buttons) off-screen.
assert.match(css, /#diagnostics-log\s*\{[^}]*overflow:\s*auto/, "the log must scroll within its own box");
assert.match(css, /#diagnostics-log\s*\{[^}]*white-space:\s*pre-wrap/, "the log must wrap long lines");

console.log("diagnostics-dialog.test.mjs: PASS");
