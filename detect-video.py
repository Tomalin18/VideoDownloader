"""Find a media URL requested by the page's player in a fresh browser session."""

from pathlib import Path
import re
import sys
from time import monotonic
from urllib.parse import urlsplit

try:
    from playwright.sync_api import Error, TimeoutError, sync_playwright
except ImportError:
    sys.exit("缺少 Playwright，請執行 download-video.sh -h 查看安裝方式。")


MANIFEST_TYPES = {
    "application/dash+xml",
    "application/mpegurl",
    "application/vnd.apple.mpegurl",
    "application/x-mpegurl",
    "audio/mpegurl",
    "audio/x-mpegurl",
}
MANIFEST_SUFFIXES = (".m3u8", ".mpd")
VIDEO_SUFFIXES = (".mp4", ".webm", ".mov", ".m4v")


def media_priority(response):
    address = urlsplit(response.url)
    if address.scheme not in ("http", "https") or not response.ok:
        return 0
    content_type = response.headers.get("content-type", "").partition(";")[0].strip().lower()
    path = address.path.lower()
    if content_type in MANIFEST_TYPES:
        return 2
    if content_type in ("", "application/octet-stream", "text/plain"):
        if path.endswith(MANIFEST_SUFFIXES):
            return 2
        if path.endswith(VIDEO_SUFFIXES):
            return 1
    if content_type in ("video/mp4", "video/webm", "video/quicktime", "video/x-m4v"):
        # Video segments requested by a player aren't complete downloads.
        if response.request.resource_type == "media":
            return 1
    return 0


def candidate_score(response, priority, playing):
    """Prefer the active player and adaptive manifests over clips and fragments."""
    path = urlsplit(response.url).path.lower()
    if re.search(r"(?:^|[/_.-])(ads?|preroll|trailer|teaser|preview|sample|promo|segment|init)(?:[/_.-]|$)", path):
        return -1
    score = 30 * priority
    if priority == 2 and ("master" in path or path.endswith(".mpd")):
        score += 25
    if response.url in playing:
        score += 45
    resolution = re.search(r"(?:^|[/_-])(2160|1440|1080|720|480|360|240)p?\b", path)
    if resolution:
        score += int(resolution.group(1)) / 100
    if priority == 1:
        size = response.headers.get("content-range", "").split("/")[-1] or response.headers.get("content-length", "")
        if size.isdigit():
            score += min(20, int(size) / 1_000_000)
    return score


def find_media(url, proxy):
    candidates = {}
    playing = set()
    first_seen = None

    def observe(response):
        priority = media_priority(response)
        if priority and len(candidates) < 64 and candidate_score(response, priority, playing) >= 0:
            candidates.setdefault(response.url, (response, priority))

    with sync_playwright() as playwright:
        chromium = playwright.chromium
        options = {} if Path(chromium.executable_path).exists() else {"channel": "chrome"}
        options["proxy"] = {"server": proxy, "bypass": "<-loopback>"}
        with chromium.launch(**options) as browser:
            page = browser.new_page(accept_downloads=False, service_workers="block")
            page.on("response", observe)
            page.add_init_script("""(() => {
                document.addEventListener('encrypted', () => {
                    window.downloadVideoProtected = true;
                }, true);
            })()""")
            try:
                response = page.goto(url, wait_until="domcontentloaded", timeout=20_000)
                if response and response.status >= 400:
                    sys.exit(f"瀏覽器無法開啟影片頁面（HTTP {response.status}）。")
            except TimeoutError:
                pass

            deadline = monotonic() + 10
            while monotonic() < deadline:
                for frame in page.frames:
                    try:
                        protected = frame.evaluate("""() => {
                            for (const video of document.querySelectorAll('video')) {
                                if (video.mediaKeys || window.downloadVideoProtected) return true;
                                if (!video.dataset.downloadVideoTried && video.paused) {
                                    video.dataset.downloadVideoTried = '1';
                                    video.muted = true;
                                    video.play().catch(() => {});
                                }
                            }
                            return Boolean(window.downloadVideoProtected);
                        }""")
                    except Error:
                        # The player iframe may be navigating or gone.
                        continue
                    if protected:
                        sys.exit("播放器使用加密媒體，已停止偵測。")
                    try:
                        playing.update(frame.evaluate("""() => Array.from(document.querySelectorAll("video"))
                            .filter(v => !v.paused && v.readyState >= 2).map(v => v.currentSrc)"""))
                    except Error:
                        pass
                if candidates:
                    first_seen = first_seen or monotonic()
                    if monotonic() - first_seen >= 2.5:
                        break
                page.wait_for_timeout(350)
            if candidates:
                ranked = sorted(candidates, key=lambda u: candidate_score(*candidates[u], playing), reverse=True)
                return ranked[:3]
    return []


if __name__ == "__main__":
    try:
        if len(sys.argv) != 3 or not re.fullmatch(r"http://127\.0\.0\.1:[0-9]+/?", sys.argv[2]):
            sys.exit("缺少安全下載代理。")
        media_url = find_media(sys.argv[1], sys.argv[2])
    except Error as error:
        sys.exit(f"Playwright 偵測失敗：{str(error).splitlines()[0]}")
    if not media_url:
        sys.exit("Playwright 未偵測到可交給 yt-dlp 的影片來源。")
    print(*media_url, sep="\n")
