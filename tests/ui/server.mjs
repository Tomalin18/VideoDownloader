// A tiny, dependency-free static server for the Reelden web pages, used only by
// the Playwright layout tests. It serves the rendered templates and the real
// /static assets, and stubs the engine's JSON API with a stable, empty library
// so each page settles into a deterministic shell + empty/loading state. It
// never binds to the engine port, never reads a real library, and has no DB.

import { createServer } from "node:http";
import { readFileSync, existsSync } from "node:fs";
import { join, extname } from "node:path";
import { renderTemplate, locale, staticDir } from "./render.mjs";
import { jobsPayload, watchVars } from "./fixtures.mjs";

const TYPES = {
  ".css": "text/css; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".png": "image/png",
  ".json": "application/json; charset=utf-8",
};

// Stable, valid API responses so app.js initialises into a populated state
// (long strings exercise overflow). Error/loading variants are driven per-test
// with page.route, so the server itself stays simple and deterministic.
const API = {
  "/api/labels": () => locale,
  "/api/jobs": () => jobsPayload,
  "/api/folders": () => jobsPayload.folders,
  "/api/devices": () => [],
  "/api/origins": () => ({ origins: [] }),
  "/api/pairing/status": () => ({ status: "idle" }),
  "/api/pairing/invitations": () => [],
};

function send(res, status, type, body) {
  res.writeHead(status, { "Content-Type": type });
  res.end(body);
}

export function createUiServer() {
  return createServer((req, res) => {
    const url = new URL(req.url, "http://localhost");
    const path = url.pathname;

    if (path === "/" || path === "/index.html") {
      return send(res, 200, "text/html; charset=utf-8", renderTemplate("index.html"));
    }
    if (path === "/pair") {
      return send(res, 200, "text/html; charset=utf-8", renderTemplate("pair.html"));
    }
    if (path === "/devices") {
      return send(res, 200, "text/html; charset=utf-8", renderTemplate("devices.html"));
    }
    if (path === "/watch" || path.startsWith("/watch/")) {
      return send(res, 200, "text/html; charset=utf-8", renderTemplate("watch.html", watchVars));
    }
    if (path === "/manifest.webmanifest") {
      return send(res, 200, "application/manifest+json", JSON.stringify({ name: "Reelden" }));
    }

    if (API[path]) {
      return send(res, 200, "application/json; charset=utf-8", JSON.stringify(API[path]()));
    }
    // Any other API call: empty success, so the JS never throws.
    if (path.startsWith("/api/")) {
      return send(res, 200, "application/json; charset=utf-8", "{}");
    }

    if (path.startsWith("/static/")) {
      const file = join(staticDir, path.slice("/static/".length));
      if (existsSync(file)) {
        return send(res, 200, TYPES[extname(file)] ?? "application/octet-stream", readFileSync(file));
      }
    }
    return send(res, 404, "text/plain", "not found");
  });
}

// Allow `node tests/ui/server.mjs [port]` for manual inspection.
if (import.meta.url === `file://${process.argv[1]}`) {
  const port = Number(process.argv[2] ?? 8799);
  createUiServer().listen(port, "127.0.0.1", () =>
    console.log(`UI harness on http://127.0.0.1:${port}/`),
  );
}
