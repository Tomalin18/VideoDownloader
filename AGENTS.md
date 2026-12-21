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

# 只跑引擎（不含 App 外殼），務必用獨立 state（已驗證可建置）
VIDEO_STATE=/tmp/video-dev cargo run -p video-engine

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

發版由 `.github/workflows/release.yml` 在推送 `v*` 標籤時觸發：建置 macOS（Universal，簽章＋公證）、Windows 安裝檔、Relay 執行檔，存成 **Release 草稿**。所需 secrets 與取得方式見 [docs/RELEASE.md](docs/RELEASE.md)；未設定的 secret 對應功能自動略過。

- macOS 簽章／公證：`APPLE_CERTIFICATE`、`APPLE_SIGNING_IDENTITY`、`APPLE_API_*` 等。
- 自動更新：`TAURI_SIGNING_PRIVATE_KEY(_PASSWORD)`、`VIDEO_UPDATER_PUBKEY`、`VIDEO_UPDATER_ENDPOINT`。
- 連線服務：`VIDEO_RELAY_URL`、`VIDEO_RELAY_ACCESS`。

```sh
# 本機簽章打包（需先設妥 docs/RELEASE.md 的環境變數；未驗證——需金鑰）
cd apps/host && cargo tauri build --config tauri.release.conf.json

# iPhone App 上傳 TestFlight（未驗證——需 App Store Connect 金鑰與 Xcode 登入）
ASC_KEY_ID=… ASC_ISSUER_ID=… ASC_KEY_PATH=…/AuthKey_xxx.p8 apps/ios/release.sh
```

Relay 部署（網域、wildcard 憑證、systemd／Caddy）見 [docs/RELAY.md](docs/RELAY.md) 與 `deploy/relay/`。

## 不可擅自做的事（都要老闆明確同意）

以下動作風險高或不可逆，**必須先取得老闆（使用者）明確同意**，不得自行判斷執行：

1. **合併（merge）**：不要合併任何 PR，也不要把分支併進 `main` 或 `dev`。PR 開著等人工審核與合併。
2. **發版（release）**：不要推送 `v*` 標籤、不要發佈 Release 草稿、不要觸發發版流程、不要手動上傳 TestFlight 或 App Store。
3. **正式金流（Stripe）**：不要改動 Stripe 產品、價格、webhook、付款連結，或在正式模式對 Stripe 下任何寫入操作。測試一律用 Stripe sandbox／test mode。
4. **簽章／公證金鑰**：不要產生、輪替、匯出、或以任何方式動到 Apple Developer ID／公證金鑰、Tauri 更新簽章金鑰、Relay 授權（Ed25519）簽章金鑰或 Windows Authenticode 憑證。
5. **不要寫入任何金鑰或祕密**到 repo、log 或輸出（`.env`、`*.p12`、`*.p8`、private key、Stripe／relay secret 等）。`.env.example` 等範本只放佔位值。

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
