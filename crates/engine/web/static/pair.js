"use strict";

const pairForm = document.querySelector("#pair-form");
const pairFeedback = document.querySelector("#pair-feedback");
const retryPairing = document.querySelector("#retry-pairing");
let pairingLabels;
let pairingState;
let pollingPair = false;

// The Mac app's library window brings its own owner invitation and device name
// (apps/host/src/main.rs show_library) and signs itself in without asking.
const hostWindow = window.__REELDEN_HOST__;
// Fragments stay outside HTTP/access logs; remove the invitation before any API call.
const [invitation, draft] = location.hash.slice(1).split("&download=", 2);
const incomingPairing = invitation
  || (hostWindow && !sessionStorage.getItem("video-pairing") ? hostWindow.invite.split("#")[1] ?? "" : "");
const invitationLink = `${location.origin}/pair#${incomingPairing}`;
history.replaceState(null, "", location.pathname);
try {
  if (/^[0-9a-f]{32}\.[0-9a-f]{64}$/.test(incomingPairing)) {
    const [id, token] = incomingPairing.split(".");
    const bytes = crypto.getRandomValues(new Uint8Array(32));
    const claim = Array.from(bytes, byte => byte.toString(16).padStart(2, "0")).join("");
    sessionStorage.setItem("video-pairing", JSON.stringify({id, token, claim, draft}));
  }
  pairingState = JSON.parse(sessionStorage.getItem("video-pairing") ?? "null");
} catch {
  pairingState = null;
}

function savePairing() {
  sessionStorage.setItem("video-pairing", JSON.stringify(pairingState));
}

async function pollPairing() {
  if (pollingPair) return;
  pollingPair = true;
  retryPairing.hidden = true;
  try {
    const result = await deviceApi("/api/pairing/status", {id: pairingState.id, claim: pairingState.claim});
    if (result.status === "approved") {
      sessionStorage.removeItem("video-pairing");
      location.replace(pairingState.draft ? "/#download=" + pairingState.draft : "/");
      return;
    }
    pairFeedback.textContent = pairingLabels.pairing_waiting;
    pairFeedback.classList.add("waiting");
    setTimeout(pollPairing, 1500);
  } catch (error) {
    pairFeedback.classList.remove("waiting");
    pairFeedback.textContent = pairingLabels[error.message] ?? pairingLabels.connection;
    if (["pairing_expired", "pairing_used"].includes(error.message)) {
      sessionStorage.removeItem("video-pairing");
    } else retryPairing.hidden = false;
  } finally {
    pollingPair = false;
  }
}

pairForm.addEventListener("submit", async event => {
  event.preventDefault();
  const button = pairForm.querySelector("button");
  if (button.disabled) return;
  button.disabled = true;
  try {
    pairingState.name = document.querySelector("#device-name").value.trim();
    savePairing();
    await deviceApi("/api/pairing/claim", pairingState);
    delete pairingState.token;
    savePairing();
    pairForm.hidden = true;
    await pollPairing();
  } catch (error) {
    pairFeedback.textContent = pairingLabels[error.message] ?? pairingLabels.connection;
  } finally {
    button.disabled = false;
  }
});
retryPairing.addEventListener("click", pollPairing);

// Inside the Reelden app: scan with the app's own scanner (its start page).
// In a phone browser with a fresh invitation (camera app scans open the browser): offer the app.
const inApp = navigator.userAgent.includes("VideoDownloaderApp/");
const android = /Android/.test(navigator.userAgent);
const freshInvitation = /^[0-9a-f]{32}\.[0-9a-f]{64}$/.test(incomingPairing);
if (inApp && !freshInvitation) {
  const scan = document.querySelector("#scan-in-app");
  scan.hidden = false;
  scan.classList.add("primary");
  scan.addEventListener("click", () => {
    location.href = android ? "http://tauri.localhost/index.html?scan=1" : "tauri://localhost/index.html?scan=1";
  });
} else if (!inApp && freshInvitation && /iPhone|iPad|Android/.test(navigator.userAgent)) {
  const open = document.querySelector("#open-in-app");
  open.hidden = false;
  open.classList.add("primary");
  document.querySelector("#open-in-app-hint").hidden = false;
  open.addEventListener("click", () => {
    sessionStorage.removeItem("video-pairing");
    location.href = `videodownloader://pair?link=${encodeURIComponent(invitationLink)}`;
  });
}

async function startPairing() {
  try {
    pairingLabels = await deviceApi("/api/labels");
    if (!pairingState) return;
    if (pairingState.token) {
      pairForm.hidden = false;
      document.querySelector("#device-name").value = pairingState.name ?? hostWindow?.name ?? "";
      pairFeedback.textContent = "";
      if (hostWindow) pairForm.requestSubmit();
    } else await pollPairing();
  } catch {
    setTimeout(startPairing, 2500);
  }
}
startPairing();
