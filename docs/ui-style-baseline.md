# 寫死樣式既有違規清單（baseline）

由 `node tools/check-hardcoded-style.mjs --baseline` 產生。這是導入 UI guards 時既有的寫死樣式，**不會讓 CI 失敗**；用途是：

- 顏色（error 類）：列出所有既有寫死色碼。只要之後**修改到這些行**又沒有改用 token，CI 就會擋。
- 字級／間距／圓角（warning 類）：永遠只是警告，供日後收斂 token 時參考。

重跑本檔：`node tools/check-hardcoded-style.mjs --baseline`。政策與理由見 [ui-guards.md](ui-guards.md)。

## 總計

| 類別 | 嚴重度 | 數量 |
| --- | --- | --- |
| color（寫死色碼） | error（僅對新增／修改行失敗） | 63 |
| font-size（寫死字級） | warning | 40 |
| spacing（margin／padding／gap 寫死） | warning | 92 |
| radius（border-radius 寫死） | warning | 26 |
| **合計** | | **221** |

依檔案：

| 檔案 | color | font-size | spacing | radius | 小計 |
| --- | --- | --- | --- | --- | --- |
| `crates/engine/web/static/app.css` | 58 | 38 | 80 | 22 | 198 |
| `apps/host/ui/host.css` | 5 | 2 | 12 | 4 | 23 |

## 備註：並非每筆都「應該」換成色票

保守起見，lint 會抓**任何**色碼字面值，但其中有幾類本質上不是「可主題化的表面色」，日後收斂 token 時可排除或保留：

- CSS mask 技巧：`linear-gradient(#000 0 0)`（`#000` 只是 mask 的實心來源，與主題無關）。
- 程序化 poster 色相：`hsl(var(--hue, …) …)`／`hsl(calc(var(--hue) + …) …)`（每部作品由名稱算出穩定色相）。
- `var(--x, #fallback)`：已經走 token，只是帶了 fallback 色。

這些都已在 baseline 內、被 grandfather，不影響 CI；列此是提醒之後別把它們當成待辦色票硬換。

## color 既有清單（完整 63 筆）

