// Shared helpers for host windows. All visible text comes from zh-TW.json.
const invoke = (command, args) => window.__TAURI__.core.invoke(command, args);
let labels = {};

async function loadLabels() {
  labels = await (await fetch("zh-TW.json")).json();
  document.querySelectorAll("[data-t]").forEach((node) => { node.textContent = t(node.dataset.t); });
  return labels;
}

function t(key, values = {}) {
  const text = key.split(".").reduce((node, part) => (node ? node[part] : undefined), labels) ?? key;
  return text.replace(/\{(\w+)\}/g, (_, name) => values[name] ?? "");
}

function errorText(error) {
  const code = error && typeof error === "object" ? error.code : null;
  return t(`errors.${code}`) === `errors.${code}` ? t("errors.unknown") : t(`errors.${code}`);
}

function show(node, text, ok = false) {
  node.textContent = text || "";
  node.classList.toggle("ok", ok);
}

function el(tag, props = {}, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
}
