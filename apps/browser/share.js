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
// the library origin. No cookie access.
export async function share(value) {
  const origin = library((await chrome.storage.local.get("origin")).origin);
  if (!origin) return chrome.runtime.openOptionsPage();
  if (!shareable(value) || new URL(value).origin === origin) return;
  const draft = new URLSearchParams({download: value});
  return chrome.tabs.create({url: origin + "/#" + draft});
}

export function playerSite(value) {
  return shareable(value) && /(^|\.)(123av\.(com|ai|ws)|javxx\.com|njavtv\.com)$/
    .test(new URL(value).hostname);
}

// Executed in the active tab's isolated world only after an explicit click.
export function playingSources(expected) {
  if (location.href !== expected) return {};
  const video = [...document.querySelectorAll("video")]
    .filter(v => !v.paused && !v.ended && v.readyState >= 2)
    .sort((a, b) => b.clientWidth * b.clientHeight - a.clientWidth * a.clientHeight)[0];
  if (!video) return {};
  if (video.mediaKeys || video.webkitKeys) return {protected: true};
  const direct = video.currentSrc;
  if (!direct.startsWith("blob:")) return {urls: [direct]};
  return {urls: performance.getEntriesByType("resource")
    .filter(r => /\.m3u8(?:[?#]|$)/i.test(r.name) && (!r.responseStatus || r.responseStatus < 400))
    .slice(-64).map(r => r.name)};
}

export function pickStream(urls = []) {
  let best, score = -1;
  for (const value of urls) {
    if (!shareable(value)) continue;
    const {protocol, pathname, search, hash} = new URL(value);
    // Drafts become visible in job history. Exclude signed query strings.
    if (protocol !== "https:" || search || hash || !/\.(m3u8|mp4|webm)$/i.test(pathname)) continue;
    if (/(^|[\/_.-])(ads?|preroll|trailer|teaser|preview|sample|promo|segment|init)([\/_.-]|$)/i.test(pathname)) continue;
    const resolution = pathname.match(/(?:^|[\/_-])(2160|1440|1080|720|480|360|240)p?\b/i);
    const master = /\/(master\/|(master|playlist)\.m3u8$)/i.test(pathname) && !resolution;
    const rank = (master ? 3000 : Number(resolution?.[1] || 0));
    if (rank >= score) { best = value; score = rank; }
  }
  return best;
}
