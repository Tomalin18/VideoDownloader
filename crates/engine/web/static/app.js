"use strict";

const form = document.querySelector("#submit");
const submit = form.querySelector('button[type="submit"]');
const input = document.querySelector("#urls");
const audioOnly = document.querySelector("#audio-only");
const feedback = document.querySelector("#feedback");
const list = document.querySelector("#jobs");
const transfers = document.querySelector("#transfers");
const jobsCount = document.querySelector("#jobs-count");
const recent = document.querySelector("#recent");
const recentSection = document.querySelector("#recent-section");
const continueList = document.querySelector("#continue");
const continueSection = document.querySelector("#continue-section");
const search = document.querySelector("#search");
const searchResults = document.querySelector("#search-results");
const searchEmpty = document.querySelector("#search-empty");
const libraryBrowse = [document.querySelector("#folder-nav"), document.querySelector("#folders")];
const library = document.querySelector("#library");
const libraryEmpty = document.querySelector("#library-empty");
const categoryEmpty = document.querySelector("#category-empty");
const folders = document.querySelector("#folders");
const folderNav = document.querySelector("#folder-nav");
const folderTitle = document.querySelector("#folder-title");
const backCategory = document.querySelector("#back-category");
const saveHost = document.querySelector("#save-host");
const saveFolder = document.querySelector("#save-folder");
const newChild = document.querySelector("#new-child");
const newFolder = document.querySelector("#new-folder");
const folderDialog = document.querySelector("#folder-dialog");
const createFolder = document.querySelector("#create-folder");
const folderName = document.querySelector("#folder-name");
const folderCategory = document.querySelector("#folder-category");
const folderFeedback = document.querySelector("#folder-feedback");
const template = document.querySelector("#job-template");
const editDialog = document.querySelector("#edit-dialog");
const editVideo = document.querySelector("#edit-video");
const editName = document.querySelector("#edit-name");
const editFolder = document.querySelector("#edit-folder-select");
const editFeedback = document.querySelector("#edit-feedback");
const folderEditDialog = document.querySelector("#folder-edit-dialog");
const renameFolder = document.querySelector("#rename-folder");
const renameFolderName = document.querySelector("#rename-folder-name");
const folderEditFeedback = document.querySelector("#folder-edit-feedback");
const editFolderButton = document.querySelector("#edit-folder");
const folderEditTitle = document.querySelector("#folder-edit-title");
const renameFolderLabel = document.querySelector("#rename-folder-label");
const saveFolderEdit = document.querySelector("#save-folder-edit");
const deleteFolderButton = document.querySelector("#delete-folder");
const diagnosticsDialog = document.querySelector("#diagnostics-dialog");
const diagnosticsLog = document.querySelector("#diagnostics-log");
const diagnosticsReason = document.querySelector("#diagnostics-reason");
const diagnosticsFeedback = document.querySelector("#diagnostics-feedback");
const copyDiagnostics = document.querySelector("#copy-diagnostics");
const closeDiagnostics = document.querySelector("#close-diagnostics");
let editing = null;
const rows = new Map();
// Remember the audio-only choice across sessions (like the watch-page quality),
// defaulting to off, and keep it set after submitting so a run of audio-only
// downloads stays audio. The choice applies to every URL in that submission.
const AUDIO_KEY = "audio-only";
audioOnly.checked = localStorage.getItem(AUDIO_KEY) === "1";
audioOnly.addEventListener("change", () => localStorage.setItem(AUDIO_KEY, audioOnly.checked ? "1" : "0"));
// Each library has a separate first-party pairing cookie. Switch the page
// itself so folders, disk status, folder creation and jobs stay on one origin.
function remember(key, value) {
  // Storage quota errors must not turn a successful submission into a retry.
  try { localStorage.setItem(key, value); } catch {}
}

const hostsKey = "download-hosts";
const folderKey = "download-folder";
const hostDialog = document.querySelector("#host-dialog");
const hostAddress = document.querySelector("#host-address");
let switching = false;

function hostLink(value) {
  try {
    const url = new URL(value);
    if (url.protocol !== "https:" || url.username || url.password || url.origin === location.origin) return null;
    if (url.pathname === "/pair" && !url.search && /^#[0-9a-f]{32}\.[0-9a-f]{64}$/.test(url.hash)) return url;
    if (url.pathname === "/") return new URL(url.origin);
  } catch {}
  return null;
}

function savedHosts() {
  const saved = (localStorage.getItem(hostsKey) ?? "").split("\n");
  return saved.filter(origin => hostLink(origin)?.origin === origin);
}

function renderHosts() {
  saveHost.replaceChildren(new Option(location.host, location.origin),
    ...savedHosts().map(origin => new Option(new URL(origin).host, origin)),
    new Option(labels.add_host, ""));
  saveHost.value = location.origin;
  saveHost.disabled = submitting || switching;
}

function switchToHost(url) {
  if (submitting || switching) return;
  switching = true;
  saveHost.disabled = submit.disabled = newChild.disabled = newFolder.disabled = saveFolder.disabled = true;
  saveFolder.replaceChildren();
  // Never store invitations or send draft URLs as query parameters.
  const draft = new URLSearchParams({download: input.value, audio: audioOnly.checked ? "1" : "0"});
  url.hash = url.hash ? url.hash + "&" + draft : draft.toString();
  location.assign(url.href);
}

function restoreDownload() {
  if (!location.hash.startsWith("#download=")) return;
  const draft = new URLSearchParams(location.hash.slice(1));
  history.replaceState(null, "", location.pathname + location.search);
  input.value = draft.get("download").slice(0, input.maxLength);
  if (draft.has("audio")) audioOnly.checked = draft.get("audio") === "1";
}

saveHost.addEventListener("change", () => {
  const target = hostLink(saveHost.value);
  if (target) return switchToHost(target);
  saveHost.value = location.origin;
  hostAddress.value = "";
  hostAddress.setCustomValidity("");
  hostDialog.showModal();
});
hostAddress.addEventListener("input", () => hostAddress.setCustomValidity(""));
document.querySelector("#close-host").addEventListener("click", () => hostDialog.close());
document.querySelector("#add-host").addEventListener("submit", event => {
  event.preventDefault();
  const target = hostLink(hostAddress.value);
  if (!target) {
    hostAddress.setCustomValidity(labels.invalid_host);
    hostAddress.reportValidity();
    return;
  }
  remember(hostsKey, [...new Set([target.origin, ...savedHosts()])].join("\n"));
  hostAddress.value = "";
  hostDialog.close();
  switchToHost(target);
});
window.addEventListener("pageshow", event => {
  if (!event.persisted || !labels) return;
  switching = false;
  selectionSignature = "";
  renderHosts();
  refresh();
});
restoreDownload();

// Inside the phone app: offer going back to its start page to pair another host.
if (/\bVideoDownloaderApp\//.test(navigator.userAgent)) {
  const switchHost = document.querySelector("#switch-host");
  switchHost.href = /Android/.test(navigator.userAgent)
    ? "http://tauri.localhost/index.html?switch=1"
    : "tauri://localhost/index.html?switch=1";
  switchHost.hidden = false;
}

// Direct first: inside the app, move to a clearly faster address of this host
// (e.g. Tailscale or a home network) instead of going through the relay.
async function probe(origin) {
  const started = performance.now();
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 2500);
  try {
    await fetch(`${origin}/api/labels`, { mode: "no-cors", cache: "no-store", signal: controller.signal });
    return performance.now() - started;
  } catch (_) {
    return Infinity;
  } finally {
    clearTimeout(timer);
  }
}

