# PR-2c 設計：區網優先 + 憑證 pinning（Bonjour LAN-first）

> 狀態：**設計待核准**，核准前不實作。基於目前 main（含 #44/#45）與 PR-2a 的連線層。

## 目標
手機在同一區網時，直接連區網 IP 播放（不經 Tailscale/Relay），把中繼路徑省掉；連不到才退回現有的 Tailscale/Relay。區網直連必須維持現有安全等級：仍走 HTTPS、仍用裝置 cookie 驗證、憑證要能被手機信任且不被中間人攻擊。

## 為什麼需要憑證設計
現況對外連線的 TLS 由 Tailscale 或 Relay 前端（Caddy）提供可信憑證。區網直連沒有這層，引擎自己在 `127.0.0.1` 跑 HTTP。要讓手機用 `https://<區網IP>` 連，主機需自備憑證，而私有 IP 無法取得公開 CA 憑證 → 採**自簽憑證 + 釘選（pinning）**，信任根由配對時經既有可信通道傳遞的指紋建立。

## 配對與信任建立（沿用既有配對流程，加一個欄位）
1. 主機首次啟用區網直連時產生一把長期自簽憑證（Ed25519 或 P-256，leaf 憑證，SAN 含區網 IP 與一個穩定的 `*.local` 名稱）。私鑰只存在主機（走現有金鑰保護方式，不新增 CI 祕密、不碰既有簽章金鑰）。
2. 既有配對 QR / `/api/pairing/*` 流程（目前經 Tailscale/Relay 的可信通道）**額外帶上該憑證的 SHA-256 指紋**（`lanCertFingerprint`）與 Bonjour 服務名。手機把指紋連同裝置 token 一起存進 Keychain（延續 PR #44 的 token 入 Keychain）。
   - 指紋經由「已可信的管道」傳遞（QR 當面掃、或已建立的 Tailscale/Relay 連線），所以初次信任不依賴區網本身，避免首次連線即被攻擊。
3. 之後區網直連時，`URLSessionDelegate` 的 `urlSession(_:didReceive:completionHandler:)` 做 pinning：只接受「leaf 憑證指紋 == 存下的 `lanCertFingerprint`」的連線，否則拒絕並退回 Tailscale/Relay。不信任系統 CA、不接受其他憑證，杜絕中間人。

## 探索（Bonjour / NWBrowser）
- 主機：引擎以 `NWListener` 或 `dns-sd` 廣播自訂服務型別（例如 `_reelden._tcp`），TXT 記錄帶 `host_id`（= 配對時的穩定 id，用來比對是同一台）與埠。主機端廣播可做在 Mac 原生殼或引擎；需確認 Windows 端對應做法（mDNS）另案評估，本設計先以 Apple 平台的 Mac 主機為主。
- 手機：`NWBrowser` 找 `_reelden._tcp`，用 TXT 的 `host_id` 對應到「目前這台已配對主機」，取得區網 `IP:port` 候選位址。
- Info.plist：需加 `NSLocalNetworkUsageDescription`（白話說明「用來在同一個 Wi-Fi 直接連到你的電腦，播放更快」）與 `NSBonjourServices`（`_reelden._tcp`）。這兩個是 `project.yml` → Info.plist 的小改，PR 說明會列出。

## 兩路並行、先通先用
- 手機要連主機時，**同時**發兩個探測：(a) 區網候選位址（Bonjour 找到者，帶 pinning）、(b) 現有遠端位址（Tailscale/Relay）。
- 用一個小型 racing：對兩者各發一個輕量請求（沿用 PR-2a 的 `/api/connection` 或 `/api/jobs` HEAD），**第一個成功回應的位址當作本次使用位址**；區網通常先到且 RTT 最低。
- 失敗退回：區網 pinning 失敗、逾時、或 Bonjour 找不到 → 用遠端位址，與現況行為一致。位址切換沿用既有 `/handoff`（一次性交接，不需重新配對）或直接改 `host.origin` 的使用位址（實作時決定，傾向不動 token、只換 base URL）。
- 連線類型顯示（PR-2a）會多一個「區域網路（最快）」實際命中的情境。

## 不做 / 邊界
- 不動 background URLSession（線 4 負責）。
- 不新增、不輪替、不匯出任何憑證/簽章金鑰的「既有」那幾把（Developer ID、公證、Tauri updater、Relay 授權）；本功能的自簽 leaf 憑證是**新的、區網專用**、由主機本機自產自存，與發版金鑰無關。實作前會再確認此點不觸及「不可擅自做的事」。
- Windows 主機的 mDNS/憑證信任流程與 Android 端另案；本 PR 先交 Apple 平台（Mac 主機 + iPhone）設計與實作，其他平台維持走 Tailscale/Relay。

## 風險
- 自簽 + pinning 的指紋輪替：主機換憑證需重新配對或經可信通道更新指紋（設計保留「配對時更新指紋」路徑）。
- 區網隱私權限：使用者第一次會看到本地網路權限詢問；文案要清楚，拒絕時自動退回遠端、功能不中斷。
- 某些網路隔離 AP（client isolation）會讓區網直連失敗 → racing 自然退回遠端，無額外處理。

## 實作拆分（核准後）
1. 主機：自簽憑證產生 + HTTPS 監聽區網介面 + Bonjour 廣播（Mac 殼/引擎）。
2. 配對流程加 `lanCertFingerprint` 與服務名欄位（主機發、手機存 Keychain）。
3. iOS：`NWBrowser` 探索 + `URLSessionDelegate` pinning + 兩路 racing + 位址切換；Info.plist 兩個鍵。
4. 測試：Rust 憑證/廣播單元測試；iOS pinning 與 racing 的純邏輯單元測試（憑證信任決策、位址選擇）。
