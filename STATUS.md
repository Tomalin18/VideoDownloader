# 工作接續

核對於 2026-12-27。只保留有效工作，完成後把歷史移到 [CHANGELOG](CHANGELOG.md)。先核對 git status -sb 和相關路徑，別把工作樹版本當成已提交版本。

## 檔案傳輸與首頁改版 · feat/file-transfers

- 基底 40be5c1（GitHub main，v0.7.1）。本機 main 尚在 fdbd023，GitHub dev 與本機 dev 為 45147df，落後遠端 main 105 個提交。尚未同步或合併。GitHub 尚有標明勿合併的區網設計 PR，與已整合的 LAN 實作分開處理。
- **尚未提交** 的 0.8.1 在 arrowworm 工作樹。Cargo.toml、Cargo.lock、apps/host、crates/core、crates/engine、apps/ios 有修改。務必包含未追蹤的 crates/engine/src/http/transfers.rs、同名子目錄、apps/ios/Reelden/Transfers/、Views/AddMenu.swift（相對 Reelden）。切勿只靠 git diff 備份。管理文件與 CI 獨立提交，不代表功能已納入 Git。
- [需求 §6.1](docs/PRD.md) 與 [首頁及下載](docs/DESIGN.md) 已實作；iOS 建置時既有 XCTest 119 通過、0 略過。這不涵蓋新版畫面實機驗收。使用者回饋前一版長文切換順暢。
- Mac 本機 /Applications/Reelden.app 版本 0.8.1，主機與 helper 程序路徑已核對，執行中二進位對應 SHA 未確認。先前 ASC 回執為 0.8.1（202612270608）VALID、IN_BETA_TESTING，群組列表為空；未重新登入，未確認個別測試者可見或商店上架。
- 公開版 [CI 51338743935](https://github.com/Tomalin18/VideoDownloader/actions/runs/51338743935) 結果 failure，Linux、Windows、Web 通過，三個 macOS job 取消。Release 與 UI guards 成功。這些結果不涵蓋本地 0.8.1。
- **下一步** 先按功能核對新增檔、版本與相依，再分批提交。整合前依 [Git](docs/GIT.md) 處理基線差異，隔離驗證傳輸與主機恢復，補齊 macOS CI，待使用者實機確認大檔續傳、結果閱讀及首頁導覽。兩類任務缺共同完成時間，最近完成暫以檔案優先、影音其次。未確認 Windows 實機、Relay 線上部署與正式金流。

## 管理機制

本地完成索引、版本與文件檢查及 CI 接線。管理檢查與 npm run check:rules 通過。尚未推送，託管 CI 與正式 tag 工作流未驗證。接續時以目前分支實際檔案和 git log 為準。
