# App 審核備註（給 Apple 審核員）

貼進 App Store Connect →「App 審核資訊」→「備註（Notes）」的是下面的 **English** 版本（審核員以英文為主）。繁中版在後面，供老闆核對。

**每一句都對照過實際程式行為**（見本檔末「事實對照」）。說法與行為不符的部分已依 PR #30 的審查修正：App 除了瀏覽與串流，也能送連結與管理片庫；影片由系統播放器在手機上解碼播放；使用規範只寫在商店描述；資料與連線說法見 [`app-privacy.md`](app-privacy.md) 的 Relay 說明。

---

## English (paste into App Review notes)

```
Reelden is a private media client for the user's OWN computer. Videos live on a
computer the user runs at home (the Reelden host app for Mac/Windows); the iPhone
app browses that library, plays it, and manages it. You do NOT need your own
computer to review the app — please use the built-in Demo mode described below.

WHAT THE iPHONE APP DOES:
- Browse and play the library, with resume, auto-play-next, picture in picture,
  AirPlay and background audio. Playback is streaming from the user's computer;
  the system player (AVPlayer) decodes and plays the video on the phone. The app
  keeps no offline copy.
- Manage the library: send a link to download (from the Downloads tab or the share
  extension), cancel/retry/remove downloads, rename/move/delete videos, and
  create/rename/delete folders and categories. (Folders are organised, not moved —
  only videos can be moved between folders.) These are management actions sent to
  the user's computer.
- When sending a link, the user can optionally choose "audio only". This sends a
  flag alongside the URL; the user's own computer keeps just the audio and saves an
  audio file. No extraction or conversion happens on the phone. Such items play with
  the same system player (audio plays with lock-screen and background-audio controls).
- The app contains NO media-extraction, download-to-device, or transcoding code.
  It does not extract source media or download it for offline use, and keeps no
  offline copy of the user's videos on the phone (playback is streamed and decoded
  on the fly; the only bundled video is a short demo sample clip). When the
  user shares or pastes a link, the app hands that URL (plus a folder/name) to the
  user's own computer; the fetching and any downloading happen on that computer,
  with the user's own tools — not on the device.

HOW TO REVIEW WITHOUT A COMPUTER (Demo mode):
1. Launch the app. On the pairing screen, tap "先逛逛示範片庫" ("Explore the demo
   library"), or type "demo" into the paste field and submit.
2. A built-in sample library opens: Home (continue watching / recently added),
   Library (folders and categories) and Downloads (a sample item in progress).
3. Tap any video to play it. Demo playback uses a sample clip bundled inside the
   app that plays entirely on-device; Demo mode makes no network requests. The
   seeded library also includes one finished audio-only item that plays a separate
   bundled audio-only clip (no video track).
4. Management works on the on-device sample library: rename/move/delete videos,
   create/rename/delete folders and categories, and add a link from the Downloads
   tab. Deleting a video removes it; renaming a folder moves its videos.
5. Share Extension: while in Demo mode, open an app that can share a web link (e.g.
   Safari), tap Share → Reelden, pick a folder (optionally "只下載音訊" / audio only),
   tap "加入下載" ("Add"). The link appears in the demo library when you return to the
   app. No computer and no network are involved in Demo mode.

   Note on adding/sharing in Demo mode: a link added from the Downloads tab or the
   share sheet (video or audio) is simulated as a queued download and stays queued —
   it does not actually fetch or complete on-device (Demo.swift `add` creates a
   `queued` job). The finished, playable samples — including the one audio-only item
   — are the items pre-seeded in the library (Demo.swift `seed`), not the ones you
   add during review.

CONNECTION & PRIVACY:
- Besides same-network / Tailscale direct connections, the host can be configured
  to use an optional relay ("connection service") that relays traffic between
  phone and computer. TLS terminates at the relay, so it can see the traffic it
  forwards (it is not end-to-end encrypted) but does not store video content. The
  iPhone app has no analytics, no ads,
  no third-party SDKs and no in-app account. See our privacy policy for how the
  relay forwards traffic and (for paid tunnels) meters monthly usage per account.
  (As of submission, no such relay is deployed.)
- Camera is used only to scan the pairing QR code shown on the user's computer.

CONTENT:
- Reelden is a general-purpose client for the user's own media library and does not
  name any third-party video service anywhere in its UI or App Store metadata.
- The App Store description asks users to only save content they are entitled to
  keep and to follow applicable law and the terms of the services they obtain
  content from.

We can provide a short screen recording of the full phone + computer flow on
request.
```