async function preferDirect() {
  if (!/\bVideoDownloaderApp\//.test(navigator.userAgent) || sessionStorage.getItem("route-checked")) return;
  sessionStorage.setItem("route-checked", "1");
  const response = await fetch("/api/origins", { cache: "no-store" }).catch(() => null);
  if (!response || !response.ok) return;
  const { origins } = await response.json();
  const others = origins.filter((origin) => origin !== location.origin);
  if (!others.length) return;
  const here = Math.min(await probe(location.origin), await probe(location.origin));
  const timed = await Promise.all(others.map(async (origin) => [origin, Math.min(await probe(origin), await probe(origin))]));
  const [best, time] = timed.sort((a, b) => a[1] - b[1])[0];
  if (time < here * 0.6 && here - time > 40) {
    location.replace(`/handoff/start?to=${encodeURIComponent(best)}`);
  }
}
preferDirect();
let labels;
let requestVersion = 0;
let submitting = false;
let latest = {jobs: [], folders: []};
let folderSignature = "";
let selectionSignature = "";
let recentSignature = "";
let continueSignature = "";
const lastStatus = new Map();
const finishedHere = new Set();
const orderTitles = new Intl.Collator(document.documentElement.lang, {numeric: true});
const megabytes = new Intl.NumberFormat(document.documentElement.lang, {
  style: "unit", unit: "megabyte", maximumFractionDigits: 1
});

async function api(path, body) {
  const options = body === undefined ? {} : {
    method: "POST",
    headers: {"Content-Type": "application/json"},
    body: JSON.stringify(body)
  };
  const response = await fetch(path, options);
  const result = await response.json();
  if (response.status === 401) location.replace("/pair");
  if (!response.ok) throw new Error(result.error ?? "connection");
  return result;
}

// Hue derived from a name gives each work a stable, distinct poster color.
const HUES = [28, 352, 268, 212, 172, 12, 236, 300, 196, 44];
function hueOf(text) {
  let hash = 0;
  for (const char of text ?? "") hash = (hash * 31 + char.codePointAt(0)) >>> 0;
  return HUES[hash % HUES.length];
}

function initialOf(text) {
  return [...(text ?? "").trim()][0]?.toUpperCase() ?? "";
}

const ICONS = {
  play: '<path d="M7 4.5v15l12-7.5z"/>',
  save: '<path d="M12 4v11m0 0-4.5-4.5M12 15l4.5-4.5M5 19.5h14"/>',
  music: '<path d="M9 18V6l10-2v12M9 18a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0Zm10-2a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0Z"/>'
};

function icon(name, filled = false) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("class", filled ? "icon fill" : "icon");
  svg.innerHTML = ICONS[name];
  return svg;
}

// Poster frame from the host; falls back to the color gradient if unavailable.
function thumb(jobId, position) {
  const img = document.createElement("img");
  img.alt = "";
  img.loading = "lazy";
  img.decoding = "async";
  img.src = `/thumb/${jobId}/${position}`;
  img.addEventListener("error", () => img.remove());
  return img;
}

// ---- "Preparing" glow ring ----------------------------------------------
// A loading ring runs around a card/row while the host prepares a playable copy.
// Only the first 6 on-screen animate; the rest show a static ring, and offscreen
// or background rings pause. Starting phase is a stable per-id offset (mod 2.4s),
// applied as a negative animation-delay so items don't march in lockstep.
// Must stay identical to the native GlowMath.stableHash/phaseOffsetSeconds, so a
// video starts at the same phase on every platform. Shared check vectors (also
// asserted in ReeldenTests/PreparingGlowTests): "demo-1/0"→0.008, "進撃/3"→0.373,
// "😀"→1.312, "a"→0.097, "ab"→0.705, ""→0. `for..of` iterates code points, so a
// non-BMP scalar (😀, U+1F600) hashes the same as Swift's unicodeScalars.
// The comet sweep animates the @property-registered --glow-angle; a browser that
// supports mask-composite but not the CSS Properties & Values API (older Safari /
// Firefox) would otherwise freeze the comet mid-arc. CSS.registerProperty ships
// alongside @property, so its absence flags that case: tag <html> and let the CSS
// fall back to the full static ring (see .no-glow-anim in app.css).
if (!(window.CSS && typeof CSS.registerProperty === "function")) {
  document.documentElement.classList.add("no-glow-anim");
}

function glowPhaseSeconds(id) {
  let hash = 0;
  for (const char of id ?? "") hash = (hash * 31 + char.codePointAt(0)) >>> 0;
  return (hash % 2400) / 1000;   // 0..<2.4s
}

// One shared IntersectionObserver + rAF-batched scheduler (not a timer per ring),
// so the 6-at-once cap and pausing stay in sync across every ring on the page.
const GLOW_CAP = 6;
let glowScheduled = false;
// Every observed host, so hosts dropped by replaceChildren / remove (which don't
// go through setPreparing(false)) can be swept and unobserved centrally.
const glowHosts = new Set();
const glowObserver = new IntersectionObserver(entries => {
  for (const entry of entries) entry.target.dataset.glowInView = entry.isIntersecting ? "1" : "";
  scheduleGlows();
});

