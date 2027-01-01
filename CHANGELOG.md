# Reelden 變更紀錄

以公開版本為界。測試與部署證據見 [STATUS](STATUS.md)，放行流程見 [RELEASE](docs/RELEASE.md)。

## Unreleased

- 修正中途插入廣告的網站影片在 iPhone 和 iPad 無法播放，並連帶使其他影片在重開 App 前也不能播放。下載完成前會檢查畫面編碼，前後不一致時先轉成統一格式。需更新主機，已下載的影片不會自動重新檢查。
- iPhone 和 Mac 播放器的「⋯」可剪掉影片片段，填開始與結束時間後一鍵處理。可剪掉這段並覆蓋原片，或輸入檔名把這段存成同資料夾的新影片，原片不變。由電腦處理，剪掉片段時書籤、章節與續看位置會對應新時間。進度、取消、失敗原因與結果也會列在 iPhone 和 Mac 的「下載」，完成後可直接播放。需先更新主機。
- iPhone 在片庫左滑影片可直接重新命名，電腦上的檔名會一起更改。原本只能長按影片後選擇。

## 0.10.1 - 2027-01-01

- Mac、iPhone 和網頁統一從播放器右下角「⋯」調整倍速、管理共用書籤及切換可用畫質。
- Mac、iPhone 和網頁播放器可用滑桿、±0.01 和 ±0.1 微調 0.25 至 2 倍的播放速度，並在本機記住選擇。
- 修正 iPhone 點選子資料夾可能沒有反應。
- iPhone 片段設定顯示主機狀態，可單獨設定本機自動略過。
- iPhone 取消檔案傳送時，避免背景工作讀取已刪除的分塊而閃退。新增子資料夾失敗時提示檢查主機版本和路徑。
- Mac、iPhone 與網頁可在新增下載時貼上多行網址，送出前顯示網址數量。部分網址無法下載時，只留下被拒絕的網址。
- CI 共用 Mac 執行機跑 Rust、片庫測試和打包檢查，發版標籤不再重複試打包。

- 舊版客戶端播放已有相容副本的影片時，預設串流使用相容版，下載原檔仍保留原始格式。
- Instagram 影片完成前檢查影像軌，將不相容格式轉為 H.264 MP4，避免在 Apple 裝置播放 VP9 時只有聲音。
- 修正 123AV 內嵌播放器與影片頁來源不同導致的串流 403，預檢和下載都使用播放器實際送出的 HTTPS 來源。
- 123AV 只選與影片頁及主播放器片長相符的唯一串流，避免選到短片。yt-dlp 明確回報 Cloudflare 403 驗證時，預檢回報網站拒絕存取。
- 修正 123AV 影片頁的登入表單含 Turnstile 元件時，主機誤報網站拒絕存取。
- 主機整合 MyTube 的影片路徑驗證、網站驗證頁辨識與 HLS 來源排序，可直接貼影片頁網址。
- Chrome／Edge 擴充功能可從指定網站分享播放來源至片庫草稿。
- 管理裝置可在「裝置管理」匯入網站的 cookies.txt，用自己的登入狀態下載需要登入的影片。只交給同一網站的下載，內容不回傳也不寫入診斷。

- [公開版本](https://github.com/Tomalin18/VideoDownloader/releases/tag/v0.10.1) · [完整差異](https://github.com/Tomalin18/VideoDownloader/compare/v0.9.0...v0.10.1)

## 0.9.0 - 2026-12-30

- Mac、iPhone 和網頁可逐層新增、瀏覽及管理子資料夾，下載和搬移影片可指定完整路徑。Finder 新增的多層資料夾也會同步。
- [公開版本](https://github.com/Tomalin18/VideoDownloader/releases/tag/v0.9.0) · [完整差異](https://github.com/Tomalin18/VideoDownloader/compare/v0.8.5...v0.9.0)

## 0.8.5 - 2026-12-30

- 修正 Mac 片庫切換分類資料夾或顯示搜尋結果時，影片列表與縮圖可能因缺少片庫模型而閃退。
- [公開版本](https://github.com/Tomalin18/VideoDownloader/releases/tag/v0.8.5) · [完整差異](https://github.com/Tomalin18/VideoDownloader/compare/v0.8.4...v0.8.5)

## 0.8.4 - 2026-12-29

- 送出下載時先由主機確認網址，確定無法下載就當場顯示原因，不建立工作。逾時或暫時性錯誤照常排入佇列。
- 網站拒絕自動存取時顯示明確原因，診斷保留瀏覽器偵測的 HTTP 狀態碼。
- 修正 macOS 每次下載都多等 5 秒讀取 yt-dlp 版本，舊版檢查也因此未生效。
- [公開版本](https://github.com/Tomalin18/VideoDownloader/releases/tag/v0.8.4) · [完整差異](https://github.com/Tomalin18/VideoDownloader/compare/v0.8.3...v0.8.4)

## 0.8.3 - 2026-12-29

- 網頁、iPhone 與 Mac 支援播放清單選集、整份加入及訂閱新片，Chrome／Edge 可分享網址至片庫草稿。
- 解析分享文字和短網址，按平台選擇格式、嵌入可用字幕，改善公開網頁影音來源排序，自動準備 Deno 與含 EJS 的 yt-dlp。
- 依來源、資料夾及影音模式略過重複項目，完成前檢查片長及影音軌差異。
- [公開版本](https://github.com/Tomalin18/VideoDownloader/releases/tag/v0.8.3) · [完整差異](https://github.com/Tomalin18/VideoDownloader/compare/v0.7.1...v0.8.3)

## 0.8.2 - 2026-12-29

- 網頁與 iPhone Safari 分享加入下載時，先選下載裝置，再選該主機的資料夾。切換後保留網址與音訊選項，各主機分別記住目的資料夾。

- iPhone 左滑刪除影片或資料夾時，確認前保留清單列，取消後可再次操作。

- 納入 0.8.1 測試版功能：分塊傳檔、錄音轉逐字稿、Codex 會議整理、Markdown 閱讀及逐段複製提示詞，首頁續播與下載分類改版。
- 開發管理：增補接續與設計索引，修正引擎隔離指令，加入文件、共用版本與發版標籤檢查。

## 0.7.1 - 2026-12-23

- 自 0.7.0 標籤後修復 Mac universal 打包路徑並新增 Web UI 檢查。
- 0.7.0 標籤包含 LAN 優先、連線品質、書籤、章節、跨裝置進度及下載工具防護。離線下載程式受編譯旗標限制。
- [公開版本](https://github.com/Tomalin18/VideoDownloader/releases/tag/v0.7.1) · [完整差異](https://github.com/Tomalin18/VideoDownloader/compare/v0.6.1...v0.7.1)

## 0.6.1 - 2026-12-22

- YouTube 間歇性 403 自動重試，失敗原因與白名單診斷，iPhone 切換已配對主機。
- [更早發布](https://github.com/Tomalin18/VideoDownloader/releases)
