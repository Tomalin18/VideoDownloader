# 前端四點自動檢查（UI guards）

把研究第二輪的「四點規則」從靠人記的提醒，變成會讓 CI 失敗的自動檢查。四點：

1. 容器錯誤或缺失
2. 操作後版面位移
3. 開發／狀態文字出現在畫面
4. 字級與間距不一致

本專案的前端有兩個網頁面（Rust 引擎內建網頁 `crates/engine/web/`、主機 App 視窗 `apps/host/ui/`）與原生畫面（SwiftUI：`apps/ios/`）。下表是各點對應的檢查、涵蓋範圍，以及原生畫面為什麼部分不適用。

| 點 | 檢查 | 檔案 | CI job |
| --- | --- | --- | --- |
| 1、4 | 寫死色碼、inline style（**只對新增／修改的行**失敗）；字級、間距、圓角寫死（**警告**，既有清單見 [ui-style-baseline.md](ui-style-baseline.md)） | `tools/check-hardcoded-style.mjs`、`tools/ui/style-rules.mjs` | `ui-rules`（純 Node，無瀏覽器，約數秒） |
| 3 | 開發／佔位／漏值字樣掃描，只看「會顯示給使用者的字串」（兩個 `zh-TW.json` 的值、HTML 模板可見文字與 title／aria-label／alt／placeholder） | `tools/check-dev-text.mjs`、`tools/ui/dev-text.mjs` | `ui-rules` |
| 1 | 五個寬度（360／768／1024／1180／1440）量 `documentElement` 與每個可見元素不得比視窗寬 | `tests/ui/layout.spec.mjs`（`rule 1`） | `ui-browser`（Playwright） |
| 2 | 開關對話框 5 次，`main` 的位置／寬度位移為 0 | `tests/ui/layout.spec.mjs`（`rule 2`） | `ui-browser` |
| 4 | 首頁空狀態 1440 寬 `toHaveScreenshot` 視覺基準（**預設關**，`UI_SCREENSHOTS=1` 才跑） | `tests/ui/layout.spec.mjs`（`rule 4`） | 預設不跑，見下 |

## 嚴重度政策（為何顏色失敗、字級只警告）

- **顏色、inline style → error**：`crates/engine/web/static/app.css` 的 `:root` 已有完整色票（`--bg`、`--accent`、`--danger`…），所以寫死色碼有 token 可用，列為錯誤。但為了不被既有程式碼擋住，**只對本分支新增或修改的行（`git diff` 比對 PR base）失敗**；既有的列為 baseline，不讓 CI 失敗。
- **字級、間距、圓角 → warning**：目前**沒有**字級與間距的 token scale（`font-size`、`margin`/`padding`/`gap` 都是散落的 px/rem）。研究要求「找不到合適 token 不新增」，所以這三類只列警告、產出既有清單，不失敗。要收斂需先設計一套 spacing／type token，屬另一項工作。
- `tools/ui/style-rules.mjs` 不檢查 `.js` 的 `element.style.*`：執行期的動態定位（進度條寬度、poster hue、`transform` 動畫）是必要的，硬擋會大量誤報。inline style 以 HTML 模板的 `style="…"` 屬性為準。

## 開發／狀態字樣清單

命中即失敗（大小寫不敏感；`{{ t.x }}` 與 `{token}` 這類 i18n／插值會先被剝除，不會誤判）：

`todo`、`coming soon`、`not implemented`、`尚未實作`、`開發中`、`lorem`、`placeholder`、`undefined`、`null`、`nan`、`[object Object]`，以及**可見字串裡含底線的英文識別字**（如 `sales_price`）。

既有命中：**0**（兩個 `zh-TW.json` 與所有模板皆乾淨）。若日後有產品文案被誤判，於 `tools/ui/dev-text-allowlist.json` 加一筆 `{ "match": "...", "source": "檔案:路徑", "reason": "理由" }`。

## 本機指令

```sh
# 規則檢查（單元測試 + 寫死樣式 + 開發字樣），對應 ui-rules job
npm run check:rules

# 單獨跑
npm run test:unit                       # 規則模組單元測試
node tools/check-hardcoded-style.mjs    # 預設以 origin/main 當 diff base
node tools/check-hardcoded-style.mjs --baseline   # 印出完整既有違規清單（產生 baseline 文件用）
node tools/check-dev-text.mjs

# 瀏覽器版面檢查（對應 ui-browser job；需先 npm ci 與安裝 chromium）
npx playwright install --with-deps chromium
npm run test:ui

# 手動開 harness 看頁面（無需 Rust 引擎、不碰正式片庫）
node tests/ui/server.mjs 8799   # 開 http://127.0.0.1:8799/
```

`tools/check-hardcoded-style.mjs` 旗標：`--base <ref>` 指定 diff base；`--all-errors` 不看 diff、對所有 error 類違規失敗（變異自測與全量掃描用）；`--baseline` 只印清單並以 0 離開。

## 瀏覽器 harness（為何不用跑 Rust 引擎）

`tests/ui/server.mjs` 是零依賴的小伺服器，用 `tests/ui/render.mjs` 比照 `crates/engine/src/http.rs` 的 `render()` 把 `{{ t.label }}` 代成語系值，再把引擎的 JSON API 回成「穩定的空片庫」（`/api/jobs` 回空佇列、`disk:true`），讓每個頁面落在確定的空／載入狀態。它不綁引擎埠、不讀任何正式片庫、沒有資料庫，所以安全且不會動到正式影片。

## 截圖基準為何預設關

`toHaveScreenshot` 對字型渲染敏感，macOS 與 Linux CI 的基準會不同，容易 flaky。所以視覺基準預設 `test.skip`，只有 `UI_SCREENSHOTS=1` 才跑。要啟用：在固定平台（建議用 CI 的 Linux runner）產生基準圖、放進 `tests/ui/layout.spec.mjs-snapshots/`，並在 PR 說明截圖為何改變。版面是否正確，幾何檢查（rule 1／2）已涵蓋且穩定。

## 原生畫面（SwiftUI）為何部分不適用

- **rule 1／2（溢出、位移）**：Playwright 只能驅動網頁，無法量 SwiftUI 的 `scrollWidth`/`boundingBox`。SwiftUI 以 Auto Layout／stack 排版，水平溢出與「操作後位移」的失效模式與網頁不同。
- **替代方案（可行時再做，本 PR 未做）**：用 XCUITest 在最小機型（iPhone SE）與最大 Dynamic Type（`accessibilityExtraExtraExtraLarge`）截圖做快照比對，抓截斷與破版。本任務限制「iOS 只編譯不開模擬器」，快照測試需開模擬器，故不在本 PR 進行，列為後續。
- **rule 3／4（開發字樣、寫死數值）**：原生字串在 `.swift`／`.strings`，可另做靜態掃描；本 PR 先涵蓋兩個網頁面的使用者可見字串，原生字串掃描列為後續。

## CI 接線

新檔 `.github/workflows/ui-checks.yml`，兩個 job 都用 **path filter**，只有改到前端相關檔案的 PR 才跑；沒碰的 PR 會略過。既有 job 名稱（`test`、`mac-library-tests`、`packaging-guard`、`web-tests`）完全沒動。
