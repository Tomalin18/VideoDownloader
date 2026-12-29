import {playerSite, playingSources, pickStream, library, shareable, share, text} from "./share.js";

document.querySelector("strong").textContent = text("name");
const open = document.querySelector("#open");
const settings = document.querySelector("#settings");
settings.textContent = text("settings");
settings.onclick = () => chrome.runtime.openOptionsPage();
open.textContent = text("open");
const [tab] = await chrome.tabs.query({active: true, currentWindow: true});
const origin = library((await chrome.storage.local.get("origin")).origin);
const valid = shareable(tab?.url) && new URL(tab.url).origin !== origin;
document.querySelector("p").textContent = valid ? origin ?? "" : text("unsupported");
open.hidden = !origin;
open.disabled = !valid;
open.onclick = () => share(tab.url);

const player = document.querySelector("#player");
player.hidden = !(origin && valid && playerSite(tab.url));
player.textContent = text("player");
player.onclick = async () => {
  player.disabled = true;
  const status = document.querySelector("p");
  try {
    const [{result}] = await chrome.scripting.executeScript({
      target: {tabId: tab.id}, func: playingSources, args: [tab.url]
    });
    const stream = pickStream(result?.urls);
    if (stream) await share(stream);
    else status.textContent = text(result?.protected ? "protected" : "missing");
  } catch {
    status.textContent = text("missing");
  } finally {
    player.disabled = false;
  }
};
