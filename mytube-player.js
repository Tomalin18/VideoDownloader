/* Adapted from franklioxygen/MyTube a5ca7ba, backend/src/services/downloaders/missav
MIT License

Copyright (c) 2025 Peifan Li

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
*/
({url, urls, html}) => {
    const PLAYER_NAVIGATION_ORIGINS = {
        "123av.com": "https://123av.com",
        "123av.ai": "https://123av.ai",
        "123av.ws": "https://123av.ws",
        "javxx.com": "https://javxx.com",
        "njavtv.com": "https://njavtv.com"
    };
    const PLAYER_MAX_VIDEO_PATH_PREFIX_SEGMENTS = 2;
    const PLAYER_PATH_PREFIX_SEGMENT_PATTERN = /^[a-z0-9_-]{1,20}$/;
    const PLAYER_VIDEO_ID_PATTERN = /^[a-zA-Z0-9_-]{2,120}$/;
    // A normal watch page can embed Turnstile in a dormant sign-in form.
    const PLAYER_CLOUDFLARE_CHALLENGE_PATTERN = /Just a moment|Performing security verification|_cf_chl_opt|challenge-platform\/h\/[a-z0-9]+\/orchestrate|challenge-(?:form|running|error-title)/i;
    function isCloudflareChallengeHtml(html) {
        return PLAYER_CLOUDFLARE_CHALLENGE_PATTERN.test(html);
    }
    function getCanonicalPlayerHost(hostname) {
        const normalized = hostname.toLowerCase();
        if (normalized === "123av.com" || normalized.endsWith(".123av.com")) {
            return "123av.com";
        }
        if (normalized === "123av.ai" || normalized.endsWith(".123av.ai")) {
            return "123av.ai";
        }
        if (normalized === "123av.ws" || normalized.endsWith(".123av.ws")) {
            return "123av.ws";
        }
        if (normalized === "javxx.com" || normalized.endsWith(".javxx.com")) {
            return "javxx.com";
        }
        if (normalized === "njavtv.com" || normalized.endsWith(".njavtv.com")) {
            return "njavtv.com";
        }
        return null;
    }
    function buildSafePlayerNavigationTarget(url) {
        const parsedUrl = new URL(url);
        if (parsedUrl.protocol !== "http:" && parsedUrl.protocol !== "https:") {
            throw new Error(`Unsupported protocol for player URL: ${parsedUrl.protocol}`);
        }
        if (parsedUrl.username || parsedUrl.password || parsedUrl.port) {
            throw new Error("SSRF protection: URLs with credentials or explicit ports are not allowed.");
        }
        const canonicalHost = getCanonicalPlayerHost(parsedUrl.hostname);
        if (!canonicalHost) {
            throw new Error(`SSRF protection: Hostname ${parsedUrl.hostname} is not allowed.`);
        }
        const pathSegments = parsedUrl.pathname.split("/").filter(Boolean);
        if (pathSegments.some((segment)=>segment === "..")) {
            throw new Error("SSRF protection: Path traversal is not allowed in URL path.");
        }
        const videoId = pathSegments[pathSegments.length - 1];
        if (!videoId || !PLAYER_VIDEO_ID_PATTERN.test(videoId)) {
            throw new Error(`SSRF protection: Invalid player video path in URL: ${parsedUrl.pathname}`);
        }
        const prefixSegments = pathSegments.slice(0, -1);
        if (prefixSegments.length > PLAYER_MAX_VIDEO_PATH_PREFIX_SEGMENTS) {
            throw new Error(`SSRF protection: Invalid player video path in URL: ${parsedUrl.pathname}`);
        }
        const normalizedPrefixSegments = prefixSegments.map((segment)=>segment.toLowerCase());
        const invalidPrefixSegment = normalizedPrefixSegments.find((segment)=>!PLAYER_PATH_PREFIX_SEGMENT_PATTERN.test(segment));
        if (invalidPrefixSegment !== undefined) {
            throw new Error(`SSRF protection: Invalid player route segment "${invalidPrefixSegment}" in URL: ${parsedUrl.pathname}`);
        }
        const encodedVideoId = encodeURIComponent(videoId);
        const safePath = `/${[
            ...normalizedPrefixSegments,
            encodedVideoId
        ].join("/")}`;
        const safeOrigin = PLAYER_NAVIGATION_ORIGINS[canonicalHost];
        if (!safeOrigin) {
            throw new Error(`SSRF protection: Hostname ${canonicalHost} has no allowed navigation origin.`);
        }
        return {
            origin: safeOrigin,
            path: safePath,
            url: `${safeOrigin}${safePath}`
        };
    }
    function selectBestM3u8Url(urls, hasFormatSort) {
        if (urls.length === 0) return null;
        const getUrlParts = (input)=>{
            try {
                const parsedUrl = new URL(input);
                return {
                    hostname: parsedUrl.hostname.toLowerCase(),
                    pathname: parsedUrl.pathname
                };
            } catch  {
                return {
                    hostname: "",
                    pathname: ""
                };
            }
        };
        const sortedUrls = [...urls].sort((a, b)=>{
            const aParts = getUrlParts(a);
            const bParts = getUrlParts(b);
            const aIsMaster = aParts.pathname.endsWith("/playlist.m3u8") || aParts.pathname.includes("/master/");
            const bIsMaster = bParts.pathname.endsWith("/playlist.m3u8") || bParts.pathname.includes("/master/");
            if (hasFormatSort) {
                if (aIsMaster && !bIsMaster) return -1;
                if (!aIsMaster && bIsMaster) return 1;
            }
            const aQuality = a.match(/(\d+p)/)?.[1] || "0p";
            const bQuality = b.match(/(\d+p)/)?.[1] || "0p";
            const aQualityNum = parseInt(aQuality) || 0;
            const bQualityNum = parseInt(bQuality) || 0;
            if (aQualityNum > 0 && bQualityNum > 0) {
                return bQualityNum - aQualityNum;
            }
            if (aIsMaster && bQualityNum > 0 && bQualityNum < 480) return -1;
            if (bIsMaster && aQualityNum > 0 && aQualityNum < 480) return 1;
            if (aQualityNum !== bQualityNum) {
                return bQualityNum - aQualityNum;
            }
            if (aIsMaster && !bIsMaster) return -1;
            if (!aIsMaster && bIsMaster) return 1;
            return 0;
        });
        return sortedUrls[0];
    }
    // Called on an isolated blank page. Never evaluate code from the media site.
    if (url) {
        try {
            return buildSafePlayerNavigationTarget(url).url;
        } catch {
            return null;
        }
    }
    if (html !== undefined) return isCloudflareChallengeHtml(html);
    const ranked = [];
    while (urls.length && ranked.length < 3) {
        const best = selectBestM3u8Url(urls, true);
        ranked.push(best);
        urls.splice(urls.indexOf(best), 1);
    }
    return ranked;
}
