# Reelden iPhone 送審資料（草稿）

這個資料夾是 Reelden iPhone 完整版送 App Store 的草稿。老闆決定「直接拿完整版送審，被拒再改」，功能全部保留（分享選單、App 內貼網址）。本資料夾由 Claude 準備，**尚未送審、尚未建立 App Store Connect 紀錄**。

送審前請先讀 [`owner-checklist.md`](owner-checklist.md)：裡面是只有老闆本人能做的事（Apple 帳號、憑證、建立 App、按送審）。

## 檔案

| 檔案 | 內容 |
|---|---|
| [`metadata.md`](metadata.md) | App 名稱、副標、描述、關鍵字、分類、宣傳文字（zh-Hant，繁中為主語言）。描述與截圖文字**不點名任何第三方影音網站**。 |
| [`app-privacy.md`](app-privacy.md) | App Store Connect「App 隱私」問卷答案、權限用途字串、加密／出口合規、對應的 `PrivacyInfo.xcprivacy`。 |
| [`review-notes.md`](review-notes.md) | 給 Apple 審核員的備註（英文＋繁中），含示範模式操作方式。每一句都對照過實際程式行為。 |
| [`owner-checklist.md`](owner-checklist.md) | 送審前老闆一定要親自做的事。 |
| [`review-risk.md`](review-risk.md) | 我判斷的審核風險與被拒時的應對，附研究 bot 的 5.2.3 案例脈絡。 |

## 這次一起做的程式變更（都在同一個 PR）

- **`apps/ios/Reelden/PrivacyInfo.xcprivacy`、`apps/ios/ShareExtension/PrivacyInfo.xcprivacy`**：隱私清單，依實際使用的 Required Reason API（`UserDefaults`：App 用 `CA92.1`＋`1C8F.1`，擴充功能只用 `1C8F.1`）與資料蒐集（無）填寫；Relay 的揭露見 `app-privacy.md`。由 `project.yml` 的 target 來源自動納入。
- **示範模式（Demo mode）**：審核員不必自備電腦也能跑完整流程。進入方式：配對畫面點「先逛逛示範片庫」，或在貼上欄輸入 `demo`。示範片庫是裝置內建資料，播放用內建樣本片段（`apps/ios/Reelden/Demo/demo-sample.mp4`，本地產生，30 秒），**不連任何後端、不走中繼、不碰金流或金鑰**。分享擴充在示範模式下會把連結以獨立檔案排入 App Group，回到 App 後逐檔匯入片庫；刪除、資料夾／分類改名（含移動影片、更新預設資料夾、撞名拒絕）、非空刪除限制等管理行為比照正式主機的對應錯誤碼（非逐一位元組對照）。可見文案走 i18n。程式：`apps/ios/Reelden/Model/Demo.swift`，測試：`apps/ios/ReeldenTests/DemoModeTests.swift`。
- **主機隔離**：進入示範或切換主機時，`AppModel` 以 generation 機制丟棄先前主機在途的回應，避免覆蓋。
- **文案去品牌／收斂**：`Localizable.strings` 第 12 行移除 YouTube，並把「任何 App」收斂為「支援分享連結的 App」。

## 驗證

- `apps/ios/generate.sh` 產生專案後，`xcodebuild test`（iOS 26.4 模擬器、`CODE_SIGNING_ALLOWED=NO`）：22 個測試全部通過（涵蓋刪除、改資料夾不留孤兒、續播在樣本長度內、分享匯入、主機隔離）。
- 完整簽章封存（`apps/ios/release.sh` → Archive → 上傳）需要老闆的 Apple 開發者帳號與憑證，見 owner-checklist。
