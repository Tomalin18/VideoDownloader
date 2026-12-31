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

const SPEED_KEY = "video-speed-hundredths";
const options = document.querySelector("#options-panel");
const speedPanel = document.querySelector("#speed-panel");
const speedSlider = document.querySelector("#speed-slider");
const speedLabel = value => options.dataset.format.replace("{value}", (value / 100).toFixed(2));
const minSpeed = Number(speedSlider.min);
const maxSpeed = Number(speedSlider.max);
let speed = 100;

function preference(key) {
  try { return localStorage.getItem(key); } catch { return null; }
}

function remember(key, value) {
  try { localStorage.setItem(key, value); } catch { /* Session-only when storage is blocked. */ }
}

const savedSpeed = Number(preference(SPEED_KEY));
if (Number.isInteger(savedSpeed) && savedSpeed >= minSpeed && savedSpeed <= maxSpeed) speed = savedSpeed;

function displaySpeed() {
  const label = speedLabel(speed);
  speedPanel.querySelector("output").value = label;
  speedSlider.value = speed;
  speedSlider.setAttribute("aria-valuetext", label);
  for (const button of speedPanel.querySelectorAll("[data-step]")) {
    button.disabled = Number(button.dataset.step) < 0 ? speed === minSpeed : speed === maxSpeed;
  }
  for (const button of speedPanel.querySelectorAll("[data-speed]")) {
    button.setAttribute("aria-pressed", String(Number(button.dataset.speed) === speed));
  }
}

function applySpeed(value) {
  speed = Math.max(minSpeed, Math.min(maxSpeed, value));
  video.defaultPlaybackRate = speed / 100;
  video.playbackRate = speed / 100;
  remember(SPEED_KEY, speed);
  displaySpeed();
}

for (const value of [50, 100, 125, 150, 200]) {
  const button = document.createElement("button");
  button.dataset.speed = value;
  button.textContent = speedLabel(value);
  button.addEventListener("click", () => applySpeed(value));
  document.querySelector("#speed-presets").append(button);
}
for (const button of speedPanel.querySelectorAll("[data-step]")) {
  button.addEventListener("click", () => applySpeed(speed + Number(button.dataset.step)));
}
speedSlider.addEventListener("input", () => applySpeed(speedSlider.valueAsNumber));
// A native speed selection also becomes the default for subsequent loads.
video.addEventListener("ratechange", () => {
  if (!video.readyState) return;
  const value = Math.round(video.playbackRate * 100);
  if (value >= minSpeed && value <= maxSpeed && value !== speed) applySpeed(value);
});
displaySpeed();


function sourceFor(choice) {
  if (!original) return `${src}?q=${choice === "compact" && variants.includes("compact") ? "compact" : "compat"}`;
  return choice === "compact" && variants.includes("compact") ? `${src}?q=compact` : src;
}

let switching = false;
function load(choice, at) {
  resumeAt = at;
  requestedAt = performance.now();
  startupMs = null;
  video.defaultPlaybackRate = speed / 100;
  video.src = sourceFor(choice);
  video.load();
  video.playbackRate = speed / 100;
}