---

## 繁體中文（供老闆核對，不一定要貼）

- Reelden 是連到使用者「自己電腦」的私人媒體客戶端。iPhone App 會**瀏覽、播放，也會管理**片庫（送連結下載、取消／重試／移除；影片可改名／搬移／刪除；資料夾與分類可新增／改名／刪除——資料夾本身不搬移，只有影片能在資料夾間搬移）。
- 送連結時可選「只下載音訊」：App 只是在網址旁多送一個旗標，由使用者自己的電腦保留聲音、存成音訊檔，手機上不做任何擷取或轉檔。這類項目用同一個系統播放器播放（音訊有鎖定畫面與背景播放控制）。
- 影片是從使用者自己的電腦串流，由系統播放器（AVPlayer）**在手機上解碼播放**；App 不留離線副本。
- App **沒有**自行擷取來源媒體、做離線下載、或轉檔的程式碼，手機上不保存使用者影片的離線副本（播放是即時串流、邊播邊解碼；唯一內建的影片是一段示範用的樣本片段）。使用者分享／貼上網址時，App 只把網址（加上資料夾／檔名）交給使用者自己的電腦；抓取與下載在那台電腦、用使用者自己的工具進行。
- 審核員不必自備電腦：配對畫面點「先逛逛示範片庫」或輸入 `demo`。示範播放用 App 內建、完全在裝置上播放的樣本片段，示範模式不連網；分享擴充在示範模式下會把連結排入並在回到 App 後真的出現在片庫。
- 連線：除了同網路／Tailscale 直連，主機可設定使用選用的 Relay 轉送。iPhone App 無分析、無廣告、無第三方 SDK、無 App 內帳號；Relay 如何轉送與（付費通道）如何按帳號計量，見隱私權政策。送審時 Relay 尚未部署。
- 相機只用於掃描配對 QR Code。
- 使用規範（只保存有權保存的內容、守法律與來源條款）寫在**商店描述**。

---

## 事實對照（內部，送審時可刪；每句備註都要能對到這裡）

