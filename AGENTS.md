# AGENTS.md

給在這個 repo 工作的 AI agent 與協作者的操作指引。架構全貌見 [HANDOFF.md](HANDOFF.md)，產品方向見 [docs/PRD.md](docs/PRD.md)，發版細節見 [docs/RELEASE.md](docs/RELEASE.md)、[docs/RELAY.md](docs/RELAY.md)。

本檔所列指令已在 0.5.0（Rust 1.92、Tauri CLI 2.x）環境實際執行驗證過；標「未驗證」者僅確認腳本存在，實跑需 Apple／Stripe 等帳號憑證。

## 專案概觀

Rust workspace（根 `Cargo.toml`，edition 2021、rust-version 1.92，版本統一於 `[workspace.package]`）＋ SwiftUI。成員：`video-core`、`video-engine`、`video-relay`、`video-host`、`video-mobile`；iOS／Mac 原生 App 在 `apps/ios`（XcodeGen 產生專案）。

## 建置

需要 Rust 1.92 以上與 Tauri CLI 2.x（`cargo install tauri-cli --version "^2"`）。iOS／Mac 原生 App 另需 Xcode 與 `xcodegen`（`brew install xcodegen`）。

```sh
# 整個 workspace（已驗證）
cargo build --workspace --locked

# 只跑引擎（不含 App 外殼）。務必完整隔離，否則會動到正式影片：
# 未設 VIDEO_LIBRARY／VIDEO_VOLUME 時引擎預設片庫為 /Volumes/TomaSSD/Videos，
# 未設 VIDEO_PORT 時預設 8765 埠（見 crates/engine/src/lib.rs 的 Settings::from_env
# 與 crates/engine/src/files.rs 的 Layout::new）。因此只設 VIDEO_STATE 不夠——
# 正式磁碟掛載且 8765 空閒時，開發引擎會接管正式影片，之後的管理／同步會改動實體檔案。
# 一律另設獨立且預先建立的 VIDEO_LIBRARY、獨立 VIDEO_PORT、獨立 VIDEO_STATE：
mkdir -p /tmp/reelden-dev-library
VIDEO_STATE=/tmp/reelden-dev-state \
VIDEO_LIBRARY=/tmp/reelden-dev-library \
VIDEO_VOLUME=/tmp/reelden-dev-library \
VIDEO_PORT=8766 VIDEO_BIND=127.0.0.1 \
cargo run -p video-engine
# （已驗證：引擎在 127.0.0.1:8766 啟動、state 建於 /tmp/reelden-dev-state，
#   /Volumes/TomaSSD 全程未被觸碰。VIDEO_LIBRARY 會覆蓋 VIDEO_VOLUME，兩者都設是保險。）

# 獨立引擎 release 二進位
cargo build --release -p video-engine

# 主機 App（Tauri；開發熱重載）
cd apps/host && cargo tauri dev

# 主機 App 本機未簽章打包（自測用）
cd apps/host && cargo tauri build --bundles app

# iPhone App 與 Mac 片庫視窗：產生 Xcode 專案後用 Xcode 開啟
apps/ios/generate.sh            # 產生 apps/ios/Reelden.xcodeproj（已驗證存在）

# Mac 原生片庫視窗（universal；主機 App 打包前需先建好）
apps/ios/mac-build.sh                                               # 需 xcodegen + Xcode
cd apps/host && cargo tauri build --bundles app --config tauri.mac-helper.conf.json
```

版本號只改工作區 `Cargo.toml` 的 `[workspace.package] version`；Mac／Windows 主機 App 與 iPhone App 共用這個版本。開發一律設獨立 `VIDEO_STATE`，避免動到正式下載佇列與裝置資料。

## 測試

```sh
# 全 workspace 單元測試（已驗證：通過，媒體測試在缺 ffmpeg 時自動略過）
cargo test --workspace --locked
```

