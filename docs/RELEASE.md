# 發佈：簽章、公證、自動更新

正式版由 `.github/workflows/release.yml` 在推送 `v*` 標籤時建置，會產生 macOS（Universal）與 Windows 安裝檔以及 Relay 執行檔，存成 GitHub Release 草稿。草稿不是公開發布。以下祕密依 [資料保護規範](../AGENTS.md) 處理。

| 功能 | Secrets | 取得方式 |
| --- | --- | --- |
| 連線服務 | `VIDEO_RELAY_URL`、`VIDEO_RELAY_ACCESS` | 部署 Relay 後填入（見 [Relay](RELAY.md)） |
| 自動更新 | `VIDEO_UPDATER_PUBKEY`、`VIDEO_UPDATER_ENDPOINT`、`TAURI_SIGNING_PRIVATE_KEY`、`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | `cargo tauri signer generate -w ~/.tauri/videodownloader.key`；端點填 `https://github.com/<owner>/<repo>/releases/latest/download/latest.json` |
| macOS 簽章 | `APPLE_CERTIFICATE`（Developer ID Application .p12 的 base64）、`APPLE_CERTIFICATE_PASSWORD`、`APPLE_SIGNING_IDENTITY` | Apple Developer Program（年費 US$99） |
| macOS 公證 | `APPLE_API_ISSUER`、`APPLE_API_KEY`、`APPLE_API_KEY_PATH_BASE64`（.p8 的 base64） | App Store Connect → 使用者與存取 → 整合 → API 金鑰 |
| Windows 簽章（未接線） | `WINDOWS_CERTIFICATE`、`WINDOWS_CERTIFICATE_PASSWORD` | Authenticode 憑證；沒有時 SmartScreen 會顯示警告 |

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

## 版本與放行

1. 核對候選 SHA、來源分支、完整差異及未追蹤檔。從乾淨 worktree 建置，排除未就緒功能；按相容性評估 major/minor/patch。日常只記 [Unreleased](../CHANGELOG.md)，測試建置與公開版分開記。
2. 只改根 Cargo.toml 的 workspace.package.version，刷新並審查 Cargo.lock。原生版重新 generate，核對主程式與擴充版號。確認 CI、平台測試、依賴、旗標、環境與資料遷移；列明未驗證範圍。正式候選將本次條目移到對應版本標題，保留 Unreleased；先跑 python3 tools/check-project.py --tag vX.Y.Z。
3. 正式主機版在 main 的核對提交打並推送對應 tag。此動作即觸發 CI，先驗證標籤、版本及紀錄，再產生草稿。檢查平台資產、簽章、公證、helper 與 latest.json，驗證後公開。核對公開 tag、下載資產及實際執行版本，更新 CHANGELOG、STATUS。不得重寫已發布 tag。
4. 替換主機前先安全停機並備份 App、完整狀態目錄（含 SQLite、WAL/SHM、配對與設定），確認片庫位置與可還原性。部署後比對程序路徑、版本、佇列與配對，確認既有媒體不受影響。失敗時停止切換，還原相容舊版與同一時間點資料，勿覆蓋新增資料。Relay 另見 [RELAY](RELAY.md)。

## 簽章差異

- **更新簽章（必填，缺少即發版阻礙）**：`TAURI_SIGNING_PRIVATE_KEY`（＋ `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`）。`apps/host/tauri.release.conf.json` 固定 `createUpdaterArtifacts: true` 並內建 updater pubkey，`release.yml` 沒有在缺金鑰時關閉它的分支，所以用 `tauri.release.conf.json` 發版時缺這把私鑰會讓簽章失敗，不是自動略過。
- **macOS 簽章／公證**：這是一組互相依賴的憑證，不是「任意缺一個就安全略過」。只設其中一部分可能讓打包或公證失敗，請整組一起備妥（未全部備妥時視為未驗證）：
  - **helper 簽章**：`APPLE_CERTIFICATE`(`_PASSWORD`)、`APPLE_SIGNING_IDENTITY`。workflow 的 `if [ -n "$APPLE_CERTIFICATE" ]` 區塊（`release.yml`）只負責把 helper 憑證匯入 keychain 並設定 `MAC_SIGNING_IDENTITY`；`apps/ios/mac-build.sh` 自身是看 `MAC_SIGNING_IDENTITY`（未給就以 `-` 做 ad hoc 簽章），並非看 `APPLE_CERTIFICATE`。
  - **外層 App 簽章**：外層 `tauri-apps/tauri-action` 一律執行（workflow 無條件），並直接採用環境中的 `APPLE_SIGNING_IDENTITY`（Tauri CLI 2.13.1 會直接套用存在的值，含空字串）。因此 identity 設錯或缺證書鏈，外層打包會失敗，不會自動略過。
  - **公證**：`APPLE_API_ISSUER`、`APPLE_API_KEY`，加上金鑰檔。CI 用 `APPLE_API_KEY_PATH_BASE64`（base64 的 `.p8`），在步驟中解碼成檔案再設 `APPLE_API_KEY_PATH`；本機 CLI 直接用已解碼的 `APPLE_API_KEY_PATH` 指向 `.p8`（見下方本機發版範例）。
