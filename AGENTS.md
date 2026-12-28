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

## 資料保護

- 金流測試一律用 Stripe sandbox／test mode。
- 祕密只透過受保護的管道供指定工具使用。不要把真實金鑰、token、憑證或其他祕密寫進 repo、log、終端輸出、PR 或 issue，也不要外洩到其他服務。範本只放佔位值。
