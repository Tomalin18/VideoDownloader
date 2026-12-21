# Reelden 交接｜架構現況（0.6.0）

> 本文描述目前 `main` 上的 Rust + SwiftUI 架構，取代先前的 Flask 版交接。所有內容取自實際程式與文件；不確定或待人工驗收的項目標註「待確認」。產品方向、競品與收費假設見 [docs/PRD.md](docs/PRD.md)。

## 一句話

影片存在你自己的電腦（主機 App），手機只負責串流。使用者分享網址給主機下載，之後在手機、網頁或 Mac 原生視窗瀏覽片庫並續看；連線走直連優先、連不到時自動中繼，全程不需架伺服器或設定 IP／憑證。

## 產品形態

- **主機 App**（`apps/host`，Tauri 2，macOS／Windows）：常駐選單列／系統匣，內嵌 Rust 引擎，負責首次設定、監管服務、遠端連線與配對確認。
- **iPhone App**（`apps/ios/Reelden`，SwiftUI＋AVKit）：原生片庫、播放器、分享選單收藏、掃碼配對、多主機切換。發行走 TestFlight（實際上架／可測狀態見下方「進度與未完成事項」）。
- **Mac 原生片庫視窗**（`apps/ios/Mac`，SwiftUI，macOS 14 以上）：與 iPhone 共用模型，打包進主機 App 的 `Contents/Helpers`，由選單列 App 自動登入開啟；更舊系統改開內嵌網頁片庫。
- **Android 過渡版**（`apps/mobile`，Tauri 2）：僅開啟網頁版，尚無原生版（原生 Kotlin＋Media3 待排程，待確認）。
- **內建網頁片庫**：引擎自帶，手機瀏覽器或加入主畫面即可使用，不需安裝 App。

## 模組（Rust workspace）

工作區定義於根目錄 `Cargo.toml`，版本統一由 `[workspace.package] version` 提供（目前 0.6.0，Mac／Windows／iPhone 共用同一版本號）。edition 2021、rust-version 1.92。

| Crate / 目錄 | 套件名 | 職責 |
|---|---|---|
| `crates/core` | `video-core` | 平台中立的主機邏輯：`config`（`host.json` 設定，使用者不手打）、`devices`（裝置憑證與單次配對邀請，schema 相容舊 Python 版 `devices.sqlite3`）、`tailscale`（M1 過渡期遠端存取，偵測 Tailscale 並以 Tailscale Serve 發佈 HTTPS）、QR 產生、逾時執行外部指令。 |
| `crates/engine` | `video-engine` | 核心服務：下載佇列、片庫、認證串流。可內嵌於主機 App，或作為獨立 `video-engine` 服務執行。資料檔相容舊 Python 引擎。 |
| `crates/relay` | `video-relay` | 連線服務（PRD M3）：主機維持一條對外 WebSocket，手機請求以編號串流多工傳輸；每台主機獨立子網域隔離 `__Host-` cookie；Pro 授權（Ed25519）即帳號、每月中繼用量計量與限額、Stripe 訂閱。relay 不保存影片或憑證，配對與 cookie 仍由主機引擎驗證。 |
| `apps/host` | `video-host` | macOS／Windows 主機 App（Tauri 2）：選單列／系統匣、首次設定精靈、監管引擎（`supervisor`）、登入自動啟動、原生配對確認視窗。 |
| `apps/ios/Reelden` | — | iPhone App（SwiftUI）：`Model/`（API、Hosts、Library、Pairing）、`Views/`、`Player/`。 |
| `apps/ios/Mac` | — | Mac 原生片庫視窗（SwiftUI）。 |
| `apps/ios/ShareExtension` | — | iOS 分享選單收藏入口。 |
| `apps/mobile` | `video-mobile` | Android 過渡版（Tauri 2，開啟網頁版）。 |
| `deploy/relay` | — | Relay 部署範本：`Caddyfile`、`video-relay.service`（systemd）、`video-relay.env.example`。 |
| `docs/` | — | [PRD.md](docs/PRD.md)、[RELAY.md](docs/RELAY.md)、[RELEASE.md](docs/RELEASE.md)。 |

