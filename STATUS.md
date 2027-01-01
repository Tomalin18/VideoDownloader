# 工作接續

核對於 2027-01-02。只保留有效工作，完成後把歷史移到 [CHANGELOG](CHANGELOG.md)。先核對 git status -sb 和相關路徑，別把工作樹版本當成已提交版本。

## 混合編碼影片 · dev

- 網站影片中途插入廣告，H.264 參數集前後不同，接點還有一格時間戳跳前 237 秒，iPhone 無法播放且連帶使其他影片失敗，重開 App 才恢復。下載上架前以 media.rs 的 mixed_h264 檢查，不一致時用 unify_mp4 統一編碼、修正時間戳並保留原幀率，失敗則保留原檔。既有片庫不重新掃描。
- 「index」另建修正副本（37,212 格無遺失），原檔未動，使用者於 2027-01-02 實機確認可播。新下載的同類影片尚未實機驗證。
- Mac mini 已安裝本機測試版（aeebda8，片庫 202701011757，版號仍為 0.10.1，arm64，Developer ID 簽章，未公證，自動更新啟用）。隔離啟動通過後停機更換，74 筆工作、5 台成員裝置、書籤、設定與 73 個片庫檔案一致。
- 唯一的回復用備份為 ~/Library/Application Support/VideoDownloader.backup-20270102-aeebda8（前一測試版 a5775e9 與 state）。公開版 0.10.1 由 GitHub Release 取得。
- 本機打包須帶 VIDEO_UPDATER_PUBKEY 與 VIDEO_UPDATER_ENDPOINT，否則會失去自動更新。Linux CI 的 ffmpeg 7.0.2 靜態版將 TS 轉 MP4 會當機，測試素材已改為直接串接 MP4。

## 影片剪輯 · dev

- 主機（crates/engine/src/trim.rs、media.rs）與 iPhone、Mac 播放選項已實作，網頁未做。填開始與結束後一鍵剪掉並覆蓋原片，或輸入檔名存成同資料夾的新影片。
- iPhone、Mac「下載」頁列出每次剪輯的進度、取消、失敗原因與結果，完成後可播放。清單只存在主機記憶體，重啟後清空，最多保留 50 筆已結束紀錄。
- Rust 全套、iOS 119、Mac 7 與 UI 規則通過。隔離引擎經 HTTP 驗證兩種剪輯、進度、取消、同名失敗、移除與未配對拒絕。未操作介面。正式主機上使用者已成功剪掉一次片段。離線下載功能（預設關閉）的手機副本不隨剪輯更新。尚未公開發布。
- Mac mini 曾安裝本機測試版（a5775e9，片庫 202701011321，版號仍為 0.10.1，arm64，Developer ID 簽章，未公證）。隔離啟動後等進行中的剪輯完成才停機更換，HTTPS 正常，50 筆工作、15 台配對、書籤、設定與 49 個片庫檔案一致，僅續看位置在重啟後更新。
- iOS 0.10.1（202701011328）含分享擴充，來源 2e0b9bd，新增左滑影片重新命名，Xcode 26.4.1 封存，主程式 SHA256 86d01f814f00fb63aa3f60225ccd9122372b66208657336110e7890e89ffd14f。ASC d7b3e659-15be-4754-a43d-d02b0d55e5c4 為 VALID、IN_BETA_TESTING，已確認內部測試群組。iOS 119 項與 UI 規則通過，左滑未操作介面。未送外測或 App Store 審核。
- 使用者回報填完時間後點不到檔名。以臨時模擬器測試重現 iPhone 橫向時鍵盤蓋住下一欄，直向與 Mac 未重現。已改為輸入列捲到上方、整列可點、鍵盤可跳下一欄，橫向複測通過，待實機確認。
- 下一步為 iPhone、Mac 實機驗收「下載」頁的剪輯狀態、「存成新影片」、橫向檔名欄位，以及 iPhone 左滑影片重新命名。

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