- **Windows 簽章：尚未接線（待驗證）。** `release.yml` 的 job env 並未傳入這兩個 secret，steps 也沒有 Windows 憑證匯入或簽章設定；`apps/host/tauri.conf.json`、`tauri.release.conf.json` 亦無 certificate thumbprint 或自訂 sign command。**只新增這兩個 GitHub Secrets 不會產生已簽章的 Windows 檔**；要簽 Windows 需另行接線 CI（本次未做）。
- **連線服務（可選，烘進 App）**：`VIDEO_RELAY_URL`、`VIDEO_RELAY_ACCESS`。
- **updater 端點／公鑰**：`VIDEO_UPDATER_PUBKEY`、`VIDEO_UPDATER_ENDPOINT` 控制 App 端是否啟用自我更新。

## 本機建置

```sh
cargo build --release --locked -p video-engine
(cd apps/host && cargo tauri build --bundles app) # 僅外殼
```

本機測試包若啟用自動更新，編譯時也要合併 tauri.release.conf.json，讓 plugins.updater 隨主程式編入。只在 bundle 階段補設定會導致啟動失敗。僅安裝本機 App 時可另覆寫 bundle.createUpdaterArtifacts 為 false，先用隔離狀態驗證能啟動及回傳網頁資源。

## Mac 原生片庫視窗

`Reelden.app/Contents/Helpers/Reelden Library.app`（SwiftUI，macOS 14 以上；更舊的系統改開內嵌網頁的片庫視窗）。Release 流程在打包前執行 `apps/ios/mac-build.sh`，以 `APPLE_CERTIFICATE`／`APPLE_SIGNING_IDENTITY` 先用 Developer ID 簽好（Hardened Runtime＋時間戳），再由 `tauri.mac-helper.conf.json` 放進主機 App；外層簽章與公證會一併涵蓋，App 自動更新也一起更新。

所有範例都從 **repo root** 執行，`cd` 一律放進 subshell `( … )`，才不會讓前一條指令殘留工作目錄影響下一條。

```sh
# 前置：universal 打包需要兩個 Rust target（CI 由 rust-toolchain 的 targets 安裝；
# 本機先確認已安裝）：
#   rustup target add aarch64-apple-darwin x86_64-apple-darwin
# 公證金鑰：本機 CLI 用「已解碼的 .p8 檔路徑」APPLE_API_KEY_PATH，不是 CI 的
# APPLE_API_KEY_PATH_BASE64；若手上是 base64，先解碼：
#   base64 -D < AuthKey_base64.txt > AuthKey.p8   # macOS base64 用 -D 讀 stdin，不接受位置參數

# 注意：單用 tauri.release.conf.json 只打包外殼，不含 Mac 原生片庫 helper
# （Contents/Helpers/Reelden Library.app 只由 tauri.mac-helper.conf.json 宣告），
# 因此這不等同完整 Mac 發版。與 CI 一致的完整 Mac 發版順序（見 release.yml）：

# 1) 先建並簽 helper（universal）——從 repo root 執行
MAC_SIGNING_IDENTITY="Developer ID Application: …" apps/ios/mac-build.sh

# 2) 外層打包：合併兩個 config、universal target；公證用已解碼的 .p8
(cd apps/host && \
  APPLE_SIGNING_IDENTITY="Developer ID Application: …" \
  APPLE_API_ISSUER=<Issuer ID> APPLE_API_KEY=<Key ID> APPLE_API_KEY_PATH=/abs/AuthKey.p8 \
  cargo tauri build \
    --target universal-apple-darwin \
    --config tauri.mac-helper.conf.json --config tauri.release.conf.json)

# 只要外殼、不要 helper（例如純功能自測）才用：
(cd apps/host && cargo tauri build --config tauri.release.conf.json)

```

## iPhone App（TestFlight）

apps/ios/generate.sh 預設以 UTC 分鐘產生 build，先查同版既有建置避免重號。確認主機 API 相容性、隱私揭露、app group、分享擴充、XCTest 及必要實機驗收。安全注入 ASC_KEY_ID、ASC_ISSUER_ID、ASC_KEY_PATH，確認 Xcode 登入，再執行 apps/ios/release.sh（會重建 apps/ios/build 下的 archive 與 export）。勿輸出憑證。

按 bundle ID、版本及 build 查 ASC。分別記錄上傳、處理 VALID、內測狀態與群組、外測送審、App Store 送審與公開結果。無法確認群組時不承諾可見。異常先保留舊可測 build，另建新號修復。上架資料見 [App Store](app-store/README.md)。
