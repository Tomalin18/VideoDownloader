// Unit tests for the hard-coded-style classifiers. Plain Node, no framework:
//
//   node tools/ui/style-rules.test.mjs

import assert from "node:assert/strict";
import { classifyCssLine, classifyHtmlLine, classifyLine } from "./style-rules.mjs";

const kinds = (findings) => findings.map((f) => f.kind).sort();

// --- colours -------------------------------------------------------------
assert.deepEqual(kinds(classifyCssLine("  background: #09090b;")), ["color"], "hex is an error");
assert.deepEqual(
  kinds(classifyCssLine("  color: rgba(255, 122, 122, .12);")),
  ["color"],
  "rgba() is an error",
);
assert.deepEqual(
  kinds(classifyCssLine("  color: var(--text);")),
  [],
  "a var() colour is fine",
);
assert.deepEqual(
  classifyCssLine("  --accent: #f2b95e;").length,
  0,
  "a token definition line is where colours are allowed",
);
assert.deepEqual(
  kinds(classifyCssLine("  --line: rgba(255, 255, 255, .07);")),
  [],
  "rgba token definition is allowed",
);

// --- colour exemptions (PR #61 QA P3.7) ----------------------------------
assert.deepEqual(
  kinds(classifyCssLine("  color: var(--danger, #f87171);")),
  [],
  "a hex fallback inside var() is a token, not a raw colour",
);
assert.deepEqual(
  kinds(classifyCssLine("  background: linear-gradient(150deg, hsl(var(--hue, 30) 38% 28%), hsl(calc(var(--hue, 30) + 20) 22% 11%));")),
  [],
  "hsl(var(--hue) …) is token-driven, not a raw colour",
);
assert.deepEqual(
  kinds(classifyCssLine("  -webkit-mask: linear-gradient(#000 0 0) content-box, linear-gradient(#000 0 0);")),
  [],
  "a #000 mask alpha source is structural, not a colour",
);
assert.deepEqual(
  kinds(classifyCssLine("  mask: linear-gradient(#000 0 0) content-box;")),
  [],
  "mask shorthand #000 is exempt",
);
// A real colour sharing a line with a token definition is still caught; only
// the token declaration itself is exempt, not the whole line.
assert.deepEqual(
  kinds(classifyCssLine("  --accent: #f2b95e; background: #000000;")),
  ["color"],
  "a real colour on a token-definition line is not wholesale-exempt",
);
// A genuine hard-coded colour alongside a token-driven one is still caught.
assert.deepEqual(
  kinds(classifyCssLine("  background: linear-gradient(90deg, #d0822f, var(--accent-strong));")),
  ["color"],
  "a raw hex beside a var() is still a violation",
);

// --- font-size (warning) -------------------------------------------------
assert.deepEqual(
  kinds(classifyCssLine("  font-size: 13px;")),
  ["font-size"],
  "raw px font-size is a warning",
);
assert.deepEqual(
  kinds(classifyCssLine("  font-size: var(--fs);")),
  [],
  "var() font-size is fine",
);

// --- spacing (warning) ---------------------------------------------------
assert.deepEqual(
  kinds(classifyCssLine("  padding: 28px 0 96px;")),
  ["spacing"],
  "raw padding is a warning",
);
assert.deepEqual(kinds(classifyCssLine("  margin: 0 auto;")), [], "unitless 0 margin is fine");
assert.deepEqual(kinds(classifyCssLine("  gap: 12px;")), ["spacing"], "raw gap is a warning");
assert.deepEqual(
  kinds(classifyCssLine("  padding: var(--pad);")),
  [],
  "var() padding is fine",
);

// --- radius (warning) ----------------------------------------------------
assert.deepEqual(
  kinds(classifyCssLine("  border-radius: 8px;")),
  ["radius"],
  "raw border-radius is a warning",
);
assert.deepEqual(
  kinds(classifyCssLine("  border-radius: var(--radius);")),
  [],
  "var() radius is fine",
);
assert.deepEqual(
  classifyCssLine("  --radius: 14px;").length,
  0,
  "the radius token definition is allowed",
);

// --- combined ------------------------------------------------------------
assert.deepEqual(
  kinds(classifyCssLine("  box-shadow: 0 1px 0 rgba(0,0,0,.9); padding: 4px;")),
  ["color", "spacing"],
  "multiple findings on one line",
);

// --- HTML inline style (error) -------------------------------------------
assert.deepEqual(
  kinds(classifyHtmlLine('<div style="color:red">x</div>')),
  ["inline-style"],
  "inline style attribute is an error",
);
assert.deepEqual(
  kinds(classifyHtmlLine("<div class=\"card\">x</div>")),
  [],
  "class attribute is fine",
);
assert.deepEqual(
  kinds(classifyHtmlLine('<div style="">x</div>')),
  [],
  "an empty style attribute is not flagged",
);

// --- dispatch & unlinted types -------------------------------------------
assert.deepEqual(classifyLine("el.style.transform = 'translateY(3px)';", ".js").length, 0, "js is not linted");
assert.deepEqual(kinds(classifyLine("  color: #fff;", ".css")), ["color"], "dispatch to css");
assert.deepEqual(kinds(classifyLine('<b style="x:1">', ".html")), ["inline-style"], "dispatch to html");

console.log("style-rules.test.mjs: PASS");
