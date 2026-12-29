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


def watch_stream(page, url, candidates, lengths):
    """Only accept the requested 123AV player's own, duration-matched VOD."""
    slug = urlsplit(url).path.rsplit("/", 1)[-1]
    if page.url.split("?", 1)[0].rstrip("/") != url:
        return []
    info = page.evaluate("""() => {
        const watch = document.querySelector('.watch__main');
        return [watch?.getAttribute('x-data') || '',
            [...document.querySelectorAll('.watch__info-row dd')].map(e => e.textContent.trim())];
    }""")
    times = [v for v in info[1] if re.fullmatch(r"\d{1,3}:[0-5]\d:[0-5]\d", v)]
    if f"'{slug}'" not in info[0] or len(times) != 1:
        return []
    h, m, s = map(int, times[0].split(":"))
    expected = h * 3600 + m * 60 + s
    players = page.query_selector_all(".watch__main iframe.player__frame")
    if len(players) != 1 or not players[0].is_visible():
        return []
    frame = players[0].content_frame()
    if not frame:
        return []
    durations = frame.evaluate("""() => Array.from(document.querySelectorAll('video'))
        .filter(v => !v.paused && v.readyState >= 2 && v.clientWidth && v.clientHeight)
        .map(v => v.duration)""")
    if len(durations) != 1 or not isinstance(durations[0], (int, float)) or abs(durations[0] - expected) > 3:
        return []
    matches = []
    for address, (response, _) in candidates.items():
        if response.frame != frame or response.status != 200:
            continue
        # Inspect only manifests already loaded by this player. Never fetch
        # arbitrary links from the page or fall back to unrelated frames.
        if response not in lengths:
            if len(lengths) >= 16:
                return []
            lengths[response] = None
            if int(response.headers.get("content-length", "0") or 0) > 4_194_304:
                continue
            body = response.body()
            if len(body) > 4_194_304 or not body.startswith(b"#EXTM3U") or b"#EXT-X-ENDLIST" not in body:
                continue
            parts = re.findall(rb"(?m)^#EXTINF:([0-9]+(?:\.[0-9]+)?),", body)
            if parts:
                lengths[response] = sum(map(float, parts))
        if lengths[response] is not None and abs(lengths[response] - expected) <= 3:
            # Preserve only the public host of the actual player request.
            # Never forward the frame path, query, cookies or other headers.
            ref = urlsplit(response.request.headers.get("referer", ""))
            if (ref.scheme == "https" and ref.hostname and ref.netloc == ref.hostname
                    and ref.netloc == urlsplit(frame.url).netloc):
                matches.append(f"{address}\t{ref.hostname}")
    return matches if len(matches) == 1 else []


def find_media(url, proxy, mytube=False):
    candidates = {}
    lengths = {}
    playing = set()
    first_seen = None

    def observe(response):
        priority = media_priority(response)
        if mytube:
            # Only complete HLS manifests, never player previews or media segments.
            if not response.ok or len(response.url) > 8192 or not urlsplit(response.url).path.lower().endswith(".m3u8"):
                return
            priority = 2
        if priority and len(candidates) < 64 and candidate_score(response, priority, playing) >= 0:
            candidates.setdefault(response.url, (response, priority))

    with sync_playwright() as playwright:
        chromium = playwright.chromium
        options = {} if Path(chromium.executable_path).exists() else {"channel": "chrome"}
        options["proxy"] = {"server": proxy, "bypass": "<-loopback>"}
        with chromium.launch(**options) as browser:
            if mytube:
                resolver = browser.new_page()
                module = Path(__file__).with_name("mytube-player.js").read_text(encoding="utf-8")
                url = resolver.evaluate(module, {"url": url})
                if not url:
                    sys.exit("ERROR: Unsupported URL")
            watch = mytube and urlsplit(url).hostname in ("123av.com", "123av.ai", "123av.ws")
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

            if mytube and resolver.evaluate(module, {"html": page.content()[:262144]}):
                sys.exit("瀏覽器遇到網站驗證頁面。")
            if mytube:
                print("PLAYER_STAGE player", file=sys.stderr)
            deadline = monotonic() + (15 if mytube else 10)
            while monotonic() < deadline:
                for frame in page.frames:
                    try:
                        if watch and (frame.parent_frame != page.main_frame or not frame.frame_element().evaluate(
                            "el => el.matches('.watch__main iframe.player__frame')"
                        )):
                            continue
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
                        if not watch:
                            break
                        try:
                            selected = watch_stream(page, url, candidates.copy(), lengths)
                        except (Error, ValueError):
                            selected = []
                        if selected:
                            return selected
                page.wait_for_timeout(350)
            if watch:
                return []
            if candidates:
                if mytube:
                    return resolver.evaluate(module, {"urls": list(candidates)})
                ranked = sorted(candidates, key=lambda u: candidate_score(*candidates[u], playing), reverse=True)
                return ranked[:3]
    return []


if __name__ == "__main__":
    try:
        if sys.argv[3:] not in ([], ["--mytube"]) or len(sys.argv) < 3 or not re.fullmatch(r"http://127\.0\.0\.1:[0-9]+/?", sys.argv[2]):
            sys.exit("缺少安全下載代理。")
        media_url = find_media(sys.argv[1], sys.argv[2], len(sys.argv) == 4)
    except Error as error:
        sys.exit(f"Playwright 偵測失敗：{str(error).splitlines()[0]}")
    if not media_url:
        sys.exit("Playwright 未偵測到可交給 yt-dlp 的影片來源。")
    print(*media_url, sep="\n")