function unobserveGlow(host) {
  glowObserver.unobserve(host);
  glowHosts.delete(host);
}

function scheduleGlows() {
  if (glowScheduled) return;
  glowScheduled = true;
  requestAnimationFrame(() => { glowScheduled = false; applyGlows(); });
}

function applyGlows() {
  // Sweep hosts that left the DOM through any path (replaceChildren, row.remove,
  // rows.delete); the global observer must not keep watching detached elements.
  for (const host of glowHosts) {
    if (!host.isConnected) unobserveGlow(host);
  }
  const hidden = document.hidden;
  let animating = 0;
  // querySelectorAll is in document order = top-to-bottom, left-to-right.
  for (const host of document.querySelectorAll(".preparing")) {
    const ring = host.querySelector(":scope > .glow-ring, :scope .poster-art > .glow-ring");
    if (!ring) continue;
    const visible = host.dataset.glowInView === "1" && !hidden;
    ring.classList.toggle("is-paused", !visible);
    const animate = visible && animating < GLOW_CAP;
    ring.classList.toggle("is-static", visible && !animate);
    if (animate) animating++;
  }
}

function glowRing(id) {
  const ring = document.createElement("span");
  ring.className = "glow-ring";
  ring.setAttribute("aria-hidden", "true");
  ring.style.setProperty("--glow-delay", `${-glowPhaseSeconds(id)}s`);
  return ring;
}

// A host element (card/row) enters or leaves the preparing state. Keeps the ring,
// the observer registration and the scheduler in sync. "Ring exists" and "is
// observed" are tracked separately: a cached row (the `rows` Map reuses the node)
// can keep its ring and class while being swept off the observer after it leaves
// the DOM, so re-adding it must re-observe even though the class is already set.
function setPreparing(host, on, id) {
  const already = host.classList.contains("preparing");
  host.classList.toggle("preparing", on);
  if (on) {
    if (!host.querySelector(".glow-ring")) {
      (host.querySelector(".poster-art") ?? host).append(glowRing(id));
    }
    // Register whenever not currently observed — this covers both the first time
    // and a cached row re-added to the DOM after a sweep (where `already` is true).
    if (!glowHosts.has(host)) {
      host.dataset.glowInView = "";          // re-evaluated on the next observer tick
      glowObserver.observe(host);
      glowHosts.add(host);
      scheduleGlows();
    }
  } else if (already) {
    unobserveGlow(host);
    host.querySelector(".glow-ring")?.remove();
    scheduleGlows();
  }
}

document.addEventListener("visibilitychange", scheduleGlows);

function posterItem(job, position, extra) {
  const item = document.createElement("li");
  const link = document.createElement("a");
  link.className = "poster";
  const playable = job.playable?.[position];
  link.href = playable ? `/watch/${job.id}/${position}` : `/files/${job.id}/${position}`;
  const art = document.createElement("span");
  art.className = "poster-art";
  art.style.setProperty("--hue", hueOf(job.folder ?? job.title));
  const initial = document.createElement("span");
  initial.className = "initial";
  initial.textContent = initialOf(folderLabel(job.folder ?? job.title));
  const play = document.createElement("span");
  play.className = "poster-play";
  play.append(icon(playable ? "play" : "save", playable));
  // Audio has no thumbnail; show a centred music glyph (not a folder initial,
  // which would look like a folder card) plus an audio badge.
  if (job.kind === "audio") {
    art.classList.add("audio");
    const glyph = icon("music");
    glyph.classList.add("poster-audio-glyph");
    art.append(glyph, play);
    const badge = document.createElement("span");
    badge.className = "badge-audio";
    badge.append(icon("music"), document.createTextNode(labels.audio_badge ?? ""));
    art.append(badge);
  } else {
    art.append(thumb(job.id, position), initial, play);
  }
  extra?.(art);
  const title = document.createElement("span");
  title.className = "poster-title";
  title.textContent = job.title;
  const meta = document.createElement("span");
  meta.className = "poster-meta";
  // Still preparing a playable copy: the meta line reads "preparing" (accent), and
  // a glow ring runs around the poster art.
  const preparing = !playable && job.kind !== "audio";
  meta.textContent = preparing ? (labels.preparing ?? "") : folderLabel(job.folder ?? "");
  link.append(art, title, meta);
  item.append(link);
  if (preparing) setPreparing(link, true, `${job.id}/${position}`);
  return item;
}

function jobButton(job, action, label) {
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = labels[label];
  if (action === "remove") button.className = "danger";
  button.addEventListener("click", async () => {
    const buttons = button.parentElement.querySelectorAll("button");
    buttons.forEach(item => { item.disabled = true; });
    try {
      await api(`/api/jobs/${job.id}/${action}`, {});
      if (action === "remove") rows.get(job.id)?.remove();
      feedback.textContent = "";
      await refresh();
    } catch (error) {
      feedback.textContent = labels[error.message] ?? labels.connection;
    } finally {
      buttons.forEach(item => { item.disabled = false; });
    }
  });
  return button;
}

// Plain-language failure text for a job: the host's `reason` when present
// (covers every category, including ones an older client's map lacks), else the
// local code map for older hosts, else the generic "download failed, open the
// diagnostics" copy — so an unrecognised code still tells the user something and
// points them at the log, matching the other platforms' generic fallback.
function failureText(job, labels) {
  return job.reason ?? labels[job.error] ?? labels.download_failed ?? "";
}

// "重試中 1/3" while a transient failure is being retried.
function retryText(retry, labels) {
  return labels.retrying.replace("{done}", retry.done).replace("{total}", retry.total);
}

