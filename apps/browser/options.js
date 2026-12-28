import {library, text} from "./share.js";
const input = document.querySelector("input");
const status = document.querySelector("p");
document.querySelector("label").textContent = text("address");
document.querySelector("button").textContent = text("save");
input.value = library((await chrome.storage.local.get("origin")).origin) ?? "";
input.oninput = () => { input.setCustomValidity(""); status.textContent = ""; };
document.querySelector("form").onsubmit = async event => {
  event.preventDefault();
  const origin = library(input.value);
  if (!origin) {
    input.setCustomValidity(text("invalid"));
    input.reportValidity();
    return;
  }
  await chrome.storage.local.set({origin});
  status.textContent = text("saved");
};
