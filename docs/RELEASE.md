# 發佈：簽章、公證、自動更新

正式版由 `.github/workflows/release.yml` 在推送 `v*` 標籤時建置，會產生 macOS（Universal）與 Windows 安裝檔以及 Relay 執行檔，存成 GitHub Release 草稿。以下秘密值需要你的帳號，沒有設定時對應功能會自動略過。

| 功能 | Secrets | 取得方式 |
| --- | --- | --- |
| 連線服務 | `VIDEO_RELAY_URL`、`VIDEO_RELAY_ACCESS` | 部署 Relay 後填入（見 `docs/RELAY.md`） |
| 自動更新 | `VIDEO_UPDATER_PUBKEY`、`VIDEO_UPDATER_ENDPOINT`、`TAURI_SIGNING_PRIVATE_KEY`、`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | `cargo tauri signer generate -w ~/.tauri/videodownloader.key`；端點填 `https://github.com/<owner>/<repo>/releases/latest/download/latest.json` |
| macOS 簽章 | `APPLE_CERTIFICATE`（Developer ID Application .p12 的 base64）、`APPLE_CERTIFICATE_PASSWORD`、`APPLE_SIGNING_IDENTITY` | Apple Developer Program（年費 US$99） |
| macOS 公證 | `APPLE_API_ISSUER`、`APPLE_API_KEY`、`APPLE_API_KEY_PATH_BASE64`（.p8 的 base64） | App Store Connect → 使用者與存取 → 整合 → API 金鑰 |
| Windows 簽章（選用） | `WINDOWS_CERTIFICATE`、`WINDOWS_CERTIFICATE_PASSWORD` | Authenticode 憑證；沒有時 SmartScreen 會顯示警告 |

## 自動更新行為

- 只有建置時同時帶入 `VIDEO_UPDATER_PUBKEY` 與 `VIDEO_UPDATER_ENDPOINT` 才會啟用，開發版不會自我更新。
- App 啟動 1 分鐘後檢查一次，之後每 6 小時檢查。更新包要通過簽章驗證才會安裝，安裝後會先把進行中的下載放回佇列，再重新啟動。

## 下載工具

yt-dlp 與 ffmpeg 不包進安裝檔。電腦上沒有這些工具時，engine 會自動下載到 `<狀態資料夾>/tools`：

- 下載後比對發佈者的 SHA-256。
- yt-dlp 每天自動更新。
- 設定 `VIDEO_NO_TOOL_INSTALL=1` 可關閉自動下載。

來源：

- yt-dlp：GitHub 官方 Release。
- ffmpeg（Windows / Linux）：BtbN/FFmpeg-Builds。
- ffmpeg（macOS）：ffmpeg.martin-riedl.de 靜態版。

## 本機建置

```sh
cd apps/host
cargo tauri build --bundles app            # 未簽章，自己測試用
cargo tauri build --config tauri.release.conf.json   # 需先設定上表環境變數
```

## Mac 原生片庫視窗

`Reelden.app/Contents/Helpers/Reelden Library.app`（SwiftUI，macOS 14 以上；更舊的系統改開內嵌網頁的片庫視窗）。Release 流程在打包前執行 `apps/ios/mac-build.sh`，以 `APPLE_CERTIFICATE`／`APPLE_SIGNING_IDENTITY` 先用 Developer ID 簽好（Hardened Runtime＋時間戳），再由 `tauri.mac-helper.conf.json` 放進主機 App；外層簽章與公證會一併涵蓋，App 自動更新也一起更新。本機測試：

```sh
MAC_SIGNING_IDENTITY="Developer ID Application: …" apps/ios/mac-build.sh
cd apps/host && cargo tauri build --bundles app --config tauri.mac-helper.conf.json
```

## iPhone App（TestFlight）

版本號與主機 App 相同（工作區 `Cargo.toml`），組建號為 UTC 時間戳。

```sh
ASC_KEY_ID=<Key ID> ASC_ISSUER_ID=<Issuer ID> ASC_KEY_PATH=<AuthKey_xxx.p8 路徑> apps/ios/release.sh
```

需先在 Xcode 登入 Apple ID（發佈簽章用）。上傳後約 10 分鐘處理完成，內部測試群組會自動取得新版。TestFlight 預設不會自動更新，測試者需在 TestFlight App 按「更新」，或開啟該 App 的「自動更新」。