function updateJob(job) {
  let row = rows.get(job.id);
  if (!row) {
    row = template.content.firstElementChild.cloneNode(true);
    rows.set(job.id, row);
  }
  row.querySelector(".host").textContent = job.host;
  row.querySelector(".host").hidden = !job.host;
  row.querySelector("h3").textContent = job.title;
  const thumbBox = row.querySelector(".job-thumb");
  thumbBox.style.setProperty("--hue", hueOf(job.folder ?? job.title));
  const isAudio = job.kind === "audio";
  thumbBox.classList.toggle("audio", isAudio);
  // A small music glyph in the thumb corner (SVG, not a bare ♪ char), kept clear
  // of the centred spinner; paired with a readable text tag for screen readers.
  let thumbAudio = thumbBox.querySelector(".thumb-audio");
  if (isAudio && !thumbAudio) {
    thumbAudio = icon("music");
    thumbAudio.classList.add("thumb-audio");
    thumbBox.append(thumbAudio);
  } else if (!isAudio && thumbAudio) {
    thumbAudio.remove();
  }
  const info = row.querySelector(".job-info");
  let audioTag = info.querySelector(".job-audio-tag");
  if (isAudio && !audioTag) {
    audioTag = document.createElement("span");
    audioTag.className = "job-audio-tag";
    audioTag.textContent = labels.audio_badge ?? "";
    info.insertBefore(audioTag, row.querySelector(".error"));
  } else if (!isAudio && audioTag) {
    audioTag.remove();
  }
  // A finished item still waiting on a playable copy: a glow ring wraps the row
  // and a visible "preparing" tag sits in the accent colour (the status column is
  // hidden in the library/search lists).
  const preparing = job.status === "done" && !isAudio
    && Array.isArray(job.playable) && job.playable.some(flag => !flag);
  let prepTag = info.querySelector(".job-prep-tag");
  if (preparing && !prepTag) {
    prepTag = document.createElement("span");
    prepTag.className = "job-prep-tag";
    prepTag.textContent = labels.preparing ?? "";
    info.insertBefore(prepTag, row.querySelector(".error"));
  } else if (!preparing && prepTag) {
    prepTag.remove();
  }
  setPreparing(row, preparing, job.id);
  if (job.status === "done" && !thumbBox.querySelector("img") && !isAudio && job.playable?.[0]) thumbBox.append(thumb(job.id, 0));
  const error = row.querySelector(".error");
  error.hidden = !job.error;
  error.textContent = failureText(job, labels);
  const progress = row.querySelector("progress");
  progress.hidden = job.status !== "running";
  const current = job.progress;
  if (current?.percent == null) progress.removeAttribute("value");
  else progress.value = current.percent;
  let status = labels.status[job.status];
  if (job.retry) {
    status = retryText(job.retry, labels);
  } else if (job.status === "running" && current) {
    if (current.percent === null) status = labels.progress_size.replace("{size}", megabytes.format(current.bytes / 1e6));
    else status = labels[current.estimated ? "progress_estimate" : "progress_exact"].replace("{percent}", current.percent);
  }
  row.querySelector(".status").textContent = status;
  if (row.dataset.status === job.status) return row;

  row.dataset.status = job.status;
  const actions = row.querySelector(".actions");
  actions.replaceChildren();
  if (job.status === "done") {
    job.files.forEach((filename, index) => {
      if (job.playable?.[index]) {
        const play = document.createElement("a");
        play.href = `/watch/${job.id}/${index}`;
        play.append(icon("play", true), job.files.length === 1 ? labels.watch : `${labels.watch} ${index + 1}`);
        play.className = "btn primary small";
        actions.append(play);
      }
      const link = document.createElement("a");
      link.href = `/files/${job.id}/${index}`;
      link.append(icon("save"), job.files.length === 1 ? labels.save : `${labels.save} ${index + 1}`);
      link.className = "btn small";
      link.download = filename;
      actions.append(link);
    });
    const edit = document.createElement("button");
    edit.type = "button";
    edit.className = "btn small";
    edit.textContent = labels.edit;
    edit.addEventListener("click", () => openEdit(job.id));
    actions.append(edit);
  } else {
    if (["queued", "running"].includes(job.status)) actions.append(jobButton(job, "cancel", "stop"));
    if (["canceled", "failed"].includes(job.status)) actions.append(jobButton(job, "retry", "retry"));
    if (job.status === "failed") {
      const diag = document.createElement("button");
      diag.type = "button";
      diag.textContent = labels.view_diagnostics;
      diag.addEventListener("click", () => openDiagnostics(job.id));
      actions.append(diag);
    }
    if (job.status !== "saving") actions.append(jobButton(job, "remove", "remove"));
  }
  return row;
}

function renderRows(target, jobs) {
  const ids = new Set(jobs.map(job => job.id));
  for (const child of [...target.children]) {
    if (!ids.has(child.dataset.jobId)) child.remove();
  }
  jobs.forEach((job, index) => {
    const row = updateJob(job);
    row.dataset.jobId = job.id;
    if (target.children[index] !== row) target.insertBefore(row, target.children[index] ?? null);
  });
}

function openFolder(name) {
  const url = new URL(location.href);
  if (name) url.searchParams.set("folder", name);
  else url.searchParams.delete("folder");
  history.pushState({}, "", url);
  renderFolders();
  if (name) folderTitle.focus();
  else folders.querySelector("button")?.focus();
}

function categoryList() {
  return latest?.categories ?? [];
}

function unfiledPath() {
  return latest?.unfiled ?? "";
}

function defaultCategory() {
  return unfiledPath().split("/")[0];
}

function categoryFor(path) {
  const [category] = (path ?? "").split("/");
  return categoryList().includes(category) ? category : defaultCategory();
}

function folderLabel(path) {
  return path.split("/").at(-1);
}

function parentFolder(path) {
  return path.includes("/") ? path.slice(0, path.lastIndexOf("/")) : categoryFor(path);
}