CI（`.github/workflows/ci.yml`）在每次 push 與 PR 於 macOS／Windows／Linux 跑 `cargo test --workspace --locked` 與 `cargo build --workspace --locked`；Linux 另裝 `libwebkit2gtk-4.1-dev` 等桌面相依，媒體測試在缺 ffmpeg 時自動跳過。前端與 App 的操作行為交由使用者實機驗收，不要替代。

## 發版（需老闆明確同意，見下方禁則）

發版由 `.github/workflows/release.yml` 在推送 `v*` 標籤時觸發：建置 macOS（Universal，簽章＋公證）、Windows 安裝檔、Relay 執行檔，存成 **Release 草稿**。所需 secrets 與取得方式見 [docs/RELEASE.md](docs/RELEASE.md)。並非所有 secret 都「缺了就自動略過」——取決於 config 與 workflow 怎麼寫：

- **更新簽章（必填，缺少即發版阻礙）**：`TAURI_SIGNING_PRIVATE_KEY`（＋ `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`）。`apps/host/tauri.release.conf.json` 固定 `createUpdaterArtifacts: true` 並內建 updater pubkey，`release.yml` 沒有在缺金鑰時關閉它的分支，所以用 `tauri.release.conf.json` 發版時缺這把私鑰會讓簽章失敗，不是自動略過。`docs/RELEASE.md` 舊稿把它寫成可略過，以程式與 config 為準。
- **macOS 簽章／公證**：這是一組互相依賴的憑證，不是「任意缺一個就安全略過」。只設其中一部分可能讓打包或公證失敗，請整組一起備妥（未全部備妥時視為未驗證）：
  - **helper 簽章**：`APPLE_CERTIFICATE`(`_PASSWORD`)、`APPLE_SIGNING_IDENTITY`。workflow 的 `if [ -n "$APPLE_CERTIFICATE" ]` 區塊（`release.yml`）只負責把 helper 憑證匯入 keychain 並設定 `MAC_SIGNING_IDENTITY`；`apps/ios/mac-build.sh` 自身是看 `MAC_SIGNING_IDENTITY`（未給就以 `-` 做 ad hoc 簽章），並非看 `APPLE_CERTIFICATE`。
  - **外層 App 簽章**：外層 `tauri-apps/tauri-action` 一律執行（workflow 無條件），並直接採用環境中的 `APPLE_SIGNING_IDENTITY`（Tauri CLI 2.13.1 會直接套用存在的值，含空字串）。因此 identity 設錯或缺證書鏈，外層打包會失敗，不會自動略過。
  - **公證**：`APPLE_API_ISSUER`、`APPLE_API_KEY`，加上金鑰檔。CI 用 `APPLE_API_KEY_PATH_BASE64`（base64 的 `.p8`），在步驟中解碼成檔案再設 `APPLE_API_KEY_PATH`；本機 CLI 直接用已解碼的 `APPLE_API_KEY_PATH` 指向 `.p8`（見下方本機發版範例）。
- **Windows 簽章：尚未接線（待驗證）。** `release.yml` 目前只有一行註解提到 `WINDOWS_CERTIFICATE(_PASSWORD)`，job env 並未傳入這兩個 secret，steps 也沒有 Windows 憑證匯入或簽章設定；`apps/host/tauri.conf.json`、`tauri.release.conf.json` 亦無 certificate thumbprint 或自訂 sign command。**只新增這兩個 GitHub Secrets 不會產生已簽章的 Windows 檔**；要簽 Windows 需另行接線 CI（本次未做）。
- **連線服務（可選，烘進 App）**：`VIDEO_RELAY_URL`、`VIDEO_RELAY_ACCESS`。
- **updater 端點／公鑰**：`VIDEO_UPDATER_PUBKEY`、`VIDEO_UPDATER_ENDPOINT` 控制 App 端是否啟用自我更新（見 `docs/RELEASE.md`）。

