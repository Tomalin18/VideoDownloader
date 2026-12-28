import {share, text} from "./share.js";

chrome.runtime.onInstalled.addListener(() => {
  chrome.contextMenus.create({id: "share", title: text("name"), contexts: ["page", "video", "link"],
    documentUrlPatterns: ["https://*/*", "http://*/*"]});
});
chrome.contextMenus.onClicked.addListener(info => {
  if (info.menuItemId === "share") share(info.linkUrl || info.srcUrl || info.pageUrl);
});
