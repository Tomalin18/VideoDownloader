<h1 align="center">
  <img src="docs/assets/icon.png" alt="Reelden" width="64" valign="middle" /> Reelden
</h1>

<p align="center">
  <a href="https://github.com/Tomalin18/VideoDownloader/releases/latest"><img src="https://img.shields.io/github/v/release/Tomalin18/VideoDownloader?style=flat&color=08C&label=release" alt="Latest release" /></a>
  <a href="https://github.com/Tomalin18/VideoDownloader/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Tomalin18/VideoDownloader/ci.yml?style=flat&label=CI" alt="CI status" /></a>
  <img src="https://img.shields.io/badge/Rust-1.92-08C?style=flat&logo=rust&logoColor=white" alt="Rust 1.92" />
  <img src="https://img.shields.io/badge/macOS%20%7C%20Windows%20%7C%20iOS-4493F8?style=flat-square" alt="支援平台：macOS、Windows、iOS" />
</p>

<h2 align="center">分享一下就存好，打開就能續看。</h2>

<p align="center">
  你的私人片窩。影片存在你自己的電腦，手機只負責串流。<br />
  不用架伺服器、不碰 IP、憑證或 VPN。在家、在外都一樣快。
</p>

<h3 align="center"><a href="https://github.com/Tomalin18/VideoDownloader/releases/latest"><ins>下載 Reelden</ins></a> &nbsp;·&nbsp; <a href="docs/PRD.md"><ins>產品規劃 →</ins></a></h3>

[版本紀錄](CHANGELOG.md) · [開發狀態](STATUS.md) · [架構](HANDOFF.md) · [協作入口](AGENTS.md)

## 功能

<table>
<tr>
<td width="50%" valign="top">

### 分享即收藏

在手機任何 App 按「分享」，或貼上網址，送出就能離開。主機在背景下載、排隊、失敗重試；主機重開或斷線後會自己接著做。

</td>
<td width="50%" valign="top">

### 片庫與續看

首頁就是「繼續觀看」與「最近收藏」。依分類與作品整理，自動產生縮圖，每部影片記住看到哪裡，換裝置也能接著看。在手機、網頁或 Mac 視窗都能改名、搬移、刪除影片，管理資料夾與分類；直接在 Finder 放進片庫資料夾的影片也會自動出現。

</td>
</tr>
<tr>
<td width="50%" valign="top">

### 任何手機都能順播

瀏覽器不支援的格式（WebM、MKV、VP9、AV1）會在背景轉成相容版本；高位元率影片另備 720p 版本，行動網路也不卡。

</td>
<td width="50%" valign="top">

### 掃碼配對，逐台管理

手機掃 QR Code，主機確認後即可使用。每台裝置可隨時撤銷，所有連線都走 HTTPS，不開放未配對的存取。

</td>
</tr>
<tr>
<td width="50%" valign="top">

### 直連優先，自動中繼

同一網路或 Tailscale 下直接連到主機；連不到時自動改走中繼服務。使用者不需要知道網路怎麼走。

</td>
<td width="50%" valign="top">

### 下載完成通知

透過 Web Push 通知下載完成或失敗，點一下直接開始播放。手機網頁與 App 都支援。

</td>
</tr>
<tr>
<td width="50%" valign="top">

### 主機 App 自己照顧自己

常駐選單列／系統匣、開機自動啟動。yt-dlp 與 ffmpeg 自動安裝並每日更新；磁碟快滿時提醒並暫停新下載；App 本身也會自動更新。

</td>
<td width="50%" valign="top">

### iPhone App

原生 App：片庫、原生播放器（續播、自動下一集、子母畫面、AirPlay）、分享選單收藏、掃碼連線、多台主機切換。也可以直接把片庫網頁加入主畫面使用。

</td>
</tr>
</table>

## 安裝

