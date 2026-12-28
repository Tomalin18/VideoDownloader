# Reelden 介面規範

## 共用

- 沿用各端現有元件與語意色。iOS 以 apps/ios/Reelden/Views/Theme.swift 為準，深色底、暖金操作、次要資訊降階；危險操作用 destructive 角色加圖示。需二次確認的左滑入口用 DeletePromptButton，只在確認時執行刪除，依主機回傳結果更新清單。原生字體樣式支援動態字級，點按區至少 44pt，純圖示保留語音標籤，尊重減少動態效果。
- 畫面只保留操作、結果與可行動的錯誤。避免重複提示或內部狀態。網頁文案放 crates/engine/web/zh-TW.json、apps/host/ui/zh-TW.json，原生與分享擴充各用 zh-Hant.lproj/Localizable.strings。網頁樣式及 CI 覆蓋見 [UI guards](ui-guards.md)。
- 操作前明確告知雲端資料用途。載入、空白、離線、失敗彼此區分；換主機立即清掉前一台內容。沿用原生 TabView、NavigationStack、List、Menu、Picker、swipeActions。

## 下載目的地

- 網頁沿用 select 與 dialog，Safari 分享卡片沿用 UIButton 與 UIMenu。裝置在資料夾前，只有一台也顯示。切換時清空舊清單，讀取完成前不可送出，各主機分開記住上次成功送出的資料夾。

## iPhone 0.8 介面

- 首頁／片庫／下載／設定四分頁。首頁用主機標題切換，橫滑續播封面與進度、一列動態摘要、最近加入雙欄。無活動隱藏摘要；點摘要回下載全部，點最近加入標題到片庫。播放沿用 PlayButton 與 Thumbnail。
- 首頁與下載共用 AddMenu。下載影音、匯入錄音、傳送檔案；示範主機不提供真實傳輸。
- 下載以全部／影音／檔案篩選，再依進行中、需要處理、最近完成分組，隱藏空組。左滑依狀態提供重試、取消或移除，完成後點影音播放、點錄音看結果。
- 結果只呈現可用文件。Markdown 呈現會議與待辦，提示詞按段複製，長文與字幕分塊延遲顯示，複製與匯出保留完整原文。