function renderFolders() {
  const byFolder = new Map(latest.folders.map(name => [name, []]));
  const assets = new Set();
  for (const job of latest.jobs) {
    if (job.status !== "done" || (job.asset && assets.has(job.asset))) continue;
    if (job.asset) assets.add(job.asset);
    byFolder.get(job.folder)?.push(job);
  }
  const current = new URL(location.href).searchParams.get("folder");
  const categories = categoryList();
  const selected = byFolder.get(current) ?? byFolder.get(`${defaultCategory()}/${current}`);
  const category = categories.includes(current) || selected ? categoryFor(current) : null;
  folderNav.hidden = !category;
  const path = selected && (byFolder.has(current) ? current : `${defaultCategory()}/${current}`);
  const parent = path || category;
  const children = new Map();
  for (const name of byFolder.keys()) {
    const key = parentFolder(name);
    if (!children.has(key)) children.set(key, []);
    children.get(key).push(name);
  }
  const inside = children.get(parent) ?? [];
  folders.hidden = Boolean(parent && !inside.length);
  newChild.dataset.parent = parent ?? "";
  newChild.textContent = selected ? labels.new_child : labels.new_folder;
  library.hidden = !selected;
  libraryEmpty.hidden = !selected || selected.length > 0 || inside.length > 0;
  backCategory.hidden = !selected;
  backCategory.dataset.parent = path ? parentFolder(path) : "";
  backCategory.textContent = backCategory.dataset.parent;
  folderTitle.textContent = selected ? folderLabel(current) : category ?? "";
  editFolderButton.hidden = selected ? path === unfiledPath() : !category;
  editFolderButton.textContent = selected ? labels.manage_folder : labels.manage_category;
  editFolderButton.dataset.kind = selected ? "folder" : "category";
  editFolderButton.dataset.folder = path || category || "";
  if (selected) {
    renderRows(library, selected.sort((a, b) => orderTitles.compare(a.title, b.title)));
  }
  const cards = (parent ? inside : categories).map(name =>
    [name, byFolder.get(name)?.length ?? 0, children.get(name)?.length ?? 0]);
  categoryEmpty.hidden = !category || Boolean(selected) || cards.length > 0;
  const signature = JSON.stringify([parent, cards]);
  if (signature === folderSignature) return;
  folderSignature = signature;
  folders.replaceChildren();
  for (const [name, total, nested] of cards) {
    const card = document.createElement("li");
    const button = document.createElement("button");
    button.type = "button";
    button.className = "folder-card";
    button.addEventListener("click", () => openFolder(name));
    const art = document.createElement("span");
    art.className = "poster-art";
    art.setAttribute("aria-hidden", "true");
    art.style.setProperty("--hue", hueOf(name));
    const initial = document.createElement("span");
    initial.className = "initial";
    initial.textContent = initialOf(folderLabel(name));
    art.append(initial);
    const text = document.createElement("span");
    text.className = "folder-label";
    text.textContent = folderLabel(name);
    const count = document.createElement("small");
    count.textContent = [
      nested || !parent ? labels.folder_count.replace("{count}", nested) : "",
      parent && (total || !nested) ? labels.count.replace("{count}", total) : "",
    ].filter(Boolean).join(" · ");
    text.append(count);
    button.append(art, text);
    card.append(button);
    folders.append(card);
  }
  if (!category) {
    const card = document.createElement("li");
    const button = document.createElement("button");
    button.type = "button";
    button.className = "folder-card add-card";
    button.addEventListener("click", () => openManage("new-category", ""));
    const art = document.createElement("span");
    art.className = "poster-art";
    art.setAttribute("aria-hidden", "true");
    art.innerHTML = '<svg class="icon plus" viewBox="0 0 24 24"><path d="M12 5v14M5 12h14"/></svg>';
    const text = document.createElement("span");
    text.className = "folder-label";
    text.textContent = labels.new_category;
    button.append(art, text);
    card.append(button);
    folders.append(card);
  }
}

// Newest finished downloads, so a quick download never seems to vanish.
function renderRecent(jobs) {
  const items = jobs.filter(job => job.status === "done" && job.host).slice(0, 10);
  recentSection.hidden = items.length === 0;
  const signature = JSON.stringify(items.map(job => [job.id, job.title, job.folder, job.playable, finishedHere.has(job.id)]));
  if (signature === recentSignature) return;
  recentSignature = signature;
  recent.replaceChildren(...items.map(job => posterItem(job, 0, art => {
    if (!finishedHere.has(job.id)) return;
    const badge = document.createElement("span");
    badge.className = "badge-new";
    badge.textContent = labels.new_badge;
    art.append(badge);
  })));
}

// Partly watched files on any device, most recent first.
function renderContinue(jobs) {
  const items = [];
  for (const job of jobs) {
    if (job.status !== "done" || !job.watched) continue;
    for (const [position, state] of Object.entries(job.watched)) {
      const ratio = state.duration ? state.seconds / state.duration : 0;
      if (ratio > 0.02 && ratio < 0.95 && job.playable?.[position]) items.push({job, position: Number(position), state, ratio});
    }
  }
  items.sort((a, b) => b.state.updated_at - a.state.updated_at);
  const shown = items.slice(0, 10);
  continueSection.hidden = shown.length === 0;
  const signature = JSON.stringify(shown.map(item => [item.job.id, item.job.title, item.job.folder, item.position, Math.round(item.ratio * 100)]));
  if (signature === continueSignature) return;
  continueSignature = signature;
  continueList.replaceChildren(...shown.map(item => {
    const node = posterItem(item.job, item.position, art => {
      const bar = document.createElement("span");
      bar.className = "poster-progress";
      const fill = document.createElement("span");
      fill.style.width = `${Math.round(item.ratio * 100)}%`;
      bar.append(fill);
      art.append(bar);
    });
    const minutes = Math.max(1, Math.round((item.state.duration - item.state.seconds) / 60));
    node.querySelector(".poster-meta").textContent = labels.watched_left.replace("{minutes}", minutes);
    return node;
  }));
}

function renderSearch() {
  const query = search.value.trim().toLocaleLowerCase();
  libraryBrowse.forEach(node => node.classList.toggle("searching", Boolean(query)));
  document.querySelector(".library").classList.toggle("searching", Boolean(query));
  if (!query) {
    searchResults.replaceChildren();
    searchEmpty.hidden = true;
    return;
  }
  const seen = new Set();
  const matches = latest.jobs.filter(job => {
    if (job.status !== "done" || (job.asset && seen.has(job.asset))) return false;
    if (job.asset) seen.add(job.asset);
    return `${job.title} ${job.folder}`.toLocaleLowerCase().includes(query);
  }).sort((a, b) => orderTitles.compare(a.title, b.title)).slice(0, 60);
  searchEmpty.hidden = matches.length > 0;
  renderRows(searchResults, matches);
}

function folderOptions(names) {
  return categoryList().map(category => {
    const group = document.createElement("optgroup");
    group.label = category;
    group.append(...names.filter(name => categoryFor(name) === category).map(name => new Option(name.slice(name.indexOf("/") + 1), name)));
    return group;
  }).filter(group => group.children.length > 0);
}

function skippedNotice(result) {
  return result.skipped ? labels.skipped_duplicates.replace("{count}", result.skipped) : "";
}