| 平台 | 方式 |
| --- | --- |
| macOS 13 以上 | 從 [Releases](https://github.com/Tomalin18/VideoDownloader/releases/latest) 下載 `.dmg`，拖進「應用程式」。已經過 Apple 簽章與公證。 |
| Windows 10 / 11 | 從 [Releases](https://github.com/Tomalin18/VideoDownloader/releases/latest) 下載 `.exe` 安裝檔。 |
| iPhone | 原生 App 目前以 TestFlight 測試中；也可以在 Safari 開啟主機的片庫網址，選「加入主畫面」。 |

第一次開啟主機 App 時，選一個存放影片的資料夾（外接硬碟也可以），再用「配對手機」掃 QR Code 即可開始使用。設定完成後，打開 App 就是片庫視窗。影片放在外接硬碟時，macOS 會詢問是否允許存取，請按「允許」。

## 運作方式

```
 手機（網頁 / iPhone App）
        │  HTTPS
        ▼
 直連（區網、Tailscale） ──失敗時──▶ Relay 中繼服務
        │                                │
        └───────────────┬────────────────┘
                        ▼
              主機 App（Mac / Windows）
              └─ engine：下載佇列、片庫、串流、轉檔、配對
                        │
                        ▼
                 你的硬碟（影片檔）
```

- 影片只存在主機的硬碟上，不經過任何雲端儲存。
- 直連不通時才改走 Relay。TLS 在 Relay 終止，所以轉送當下 Relay 看得到流量內容（包含影片串流）——這不是端對端加密——但 Relay 不保存你的影片內容。

## 專案結構

| 路徑 | 內容 |
| --- | --- |
| `crates/core` | 共用型別：設定、裝置與配對、權限 |
| `crates/engine` | 核心服務：下載佇列（yt-dlp）、片庫、HTTP 串流、轉檔、Web Push、內建網頁 |
| `crates/relay` | 中繼服務：通道、授權、用量計算、Stripe 訂閱 |
| `apps/host` | Mac / Windows 主機 App（Tauri 2） |
| `apps/ios` | iPhone App（SwiftUI、AVKit）：片庫、原生播放器、配對、分享選單；`Mac/` 為 Mac 原生片庫視窗（與 iPhone 共用模型），內嵌在主機 App 的 `Contents/Helpers` |
| `apps/mobile` | Android 過渡版（Tauri 2，開啟網頁版） |
| `deploy/relay` | Relay 部署範本（systemd、Caddy） |
| `docs` | [產品規劃](docs/PRD.md)、[Relay 部署](docs/RELAY.md)、[發版流程](docs/RELEASE.md) |

## 從原始碼建置

Rust 1.92 以上；主機另需 Tauri CLI 2（發版固定 2.13.1），Apple 端需 Xcode 與 XcodeGen。管理檢查用 Python 3.11+，網頁規則用 Node 20+。

```sh
# 在 repo 根目錄執行
python3 tools/check-project.py
cargo build --workspace --locked
cargo test --workspace --locked
npm run check:rules
apps/ios/generate.sh
```

Xcode 開啟 apps/ios/Reelden.xcodeproj，iPhone 選 Reelden，Mac 片庫選 ReeldenMac。用既有 XCTest 驗證；缺 ffmpeg 時部分媒體測試會略過。原生打包見 [發布流程](docs/RELEASE.md)。

### 隔離啟動獨立引擎

以下使用新的暫存目錄與獨立埠，請保留所有環境設定。正式預設會指向 /Volumes/TomaSSD/Videos 與 8765。主機外殼另有自己的設定精靈，測試時也只選隔離片庫。

```sh
(
  set -eu
  root=$(mktemp -d)
  mkdir -p "$root/library" "$root/state"
  export VIDEO_STATE="$root/state" VIDEO_LIBRARY="$root/library" VIDEO_VOLUME="$root/library"
  export VIDEO_PORT=8766 VIDEO_BIND=127.0.0.1
  cargo run --locked -p video-engine
)
```

## 發版

平台打包、簽章、公證、更新、TestFlight 與回滾見 [發布流程](docs/RELEASE.md)。

## 使用規範

本工具僅供下載你有權保存的內容。請遵守各網站的服務條款與當地著作權法規；本專案不提供 DRM 破解，也不支援公開分享或散布影片。

### 個人測試主機直接貼網址

在下載欄貼上有權保存的 123AV、JavXX 或 NJAVTV 單片頁面，不需要瀏覽器擴充功能。主機需要可執行 Playwright 的 Python（可指定 VIDEO_BROWSER_PYTHON）、Chromium 或 Chrome、yt-dlp 和 ffmpeg。部署時將 detect-video.py 與 mytube-player.js 放在一起。一般網址仍由 yt-dlp 優先解析。

mytube-player.js 取自 [MyTube](https://github.com/franklioxygen/MyTube/tree/a5ca7ba/backend/src/services/downloaders/missav) 的 constants、navigation 和 m3u8 模組，保留 MIT 授權。主機透過 Playwright 在獨立空白頁執行這些函式，另開播放器頁面收集 HLS，再由 Reelden 的安全代理和下載佇列處理。123AV 僅接受原頁主播放器內唯一符合頁面片長的完整 HLS 清單，頁面、播放器和串流缺少可核對的片長時停止。其他站最多嘗試三個來源，不轉送登入檔至串流主機，不處理 DRM 或網站驗證。片源需可由主機直接存取。

### Chrome / Edge 分享至 Reelden

在 Chrome 或 Edge 的擴充功能頁開啟開發人員模式，選「載入未封裝項目」，指定 [apps/browser](apps/browser) 中含有 manifest.json 的資料夾。若使用 ZIP 請先解壓縮。在擴充功能設定中儲存已配對的 HTTPS 片庫首頁，請勿填入配對連結。

開啟影片後點工具列圖示，或右鍵分享頁面、影片或連結。在片庫確認主機與資料夾，再送出單片或選「播放清單與頻道」。擴充功能只開啟草稿，不讀取網站 Cookie。主機須支援下載草稿。

個人測試版 1.1.0 新增 scripting 權限，重新載入擴充功能後，在 123AV、JavXX 或 NJAVTV 播放有權保存的正片，點「分享播放中的影片」。僅在點選時檢查目前分頁的主文件，從影片網址或資源清單選取 HTTPS 來源。請核對草稿，送出後來源網址會出現在主機工作紀錄。跨站內嵌播放器、含查詢參數的串流、需要額外驗證或綁定 IP 的來源可能無法下載。