function save(final = false) {
  if (switching || !video.duration || !Number.isFinite(video.duration)) return;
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
  if (switching || (resumeAt > 3 && resumeAt < video.duration - 5)) video.currentTime = resumeAt;
  switching = false;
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

if (!isAudio && variants.includes("compact")) {
  quality.closest(".quality").hidden = false;
  quality.value = preference(QUALITY_KEY) === "compact" ? "compact" : "";
  quality.addEventListener("change", () => {
    remember(QUALITY_KEY, quality.value);
    const at = switching || !video.readyState ? resumeAt : video.currentTime;
    switching = true;
    const playing = !video.paused;
    load(quality.value, at);
    if (playing) video.play().catch(() => {});
  });
}
load(quality.value, resumeAt);
video.play().catch(() => {});

// Keep the menu in the fullscreen element. A browser with no dialog support
// keeps its own transport controls and can still open the panel inline.
const stage = video.closest(".player");
const more = document.querySelector("#player-options");
const bar = stage.querySelector(".transport");
const timeline = document.querySelector("#timeline");
const clock = document.querySelector("#clock");
const play = document.querySelector("#play");
const mute = document.querySelector("#mute");
const volume = document.querySelector("#volume");
const fullscreen = document.querySelector("#fullscreen");
const pip = document.querySelector("#pip");
const airplay = document.querySelector("#airplay");
const failed = document.querySelector("#player-failed");
let sleepTimer;

function reveal() {
  stage.classList.remove("idle");
  clearTimeout(sleepTimer);
  if (!video.paused && !options.open && failed.hidden) {
    sleepTimer = setTimeout(() => stage.classList.add("idle"), 3000);
  }
}
function closeOptions() {
  if (options.close) options.close();
  else options.removeAttribute("open");
  reveal();
}
more.hidden = false;
more.addEventListener("click", () => {
  if (options.open) return closeOptions();
  if (options.showModal) options.showModal();
  else options.setAttribute("open", "");
  reveal();
});
options.addEventListener("close", reveal);
options.addEventListener("click", event => {
  if (event.target !== options) return;
  const rect = options.getBoundingClientRect();
  if (event.clientX < rect.left || event.clientX > rect.right ||
      event.clientY < rect.top || event.clientY > rect.bottom) closeOptions();
});
document.querySelector("#close-options").addEventListener("click", closeOptions);

// Audio tracks and text tracks are independent. Some browsers do not
// expose alternate audio tracks, even when the media has several.
const trackControl = document.querySelector("#audio-tracks");
const trackChoice = document.querySelector("#audio-choice");
function trackNames(tracks) {
  const locale = document.documentElement.lang;
  const names = Intl.DisplayNames && new Intl.DisplayNames([locale], {type: "language"});
  const labels = tracks.map(track => {
    if (track.label) return track.label;
    if (!track.language || track.language === "und") return "";
    try { return names?.of(track.language) || track.language; }
    catch { return track.language; }
  });
  return labels.map((label, index) => {
    if (label && labels.indexOf(label) === labels.lastIndexOf(label)) return label;
    const number = trackChoice.dataset.number.replace("{number}", index + 1);
    return label ? number + " · " + label : number;
  });
}
function refreshAudioTracks() {
  const tracks = Array.from(video.audioTracks || []);
  trackControl.hidden = tracks.length < 2;
  if (trackControl.hidden) return;
  trackChoice.replaceChildren(...trackNames(tracks).map((name, index) => new Option(name, String(index))));
  trackChoice.selectedIndex = tracks.findIndex(track => track.enabled);
}
if (video.audioTracks) {
  for (const type of ["addtrack", "removetrack", "change"]) {
    video.audioTracks.addEventListener(type, refreshAudioTracks);
  }
  video.addEventListener("loadedmetadata", refreshAudioTracks);
  video.addEventListener("emptied", () => { trackControl.hidden = true; });
  trackChoice.addEventListener("change", () => {
    const tracks = Array.from(video.audioTracks);
    const selected = tracks[trackChoice.selectedIndex];
    if (!selected) return;
    selected.enabled = true;
    for (const track of tracks) if (track !== selected) track.enabled = false;
    refreshAudioTracks();
    reveal();
  });
  refreshAudioTracks();
}

function timecode(seconds) {
  const n = Number.isFinite(seconds) ? Math.round(Math.max(0, seconds)) : 0;
  const parts = [Math.floor(n / 60) % 60, n % 60];
  if (n >= 3600) parts.unshift(Math.floor(n / 3600));
  return parts.map((part, index) => String(part).padStart(index ? 2 : 1, "0")).join(":");
}

function updateClock() {
  const duration = Number.isFinite(video.duration) ? video.duration : 0;
  timeline.disabled = !duration;
  timeline.max = duration;
  timeline.value = video.currentTime;
  clock.textContent = timecode(video.currentTime) + " / " + timecode(duration);
  timeline.setAttribute("aria-valuetext", clock.textContent);
}
function toggleIcon(button, active) {
  button.dataset.initial ??= button.getAttribute("aria-label");
  button.setAttribute("aria-label", active ? button.dataset.alt : button.dataset.initial);
  button.querySelectorAll("path").forEach((path, i) => path.toggleAttribute("hidden", i !== Number(active)));
}
function togglePlay() {
  if (video.paused) video.play().catch(reveal);
  else video.pause();
}
function restoreNative() {
  stage.insertBefore(more, bar);
  video.controls = true;
  bar.hidden = true;
  stage.classList.remove("custom");
  reveal();
}
async function toggleFullScreen() {
  try {
    if (document.fullscreenElement) await document.exitFullscreen();
    else if (document.fullscreenEnabled) await stage.requestFullscreen();
    else video.webkitEnterFullscreen();
  } catch {
    restoreNative();
  }
}

if (options.showModal) {
  bar.append(more);
  bar.hidden = false;
  stage.classList.add("custom");
  video.controls = false;
  for (const type of ["loadedmetadata", "durationchange", "timeupdate", "emptied"]) {
    video.addEventListener(type, updateClock);
  }
  for (const type of ["play", "pause", "ended"]) {
    video.addEventListener(type, () => {
      toggleIcon(play, !video.paused);
      reveal();
    });
  }
  video.addEventListener("error", () => { failed.hidden = false; reveal(); });
  video.addEventListener("loadstart", () => { failed.hidden = true; });
  video.addEventListener("volumechange", () => {
    volume.value = video.volume;
    toggleIcon(mute, video.muted || video.volume === 0);
  });
  for (const type of ["pointermove", "pointerdown", "focusin", "keydown"]) stage.addEventListener(type, reveal);
  play.addEventListener("click", togglePlay);
  let touch = false;
  video.addEventListener("pointerdown", event => { touch = event.pointerType === "touch"; });
  video.addEventListener("click", () => {
    if (!video.controls && (!touch || video.paused)) togglePlay();
  });
  timeline.addEventListener("input", () => { video.currentTime = timeline.valueAsNumber; });
  mute.addEventListener("click", () => {
    if (!video.volume) { video.volume = 1; video.muted = false; }
    else video.muted = !video.muted;
  });
  volume.addEventListener("input", () => {
    video.muted = false;
    video.volume = volume.valueAsNumber;
  });
  if (!isAudio && (document.fullscreenEnabled || video.webkitEnterFullscreen)) {
    fullscreen.hidden = false;
    fullscreen.addEventListener("click", toggleFullScreen);
    video.addEventListener("dblclick", () => { if (!video.controls) toggleFullScreen(); });
    document.addEventListener("fullscreenchange", () => toggleIcon(fullscreen, !!document.fullscreenElement));
  }
  if (!isAudio && document.pictureInPictureEnabled && video.requestPictureInPicture) {
    pip.hidden = false;
    pip.addEventListener("click", async () => {
      try {
        if (document.pictureInPictureElement) await document.exitPictureInPicture();
        else await video.requestPictureInPicture();
      } catch { restoreNative(); }
    });
  } else if (!isAudio && video.webkitSupportsPresentationMode && video.webkitSetPresentationMode) {
    video.addEventListener("loadedmetadata", () => {
      pip.hidden = !video.webkitSupportsPresentationMode("picture-in-picture");
    });
    pip.addEventListener("click", () => {
      try {
        video.webkitSetPresentationMode(video.webkitPresentationMode === "picture-in-picture" ? "inline" : "picture-in-picture");
      } catch { restoreNative(); }
    });
  }
  if (video.webkitShowPlaybackTargetPicker) {
    airplay.hidden = false;
    airplay.addEventListener("click", () => video.webkitShowPlaybackTargetPicker());
  }
  stage.addEventListener("keydown", event => {
    if (video.controls || options.open || event.target.closest("button,input,select,summary")) return;
    if (event.key === " ") togglePlay();
    else if (event.key === "ArrowRight") video.currentTime += 10;
    else if (event.key === "ArrowLeft") video.currentTime = Math.max(0, video.currentTime - 10);
    else return;
    event.preventDefault();
  });
  video.tabIndex = 0;
  toggleIcon(play, !video.paused);
  updateClock();
  reveal();
}

// Reuse the same host records and mutations as the native apps.
const marks = document.querySelector("#marks");
const editor = document.querySelector("#mark-form");
const note = document.querySelector("#mark-note");
const submitMark = editor.querySelector("button[type=submit]");
const addLabel = submitMark.textContent;
const cancelEdit = document.querySelector("#cancel-edit");
const markError = document.querySelector("#mark-error");
const markURL = "/api/bookmarks/" + encodeURIComponent(job) + "/" + encodeURIComponent(position);
const actionURL = (id, action) => "/api/bookmark/" + encodeURIComponent(id) + "/" + action;
let editing = null;
let busy = false;

function editMark(mark) {
  editing = mark?.id ?? null;
  note.value = mark?.note ?? "";
  cancelEdit.hidden = !editing;
  submitMark.textContent = editing ? submitMark.dataset.save : addLabel;
  if (editing) note.focus();
}

function markRow(mark) {
  const row = document.createElement("li");
  const action = (label, handler) => {
    const button = document.createElement("button");
    button.textContent = label;
    button.addEventListener("click", handler);
    row.append(button);
  };
  action([timecode(mark.seconds), mark.note].filter(Boolean).join(" · "), () => {
    if (!video.readyState) { resumeAt = mark.seconds; switching = true; }
    else video.currentTime = mark.seconds;
    closeOptions();
  });
  action(marks.dataset.edit, () => editMark(mark));
  action(marks.dataset.delete, () => {
    if (window.confirm(marks.dataset.confirm)) refreshMarks(actionURL(mark.id, "delete"), {});
  });
  return row;
}

async function refreshMarks(url, body) {
  if (busy) return;
  busy = true;
  markError.hidden = true;
  const disable = value => options.querySelectorAll("#bookmarks button, #mark-note")
    .forEach(control => { control.disabled = value; });
  disable(true);
  try {
    if (url) {
      const result = await fetch(url, {
        method: "POST", credentials: "same-origin", headers: {"Content-Type": "application/json"},
        body: JSON.stringify(body)
      });
      if (!result.ok) throw new Error();
      if (body.note !== undefined || (editing && url === actionURL(editing, "delete"))) editMark(null);
    }
    const result = await fetch(markURL, {cache: "no-store", credentials: "same-origin"});
    if (!result.ok) throw new Error();
    const {bookmarks} = await result.json();
    marks.replaceChildren(...bookmarks.map(markRow));
    document.querySelector("#mark-empty").hidden = bookmarks.length !== 0;
  } catch {
    markError.hidden = false;
  } finally {
    busy = false;
    disable(false);
  }
}

document.querySelector("#bookmarks").addEventListener("toggle", event => {
  if (event.target.open) refreshMarks();
});
options.addEventListener("close", () => { document.querySelector("#bookmarks").open = false; });
markError.querySelector("button").addEventListener("click", () => refreshMarks());
cancelEdit.addEventListener("click", () => editMark(null));
editor.addEventListener("submit", event => {
  event.preventDefault();
  if (editing) refreshMarks(actionURL(editing, "edit"), {note: note.value});
  else refreshMarks(markURL, {seconds: video.readyState ? video.currentTime : resumeAt, note: note.value});
});
