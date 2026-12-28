# 工作接續

核對於 2026-12-29。只保留有效工作，完成後把歷史移到 [CHANGELOG](CHANGELOG.md)。先核對 git status -sb 和相關路徑，別把工作樹版本當成已提交版本。

## 0.8.3 發版中 · feat/platform-downloads

- 內容為多平台下載、選集、訂閱、影音完整性檢查與瀏覽器擴充，並帶出未公開的 0.8.2（草稿）與 0.8.1。入口為 crates/engine/src/source.rs、http/feeds.rs、網頁新增下載、SeriesPicker.swift 及 apps/browser。範圍與限制見 [公開影音下載與訂閱](docs/PRD.md#公開影音下載與訂閱)。
- 隔離驗證 Rust 173 通過、1 忽略，Web 3 項及 npm run check:rules 通過。隔離引擎實際下載 YouTube（含字幕）、TikTok、X 成功。Vimeo 要求登入，Bilibili 測試影片受地區限制，兩站未驗證。
- 順序：dev CI 通過後同步 main 並打 v0.8.3，核對草稿資產後公開，備份並更新本機 Mac，另上傳 TestFlight。
- 實機接續驗收 Chrome／Edge 分享、iPhone 和 Mac 選集、跨主機切換與取消訂閱。選配播放器偵測及 Windows 實機尚未驗證。

## 前版接續

- 保留大檔續傳、結果閱讀、首頁導覽及反覆左滑刪除的實機驗收。最近完成暫以檔案優先、影音其次，兩類任務缺共同完成時間。