| 備註中的說法 | 程式依據 | 核對 |
|---|---|---|
| App 會瀏覽、播放、管理（送連結、取消／重試／移除；影片改名／搬移／刪除；資料夾與分類新增／改名／刪除，資料夾不搬移） | `Views/DownloadsView.swift:18-28,146-162`、`Views/ManageViews.swift:5-7,64-119,229-239`、`Model/API.swift:134-177` | 相符 |
| 播放為串流，系統播放器在手機解碼，不留離線副本 | `Player/Player.swift:69,77,83`；`Model/API.swift` `asset` 用 `/stream` | 相符（AVPlayer 解碼；未見離線下載／永久保存） |
| App 無擷取／下載到手機／轉檔程式碼（送審建置）；只把 URL 交給使用者的電腦 | **送審建置 `OFFLINE_DOWNLOADS` 旗標關閉**：離線下載程式整包在 `Model/Offline/*`（`OfflineStore`、`OfflineDownloader`、`OfflineModels`）且每個檔案全檔以 `#if OFFLINE_DOWNLOADS` 包住，旗標關時編成空翻譯單元、不進二進位，相關測試（`ReeldenTests/OfflineStoreTests.swift`）同樣整檔旗標隔離、旗標關時不編入。**驗證**：以送審設定（旗標關）建置後，對 **Release／archive 產物**的主執行檔 `Reelden.app/Reelden` 執行 `nm`／`strings` 查不到 `OfflineDownloader`／`OfflineStore`／`app.reelden.mobile.offline` 等符號；旗標開啟才會出現。**務必對 Release／archive 產物跑**：Debug 建置會把程式碼切到 `Reelden.debug.dylib`，只檢查主執行檔會假通過；送審上傳的是 Release／archive 產物。**字串資源例外**：旗標關的二進位沒有離線程式符號，但 `zh-Hant.lproj/Localizable.strings` 仍保留 `offline.*`（含 `offline.recover.*` 離線檔還原清理用字）／`settings.offline*` 等鍵（旗標關時沒有任何程式會讀取或顯示；字串本身為白話中文、不含平台或第三方服務名稱）。仍無 yt-dlp／解析；`API.swift` `add` 與 `ShareViewController.swift` 只送 URL／folder／name／audio 旗標；下載在 `crates/engine/src/download.rs`（主機端） | 相符（前提：送審建置旗標關閉。原始碼含旗標隔離的離線下載程式，送審二進位不含；旗標開啟屬未送審的內部建置） |
| 「只下載音訊」只是送旗標，擷取／轉檔在主機 | `API.swift` `add(audio:)`、`DownloadsView.swift`／`Pages.swift` Toggle、`ShareViewController.swift` audio 開關，僅在 POST body 加 `audio:true`；音訊擷取（`-x --audio-format m4a`）在 `crates/engine/src/download.rs`（主機端 ffmpeg） | 相符（手機端不擷取、不轉檔） |
| 音訊項目用同一系統播放器直接播放 | `Model/API.swift` `Video.isAudio`／`needsCompat` 對 kind=audio 或 m4a/mp3/aac 回傳可直接播放，`asset` 走 `/stream`（不請求 `?q=compat`）；`Player/Player.swift`、`Mac/PlayerWindow.swift` 用 AVPlayer | 相符 |
| 連線走 HTTPS，連到使用者的主機（可能經 Relay） | `Model/Pairing.swift:23` 要求 `https`；`API.swift` 以 `host.origin` 組 URL；`crates/core/src/config.rs` `origins()` 可把 relay 排前 | 相符（不再宣稱一定直連、開發者絕不經手） |
| 無分析／廣告／第三方 SDK／App 內帳號 | iOS 只 import Apple 框架；`project.yml` 無第三方依賴 | iOS App 相符（整個服務含 Relay 的帳號留存見 app-privacy） |
| 示範模式不連網、不碰後端／金流／金鑰；樣本本機播放 | `Model/Demo.swift`、`API.swift` 的 `isDemo` 分支；`asset` fail-closed 用 bundled `demo-sample.mp4` 或本機 placeholder | 相符 |
| 示範分享會在成功寫入後加入片庫 | `ShareViewController.swift` demo 分支 `DemoShare.enqueue` 將單筆分享寫成 App Group `demo-inbox/<UUID>.json`，寫入失敗會回報錯誤（不顯示「已加入」）；唯一的 consumer（App 的 `DemoBackend.shared`，extension 只 enqueue）在 `jobList()` drain：先讀取解碼，再把檔案原子 rename 成 `<UUID>.processing`，匯入成功後才移除 `.processing` 作為 ack。讀取失敗保留重試、損壞檔丟棄；claim 後若中止，`.processing` 會被下次（含新程序）drain 恢復補匯；同一個 consumer 以已匯入 UUID 去重，清理失敗只重試清理、不重複匯入 | 相符（已修正：寫入／讀取／刪除／中止失敗都有處理，非只有成功 UI；為單一 consumer 前提） |
| 示範續播在樣本長度內 | `Demo.sampleSeconds = 30`，seed 續播位置 = 10s；`Player` seek 至 `video.resume` | 相符（已修正，原為 120/360） |
| 示範刪除生效、改資料夾不留孤兒 | `Demo.swift` `change "delete"`、`renameFolder`/`renameCategory` 連動 jobs、非空刪除擲 `folder_not_empty`／`category_not_empty` | 相符（已修正） |
| UI／metadata 不點名第三方影音站 | `Localizable.strings:12`；`metadata.md`；iOS 字串搜尋 | 相符 |
| 使用規範在商店描述 | `metadata.md` 描述末段 | 相符（不再宣稱 App 內有此提醒） |
| 可提供操作錄影 | 人的後續承諾 | 無法由程式驗證 |
