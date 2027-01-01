# 工作接續

核對於 2027-01-01。只保留有效工作，完成後把歷史移到 [CHANGELOG](CHANGELOG.md)。先核對 git status -sb 和相關路徑，別把工作樹版本當成已提交版本。

## 影片剪輯簡化 · feat/trim-simple

- 使用者回報點剪輯沒反應。未在實機重現，程式上可解釋的原因是輸入不完整時按鈕停用且不說明，以及錯誤訊息在表單頂端。已改為填開始與結束後一鍵送出，按鈕不因輸入停用，原因顯示在按鈕下方，移除多段、帶入目前位置與二次確認。
- 新增「存成新影片」，輸入檔名後存在同資料夾，原片不變。主機接受 keep、name，舊主機會拒絕且不改檔，需先更新主機。
- Rust 全套、iOS 119、Mac 7 與 UI 規則通過。隔離引擎經 HTTP 驗證另存、同名拒絕、錯誤輸入、剪掉覆蓋，同步後不重複。未操作介面。
- 尚未提交、整合、部署或上傳 TestFlight。下一步為提交並合併 dev，更新 Mac mini 主機與片庫，再上傳 TestFlight 供實機驗收。

## 影片剪輯 · dev

- 已實作主機剪輯（crates/engine/src/trim.rs、media.rs）與 iPhone、Mac 播放選項，直接覆蓋原片，網頁未做。
- Rust 全套、iOS、Mac 測試及 UI 規則通過。隔離引擎經 HTTP 剪掉兩段，長度與檔名正確。真實 ffmpeg 測試涵蓋 MP4、WebM、10-bit、取消、同名檔與時間換算。
- 未操作介面，待實機驗收。離線下載功能（預設關閉）的手機副本不會隨剪輯更新。尚未公開發布。
- iOS 0.10.1（202701011221）含分享擴充，來源 edea577，Xcode 26.4.1 封存，主程式 SHA256 3bc3336a2e3e338a9d18b53a8915263277e6a7ac8c8ed435b03c1d764daa2eec。ASC 6cc1de75-feef-4434-870f-373d49d4db57 為 VALID、IN_BETA_TESTING，已確認內部測試群組。未送外測或 App Store 審核。下一步為 iPhone、Mac 剪輯實機驗收。
- Mac mini 已安裝本機測試版（5e893b9，版號仍為 0.10.1，arm64，Developer ID 簽章，未公證）。CI 三平台與試打包通過，隔離啟動後停機更換。41 筆工作、15 台配對、書籤、進度、設定與 95 個片庫檔案一致。
- 備份只留 ~/Library/Application Support/VideoDownloader.backup-20270101-5e893b9（公開版 0.10.1 與 state），更早的資料庫在其 older-databases。

## 0.10.1 已發布 · main、dev

