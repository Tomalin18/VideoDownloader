# App 審核備註（給 Apple 審核員）

貼進 App Store Connect →「App 審核資訊」→「備註（Notes）」的是下面的 **English** 版本（審核員以英文為主）。繁中版在後面，供老闆核對。

**每一句都對照過實際程式行為**（見本檔末「事實對照」），沒有寫程式做不到的保證，也沒有隱瞞功能。

---

## English (paste into App Review notes)

```
Reelden is a private media client for the user's OWN computer. Videos live on a
computer the user runs at home (the Reelden host app for Mac/Windows); the iPhone
app only browses and streams that library. You do NOT need your own computer to
review the full app — please use the built-in Demo mode described below.

HOW TO REVIEW WITHOUT A COMPUTER (Demo mode):
1. Launch the app. On the pairing screen, tap "先逛逛示範片庫" ("Explore the demo
   library"), or type "demo" into the paste field and submit.
2. A built-in sample library opens: Home (continue watching / recently added),
   Library (folders and categories), and Downloads (a sample item in progress).
3. Tap any video to play it. Playback uses a short sample clip that is bundled
   inside the app and plays entirely on-device — nothing is streamed or downloaded
   from the network in Demo mode.
4. You can rename/move/delete items, create folders, and add a link from the
   Downloads tab; all of it updates the on-device sample library only.
5. Share Extension: while in Demo mode, open Safari (or any app), tap Share →
   Reelden, pick a folder, tap "加入下載" ("Add"). It completes against the demo
   library. No computer and no network are involved.

WHAT THE iPHONE APP DOES AND DOES NOT DO:
- The iPhone app and its Share Extension contain NO media-extraction, parsing, or
  download code. They do not fetch, decode, convert, or save video files on the
  phone.
- When the user shares a link (or pastes one), the app only hands that URL to the
  user's own computer over HTTPS. All fetching and any downloading happen on the
  user's computer, under the user's control, with the user's own tools — not on
  the device and not on any Reelden server.
- Playback is streaming only (AVPlayer over HTTP range requests from the user's
  own computer). The app keeps no offline copy of any video.

PRIVACY:
- Reelden collects no data. There is no Reelden account, no analytics, no ads, and
  no third-party SDKs. Host addresses, the device sign-in token, and watch progress
  stay between the phone and the user's own computer. The developer receives none
  of it. (This is why the App Privacy answers are "Data Not Collected".)
- Camera is used only to scan the pairing QR code shown on the user's computer.

CONTENT:
- Reelden is a general-purpose client for the user's own media library and is not
  built for, nor does it advertise, any specific third-party service. The app does
  not name any third-party video site anywhere in its UI or metadata.
- The app's usage guidance asks users to only save content they are entitled to
  keep and to follow applicable law and the terms of the services they obtain
  content from.

If anything about the host side is unclear, we are happy to provide a short screen
recording of the full phone + computer flow on request.
```

---

## 繁體中文（供老闆核對，不一定要貼）

- Reelden 是連到使用者「自己電腦」的私人媒體客戶端。影片放在使用者家中的電腦（Mac／Windows 的 Reelden 主機 App），iPhone App 只瀏覽與串流。
- 審核員不必自備電腦：配對畫面點「先逛逛示範片庫」或輸入 `demo` 即可體驗完整介面；播放的是**內建於 App、完全在裝置上播放**的樣本片段，示範模式不連網。
- iPhone App 與分享擴充功能**沒有任何擷取、解析、下載影片的程式碼**，不會在手機上抓取、解碼、轉檔或保存影片。
- 使用者分享／貼上網址時，App 只把網址經 HTTPS 交給使用者自己的電腦；抓取與下載都在使用者自己的電腦、用使用者自己的工具進行，不在裝置上、也不在任何 Reelden 伺服器上。
- 播放只做串流（AVPlayer 向使用者自己的電腦發 HTTP Range 請求），手機不留任何離線副本。
- 不蒐集資料、無帳號、無分析、無廣告、無第三方 SDK；相機只用於掃描配對 QR Code。
- App 介面與中繼資料不點名任何第三方影音網站；使用規範要求使用者只保存自己有權保存的內容並遵守當地法律與來源服務條款。

---

## 事實對照（內部，送審時可刪，但每句備註都要能對到這裡）

| 備註中的說法 | 程式依據 |
|---|---|
| iPhone App／擴充功能沒有擷取或下載程式碼 | 全專案 iOS 目錄 grep 無 yt-dlp／解析／`downloadTask`／寫檔；下載佇列在 `crates/engine/src/download.rs`（主機端） |
| 分享／貼網址只把 URL 交給使用者的電腦 | `ShareExtension/ShareViewController.swift` 的 `send()` POST `/api/jobs`；`Model/API.swift` 的 `add(url:...)` 同樣只送 URL 到 `host.origin` |
| 連線走 HTTPS、連到使用者自己的電腦 | `Model/Pairing.swift` 要求配對連結 `scheme == "https"`；`host.origin` 為 `https://…`；`API.request` 以 `host.origin` 組 URL |
| 播放只做串流、不留離線副本 | `Player/Player.swift` 用 `AVPlayer` 播 `API.asset`（`/stream/...`）；無存檔、無相簿寫入 |
| 不蒐集資料、無帳號／分析／廣告／第三方 SDK | iOS 只 import Apple 系統框架；無網路目的地除了 `host.origin` 與 App Group ID；`PrivacyInfo.xcprivacy` 蒐集類型為空 |
| 相機只用於掃 QR | `Views/PairingView.swift` 用 VisionKit `DataScannerViewController` 掃 QR；`NSCameraUsageDescription` 字串一致 |
| 示範模式不連網、不碰後端／金流／金鑰 | `Model/Demo.swift`：`API`／擴充功能遇 `Demo.origin` 改用裝置內建資料；播放用 bundled `demo-sample.mp4`；iOS 無任何金流程式（Stripe 在 `crates/relay`，主機端） |
| UI／中繼資料不點名第三方站 | `Localizable.strings` 已移除 YouTube；全 iOS grep 無第三方站名 |
