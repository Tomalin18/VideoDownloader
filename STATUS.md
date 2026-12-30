# 工作接續

核對於 2026-12-31。只保留有效工作，完成後把歷史移到 [CHANGELOG](CHANGELOG.md)。先核對 git status -sb 和相關路徑，別把工作樹版本當成已提交版本。

## iPhone 0.9.0 內測版 · fix/ios-folder-tap

- 202612301510 延續 202612301500，分離資料夾導覽和影片選取。119 項通過，未操作 UI，待實機逐層開啟。00:25 JST 查 App Store Connect，202612301500 與 202612301510 已上傳，皆為 PROCESSING，尚無錯誤，待確認內測群組。
- 基於 v0.9.0，含 iPhone 批次加入、子資料夾錯誤提示與取消傳檔修正。隔離模擬器在建立上傳任務前強制取消可重現 NSInvalidArgumentException，修正後同樣時序通過。既有 iOS 119 項通過。未取得使用者該次崩潰報告，仍需實機驗收。
- 202612301453 已進入內測。202612301500 加入書籤收合與片段設定權限修正，119 項通過。隔離引擎確認擁有者可寫，成員可讀不可寫。待確認 TestFlight 狀態與實機播放、主機狀態。

## 批次下載 · feat/batch-links

- 以開發線合入 v0.9.0 後的 431e822 為基準，Mac 與網頁未發布。Mac／iPhone 多行貼上、Mac 多網址拖入、三端送出數量、拒絕網址保留。沿用既有 POST /api/jobs，未改排程。
- Mac 7、iOS 模擬器 119、Web 3 與規則通過。隔離 XCTest 模擬多筆送出及部分拒絕；隔離 0.9.0 主機以模擬下載器確認多筆去重、音訊與子資料夾、31 筆和共用檔名拒絕。未下載真實媒體，待三端畫面驗收。

## 0.9.0 已發布 · 主機

- [公開版](https://github.com/Tomalin18/VideoDownloader/releases/tag/v0.9.0) 對應 7f381db，Mac、iPhone、網頁可新增多層資料夾。先更新主機，舊主機會拒絕子路徑。未替換已安裝的主機。iPhone 同版 202612301431 已進入內測，後續內測修正不在此標籤。
- Release 52770537015 成功。核對主程式和片庫版本、雙架構、Developer ID、公證、六筆更新簽章、DMG 和八份資產摘要，公開 latest.json、Mac 更新包逐位元一致。獨立 CI 和試打包各有 Mac 工作受執行機容量影響重排，查 7f381db 的 Actions。
- 本機 Rust 174 通過、1 忽略，Mac 7、iOS 119、網頁 3 通過，隔離引擎確認子資料夾與磁碟同步。待實機升級和操作驗收。

## 未發布 · dev

- 已整合網站登入、Instagram 影像軌驗證與相容轉檔、預設相容串流、123AV／JavXX／NJAVTV 解析和瀏覽器分享。未納入 MissAV 專用流程。main 已發布 0.9.0，未包含上述功能。
- 本機 Rust 175 項通過，另跑預設略過的代理效能測試通過。Web 3 項、規則、網址分流與清單排序檢查通過。前次網站登入使用假 cookie，仍待真實帳號、Windows 及裝置畫面驗收。
- 本機 Mac 安裝 0.8.5，與 dev 不同，尚未更新至 0.9.0。上次更新備份在 ~/Library/Application Support/VideoDownloader.backup-20261229-205758-adb4ec9。

## 0.8.4 已發布 · main、dev

- [公開版](https://github.com/Tomalin18/VideoDownloader/releases/tag/v0.8.4) 標籤為 510011c。POST /api/jobs 帶 check 時先判定能否下載，確定失敗不建立工作，舊版 App 不帶 check，行為不變。
- Developer ID、公證、更新簽章、latest.json 與下載資產已核對，main、dev 與標籤的 CI 全部通過。測試為 Rust 174 通過、1 忽略，iOS 119、Mac 7。
- TestFlight build 202612290509 處理為 VALID，內測群組可用，未送外測或 App Store 審核。
- Mac mini 已由 0.8.3 更新，工作、配對成員及片庫檔案不變。備份在 ~/Library/Application Support/VideoDownloader.backup-20261229-143738-0.8.3，含狀態與舊 App。
- 待辦：網頁、iPhone、Mac 與 Safari 分享的下載前確認實機驗收。

## 0.8.3 已發布 · main、dev

- [公開版](https://github.com/Tomalin18/VideoDownloader/releases/tag/v0.8.3) 標籤為 88fc700，含未公開的 0.8.1、0.8.2 內容，0.8.2 仍是草稿。Developer ID、公證、更新簽章、latest.json 與下載資產已核對。
- TestFlight build 202612281815 處理為 VALID，內測群組可用，未送外測或 App Store 審核。
- Mac mini 已由 0.8.1 更新，核對版本、34 筆工作、4 台配對裝置及片庫檔案不變。備份在 ~/Library/Application Support/VideoDownloader.backup-20261229-042615-0.8.1，含狀態與舊 App。
- 隔離驗證 Rust 173 通過、1 忽略，iOS 119、Mac 7、Web 3 項通過。隔離引擎實際下載 YouTube（含字幕）、TikTok、X 成功。Vimeo 要求登入，Bilibili 測試影片受地區限制，兩站未驗證。
- 待辦：toma-macbook-air 由 0.7.1 更新至最新版，按「檢查更新」，確認自動更新的下載、安裝與重啟。背景更新失敗目前不顯示原因。
- 實機接續驗收 Chrome／Edge 分享、iPhone 和 Mac 選集、跨主機切換與取消訂閱。選配播放器偵測及 Windows 實機尚未驗證。

## 前版接續

- 保留大檔續傳、結果閱讀、首頁導覽及反覆左滑刪除的實機驗收。最近完成暫以檔案優先、影音其次，兩類任務缺共同完成時間。