所有範例都從 **repo root** 執行，`cd` 一律放進 subshell `( … )`，才不會讓前一條指令殘留工作目錄影響下一條（未驗證——需金鑰；步驟本身未實跑）。

```sh
# 前置：universal 打包需要兩個 Rust target（CI 由 rust-toolchain 的 targets 安裝；
# 本機需自行安裝，本任務未安裝）：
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

# iPhone App 上傳 TestFlight（未驗證——需 App Store Connect 金鑰與 Xcode 登入）；
# release.sh 自己會 cd 到 apps/ios，從 repo root 呼叫即可：
ASC_KEY_ID=<Key ID> ASC_ISSUER_ID=<Issuer ID> ASC_KEY_PATH=/abs/AuthKey_xxx.p8 apps/ios/release.sh
```

Relay 部署（網域、wildcard 憑證、systemd／Caddy）見 [docs/RELAY.md](docs/RELAY.md) 與 `deploy/relay/`。

## 不可擅自做的事（都要老闆明確同意）

以下動作風險高或不可逆，**必須先取得老闆（使用者）明確同意**，不得自行判斷執行：

1. **合併（merge）**：不要合併任何 PR，也不要把分支併進 `main` 或 `dev`。PR 開著等人工審核與合併。
2. **發版（release）**：不要推送 `v*` 標籤、不要發佈 Release 草稿、不要觸發發版流程、不要手動上傳 TestFlight 或 App Store。
3. **正式金流（Stripe）**：不要改動 Stripe 產品、價格、webhook、付款連結，或在正式模式對 Stripe 下任何寫入操作。測試一律用 Stripe sandbox／test mode。
4. **簽章／公證金鑰**：不要產生、輪替、匯出、或以任何方式動到 Apple Developer ID／公證金鑰、Tauri 更新簽章金鑰、Relay 授權（Ed25519）簽章金鑰或 Windows Authenticode 憑證。
5. **祕密的任何處置都要老闆明確、個別授權。** 不只是「寫入」：讀取、使用、新增、更新、刪除、輪替、撤銷既有祕密都算，涵蓋 GitHub Actions Secrets、Relay access（`RELAY_ACCESS`／`VIDEO_RELAY_ACCESS`，見 `.github/workflows/release.yml`、`docs/RELAY.md`）、Stripe webhook secret 與金鑰等——這些未必屬於第 4 項的簽章金鑰。
6. **絕不輸出或外洩祕密。** 不要把任何真實金鑰、token、憑證或祕密內容寫進 repo、log、終端輸出、PR／issue 或送往外部服務（`.env`、`*.p12`、`*.p8`、private key、Stripe／relay secret 等）；`.env.example` 等範本只放佔位值。**本節頂部「都要老闆同意」是指這些高風險動作在取得授權後才能做；它不代表、也永遠不代表「拿到一般任務授權後就能輸出或外洩祕密」——外洩祕密本身絕不允許。**

其他慣例：從 `dev` 開 `feat/` 或 `fix/` 分支；不動 `main`；前端文案放語系檔；未經要求不新增測試檔或報告。

## 關鍵路徑速查

| 位置 | 用途 |
|---|---|
| `crates/core` | `video-core`：設定、裝置與配對、Tailscale 偵測 |
| `crates/engine` | `video-engine`：下載佇列、片庫、串流、轉檔、Web Push、內建網頁 |
| `crates/engine/web/zh-TW.json` | 網頁前端語系檔 |
| `crates/relay` | `video-relay`：通道、授權、用量、Stripe |
| `apps/host` | 主機 App（Tauri 2）；`tauri.*.conf.json` 為各打包設定 |
| `apps/ios` | iPhone App、Mac 片庫視窗、ShareExtension；`project.yml` + XcodeGen |
| `apps/mobile` | Android 過渡版（Tauri 2，開網頁版） |
| `deploy/relay` | Relay 部署範本（systemd、Caddy） |
| `.github/workflows` | `ci.yml`（測試＋建置）、`release.yml`（簽章發版） |