const pickEpisodes = document.querySelector("#pick-episodes");
const showFeeds = document.querySelector("#show-feeds");
const seriesDialog = document.querySelector("#series-dialog");
const seriesItems = document.querySelector("#series-items");
const seriesStatus = document.querySelector("#series-status");
const seriesAdd = document.querySelector("#series-add");
const wholeSeries = document.querySelector("#series-whole");
const selectPage = document.querySelector("#series-all");
const prevPage = document.querySelector("#series-back");
const nextPage = document.querySelector("#series-next");
const subscribe = document.querySelector("#series-subscribe");
let seriesVersion = 0;
let series;
const selectedLinks = () => [...seriesItems.querySelectorAll("input:checked")].map(node => node.value);

function updateSelection() {
  const count = selectedLinks().length;
  seriesAdd.disabled = count === 0;
  selectPage.textContent = count === seriesItems.childElementCount ? labels.deselect_page : labels.select_page;
}

async function loadSeries(page) {
  const version = ++seriesVersion;
  const {feeds, url} = series;
  series.page = page;
  seriesItems.replaceChildren();
  seriesStatus.textContent = labels.series_loading;
  for (const button of [seriesAdd, wholeSeries, selectPage, prevPage, nextPage, subscribe]) button.hidden = true;
  try {
    const data = feeds ? await api("/api/subscriptions") : await api("/api/playlist", {url, page});
    if (version !== seriesVersion) return;
    seriesStatus.textContent = "";
    if (feeds) {
      if (!data.feeds.length) seriesStatus.textContent = labels.feeds_empty;
      for (const feed of data.feeds) {
        const row = document.createElement("div");
        const remove = document.createElement("button");
        remove.type = "button";
        remove.textContent = labels.unsubscribe;
        remove.addEventListener("click", () => changeSeries("/api/subscriptions/" + feed.id + "/remove", {}));
        row.append([feed.url, feed.folder, feed.kind === "audio" && labels.audio_only,
          feed.failed && labels.feed_error].filter(Boolean).join(" · "), remove);
        seriesItems.append(row);
      }
      return;
    }
    for (const entry of data.entries) {
      const row = document.createElement("label");
      const check = document.createElement("input");
      check.type = "checkbox";
      check.value = entry.url;
      row.append(check, entry.title || entry.url);
      seriesItems.append(row);
    }
    if (!data.entries.length) seriesStatus.textContent = labels.playlist_empty;
    prevPage.hidden = page === 0;
    nextPage.hidden = !data.more;
    wholeSeries.hidden = !data.more && page === 0;
    seriesAdd.hidden = subscribe.hidden = selectPage.hidden = !data.entries.length;
    updateSelection();
  } catch (error) {
    if (version === seriesVersion) seriesStatus.textContent = labels[error.message] ?? labels.connection;
  }
}

function openSeries(feeds) {
  if (switching || submitting || !labels) return;
  if (!feeds && (!input.reportValidity() || submit.disabled)) return;
  series = {feeds, url: input.value, folder: saveFolder.value, audio: audioOnly.checked};
  document.querySelector("#series-title").textContent = feeds ? labels.feeds : labels.playlist;
  document.querySelector("#series-destination").textContent = feeds ? location.host :
    [location.host, series.folder, series.audio && labels.audio_only].filter(Boolean).join(" · ");
  seriesDialog.showModal();
  loadSeries(0);
}

async function changeSeries(path, body) {
  if (series.busy) return;
  series.busy = true;
  seriesStatus.textContent = labels.series_loading;
  const controls = [...seriesDialog.querySelectorAll("input,button")];
  controls.forEach(node => { node.disabled = true; });
  try {
    const result = await api(path, body);
    if (series.feeds) await loadSeries(0);
    else {
      remember(folderKey, series.folder);
      feedback.textContent = path === "/api/subscriptions" ? labels.subscribed : skippedNotice(result);
      seriesDialog.close();
      refresh();
    }
  } catch (error) {
    seriesStatus.textContent = labels[error.message] ?? labels.connection;
  } finally {
    series.busy = false;
    controls.forEach(node => { node.disabled = false; });
    updateSelection();
  }
}

seriesDialog.addEventListener("cancel", event => { if (series.busy) event.preventDefault(); });
seriesDialog.addEventListener("close", () => { ++seriesVersion; });
document.querySelector("#series-close").addEventListener("click", () => seriesDialog.close());
pickEpisodes.addEventListener("click", () => openSeries(false));
showFeeds.addEventListener("click", () => openSeries(true));
seriesItems.addEventListener("change", updateSelection);
selectPage.addEventListener("click", () => {
  const all = selectedLinks().length === seriesItems.childElementCount;
  for (const check of seriesItems.querySelectorAll("input")) check.checked = !all;
  updateSelection();
});
prevPage.addEventListener("click", () => loadSeries(series.page - 1));
nextPage.addEventListener("click", () => loadSeries(series.page + 1));
wholeSeries.addEventListener("click", () => {
  const {url, folder, audio} = series;
  if (confirm(labels.series_confirm)) changeSeries("/api/playlist/all", {url, folder, audio});
});
subscribe.addEventListener("click", () => {
  const {url, folder, audio} = series;
  changeSeries("/api/subscriptions", {url, folder, audio});
});
document.querySelector("#series-form").addEventListener("submit", event => {
  event.preventDefault();
  const {folder, audio} = series;
  if (!series.feeds && selectedLinks().length) changeSeries("/api/jobs", {urls: selectedLinks().join("\n"), folder, audio});
});

