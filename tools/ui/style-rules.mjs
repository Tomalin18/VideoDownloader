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
// not invent tokens here — see the task note). Radius has tokens but the
// existing code mixes raw px freely, so it stays a warning to avoid a noisy
// hard failure in this first pass.

// A hex colour (#rgb / #rrggbb / #rrggbbaa) or a colour function literal.
const HEX_RE = /#(?:[0-9a-fA-F]{8}|[0-9a-fA-F]{6}|[0-9a-fA-F]{3,4})\b/;
const FUNC_COLOR_RE = /\b(?:rgb|rgba|hsl|hsla)\s*\(/i;

// A length literal with a visual unit. `0` without a unit is always fine.
const LENGTH_RE = /\b\d*\.?\d+(?:px|rem|em|pt)\b/;

// A CSS custom-property definition line: `--foo: …`. This is where tokens are
// defined, so a colour literal there is the token itself, not a violation.
const TOKEN_DEF_RE = /^\s*--[\w-]+\s*:/;

function hasRawColor(value) {
  return HEX_RE.test(value) || FUNC_COLOR_RE.test(value);
}

// Classify one line of CSS. `line` must already have comments stripped.
export function classifyCssLine(line) {
  const findings = [];
  const isTokenDef = TOKEN_DEF_RE.test(line);

  // Colour: error unless this is the custom-property definition itself.
  if (!isTokenDef && hasRawColor(line)) {
    findings.push({ kind: "color", severity: "error" });
  }

  // font-size with a raw length and no var() -> warning (no token exists yet).
  const fontMatch = line.match(/font-size\s*:\s*([^;}]*)/i);
  if (fontMatch && !/var\(/.test(fontMatch[1]) && LENGTH_RE.test(fontMatch[1])) {
    findings.push({ kind: "font-size", severity: "warning" });
  }

  // Spacing scale (margin / padding / gap) with a raw length and no var().
  const spacingMatch = line.match(
    /(?:^|[\s;{])(?:margin|padding|gap|row-gap|column-gap)(?:-(?:top|right|bottom|left|block|inline)(?:-(?:start|end))?)?\s*:\s*([^;}]*)/i,
  );
  if (spacingMatch && !/var\(/.test(spacingMatch[1]) && LENGTH_RE.test(spacingMatch[1])) {
    findings.push({ kind: "spacing", severity: "warning" });
  }

  // border-radius with a raw length and no var() (token --radius* exists).
  const radiusMatch = line.match(/border-radius\s*:\s*([^;}]*)/i);
  if (
    !isTokenDef &&
    radiusMatch &&
    !/var\(/.test(radiusMatch[1]) &&
    LENGTH_RE.test(radiusMatch[1])
  ) {
    findings.push({ kind: "radius", severity: "warning" });
  }

  return findings;
}

// Classify one line of HTML. Inline `style="…"` / `style='…'` attributes are
// banned outright (error); a raw colour inside one is covered by that finding.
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
