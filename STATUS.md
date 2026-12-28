# 工作接續

核對於 2026-12-29。只保留有效工作，完成後把歷史移到 [CHANGELOG](CHANGELOG.md)。先核對 git status -sb 和相關路徑，別把工作樹版本當成已提交版本。

## 未發布 · feat/platform-downloads

- 從 dev 的 c1978a7 開發。入口為 crates/engine/src/source.rs、http/feeds.rs、網頁新增下載、SeriesPicker.swift 及 apps/browser。範圍與限制見 [公開影音下載與訂閱](docs/PRD.md#公開影音下載與訂閱)。
- Rust 隔離測試 173 通過，預設忽略的 proxy_overhead_measurement 另跑通過。iOS XCTest 119、Mac XCTest 7、Web 既有 3 項及 npm run check:rules 通過。使用合成影音檢查片長，隔離主機驗證公開清單、訂閱、去重及入列，未批量下載影片。
- 實機接續驗收 Chrome／Edge 分享、iPhone 和 Mac 選集、跨主機切換與取消訂閱。各平台真實檔案、字幕、選配播放器偵測及 Windows 尚未全面驗證。未整合、部署或變更正式片庫。

## 前版接續

- 0.8.2（749a724）已包含檔案傳輸、錄音整理及下載目的地，位於本機 main 與 dev。後續發布前另核對 GitHub 草稿、更新通道、TestFlight 與 Mac 安裝狀態。
- 保留大檔續傳、結果閱讀、首頁導覽及反覆左滑刪除的實機驗收。最近完成暫以檔案優先、影音其次，兩類任務缺共同完成時間。