| 檔案 | 行 | 內容（截斷） |
| --- | --- | --- |
| `apps/host/ui/host.css` | 11 | `background: radial-gradient(700px 300px at 90% -10%, #17120a, transparent 70%), var(--bg);` |
| `apps/host/ui/host.css` | 25 | `border: 1px solid var(--line-strong); background: rgba(255, 255, 255, .04); color: var(...` |
| `apps/host/ui/host.css` | 28 | `button:hover { background: rgba(255, 255, 255, .08); }` |
| `apps/host/ui/host.css` | 31 | `button.danger { color: var(--danger); border-color: rgba(255, 122, 122, .35); }` |
| `apps/host/ui/host.css` | 45 | `.qr svg { width: 220px; height: 220px; padding: 10px; background: #fff; border-radius: ...` |
| `crates/engine/web/static/app.css` | 42 | `radial-gradient(900px 420px at -10% 0%, #0e0f16, transparent 70%),` |
| `crates/engine/web/static/app.css` | 59 | `background: rgba(9, 9, 11, .72);` |
| `crates/engine/web/static/app.css` | 72 | `background: linear-gradient(140deg, var(--accent-strong), #d0822f);` |
| `crates/engine/web/static/app.css` | 73 | `box-shadow: 0 6px 18px -6px rgba(242, 185, 94, .6);` |
| `crates/engine/web/static/app.css` | 90 | `background: rgba(255, 255, 255, .03); color: var(--text);` |
| `crates/engine/web/static/app.css` | 95 | `button:hover, .btn:hover { background: rgba(255, 255, 255, .07); border-color: rgba(255...` |
| `crates/engine/web/static/app.css` | 100 | `box-shadow: 0 10px 24px -14px rgba(242, 185, 94, .8);` |
| `crates/engine/web/static/app.css` | 105 | `.danger:hover, .remove-job:hover { background: var(--danger-soft); border-color: rgba(2...` |
| `crates/engine/web/static/app.css` | 106 | `dialog .remove-job[type=submit] { background: var(--danger); color: #210808; box-shadow...` |
| `crates/engine/web/static/app.css` | 116 | `textarea:focus, select:focus, input:focus { outline: none; border-color: rgba(242, 185,...` |
| `crates/engine/web/static/app.css` | 130 | `background: linear-gradient(180deg, rgba(255, 255, 255, .035), rgba(255, 255, 255, .01)...` |
| `crates/engine/web/static/app.css` | 148 | `background: linear-gradient(150deg, hsl(var(--hue, 30) 38% 28%), hsl(calc(var(--hue, 30...` |
| `crates/engine/web/static/app.css` | 152 | `border: 2px solid rgba(255, 255, 255, .25); border-top-color: var(--accent);` |
| `crates/engine/web/static/app.css` | 155 | `.job:not([data-status=running]):not([data-status=saving]) .job-thumb::after { animation...` |
| `crates/engine/web/static/app.css` | 165 | `padding: 4px 10px; border-radius: 999px; background: rgba(255, 255, 255, .05);` |
| `crates/engine/web/static/app.css` | 169 | `[data-status=done] .status { color: var(--success); background: rgba(111, 214, 160, .1); }` |
| `crates/engine/web/static/app.css` | 174 | `appearance: none; -webkit-appearance: none; background: rgba(255, 255, 255, .08);` |
| `crates/engine/web/static/app.css` | 176 | `progress::-webkit-progress-bar { background: rgba(255, 255, 255, .08); border-radius: 9...` |
| `crates/engine/web/static/app.css` | 177 | `progress::-webkit-progress-value { background: linear-gradient(90deg, #d0822f, var(--ac...` |
| `crates/engine/web/static/app.css` | 178 | `progress::-moz-progress-bar { background: linear-gradient(90deg, #d0822f, var(--accent-...` |
| `crates/engine/web/static/app.css` | 179 | `progress:indeterminate { background: linear-gradient(90deg, transparent, var(--accent) ...` |
| `crates/engine/web/static/app.css` | 195 | `radial-gradient(120% 100% at 15% 0%, hsl(var(--hue, 30) 42% 34% / .85), transparent 62%),` |
| `crates/engine/web/static/app.css` | 196 | `radial-gradient(90% 80% at 100% 100%, hsl(calc(var(--hue, 30) + 25) 35% 20% / .7), tran...` |
| `crates/engine/web/static/app.css` | 197 | `linear-gradient(160deg, hsl(var(--hue, 30) 18% 13%), hsl(calc(var(--hue, 30) + 20) 20% ...` |
| `crates/engine/web/static/app.css` | 200 | `.poster-art .initial { font-size: 2.2rem; font-weight: 700; letter-spacing: -.04em; col...` |
| `crates/engine/web/static/app.css` | 203 | `display: grid; place-items: center; background: rgba(9, 9, 11, .55); color: var(--text);` |
| `crates/engine/web/static/app.css` | 204 | `backdrop-filter: blur(8px); -webkit-backdrop-filter: blur(8px); border: 1px solid rgba(...` |
| `crates/engine/web/static/app.css` | 213 | `.badge-audio { position: absolute; right: 10px; top: 10px; left: auto; display: inline-...` |
| `crates/engine/web/static/app.css` | 216 | `.poster-art.audio .poster-audio-glyph { width: 40px; height: 40px; color: rgba(255, 255...` |
| `crates/engine/web/static/app.css` | 221 | `.job-thumb .thumb-audio { position: absolute; right: 3px; bottom: 3px; width: 14px; hei...` |
| `crates/engine/web/static/app.css` | 223 | `.job-audio-tag { display: inline-flex; align-items: center; width: fit-content; margin-...` |
| `crates/engine/web/static/app.css` | 245 | `#library .job:hover { background: rgba(255, 255, 255, .02); }` |
| `crates/engine/web/static/app.css` | 255 | `box-shadow: 0 40px 80px -30px rgba(0, 0, 0, .9);` |
| `crates/engine/web/static/app.css` | 258 | `dialog::backdrop { background: rgba(0, 0, 0, .6); backdrop-filter: blur(6px); -webkit-b...` |
| `crates/engine/web/static/app.css` | 295 | `border-radius: var(--radius-lg); overflow: hidden; background: #000;` |
| `crates/engine/web/static/app.css` | 296 | `border: 1px solid var(--line); box-shadow: 0 50px 100px -40px rgba(0, 0, 0, 1), 0 0 0 1...` |
| `crates/engine/web/static/app.css` | 298 | `.watch-page video { display: block; width: 100%; max-height: 78vh; aspect-ratio: 16 / 9...` |
| `crates/engine/web/static/app.css` | 311 | `radial-gradient(120% 100% at 15% 0%, hsl(var(--hue, 30) 42% 34% / .85), transparent 62%),` |
| `crates/engine/web/static/app.css` | 312 | `radial-gradient(90% 80% at 100% 100%, hsl(calc(var(--hue, 30) + 25) 35% 20% / .7), tran...` |
| `crates/engine/web/static/app.css` | 313 | `linear-gradient(160deg, hsl(var(--hue, 30) 18% 13%), hsl(calc(var(--hue, 30) + 20) 20% ...` |
| `crates/engine/web/static/app.css` | 319 | `color: rgba(255, 255, 255, .38); pointer-events: none;` |
| `crates/engine/web/static/app.css` | 335 | `.pair-app-hint { margin-top: 10px; font-size: .85rem; color: var(--muted, #9a9aa6); }` |
| `crates/engine/web/static/app.css` | 339 | `border: 2px solid rgba(255, 255, 255, .2); border-top-color: var(--accent); animation: ...` |
| `crates/engine/web/static/app.css` | 345 | `#pairing-qr { display: block; width: 100%; max-width: 260px; height: auto; margin: 4px ...` |
| `crates/engine/web/static/app.css` | 383 | `.poster-progress { position: absolute; left: 10px; right: 10px; bottom: 8px; height: 3p...` |
| `crates/engine/web/static/app.css` | 387 | `.poster-art::after { content: ""; position: absolute; inset: 0; background: linear-grad...` |
| `crates/engine/web/static/app.css` | 401 | `.count.warn { color: var(--danger, #f87171); }` |
| `crates/engine/web/static/app.css` | 419 | `border: 2px solid rgba(242, 185, 94, .5);` |
| `crates/engine/web/static/app.css` | 428 | `-webkit-mask: linear-gradient(#000 0 0) content-box, linear-gradient(#000 0 0);` |
| `crates/engine/web/static/app.css` | 430 | `mask: linear-gradient(#000 0 0) content-box, linear-gradient(#000 0 0);` |
| `crates/engine/web/static/app.css` | 432 | `background: rgba(242, 185, 94, .16);` |
| `crates/engine/web/static/app.css` | 437 | `-webkit-mask: linear-gradient(#000 0 0) content-box, linear-gradient(#000 0 0);` |
| `crates/engine/web/static/app.css` | 439 | `mask: linear-gradient(#000 0 0) content-box, linear-gradient(#000 0 0);` |
| `crates/engine/web/static/app.css` | 444 | `rgba(242, 185, 94, 0) 0deg,` |
| `crates/engine/web/static/app.css` | 445 | `rgba(242, 185, 94, 1) 108deg,` |
| `crates/engine/web/static/app.css` | 446 | `rgba(242, 185, 94, 0) 108deg 360deg);` |
| `crates/engine/web/static/app.css` | 447 | `filter: drop-shadow(0 0 6px rgba(242, 185, 94, .25));` |
| `crates/engine/web/static/app.css` | 454 | `.glow-ring.is-static, .glow-ring.is-paused { background: rgba(242, 185, 94, .5); }` |

## font-size／spacing／radius（warning）

數量見上方總計表。這三類沒有既定 token scale，屬於「找不到合適 token 不新增」的範圍，故只列警告、不逐筆列出；需要完整逐行清單時執行：

```sh
node tools/check-hardcoded-style.mjs --baseline
```
