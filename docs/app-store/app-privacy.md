# App 隱私問卷與權限（草稿）

這份對照實際程式行為填寫。對應的機器可讀清單在 `apps/ios/Reelden/PrivacyInfo.xcprivacy` 與 `apps/ios/ShareExtension/PrivacyInfo.xcprivacy`。

## App Store Connect「App 隱私」問卷

**Data Collection：選「Data Not Collected（不蒐集資料）」。**

理由（供老闆理解，並可寫進隱私權政策）：Apple 對「蒐集」的定義是**把資料傳出裝置、讓開發者或第三方合作夥伴能取得**。Reelden 的情況：

- App 處理的所有資料——已配對主機的位址、裝置登入權杖（cookie）、觀看進度、片庫名稱——只在**手機與使用者自己的電腦**之間傳遞。
- Reelden（開發者）**收不到**任何這些資料；沒有 Reelden 帳號、沒有分析 SDK、沒有廣告、沒有第三方 SDK（程式只用 Apple 系統框架）。
- 使用者自己的電腦不是「開發者或第三方」，所以依 Apple 定義不算「蒐集」。

因此整份問卷可一路選「不蒐集」。**若審核時 Apple 對此有疑義**，據實補充上述說明即可（審核備註已提到這點）。

> 注意：這和隱私清單裡的 `NSPrivacyCollectedDataTypes` 為空一致；兩者要保持一致，日後若加入任何分析或帳號功能，務必同步更新問卷與 `PrivacyInfo.xcprivacy`。

## 追蹤（Tracking）

- **不追蹤。** `NSPrivacyTracking = false`，無追蹤網域。沒有 App Tracking Transparency 需求（沒有跨 App／跨網站追蹤，也沒有 IDFA）。

## Required Reason API

程式實際搜尋結果（iPhone App 與分享擴充功能）：

| API 類別 | 是否使用 | 位置 | 理由碼 |
|---|---|---|---|
| User Defaults（`NSPrivacyAccessedAPICategoryUserDefaults`） | **是** | App：`Model/Hosts.swift`、`Player/Player.swift`、`Views/SettingsView.swift`（`@AppStorage`）。擴充功能：`ShareViewController.swift`（App Group suite） | **`CA92.1`**（資料僅供 App 本身／同一 App Group 內的 App 與其擴充功能存取） |
| File timestamp（`C617.1`） | 否（iPhone／擴充功能沒有讀取檔案建立／修改時間） | — | — |
| System boot time（`35F9.1`） | 否 | — | — |
| Disk space（`85F4.1`/`E174.1`/…） | 否 | — | — |
| Active keyboard（`54BD.1`） | 否 | — | — |

（`apps/ios/Mac/` 是隨主機 App 以 Developer ID 發佈的 Mac 片庫視窗，不走 App Store，不在本次送審範圍。）

## 權限用途字串（已在 project.yml）

- 相機 `NSCameraUsageDescription`：「掃描電腦上的配對 QR Code。」——實際用途：`PairingView` 用 VisionKit 掃 QR Code 配對，屬實。
- 背景模式 `UIBackgroundModes: [audio]`：背景與子母畫面持續播放聲音（`ReeldenApp` 設定 `AVAudioSession .playback`、`Player` 開啟 PiP）——屬實，審核如問是為了鎖定螢幕／背景繼續播放。
- 無麥克風、無相簿、無定位、無通訊錄、無健康等權限。

## 加密與出口合規（Export Compliance）

- `ITSAppUsesNonExemptEncryption = false`（已在 project.yml）。App 只用 HTTPS（標準加密），屬於豁免範圍，不需額外出口合規文件。送審時 App Store Connect 的加密問題可依此回答。

## 隱私權政策草稿（可放到公開網址）

```
Reelden 隱私權政策

Reelden 不蒐集、不儲存、也不會接收你的任何個人資料。

Reelden 是連到你自己電腦的客戶端。你的影片、片庫資訊、觀看進度與已配對電腦的資訊，
只在你的裝置與你自己的電腦之間傳遞，全程使用 HTTPS 加密。我們（開發者）看不到、
也收不到這些資料。

Reelden 不含廣告、不含分析工具、不含任何第三方追蹤或第三方 SDK，也沒有帳號系統。

App 使用相機僅用於掃描你電腦上顯示的配對 QR Code，影像不會離開你的裝置。

如有疑問，請聯絡：（老闆的聯絡信箱／支援頁）。
```
