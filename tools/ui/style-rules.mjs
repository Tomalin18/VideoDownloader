// Pure, dependency-free classifiers for the hard-coded-style lint (front-end
// rule 1/4: no raw colours, inline styles, or ad-hoc size/spacing/radius
// numbers). Each function takes a single already-comment-stripped source line
// and returns zero or more findings:
//
//   { kind, severity }
//     kind     "color" | "inline-style" | "font-size" | "spacing" | "radius"
//     severity "error"   -> breaks CI, but only on added/changed lines
//              "warning" -> reported only (listed in docs/ui-style-baseline.md)
//
// The design tokens live in :root of crates/engine/web/static/app.css
// (--bg, --accent, --radius, …). Colours therefore have tokens and are errors;
// font-size and spacing have NO tokens yet, so they are warnings only (we do
// not invent tokens here). Radius has tokens but the existing code mixes raw px
// freely, so it stays a warning to avoid a noisy hard failure in this pass.
//
// Colour detection deliberately does NOT flag (PR #61 QA P3.7):
//   * var(--x, #hex)                 token with a fallback -> already a token
//   * hsl(var(--hue) …) / rgb(var()) token-driven colour functions
//   * mask / -webkit-mask: … #000    structural mask alpha source, not a colour
//   * a custom-property definition    --accent: #f2b95e (the token itself)
// But a real colour sharing a line with a token definition IS flagged (only the
// token declaration is exempt, not the whole line).

const HEX_RE = /#(?:[0-9a-fA-F]{8}|[0-9a-fA-F]{6}|[0-9a-fA-F]{3,4})\b/;
const FN_COLOR_RE = /\b(?:rgb|rgba|hsl|hsla)\s*\(/gi;

// A length literal with a visual unit. `0` without a unit is always fine.
const LENGTH_RE = /\b\d*\.?\d+(?:px|rem|em|pt)\b/;

// Remove `var(...)` expressions, innermost first, so nested var()s and their
// fallback colours disappear (var(--x, #hex), hsl(calc(var(--h)…) …)).
export function stripVar(s) {
  let prev;
  do {
    prev = s;
    s = s.replace(/var\(\s*[^()]*\)/gi, " ");
  } while (s !== prev);
  return s;
}

// Remove whole declarations `prop: value` (value up to ; } or EOL) for the
// properties matched by `propRe`, keeping any leading separator. Used to exempt
// custom-property definitions and mask declarations from colour scanning.
function stripDecls(s, propRe) {
  return s.replace(new RegExp(`(^|[\\s;{])(?:${propRe})\\s*:\\s*[^;}]*`, "gi"), "$1");
}

// Extract each balanced `fn( … )` colour-function expression from `s`.
function fnColorExprs(s) {
  const out = [];
  FN_COLOR_RE.lastIndex = 0;
  let m;
  while ((m = FN_COLOR_RE.exec(s)) !== null) {
    let depth = 1;
    let i = m.index + m[0].length;
    for (; i < s.length && depth > 0; i++) {
      if (s[i] === "(") depth++;
      else if (s[i] === ")") depth--;
    }
    out.push(s.slice(m.index, i));
  }
  return out;
}

// True if the line contains a raw, themeable colour literal.
export function hasRawColor(line) {
  // Exempt token definitions and mask declarations (per-declaration, not the
  // whole line).
  let s = stripDecls(line, "--[\\w-]+");
  s = stripDecls(s, "(?:-webkit-)?mask(?:-image)?");

  // A colour function is hard-coded only when it is not token-driven.
  for (const expr of fnColorExprs(s)) {
    if (!/var\(/i.test(expr)) return true;
  }

  // A hex literal that is not inside a var() fallback.
  if (HEX_RE.test(stripVar(s))) return true;

  return false;
}

// Classify one line of CSS. `line` must already have comments stripped.
export function classifyCssLine(line) {
  const findings = [];

  if (hasRawColor(line)) findings.push({ kind: "color", severity: "error" });

  const fontMatch = line.match(/font-size\s*:\s*([^;}]*)/i);
  if (fontMatch && !/var\(/.test(fontMatch[1]) && LENGTH_RE.test(fontMatch[1])) {
    findings.push({ kind: "font-size", severity: "warning" });
  }

  const spacingMatch = line.match(
    /(?:^|[\s;{])(?:margin|padding|gap|row-gap|column-gap)(?:-(?:top|right|bottom|left|block|inline)(?:-(?:start|end))?)?\s*:\s*([^;}]*)/i,
  );
  if (spacingMatch && !/var\(/.test(spacingMatch[1]) && LENGTH_RE.test(spacingMatch[1])) {
    findings.push({ kind: "spacing", severity: "warning" });
  }

  const radiusMatch = line.match(/border-radius\s*:\s*([^;}]*)/i);
  if (radiusMatch && !/var\(/.test(radiusMatch[1]) && LENGTH_RE.test(radiusMatch[1])) {
    findings.push({ kind: "radius", severity: "warning" });
  }

  return findings;
}

// Classify one line of HTML. Inline `style="…"` / `style='…'` attributes are
// banned outright (error). Callers must strip HTML comments beforehand.
export function classifyHtmlLine(line) {
  const findings = [];
  if (/\sstyle\s*=\s*["'][^"']*\S[^"']*["']/i.test(line)) {
    findings.push({ kind: "inline-style", severity: "error" });
  }
  return findings;
}

// Dispatch by file extension. Returns [] for file types we do not lint
// (e.g. .js, where runtime-driven .style writes are legitimate).
export function classifyLine(line, ext) {
  if (ext === ".css") return classifyCssLine(line);
  if (ext === ".html" || ext === ".htm") return classifyHtmlLine(line);
  return [];
}

export const ERROR_KINDS = new Set(["color", "inline-style"]);