### engine 內部模組（`crates/engine/src`）

- `download` — 對單一 URL 執行 yt-dlp（及選用的瀏覽器偵測 fallback），解析 `VIDEO_PROGRESS`、`已下載：<path>` 結果與錯誤行。
- `files` — 片庫排版、資料夾驗證、下載成品的防當機發布（SSD 曾不支援硬連結，發布時保護同名檔、驗證副本後才清理來源）。
- `http` — HTTP API、頁面與串流（axum 0.8）；URL 與 JSON 相容既有前端。
- `manage` — 片庫管理：成品影片改名／搬移／刪除，資料夾改名／刪除。
- `media` — ffmpeg／ffprobe：縮圖、`compat`（不相容格式轉 H.264/AAC MP4）、`compact`（高碼率轉 720p ~2.5 Mbps）；快取於 `<state>/media`，以路徑、大小、mtime 為鍵。
- `net` — 位址檢查：允許的 peers、Host 名稱、安全下載 URL。
- `sync` — 片庫與磁碟資料夾同步：Finder 中新增／刪除的分類、資料夾、影片自動反映。
- `push` — Web Push 通知（VAPID RFC 8292、payload 加密 RFC 8291 aes128gcm），用系統 `curl` 送達。不需另外註冊推播供應商帳號，但仍透過瀏覽器廠商的 Web Push 服務送達——程式白名單只允許 Apple、Google FCM、Mozilla、Windows 的 push 端點（`push.rs` 的 `PUSH_HOSTS`），並以 curl 向訂閱者的 endpoint 發送。
- `supervisor` — 主機 App 內監管引擎：設定完成後啟動，設定變更或異常停止後重啟，離開時乾淨停止（進行中下載放回佇列）。狀態機：`NeedsSetup`／`Starting`／`Running`／`Restarting`／`Failed`／`Stopped`。
- `tools` — 受管的 yt-dlp／ffmpeg（PRD M6）：電腦沒有時安裝到 `<state>/tools`，比對發佈者 SHA-256，yt-dlp 每日更新；`VIDEO_NO_TOOL_INSTALL=1` 關閉。
- `main` — 獨立 `video-engine` 服務與 CLI：`serve`、`download [-o DIR] URL...`、`owner-link`（把本機瀏覽器配對為擁有者）。

### relay 內部模組（`crates/relay/src`）

- `server` — relay 伺服器，跑在持有 `*.<domain>` wildcard 憑證的 TLS 終結器後。
- `client` — 主機端通道：維持對 relay 的連線，把手機請求以可信 HTTPS proxy 身分轉給本機引擎。
- `frame` — 通道框架：每個二進位 WebSocket 訊息為 `[stream u32][kind u8][payload]`（HEAD／DATA／END／RESET／信用額度）。
- `license` — Pro 授權：`VDL1.<payload>.<signature>`（base64url，Ed25519 簽章），帶 plan、每月中繼額度與到期。簽章可離線驗證（無需向外部查詢），但 relay 仍會查本地帳號狀態：連線時檢查撤銷（`server.rs` 的 revoked），每個代理請求再查撤銷與用量（`store.rs` 保存帳號狀態），逾期或超額會擋下。
- `billing` — Stripe 訂閱：Stripe 託管結帳與客戶入口，relay 只聽 webhook（`checkout.session.completed`／`invoice.paid`／`customer.subscription.deleted`／`charge.refunded`），把付費期間轉成簽章授權（+3 天寬限）。
- `store` — 需跨重啟保存的狀態（帳號、每月流量、已處理付款事件），存成單一 JSON 檔。
- `main` — `video-relay` 服務；`connect` 子命令讓無桌面環境的主機（伺服器、NAS）跑主機端；`license keygen`／`license issue` 供 beta 測試與客服。

## 資料流