async function refresh() {
  const version = ++requestVersion;
  try {
    const data = await api("/api/jobs");
    if (version !== requestVersion || switching) return;
    const {jobs, folders: names, disk} = data;
    renderSpace(data.space);
    latest = data;
    if (!disk) feedback.textContent = labels.disk;
    else if ([labels.disk, labels.connection].includes(feedback.textContent)) feedback.textContent = "";
    saveFolder.disabled = !disk;
    newChild.disabled = newFolder.disabled = !disk;
    const signature = JSON.stringify([names, data.categories]);
    if (signature !== selectionSignature) {
      selectionSignature = signature;
      const previous = saveFolder.value || localStorage.getItem(folderKey);
      saveFolder.replaceChildren(...folderOptions(names));
      saveFolder.value = names.includes(previous) ? previous : names.includes(unfiledPath()) ? unfiledPath() : names[0] ?? "";
      const category = folderCategory.value;
      folderCategory.replaceChildren(...data.categories.flatMap(root =>
        [root, ...names.filter(name => name.startsWith(root + "/"))].map(name => new Option(name, name))));
      folderCategory.value = data.categories.includes(category) || names.includes(category) ? category : defaultCategory();
    }
    submit.disabled = !disk || submitting || !names.includes(saveFolder.value);
    updateLinkActions();
    showFeeds.disabled = submitting;
    const active = jobs.filter(job => job.status !== "done");
    transfers.hidden = active.length === 0;
    jobsCount.textContent = active.length ? String(active.length) : "";
    for (const job of jobs) {
      const before = lastStatus.get(job.id);
      if (before && before !== "done" && job.status === "done") finishedHere.add(job.id);
      lastStatus.set(job.id, job.status);
    }
    renderRecent(jobs);
    renderContinue(jobs);
    const visible = new Set(jobs.map(job => job.id));
    for (const [id, row] of rows) {
      if (!visible.has(id)) {
        row.remove();
        rows.delete(id);
      }
    }
    renderRows(list, active);
    renderFolders();
    renderSearch();
    // Sweep glow hosts dropped by this render's replaceChildren / row.remove paths.
    scheduleGlows();
  } catch {
    if (version !== requestVersion || switching) return;
    feedback.textContent = labels.connection;
    submit.disabled = true;
    saveFolder.disabled = true;
    newChild.disabled = newFolder.disabled = true;
  }
}

