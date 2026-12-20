"""Find a media URL requested by the page's player in a fresh browser session."""

from pathlib import Path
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


def find_media(url):
    candidates = {}

    def observe(response):
        priority = media_priority(response)
        if priority:
            candidates.setdefault(response.url, priority)

    with sync_playwright() as playwright:
        chromium = playwright.chromium
        options = {} if Path(chromium.executable_path).exists() else {"channel": "chrome"}
        with chromium.launch(**options) as browser:
            page = browser.new_page(accept_downloads=False)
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
                if candidates:
                    return max(candidates, key=candidates.get)
                page.wait_for_timeout(350)
    return None


if __name__ == "__main__":
    try:
        media_url = find_media(sys.argv[1])
    except Error as error:
        sys.exit(f"Playwright 偵測失敗：{str(error).splitlines()[0]}")
    if not media_url:
        sys.exit("Playwright 未偵測到可交給 yt-dlp 的影片來源。")
    print(media_url)