1. **收藏／下載**：手機（App 分享選單或網頁貼網址）送出 → 引擎 `/api/jobs` 建立任務，寫入 SQLite 佇列。最多 6 筆同時下載（`WORKERS = 6`），其餘排隊。`download` 跑 yt-dlp；**下載進度**由 `GET /api/jobs` 回傳的每筆任務 `progress` 欄位讀取（不是 `/api/progress`——後者是 `POST` 播放續看進度）。可停止、重試；移除未完成任務會清理暫存。
2. **發布**：完成後 `files` 將成品搬進片庫（分類／作品／影片），`media` 產生縮圖與必要的相容／低碼率版本。片庫磁碟可用空間低於 `MIN_FREE`（2 GB）時暫停新下載，低於 `LOW_FREE`（10 GB）時提示。
3. **同步**：`sync` 定期掃描片庫資料夾，把 Finder 中新增或刪除的分類、資料夾、影片同步進紀錄。
4. **瀏覽與播放**：`/`（片庫頁）、`/watch/<job>/<pos>`（播放頁）讀 `/stream/<job>/<pos>`（HTTP Range，可跳轉、按需讀取）；縮圖 `/thumb/...`；續看進度跨裝置同步；`/handoff` 支援一次性裝置交接（切換較快的連線位址不需重新配對）。
5. **連線**：同網路或 Tailscale 直連引擎（M1 以 `core/tailscale` 的 Tailscale Serve HTTPS 過渡）；連不到時手機經 relay，relay 把請求多工轉到主機的 `client`，再由 `client` 當可信 proxy 轉給本機引擎。App 內自動測速切到較快位址。
6. **配對**：主機顯示短效單次 QR（`/pair`、`/api/pairing/*`），手機掃碼後主機原生視窗確認裝置名稱並核發獨立授權；`/api/devices/<id>/revoke` 逐台撤銷。`devices` 的 `issuer: None` 代表主機自身，`Some(device_id)` 代表擁有者裝置從瀏覽器代為操作。
7. **通知**：`push` 於下載完成／失敗經 Web Push 送達，點一下開始播放。

### HTTP 入口（engine）

下載／片庫：`/api/labels`、`/api/jobs`（含每筆任務的 `progress` 下載進度欄位）、`/api/jobs/{job}`、`/api/jobs/{job}/{action}`、`/api/folders`、`/api/folders/{action}`、`/api/categories/{action}`、`/api/origins`。
播放／檔案：`/files/{job}/{pos}`、`/watch/{job}/{pos}`、`/stream/{job}/{pos}`、`/thumb/{job}/{pos}`、`POST /api/progress`（播放續看進度：`seconds`／`duration`）。
配對／裝置：`/pair`、`/api/pairing/claim`、`/api/pairing/status`、`/api/pairing/invitations`、`/api/pairing/{invite}/{action}`、`/devices`、`/api/devices`、`/api/devices/{device}/revoke`。
通知／PWA／交接：`/api/push`、`/api/push/unsubscribe`、`/manifest.webmanifest`、`/sw.js`、`/static/{name}`、`/handoff`、`/handoff/start`。

## 設定與狀態位置

