"use strict";

// Resumes where any device left off, saves progress, and reports start-up
// time and stalls so playback quality can be measured (PRD §7).
const video = document.querySelector("#player");
const quality = document.querySelector("#quality");
const {job, position, src} = video.dataset;
const variants = (video.dataset.variants || "").split(",").filter(Boolean);
const original = video.dataset.original === "1";
// Audio-only items have no picture; mark the page so the player shows art.
const isAudio = video.dataset.kind === "audio";
document.body.classList.toggle("audio", isAudio);
if (isAudio) {
  // The picture-in-picture and full-screen controls are meaningless for audio.
  video.disablePictureInPicture = true;
  video.setAttribute("controlsList", "nofullscreen");
  // Tint the art with the same content-derived hue as this item's library poster
  // (same HUES/hueOf as app.js). The displayed folder un-spaces back to its path.
  const HUES = [28, 352, 268, 212, 172, 12, 236, 300, 196, 44];
  const hueOf = (text) => {
    let hash = 0;
    for (const char of text ?? "") hash = (hash * 31 + char.codePointAt(0)) >>> 0;
    return HUES[hash % HUES.length];
  };
  const folder = document.querySelector(".watch-meta span")?.textContent?.trim().replaceAll(" / ", "/");
  const hue = hueOf(folder || video.getAttribute("aria-label") || "");
  document.querySelector(".player")?.style.setProperty("--hue", hue);
}
const QUALITY_KEY = "video-quality";
let resumeAt = Number(video.dataset.resume) || 0;
let requestedAt = 0;
let startupMs = null;
let stalls = 0;
let stallMs = 0;
let stalledSince = 0;
let lastSaved = 0;
let reported = false;

function sourceFor(choice) {
  if (!original) return `${src}?q=${choice === "compact" && variants.includes("compact") ? "compact" : "compat"}`;
  return choice === "compact" && variants.includes("compact") ? `${src}?q=compact` : src;
}

function load(choice, at) {
  resumeAt = at;
  requestedAt = performance.now();
  startupMs = null;
  video.src = sourceFor(choice);
  video.load();
}

function save(final = false) {
  if (!video.duration || !Number.isFinite(video.duration)) return;
  const body = {id: job, position: Number(position), seconds: video.currentTime, duration: video.duration};
  if (final && !reported && startupMs !== null) {
    reported = true;
    body.metrics = {
      startup_ms: Math.round(startupMs), stalls, stall_ms: Math.round(stallMs),
      variant: quality.value || (original ? "" : "compat"), network: navigator.connection?.effectiveType ?? ""
    };
  }
  lastSaved = Date.now();
  fetch("/api/progress", {
    method: "POST", keepalive: true, credentials: "same-origin",
    headers: {"Content-Type": "application/json"}, body: JSON.stringify(body)
  }).catch(() => {});
}

video.addEventListener("loadedmetadata", () => {
  if (resumeAt > 3 && resumeAt < video.duration - 5) video.currentTime = resumeAt;
});
video.addEventListener("playing", () => {
  if (startupMs === null) startupMs = performance.now() - requestedAt;
  if (stalledSince) {
    stallMs += performance.now() - stalledSince;
    stalledSince = 0;
  }
});
video.addEventListener("waiting", () => {
  if (startupMs !== null && !video.seeking) {
    stalls += 1;
    stalledSince = performance.now();
  }
});
video.addEventListener("timeupdate", () => {
  if (!video.paused && Date.now() - lastSaved > 5000) save();
});
video.addEventListener("pause", () => save());
video.addEventListener("ended", () => {
  save(true);
  document.querySelector("#next-link")?.focus();
});
document.addEventListener("visibilitychange", () => { if (document.hidden) save(true); });
window.addEventListener("pagehide", () => save(true));

if (variants.includes("compact")) {
  quality.closest(".quality").hidden = false;
  quality.value = localStorage.getItem(QUALITY_KEY) === "compact" ? "compact" : "";
  quality.addEventListener("change", () => {
    localStorage.setItem(QUALITY_KEY, quality.value);
    const at = video.currentTime;
    const playing = !video.paused;
    load(quality.value, at);
    if (playing) video.play().catch(() => {});
  });
}
load(quality.value, resumeAt);
video.play().catch(() => {});