- 完整合併 dev 0db26ef，包含批次下載、播放器、iPhone 修正、網站登入、相容轉檔、網站解析與 Chrome／Edge 擴充。移除三端額外的音軌選單，保留右下角播放選項與系統音量。1.0.0 和 0.10.0 候選未公開。[公開版](https://github.com/Tomalin18/VideoDownloader/releases/tag/v0.10.1) 對應 1c288e9。
- Release 53042328058、CI、UI guards 與 macOS 試打包通過。核對雙架構主程式與片庫、Developer ID、Apple 公證、DMG 校驗、六筆更新簽章及九份公開下載，均與草稿核對一致。隔離啟動正式包，確認播放器 JS、CSS 與原始碼一致。
- Mac 7、iOS 119、Web 3 及 UI 規則通過。未實機操作播放器、驗收 Windows 安裝或使用真實網站帳號。Windows 安裝檔無 Authenticode 簽章。
- iOS 0.10.1（202701010210）含分享擴充，來源 c18155d 與標籤僅差 STATUS.md。Xcode 26.4.1 封存，主程式 SHA256 83fad9a2b0eab77526ad7a71dc44e3ae3cc3beb228cb8af1b7f4255f7876ae78。ASC 138911ab-699b-4a1c-8bf9-c1e83c7f19f4 為 VALID、IN_BETA_TESTING，已確認內部測試群組。未送外測或 App Store 審核。上架偏好為繁中、免費、台灣、手動發布，日後可使用模擬器示範片庫截圖。
- Mac mini 已安裝公開版 0.10.1（片庫 202612312147），先隔離驗證，再停機更換，當時備份已由上列備份取代。主機與片庫已重啟，HTTPS 播放器檔案與正式版一致。41 筆工作、15 台配對、進度、書籤、邀請、傳送與設定未變，117 個媒體庫檔案的路徑、大小與修改時間一致。待實機驗收。

## 0.9.0 已發布 · 主機

- [公開版](https://github.com/Tomalin18/VideoDownloader/releases/tag/v0.9.0) 對應 7f381db，Mac、iPhone、網頁可新增多層資料夾。先更新主機，舊主機會拒絕子路徑。未替換已安裝的主機。iPhone 同版 202612301431 已進入內測，後續內測修正不在此標籤。
- Release 52770537015 成功。核對主程式和片庫版本、雙架構、Developer ID、公證、六筆更新簽章、DMG 和八份資產摘要，公開 latest.json、Mac 更新包逐位元一致。獨立 CI 和試打包各有 Mac 工作受執行機容量影響重排，查 7f381db 的 Actions。
- 本機 Rust 174 通過、1 忽略，Mac 7、iOS 119、網頁 3 通過，隔離引擎確認子資料夾與磁碟同步。待實機升級和操作驗收。

## 0.8.4 已發布 · main、dev

- [公開版](https://github.com/Tomalin18/VideoDownloader/releases/tag/v0.8.4) 標籤為 510011c。POST /api/jobs 帶 check 時先判定能否下載，確定失敗不建立工作，舊版 App 不帶 check，行為不變。
- Developer ID、公證、更新簽章、latest.json 與下載資產已核對，main、dev 與標籤的 CI 全部通過。測試為 Rust 174 通過、1 忽略，iOS 119、Mac 7。
- TestFlight build 202612290509 處理為 VALID，內測群組可用，未送外測或 App Store 審核。
- Mac mini 已由 0.8.3 更新，工作、配對成員及片庫檔案不變。舊備份已清理。
- 待辦：網頁、iPhone、Mac 與 Safari 分享的下載前確認實機驗收。

## 0.8.3 已發布 · main、dev

- [公開版](https://github.com/Tomalin18/VideoDownloader/releases/tag/v0.8.3) 標籤為 88fc700，含未公開的 0.8.1、0.8.2 內容，0.8.2 仍是草稿。Developer ID、公證、更新簽章、latest.json 與下載資產已核對。
- TestFlight build 202612281815 處理為 VALID，內測群組可用，未送外測或 App Store 審核。
- Mac mini 已由 0.8.1 更新，核對版本、34 筆工作、4 台配對裝置及片庫檔案不變。舊備份已清理。
- 隔離驗證 Rust 173 通過、1 忽略，iOS 119、Mac 7、Web 3 項通過。隔離引擎實際下載 YouTube（含字幕）、TikTok、X 成功。Vimeo 要求登入，Bilibili 測試影片受地區限制，兩站未驗證。
- 待辦：toma-macbook-air 由 0.7.1 更新至最新版，按「檢查更新」，確認自動更新的下載、安裝與重啟。背景更新失敗目前不顯示原因。
- 實機接續驗收 Chrome／Edge 分享、iPhone 和 Mac 選集、跨主機切換與取消訂閱。選配播放器偵測及 Windows 實機尚未驗證。

## 前版接續

- 保留大檔續傳、結果閱讀、首頁導覽及反覆左滑刪除的實機驗收。最近完成暫以檔案優先、影音其次，兩類任務缺共同完成時間。
