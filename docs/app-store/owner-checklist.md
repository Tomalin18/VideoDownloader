# 送審前：只有老闆能親自做的事

這些都牽涉 Apple 帳號、法律主體、憑證與金流，Claude 不能也不應代做（任務明定不碰簽章／憑證、不寫金鑰、不送審）。按順序做。

## A. 帳號與法律主體

1. **確認 Apple Developer Program 帳號**（年費 US$99）可用，且主體（個人／公司）與你要掛的版權、稅務一致。project.yml 目前 `DEVELOPMENT_TEAM: TMQU43F66F`——確認這就是你要用的 Team，否則改掉。
2. 在 **App Store Connect → 協議、稅務與銀行**，完成「付費或免費 App」的協議（即使免費也要簽），否則無法送審。

## B. 憑證與識別碼（多數可用 Xcode 自動簽章）

3. 以你的 Apple ID 登入 Xcode，確認該 Team 能自動管理簽章。
4. 在 **Certificates, Identifiers & Profiles**：
   - App ID：`app.reelden.mobile`（App）、`app.reelden.mobile.share`（分享擴充功能）。
   - **App Group：`group.app.reelden.mobile`**——兩個 target 都要勾，且要先在這裡建立，否則配對資料無法在 App 與擴充功能間共用。
5. 準備 **App Store Connect API 金鑰**（.p8，Key ID、Issuer ID）供 `apps/ios/release.sh` 上傳用。**不要把 .p8 或任何金鑰 commit 進 repo。**

## C. 在 App Store Connect 建立 App

6. 新增 App：平台 iOS、名稱 `Reelden`、主要語言 **繁體中文**、Bundle ID `app.reelden.mobile`、SKU 自訂。
7. 填中繼資料：照 [`metadata.md`](metadata.md)（名稱、副標、描述、關鍵字、分類、宣傳文字）。
8. 填 **App 隱私**：照 [`app-privacy.md`](app-privacy.md)（選「不蒐集資料」、不追蹤）。
9. 設 **支援網址** 與 **隱私權政策網址**（必填）——目前草稿缺真實網址，需你提供；隱私權政策內容可直接用 app-privacy.md 的草稿。
10. **App 審核資訊 → 備註**：貼 [`review-notes.md`](review-notes.md) 的 English 版。示範模式不需要帳號，若審核仍要測試帳號欄位，填「Not required — use in-app Demo mode」。
11. 上傳截圖（至少 6.9" 與 6.5" 各一組；可用 App 內「示範片庫」畫面）。**截圖不要出現任何第三方影音網站。**

## D. 建置、上傳、送審

12. 產生專案並封存上傳 TestFlight／App Store Connect：
    ```sh
    cd apps/ios
    ASC_KEY_ID=<Key ID> ASC_ISSUER_ID=<Issuer ID> ASC_KEY_PATH=<AuthKey_xxx.p8 路徑> ./release.sh
    ```
    （需先在 Xcode 登入 Apple ID；見 `docs/RELEASE.md`。）
13. 回答 **出口合規** 問題：App 只用 HTTPS 標準加密 → 可宣告豁免（project.yml 已設 `ITSAppUsesNonExemptEncryption = false`）。
14. 選好剛上傳的 build，確認版本、年齡分級（Age Rating 問卷，照實填；無成人內容），**然後按「提交以供審核」**。

## D2. Relay（連線服務）上線前 — 一定要先決定並據實申報

送審盤點時 **Relay 尚未部署**，目前的 App Privacy 申報是以「直連，或沒有由開發者營運並留存資料的 Relay」為前提。在你實際部署或啟用 Relay（讓手機可經由它連到主機）之前：

17b. 決定 **Relay 由誰營運**（你自己／第三方供應商／由使用者自管）。
17c. 決定 Relay **保存哪些資料、保存多久**。現況：付費通道會按帳號記錄當月轉送位元組量（`crates/relay/src/store.rs` 的 `usage`），並保存帳號／Stripe 顧客／工作階段紀錄；影片內容不保存。確認日誌是否另外記 IP／request 路徑，以及保存期限。
17d. 依上述**更新 App Store Connect 的 App Privacy 申報**與兩份 `PrivacyInfo.xcprivacy`、隱私權政策。若由開發者營運並留存帳號流量，至少要申報 Identifiers（帳號／User ID）與 Usage Data（用途 App Functionality），並據實說明是否連結身分。細節見 [`app-privacy.md`](app-privacy.md)。
17e. 金流：Relay 的付費訂閱走 Stripe（`crates/relay`），這是主機／Relay 端，不在 iPhone App 內；不要把任何金鑰寫進 repo。

## E. 送審後

15. 留意 **Resolution Center**。若被以 Guideline 5.2.3 等拒絕，依 [`review-risk.md`](review-risk.md) 的腳本回覆、申請通話或向 App Review Board 申訴。
16. 這個 PR **不要合併到 main、也不要靠它觸發任何發版**；它只是把送審資料與程式準備好。版本標籤（`v*`）會觸發主機 App 發版流程，送 iPhone 不需要打標籤。

---

**Claude 不會做：** 建立或上傳任何憑證／金鑰、登入你的 Apple 帳號、在 App Store Connect 建立或提交 App、合併 PR、推標籤、動 main。
