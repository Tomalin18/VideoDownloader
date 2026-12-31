# 工作接續

核對於 2027-01-01。只保留有效工作，完成後把歷史移到 [CHANGELOG](CHANGELOG.md)。先核對 git status -sb 和相關路徑，別把工作樹版本當成已提交版本。

## 播放控制位置與音軌 · dev 098957b · Mac mini 與 TestFlight

- 三端的「⋯」移至右下，可調倍速、管理書籤及切換畫質。右上只在有多條音軌時顯示切換入口。原生共用 AudioTrackMenu.swift，保留 AVKit 音訊／字幕入口。網頁依賴 audioTracks，瀏覽器未提供時隱藏。CI、UI guards 通過，另查 macOS 試打包 53038488600。
- Mac mini 本機測試版 0.9.0（arm64，Developer ID 簽章，未公證），片庫 build 202612312107。隔離啟動驗證後停機，備份至 ~/Library/Application Support/VideoDownloader.backup-20270101-098957b（Reelden.app 與 state）。主機與片庫已啟動，HTTPS 的 watch.js、app.css 與原始碼一致。41 筆工作、15 台配對裝置、進度、書籤、邀請、傳送及設定未變，117 個片庫檔案的路徑、大小與修改時間一致。
- iPhone 0.9.0（202612312107）含分享擴充，ASC 0c055f0f-a12a-4c70-a152-c59ce7628407 為 VALID、IN_BETA_TESTING，已核對內部測試群組。未送外測或 App Store 審核，main 與公開更新不變。
- Mac 7、iOS 119、Web 3 項及 UI 規則通過。合成影片驗證 Mac 暫停與 1.37 倍播放中切換英日音軌時字幕選擇不變、單音軌隱藏，Node 檢查語系、重名與無可選音軌情況。待實機驗收橫直向、全螢幕、多音軌、手勢、子母畫面、AirPlay 及跨裝置書籤。瀏覽器僅支援影片原生全螢幕時需退出才能開啟網頁選單。

## 已整合 · dev

- 批次下載和 iPhone 修正來自 465102e，已納入 Mac mini 測試版。多行貼上、Mac 多網址拖入、三端送出數量、拒絕網址保留。沿用 POST /api/jobs。Mac 7、iOS 119、Web 3 與規則通過。隔離主機驗證多筆去重、音訊與子資料夾、上限和拒絕項目。未下載真實媒體，待三端畫面驗收。
- iPhone 0.9.0（202612301510，4fba3f2）已確認 VALID 並進入 TestFlight 內部測試。含批次下載、取消傳檔、子資料夾導覽、書籤收合和片段設定權限修正。隔離模擬器重現傳檔取消例外並驗證修正，未取得使用者該次崩潰報告，待實機驗收。
- PR #63 已合併。分支試打包首次成功，PR 的兩個 Mac 工作因執行機容量不足各重排一次後通過。一般 CI 共用一台 Mac，版本標籤只做正式打包。處置方式見 docs/GIT.md。整合後的檢查以 dev 最新 SHA 的 Actions 為準。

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
