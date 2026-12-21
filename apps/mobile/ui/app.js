"use strict";
// Start page of the phone app: remembers the paired host and opens it.
const KEY = "host";
const $ = (id) => document.getElementById(id);
// Copy lives in zh-TW.js (locale file), loaded before this script.
const labels = window.LABELS || {};
const t = (key, values = {}) => (labels[key] || key).replace(/\{(\w+)\}/g, (_, name) => values[name] ?? "");

/** Accepts only https://<host>/pair#<id>.<secret> from a host app. */
function parseLink(text) {
  try {
    const url = new URL(text.trim());
    if (url.protocol !== "https:" || url.pathname !== "/pair" || !/^#[0-9a-f]+\.[0-9a-f]+$/.test(url.hash)) return null;
    return url;
  } catch (_) {
    return null;
  }
}

function connect(text) {
  const url = parseLink(text);
  if (!url) {
    $("feedback").textContent = t("invalid");
    return;
  }
  localStorage.setItem(KEY, url.origin);
  location.href = url.href;
}

async function scan() {
  const scanner = window.__TAURI__ && window.__TAURI__.core;
  try {
    let permission = await scanner.invoke("plugin:barcode-scanner|check_permissions");
    if (permission.camera !== "granted") {
      permission = await scanner.invoke("plugin:barcode-scanner|request_permissions");
    }
    if (permission.camera !== "granted") throw new Error("denied");
    const result = await scanner.invoke("plugin:barcode-scanner|scan", { windowed: false, formats: ["QR_CODE"] });
    connect(result.content);
  } catch (_) {
    $("feedback").textContent = t("scan_failed");
  }
}

async function start() {
  document.title = t("title");
  document.querySelectorAll("[data-t]").forEach((node) => { node.textContent = t(node.dataset.t); });
  const given = new URLSearchParams(location.search).get("link");
  if (given) {
    connect(given);
    return;
  }
  const saved = localStorage.getItem(KEY);
  const shared = new URLSearchParams(location.search).get("add");
  if (saved && shared) {
    location.replace(`${saved}/?add=${encodeURIComponent(shared)}`);
    return;
  }
  const params = new URLSearchParams(location.search);
  if (saved && !params.has("switch") && !params.has("scan")) {
    location.replace(`${saved}/`);
    return;
  }
  $("setup").hidden = false;
  if (shared) $("feedback").textContent = t("pair_first");
  if (saved) {
    $("current").textContent = t("current", { host: new URL(saved).host });
    $("reopen").hidden = false;
    $("reopen").addEventListener("click", () => location.replace(`${saved}/`));
  }
  const mobile = /iPhone|iPad|Android/.test(navigator.userAgent);
  $("scan").hidden = !(mobile && window.__TAURI__);
  $("scan").addEventListener("click", scan);
  // Opened from the host's pairing page ("掃描 QR Code"): go straight to the camera.
  if (params.has("scan") && !$("scan").hidden) scan();
  $("manual").addEventListener("submit", (event) => {
    event.preventDefault();
    connect($("link").value);
  });
}

start();
