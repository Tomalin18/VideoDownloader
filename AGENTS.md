# Reelden 協作入口

Rust 1.92 workspace、Tauri 2、SwiftUI。用繁中回報，結論先行，最多五句。Agent 自行管理任務、隔離、版本、文件及驗證，不增加使用者管理流程。

## 只讀當次需要的段落

- 接手或換任務看 [STATUS](STATUS.md)，先查 git status -sb、相關 diff 與未追蹤檔，核對分支、實作和驗證證據。按標題搜尋，未變更不重讀。
- 需求看 [PRD](docs/PRD.md)，規劃看 [ROADMAP](ROADMAP.md)，跨模組看 [架構](HANDOFF.md)，環境與隔離指令看 [README](README.md)。
- UI 看 [DESIGN](docs/DESIGN.md) 與相關設計稿。先找既有／官方元件，文案一律走語系檔。未明確要求不新增測試檔、測試文件或報告，不自行操作前端，實機驗收由使用者進行。
- 分支與接續看 [Git](docs/GIT.md)。一般從 dev 開 feat/* 或 fix/*，必要時 release/*，不直接在 main、dev 開發。Conventional Commits，僅提交本任務路徑，先檢查暫存差異。
- 發布才讀 [RELEASE](docs/RELEASE.md) 與 [CHANGELOG](CHANGELOG.md) 對應版本，Relay 查 [部署](docs/RELAY.md)。版本唯一來源是 Cargo.toml 的 workspace.package.version。

## 執行與交接

- 需求變動時先界定範圍與相依，沿用既有模型，分段驗證。修錯先重現，假設失效就重查；反覆問題優先做成共用機制或 CI。
- 禁用正式資料測試。獨立引擎必須同時隔離 VIDEO_STATE、預建 VIDEO_LIBRARY、VIDEO_VOLUME、VIDEO_PORT，綁定 127.0.0.1。只改 state 仍可能修改正式影片。
- 依範圍執行既有測試，如 cargo test --workspace --locked、npm run check:rules、原生 XCTest。記錄失敗、略過和未驗證處，不能只憑編譯或他人結論宣稱完成。
- 同步更新受影響的規格、設計和 Unreleased；中斷、切換或收尾更新 STATUS 的分支、驗證、阻塞、下一步與恢復位置。區分實作、驗證、整合、部署；移除失效狀態，歷史留在 Git 與變更紀錄。提交前跑 python3 tools/check-project.py 及 git diff --check。

## 不可擅自做的事（都要老闆明確同意）

以下動作風險高或不可逆，**必須先取得老闆（使用者）明確同意**，不得自行判斷執行：

1. **合併（merge）**：不要合併任何 PR，也不要把分支併進 `main` 或 `dev`。PR 開著等人工審核與合併。
2. **發版（release）**：不要推送 `v*` 標籤、不要發佈 Release 草稿、不要觸發發版流程、不要手動上傳 TestFlight 或 App Store。
3. **正式金流（Stripe）**：不要改動 Stripe 產品、價格、webhook、付款連結，或在正式模式對 Stripe 下任何寫入操作。測試一律用 Stripe sandbox／test mode。
4. **簽章／公證金鑰**：不要產生、輪替、匯出、或以任何方式動到 Apple Developer ID／公證金鑰、Tauri 更新簽章金鑰、Relay 授權（Ed25519）簽章金鑰或 Windows Authenticode 憑證。
5. **祕密的任何處置都要老闆明確、個別授權。** 不只是「寫入」：讀取、使用、新增、更新、刪除、輪替、撤銷既有祕密都算，涵蓋 GitHub Actions Secrets、Relay access（`RELAY_ACCESS`／`VIDEO_RELAY_ACCESS`，見 `.github/workflows/release.yml`、`docs/RELAY.md`）、Stripe webhook secret 與金鑰等——這些未必屬於第 4 項的簽章金鑰。
6. **絕不輸出或外洩祕密。** 不要把任何真實金鑰、token、憑證或祕密內容寫進 repo、log、終端輸出、PR／issue 或送往外部服務（`.env`、`*.p12`、`*.p8`、private key、Stripe／relay secret 等）；`.env.example` 等範本只放佔位值。**本節頂部「都要老闆同意」是指這些高風險動作在取得授權後才能做；它不代表、也永遠不代表「拿到一般任務授權後就能輸出或外洩祕密」——外洩祕密本身絕不允許。**