- 主機 App 設定寫在 `host.json`（`video-core::config`），使用者不手動編輯——由設定精靈與配對視窗產生。
- 獨立引擎以 `VIDEO_*` 環境變數設定（見 `.env.example`）：`VIDEO_LIBRARY`／`VIDEO_VOLUME`、`VIDEO_BIND`、`VIDEO_PORT`、`VIDEO_STATE`、`VIDEO_PUBLIC_URL`、`VIDEO_EXTRA_ORIGINS`、`VIDEO_HOSTS`、`VIDEO_PEERS`、`VIDEO_TRUSTED_PROXY`，工具路徑覆寫 `VIDEO_YTDLP`／`VIDEO_BROWSER_PYTHON`／`VIDEO_DETECTOR`。預設值：未設 `VIDEO_VOLUME` 時為 `/Volumes/TomaSSD`、未設 `VIDEO_LIBRARY` 時片庫即該磁碟的 `Videos`（`VIDEO_LIBRARY` 會覆蓋 `VIDEO_VOLUME`）、未設 `VIDEO_PORT` 時為 `8765`（`crates/engine/src/lib.rs` 的 `Settings::from_env`、`crates/engine/src/files.rs` 的 `Layout::new`）。**開發務必完整隔離：另設獨立且預先建立的 `VIDEO_LIBRARY`、獨立 `VIDEO_PORT`、獨立 `VIDEO_STATE`。只設 `VIDEO_STATE` 不夠——正式磁碟掛載且 8765 空閒時，開發引擎會接管正式影片，之後的管理（`manage.rs`）與資料夾同步（`sync.rs` 會建立實體資料夾）會改動磁碟上的正式檔案。** 具體範例見 [AGENTS.md](AGENTS.md) 建置一節。
- SQLite 佇列與 `devices.sqlite3` 相容舊 Python 版；媒體快取在 `<state>/media`、受管工具在 `<state>/tools`。

## 進度與未完成事項

進度詳見 [docs/PRD.md](docs/PRD.md) 第 10 節「進度（2026-12-21，0.5.0）」。摘要：

- **已完成並待使用者實機驗收**：M0–M2、M5（核心流程、片庫、續看、播放品質量測）；M3 Relay 與主機通道、獨立子網域、Pro 授權與用量計量、直連優先；M4 Windows 交叉編譯與 CI（macOS／Windows／Linux）、iPhone App（Tauri 版，模擬器走完整流程）、Web Push；M6 yt-dlp／ffmpeg 自動安裝更新、App 自動更新、簽章公證發佈、Stripe 訂閱；M7 iPhone 原生 App（SwiftUI）P0、片庫管理；M8 Mac 原生片庫；M9 自訂分類與硬碟同步。
- **未完成／待確認**：
  - 需部署 Relay 才能驗證 M3（網域、wildcard 憑證、主機設定，見 [docs/RELAY.md](docs/RELAY.md)）。
  - Windows 實機驗收（Homebrew 的 Wine 已停用，需實機或 CI）。
  - iPhone TestFlight 狀態（分開看，避免照搬互相矛盾的舊進度）：
    - 歷史文件記載曾上傳（`docs/PRD.md` 的 M7 寫 0.2.0 已上傳 TestFlight、M8 記 Developer ID 簽章與公證已驗證）。
    - **0.6.0 當前是否已在 TestFlight 處理完成／可測，本地查不到**——需查 App Store Connect 才能確認；程式只能證明下一次產生用 0.6.0（`apps/ios/generate.sh`、`project.yml`）且有上傳流程（`apps/ios/release.sh`），無法證明 0.6.0 現已在 TestFlight。
    - 仍待：Apple Developer 帳號與發布流程的實機驗收。
  - 原生 App 的 APNs 推播：未完成（M4／M7 P1）。
  - iPhone 原生 App 其餘 P1：睡眠定時、手勢、離線下載、字幕。
  - Android 原生版（Kotlin＋Media3）待排程。
  - 手機實際起播時間、卡頓、跨網路表現仍待使用者驗收（待確認）。
  - 收費前的營運面：方案權限、付款成功／失敗、取消、退款、換機恢復、用量上限、客服、服務條款與隱私（見 PRD 第 10、12 節）。

## 協作約定

開工先讀本文、[AGENTS.md](AGENTS.md)、[docs/PRD.md](docs/PRD.md) 與相關 docs，核對目前分支與部署版本。前端文案放語系檔（`crates/engine/web/zh-TW.json`、`apps/ios/.../Localizable.strings`），沿用既有元件與回饋位置。可跑既有自動化測試，前端操作驗收交給使用者。未經要求不新增測試檔、報告或操作紀錄。回報繁中、結論優先、最多五句。**不可擅自做的事見 [AGENTS.md](AGENTS.md)。**