// Match the share-text delimiters used by source::links. The host still
// validates, canonicalizes and deduplicates the entire submission.
function updateLinkActions() {
  if (!labels) return;
  const count = input.value.match(/https?:\/\/[^\s<>"「」【】《》，。！？、]+/gi)?.length ?? 0;
  const label = count > 1 ? labels.add_batch.replace("{count}", count) : labels.add;
  if (submit.textContent !== label) submit.textContent = label;
  pickEpisodes.disabled = submit.disabled || count > 1;
}
input.addEventListener("input", updateLinkActions);

form.addEventListener("submit", async event => {
  event.preventDefault();
  if (!labels || submit.disabled || switching || submitting || !input.value.trim() || !latest.folders.includes(saveFolder.value)) return;
  submitting = true;
  saveHost.disabled = true;
  const folder = saveFolder.value;
  submit.disabled = true;
  updateLinkActions();
  input.readOnly = true;
  feedback.textContent = labels.checking;
  try {
    const result = await api("/api/jobs", {urls: input.value, folder, audio: audioOnly.checked, check: true});
    remember(folderKey, folder);
    // Links the host refused stay in the box next to the reason.
    const rejected = result.rejected ?? [];
    input.value = rejected.map(item => item.url).join("\n");
    feedback.textContent = [skippedNotice(result), rejected.length &&
      labels.some_rejected.replace("{count}", rejected.length) + (labels[rejected[0].error] ?? labels.download_failed)
    ].filter(Boolean).join(" ");
  } catch (error) {
    feedback.textContent = labels[error.message] ?? labels.connection;
  } finally {
    submitting = false;
    input.readOnly = false;
    updateLinkActions();
    saveHost.disabled = false;
    await refresh();
  }
});

document.querySelector("#back-folders").addEventListener("click", () => openFolder(null));
backCategory.addEventListener("click", () => openFolder(backCategory.dataset.parent));
window.addEventListener("popstate", () => { if (labels) renderFolders(); });
newChild.addEventListener("click", () => createInside(newChild.dataset.parent));
newFolder.addEventListener("click", () => createInside(newChild.dataset.parent || categoryFor(saveFolder.value)));
function createInside(parent) {
  folderName.value = "";
  folderFeedback.textContent = "";
  folderCategory.value = parent;
  folderDialog.showModal();
}
document.querySelector("#close-folder").addEventListener("click", () => folderDialog.close());
createFolder.addEventListener("submit", async event => {
  event.preventDefault();
  const button = createFolder.querySelector('button[type="submit"]');
  if (button.disabled) return;
  button.disabled = true;
  try {
    const result = await api("/api/folders", {name: folderName.value, category: folderCategory.value});
    await refresh();
    saveFolder.value = result.folder;
    folderDialog.close();
  } catch (error) {
    folderFeedback.textContent = labels[error.message] ?? labels.connection;
  } finally {
    button.disabled = false;
  }
});

// Renaming, moving and deleting finished videos, and renaming or deleting folders.
function openEdit(jobId) {
  const job = latest.jobs.find(item => item.id === jobId);
  if (!job) return;
  editing = job;
  editName.value = job.title;
  editFolder.replaceChildren(...folderOptions(latest.folders));
  editFolder.value = job.folder;
  editFeedback.textContent = "";
  editDialog.showModal();
}

// Fetches and shows the masked diagnostic log for a failed download, with a copy
// button. The log never leaves the host unless the person copies it themselves.
async function openDiagnostics(jobId) {
  diagnosticsReason.textContent = "";
  diagnosticsLog.textContent = "";
  diagnosticsFeedback.textContent = "";
  diagnosticsDialog.showModal();
  try {
    const result = await api(`/api/diagnostics/${jobId}`);
    diagnosticsReason.textContent = result.reason ?? "";
    diagnosticsLog.textContent = result.log?.trim() ? result.log : labels.diagnostics_empty;
  } catch (error) {
    diagnosticsLog.textContent = labels[error.message] ?? labels.connection;
  }
}

copyDiagnostics.addEventListener("click", async () => {
  try {
    await navigator.clipboard.writeText(diagnosticsLog.textContent);
    diagnosticsFeedback.textContent = labels.copied;
  } catch {
    diagnosticsFeedback.textContent = labels.copy_failed;
  }
});
closeDiagnostics.addEventListener("click", () => diagnosticsDialog.close());

async function busy(form, action, feedbackNode) {
  const buttons = form.querySelectorAll("button");
  if ([...buttons].some(button => button.disabled)) return false;
  buttons.forEach(button => { button.disabled = true; });
  try {
    await action();
    await refresh();
    return true;
  } catch (error) {
    feedbackNode.textContent = labels[error.message] ?? labels.connection;
    return false;
  } finally {
    buttons.forEach(button => { button.disabled = false; });
  }
}

editVideo.addEventListener("submit", async event => {
  event.preventDefault();
  const job = editing;
  const body = {};
  if (editName.value.trim() !== job.title) body.name = editName.value;
  if (editFolder.value !== job.folder) body.folder = editFolder.value;
  if (!Object.keys(body).length) return editDialog.close();
  if (await busy(editVideo, () => api(`/api/jobs/${job.id}`, body), editFeedback)) editDialog.close();
});
document.querySelector("#close-edit").addEventListener("click", () => editDialog.close());
document.querySelector("#delete-video").addEventListener("click", async () => {
  const job = editing;
  if (!confirm(labels.delete_video_confirm.replace("{name}", job.title))) return;
  if (await busy(editVideo, () => api(`/api/jobs/${job.id}/delete`, {}), editFeedback)) {
    rows.get(job.id)?.remove();
    rows.delete(job.id);
    editDialog.close();
  }
});

// One dialog renames or deletes a folder or category, or names a new category.
let managing = {kind: "folder", path: ""};
function openManage(kind, path) {
  managing = {kind, path};
  const folder = kind === "folder";
  folderEditTitle.textContent = labels[{folder: "manage_folder", category: "manage_category"}[kind] ?? "new_category"];
  renameFolderLabel.textContent = folder ? labels.folder_name : labels.category_name;
  deleteFolderButton.textContent = folder ? labels.delete_folder : labels.delete_category;
  deleteFolderButton.hidden = kind === "new-category";
  saveFolderEdit.textContent = kind === "new-category" ? labels.create_folder : labels.save_changes;
  renameFolderName.value = path ? folderLabel(path) : "";
  folderEditFeedback.textContent = "";
  folderEditDialog.showModal();
}

function showFolder(name) {
  const url = new URL(location.href);
  url.searchParams.set("folder", name);
  history.replaceState({}, "", url);
  folderSignature = "";
  renderFolders();
}

editFolderButton.addEventListener("click", () => openManage(editFolderButton.dataset.kind, editFolderButton.dataset.folder));
document.querySelector("#close-folder-edit").addEventListener("click", () => folderEditDialog.close());
renameFolder.addEventListener("submit", async event => {
  event.preventDefault();
  const {kind, path} = managing;
  const name = renameFolderName.value.trim();
  const request = {
    folder: () => api("/api/folders/rename", {folder: path, name}),
    category: () => api("/api/categories/rename", {category: path, name}),
    "new-category": () => api("/api/categories/add", {name}),
  }[kind];
  if (!await busy(renameFolder, request, folderEditFeedback)) return;
  folderEditDialog.close();
  showFolder(kind === "folder" ? `${parentFolder(path)}/${name}` : name);
});
deleteFolderButton.addEventListener("click", async () => {
  const {kind, path} = managing;
  const folder = kind === "folder";
  const question = folder ? labels.delete_folder_confirm : labels.delete_category_confirm;
  if (!confirm(question.replace("{name}", folderLabel(path)))) return;
  const request = folder
    ? () => api("/api/folders/delete", {folder: path})
    : () => api("/api/categories/delete", {category: path});
  if (await busy(renameFolder, request, folderEditFeedback)) {
    folderEditDialog.close();
    openFolder(folder ? parentFolder(path) : null);
  }
});

// Links shared from the phone's share sheet (or an iOS Shortcut) open "/?add=…".
function prefillShared() {
  const url = new URL(location.href);
  const shared = ["add", "add_text", "add_title"].map(key => url.searchParams.get(key) ?? "").join(" ");
  const links = shared.match(/https?:\/\/[^\s<>"]+/g);
  ["add", "add_text", "add_title"].forEach(key => url.searchParams.delete(key));
  history.replaceState({}, "", url);
  if (!links) return;
  input.value = [...new Set(links)].join("\n");
  feedback.textContent = "";
  const hint = document.createElement("p");
  hint.className = "hint";
  hint.textContent = labels.shared_hint;
  form.append(hint);
  input.focus();
  form.addEventListener("submit", () => hint.remove(), {once: true});
}

search.addEventListener("input", () => { if (labels) renderSearch(); });

function gigabytes(bytes) {
  return (bytes / 1e9).toFixed(bytes < 1e10 ? 1 : 0);
}

/** Free space on the library disk; queued downloads wait while it is full. */
function renderSpace(space) {
  const node = document.querySelector("#space");
  if (!space) {
    node.textContent = "";
    return;
  }
  node.textContent = labels.space_free.replace("{free}", gigabytes(space.free));
  node.classList.toggle("warn", space.low);
  const notice = space.full ? labels.space_full : space.low ? labels.space_low : "";
  if (notice) feedback.textContent = notice;
  else if ([labels.space_full, labels.space_low].includes(feedback.textContent)) feedback.textContent = "";
}

// "Download finished" notifications (browsers and home-screen web apps).
function keyBytes(text) {
  const raw = atob(text.replace(/-/g, "+").replace(/_/g, "/"));
  return Uint8Array.from(raw, (char) => char.charCodeAt(0));
}

async function setupNotifications() {
  const button = document.querySelector("#notify");
  if (!("serviceWorker" in navigator) || !("PushManager" in window) || !("Notification" in window)) return;
  const registration = await navigator.serviceWorker.register("/sw.js").catch(() => null);
  const info = registration && await api("/api/push").catch(() => null);
  if (!info || Notification.permission === "denied") return;
  const current = await registration.pushManager.getSubscription();
  if (current && info.endpoints.includes(current.endpoint)) return;
  if (current && Notification.permission === "granted") {
    await api("/api/push", current.toJSON()).catch(() => {});
    return;
  }
  button.hidden = false;
  button.addEventListener("click", async () => {
    if (await Notification.requestPermission() !== "granted") {
      feedback.textContent = labels.notify_denied;
      return;
    }
    try {
      const subscription = await registration.pushManager.subscribe({
        userVisibleOnly: true, applicationServerKey: keyBytes(info.key),
      });
      await api("/api/push", subscription.toJSON());
      button.hidden = true;
      feedback.textContent = labels.notify_on;
    } catch (error) {
      feedback.textContent = labels[error.message] ?? labels.connection;
    }
  });
}

async function start() {
  try {
    labels = await api("/api/labels");
    renderHosts();
    prefillShared();
    setupNotifications();
  } catch {
    setTimeout(start, 2500);
    return;
  }
  await refresh();
  setInterval(refresh, 2200);
}
start();
