// Pure, dependency-free scanner for development / placeholder / leaked-value
// text in user-visible strings (front-end rule 3). It is applied only to
// strings that actually reach the screen: the i18n dictionary *values* in the
// two zh-TW.json files and the literal text / caption attributes of the HTML
// templates. Code identifiers, comments and object keys are never scanned, so
// the matches below mean a real string is about to be shown to a person.

// Multi-word / literal phrases (case-insensitive).
const PHRASES = [
  "coming soon",
  "not implemented",
  "[object object]",
  "尚未實作",
  "開發中",
];

// Standalone words (case-insensitive, whole-word).
const WORDS = ["todo", "lorem", "placeholder", "undefined", "null", "nan"];

// An English snake_case identifier leaking into visible text (e.g. sales_price).
const SNAKE_RE = /\b[a-z][a-z0-9]*(?:_[a-z0-9]+)+\b/g;

// Remove i18n interpolation tokens so they are never mistaken for leaked text:
//   {{ t.foo_bar }}  (template placeholder, resolved elsewhere)
//   {status}         (runtime interpolation)
export function stripPlaceholders(text) {
  return text.replace(/\{\{[^}]*\}\}/g, " ").replace(/\{[^}]*\}/g, " ");
}

// Scan one visible string. Returns [{ match, kind }] where kind is
// "phrase" | "word" | "snake_case". Case is preserved in `match`.
export function scanString(raw) {
  const text = stripPlaceholders(String(raw));
  const lower = text.toLowerCase();
  const findings = [];

  for (const phrase of PHRASES) {
    let from = 0;
    let at;
    while ((at = lower.indexOf(phrase, from)) !== -1) {
      findings.push({ match: text.slice(at, at + phrase.length), kind: "phrase" });
      from = at + phrase.length;
    }
  }

  for (const word of WORDS) {
    const re = new RegExp(`\\b${word}\\b`, "gi");
    let m;
    while ((m = re.exec(text)) !== null) {
      findings.push({ match: m[0], kind: "word" });
    }
  }

  let sm;
  while ((sm = SNAKE_RE.exec(text)) !== null) {
    findings.push({ match: sm[0], kind: "snake_case" });
  }

  return findings;
}

// Allowlist entries must each carry a non-empty `match` and a non-empty
// `reason`, so an exception can never be added silently (PR #61 QA P3.6).
// Returns the offending entries (empty array = valid).
export function invalidAllowlistEntries(entries) {
  if (!Array.isArray(entries)) return [{ error: "allowlist must be a JSON array" }];
  return entries.filter(
    (a) =>
      !a ||
      typeof a.match !== "string" ||
      !a.match ||
      typeof a.reason !== "string" ||
      !a.reason.trim(),
  );
}

// Walk a parsed JSON value and yield every string leaf with a dotted path.
export function* jsonStrings(value, path = "") {
  if (typeof value === "string") {
    yield { path, value };
  } else if (Array.isArray(value)) {
    for (let i = 0; i < value.length; i++) yield* jsonStrings(value[i], `${path}[${i}]`);
  } else if (value && typeof value === "object") {
    for (const [k, v] of Object.entries(value)) {
      yield* jsonStrings(v, path ? `${path}.${k}` : k);
    }
  }
}
