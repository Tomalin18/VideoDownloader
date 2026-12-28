export const text = key => chrome.i18n.getMessage(key);

export function library(value) {
  try {
    const url = new URL(value);
    if (url.protocol === "https:" && !url.username && !url.password &&
        url.pathname === "/" && !url.hash && !url.search) return url.origin;
  } catch {}
  return null;
}

export function shareable(value) {
  try {
    const url = new URL(value);
    return ["https:", "http:"].includes(url.protocol) && !url.username && !url.password &&
      !url.port && url.pathname !== "/pair" && !url.pathname.startsWith("/handoff") && value.length <= 2048;
  } catch { return false; }
}

// Only open a draft. Pairing, folder selection and submission stay on
// the library origin. No access to browser cookies or page contents.
export async function share(value) {
  const origin = library((await chrome.storage.local.get("origin")).origin);
  if (!origin) return chrome.runtime.openOptionsPage();
  if (!shareable(value) || new URL(value).origin === origin) return;
  const draft = new URLSearchParams({download: value});
  return chrome.tabs.create({url: origin + "/#" + draft});
}
