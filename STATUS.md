# 工作接續

核對於 2026-12-29。只保留有效工作，完成後把歷史移到 [CHANGELOG](CHANGELOG.md)。先核對 git status -sb 和相關路徑，別把工作樹版本當成已提交版本。

## 0.8.2 · feat/device-folder-download

- 候選版包含 feat/file-transfers 到 e332d7a 及網頁與 Safari 分享的下載目的地選單。Rust 隔離測試 173 通過、1 忽略，iOS XCTest 119 通過，Web 既有三項測試通過。實機畫面由使用者驗收。
- iOS 0.8.2（202612281658）已封存，主程式與分享擴充版本、簽章核對通過。接續核對 TestFlight、main/dev、v0.8.2 Release、更新通道及 Mac 安裝版本。

## 0.8.1 發版前狀態 · feat/file-transfers

- 2026-12-27 核對本機與 GitHub 的 main、dev 均為 40be5c1（v0.7.1）。dev 已快轉 105 個提交。區網設計 PR 標明勿合併，與已整合 LAN 實作分開處理。
- 0.8.1 於 feat/file-transfers 本機提交 03d5bfc（26 檔），管理規範為 ae0dbec，兩者尚未推送或整合。接續從 apps/ios/Reelden/Transfers、Views/AddMenu.swift、crates/engine/src/http/transfers.rs 與同名子目錄開始。隔離執行 cargo test --workspace --locked，173 通過、1 忽略，暫存差異 Gitleaks 掃描通過。
- [需求 §6.1](docs/PRD.md) 與 [首頁及下載](docs/DESIGN.md) 已實作；iOS 建置時既有 XCTest 119 通過、0 略過。這不涵蓋新版畫面實機驗收。使用者回饋前一版長文切換順暢。
- Mac 本機 /Applications/Reelden.app 版本 0.8.1，主機與 helper 程序路徑已核對，執行中二進位對應 SHA 未確認。
- iOS 修正 8456c13 已上傳 TestFlight 0.8.1（202612281053），ASC 確認 VALID、IN_BETA_TESTING，XCTest 119 通過、0 略過。待實機反覆左滑刪除、取消、再確認，驗證清單與閃退；尚無對應崩潰堆疊。
- 公開版 [CI 51338743935](https://github.com/Tomalin18/VideoDownloader/actions/runs/51338743935) 結果 failure，Linux、Windows、Web 通過，三個 macOS job 取消。Release 與 UI guards 成功。這些結果不涵蓋本地 0.8.1。
- **下一步** 依 [Git](docs/GIT.md) 以 dev 為整合目標，隔離驗證傳輸與主機恢復，補齊 macOS CI，待使用者實機確認大檔續傳、結果閱讀及首頁導覽。兩類任務缺共同完成時間，最近完成暫以檔案優先、影音其次。未確認 Windows 實機、Relay 線上部署與正式金流。

## 管理機制

本地完成索引、版本與文件檢查及 CI 接線。管理檢查與 npm run check:rules 通過。尚未推送，託管 CI 與正式 tag 工作流未驗證。接續時以目前分支實際檔案和 git log 為準。
