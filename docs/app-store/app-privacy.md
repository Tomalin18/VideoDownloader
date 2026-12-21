# App 隱私問卷與權限（草稿）

這份對照實際程式行為填寫。對應的機器可讀清單在 `apps/ios/Reelden/PrivacyInfo.xcprivacy` 與 `apps/ios/ShareExtension/PrivacyInfo.xcprivacy`。

> **重要前提（Relay）**：Reelden 除了同網路／Tailscale 直連，還支援一個選用的「連線服務」Relay。送審盤點時 **Relay 尚未部署**，營運者、啟用範圍與資料留存政策都還沒決定。以下申報是以「直連，或未啟用由開發者營運並留存資料的 Relay」為前提；**若啟用這類 Relay，必須同步改這份問卷與兩份 `PrivacyInfo.xcprivacy`**（見下節與 [`owner-checklist.md`](owner-checklist.md)）。

## App Store Connect「App 隱私」問卷

**目前（無已部署的開發者 Relay）：Data Collection 可選「Data Not Collected（不蒐集資料）」，但理由要寫對，不能用無條件保證。**

Apple 對「蒐集」的定義是**把資料傳出裝置、讓開發者或第三方合作夥伴在當次請求之後仍能取得**。要點：

- iPhone App 與擴充功能本身不含分析、廣告、帳號或第三方 SDK（只用 Apple 系統框架），不會把資料送到任何開發者的分析端點。
- App 把裝置登入權杖（cookie）、觀看進度、片庫操作送到**配對時取得的主機 origin**（`apps/ios/Reelden/Model/API.swift` 的 `request`／`asset`）。這個 origin 多半是使用者自己的電腦；但主機可被設定成優先使用 Relay（`crates/core/src/config.rs` 的 `origins()` 把 relay 排在最前）。
- **即時轉送 ≠ 蒐集**：Relay 是純轉送代理，把 request headers（含 cookie）、body 與回應串流（含影片）在手機與主機間轉送（`crates/relay/src/server.rs`）。單純即時轉送、未留存的流量，依 Apple 定義不必然算「蒐集」。
- **但留存要分開看**：付費（Pro）通道的 Relay 會**按帳號記錄當月轉送位元組量**（`crates/relay/src/server.rs` 的 `add_usage`、`crates/relay/src/store.rs` 的 `usage`），並保存帳號／Stripe 顧客／工作階段紀錄。這些是超出單次請求、營運者可取得的留存資料。

因此：
- **若上架時只走直連、或 Relay 由使用者自管／不留存**：可申報「不蒐集」，但問卷若被追問，要據實說明 Relay 的存在與上面的轉送／留存機制，不要宣稱「開發者絕對收不到任何資料」。
- **若由開發者營運並啟用帳號流量留存**：至少要申報 **Identifiers（帳號／User ID）** 與 **Usage Data**，用途為「App Functionality（連線服務計量與額度控管）」，並據實說明是否連結到身分、是否用於追蹤（計量本身不是追蹤）。

> 這要和 `NSPrivacyCollectedDataTypes`（目前為空）保持一致；一旦啟用上述 Relay 留存，問卷與兩份 manifest 要一起更新。

## 追蹤（Tracking）

- **不追蹤。** `NSPrivacyTracking = false`，無追蹤網域。沒有跨 App／跨網站追蹤，也沒有 IDFA、無 ATT 需求。Relay 的流量計量是功能性計費用途，不是跨服務追蹤。

## Required Reason API

程式實際搜尋結果（iPhone App 與分享擴充功能）：

| API 類別 | 是否使用 | 位置 | 理由碼 |
|---|---|---|---|
| User Defaults（`NSPrivacyAccessedAPICategoryUserDefaults`） | **是** | App：standard defaults 於 `Player/Player.swift:52,68`、`Views/SettingsView.swift:7`（`@AppStorage` 省流量偏好）；App Group suite 於 `Model/Hosts.swift:16,65-67`。擴充功能：**只用** App Group suite（`ShareViewController.swift` 的 `defaults`） | App：**`CA92.1`**（standard defaults，僅 App 自己存取）＋**`1C8F.1`**（App Group suite，與擴充功能共用）。擴充功能：**只有 `1C8F.1`**（只用 group suite，沒有獨立的 standard defaults 用途） |
| File timestamp（`C617.1`） | 否（iPhone／擴充功能沒有讀取檔案建立／修改時間；讀 Bundle URL 不屬此類） | — | — |
| System boot time（`35F9.1`） | 否（`Demo.swift` 用的是 `Date`，不是開機時間） | — | — |
| Disk space（`85F4.1`/`E174.1`/…） | 否（`API.swift` 的 `disk` 是主機回傳的 Bool，不是裝置容量查詢） | — | — |
| Active keyboard（`54BD.1`） | 否（只有鍵盤型別設定，未讀 `activeInputModes`） | — | — |

（`apps/ios/Mac/` 是隨主機 App 以 Developer ID 發佈的 Mac 片庫視窗，不走 App Store，不在本次送審範圍。）

## 權限用途字串（已在 project.yml）

- 相機 `NSCameraUsageDescription`：「掃描電腦上的配對 QR Code。」——實際用途：`PairingView` 用 VisionKit 掃 QR Code 配對，屬實。
- 背景模式 `UIBackgroundModes: [audio]`：背景與子母畫面持續播放聲音（`ReeldenApp` 設定 `AVAudioSession .playback`、`Player` 開啟 PiP）——屬實，審核如問是為了鎖定螢幕／背景繼續播放。
- 無麥克風、無相簿、無定位、無通訊錄、無健康等權限。

## 加密與出口合規（Export Compliance）

- `ITSAppUsesNonExemptEncryption = false`（已在 project.yml）。App 只用 HTTPS（標準加密），屬於豁免範圍，不需額外出口合規文件。送審時 App Store Connect 的加密問題可依此回答。

## 隱私權政策草稿（可放到公開網址）

> 這版避免無條件保證，並寫入 Relay 的實際情形。Relay 營運者與留存政策定案後要再更新。

```
Reelden 隱私權政策

Reelden 的 iPhone App 本身不含廣告、不含分析工具、沒有第三方追蹤或第三方 SDK，也沒有
App 內帳號系統。App 不會把你的資料送到任何我們營運的分析服務。

Reelden 是連到你自己電腦的客戶端。你的影片只存在你自己的電腦上。App 會把裝置登入資訊、
觀看進度與片庫操作，經 HTTPS 送到你配對的主機。

連線方式：在同一網路或 Tailscale 下，App 直接連到你的電腦。當你的主機啟用選用的「連線
服務」（Relay）時，這些連線會改經由 Relay 轉送到你的電腦；Relay 會轉送連線內容（包含影片
串流），付費方案還會依帳號記錄每月轉送流量以計算用量與額度。Relay 不保存你的影片內容。
Relay 的營運者與資料留存細節，請見本政策最新版本的說明。

App 使用相機僅用於掃描你電腦上顯示的配對 QR Code，影像不會離開你的裝置。

如有疑問，請聯絡：（老闆的聯絡信箱／支援頁）。
```
