import {library, shareable, share, text} from "./share.js";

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
