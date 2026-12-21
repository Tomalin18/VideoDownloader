// Regression test for the "preparing" glow coordinator in static/app.js, run with
// plain Node (no browser, no test framework):
//
//   node crates/engine/web/tests/glow-reattach.test.mjs
//
// It extracts the real coordinator functions from app.js (so it always tests the
// shipped code) and drives them against a tiny DOM/IntersectionObserver mock.
//
// Guards the fix for the cached-row bug: a row the `rows` Map reuses is swept off
// the observer when it leaves the DOM, but still carries the `preparing` class and
// its ring; when it is re-added, setPreparing(true) must re-observe it (not skip
// because the class is already set), or its ring stays permanently static.

import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";
import assert from "node:assert/strict";

const here = dirname(fileURLToPath(import.meta.url));
const source = readFileSync(join(here, "../static/app.js"), "utf8");

// Pull out the contiguous coordinator block (glowPhaseSeconds … the
// visibilitychange listener) and evaluate it with injected globals.
const start = source.indexOf("function glowPhaseSeconds");
const endMarker = 'document.addEventListener("visibilitychange", scheduleGlows);';
const end = source.indexOf(endMarker) + endMarker.length;
assert.ok(start >= 0 && end > start, "could not locate the glow coordinator block");
const code = source.slice(start, end);

// ---- Minimal DOM + IntersectionObserver mock -----------------------------
const allHosts = [];

function makeClassList() {
  const set = new Set();
  return {
    set,
    add: (c) => set.add(c),
    remove: (c) => set.delete(c),
    contains: (c) => set.has(c),
    toggle: (c, on) => {
      const want = on === undefined ? !set.has(c) : on;
      if (want) set.add(c); else set.delete(c);
      return want;
    },
  };
}

function makeElement({ ring = false } = {}) {
  const children = [];
  const el = {
    _ring: ring,
    children,
    dataset: {},
    isConnected: true,
    intersecting: false,          // test-controlled viewport state
    classList: makeClassList(),
    style: { setProperty() {} },
    setAttribute() {},
    set className(v) { if (String(v).includes("glow-ring")) this._ring = true; },
    append: (child) => children.push(child),
    querySelector: (sel) => {
      if (sel.includes("glow-ring")) return children.find((c) => c._ring) ?? null;
      if (sel.includes("poster-art")) return null;   // rows have no poster-art
      return null;
    },
  };
  return el;
}

function makeRow() {
  const el = makeElement();
  allHosts.push(el);
  return el;
}

let observer = null;
class MockIntersectionObserver {
  constructor(cb) { this.cb = cb; observer = this; this.targets = new Set(); }
  observe(t) {
    this.targets.add(t);
    // The browser delivers an initial callback with the current state; model that.
    this.cb([{ target: t, isIntersecting: !!t.intersecting }]);
  }
  unobserve(t) { this.targets.delete(t); }
  fire(t, isIntersecting) {
    t.intersecting = isIntersecting;
    this.cb([{ target: t, isIntersecting }]);
  }
}

const documentMock = {
  hidden: false,
  addEventListener() {},
  createElement: () => makeElement({ ring: true }),
  querySelectorAll: (sel) => {
    assert.equal(sel, ".preparing");
    return allHosts.filter((h) => h.isConnected && h.classList.contains("preparing"));
  },
};

// rAF runs synchronously so the test is deterministic.
const rafMock = (cb) => { cb(); return 0; };

const factory = new Function(
  "document", "IntersectionObserver", "requestAnimationFrame",
  `${code}\nreturn { setPreparing, applyGlows, glowHosts };`,
);
const glow = factory(documentMock, MockIntersectionObserver, rafMock);

// ---- Scenario ------------------------------------------------------------
const ring = (host) => host.querySelector(".glow-ring");
const stateOf = (host) => ({
  registered: glow.glowHosts.has(host),
  inView: host.dataset.glowInView,
  paused: ring(host)?.classList.contains("is-paused") ?? null,
  static: ring(host)?.classList.contains("is-static") ?? null,
});

const row = makeRow();
row.intersecting = true;

// 1) Preparing row enters the view → registered and animating.
glow.setPreparing(row, true, "job1/0");
let s = stateOf(row);
assert.deepEqual(
  { registered: s.registered, inView: s.inView, paused: s.paused, static: s.static },
  { registered: true, inView: "1", paused: false, static: false },
  "initial: should be registered and animating",
);

// 2) Scroll it off-screen → paused.
observer.fire(row, false);
glow.applyGlows();
assert.equal(stateOf(row).paused, true, "offscreen: paused");

// 3) Leave the DOM (search / folder change) → sweep unobserves it; the cached
//    node keeps its preparing class and ring.
row.isConnected = false;
glow.applyGlows();
assert.equal(glow.glowHosts.has(row), false, "detached: swept off the observer");
assert.equal(row.classList.contains("preparing"), true, "detached: cached node keeps the class");

// 4) Shown again (rows Map reuses the node) → updateJob calls setPreparing(true).
row.isConnected = true;
row.intersecting = true;
glow.setPreparing(row, true, "job1/0");
glow.applyGlows();
s = stateOf(row);
assert.deepEqual(
  { registered: s.registered, inView: s.inView, paused: s.paused, static: s.static },
  { registered: true, inView: "1", paused: false, static: false },
  "reattached: must re-register and animate (regression: stayed static)",
);

console.log("glow-reattach.test.mjs: PASS");
