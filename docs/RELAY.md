# 連線服務（Relay）部署

連線服務讓手機在任何網路連回家裡的主機，不需要設定路由器或安裝 VPN（PRD M3）。

## 運作方式

- 主機 App 對 Relay 保持一條對外的 WebSocket（`wss://<domain>/_tunnel`），以主機金鑰（64 位 hex，只存在主機的 `host.json`）登入。
- 每台主機有自己的網址 `https://<id>.<domain>`，`<id>` 由金鑰雜湊而來，重新連線位址不變。每台主機一個子網域，`__Host-` 裝置 Cookie 才不會在主機之間共用。
- 手機請求在通道內以串流多工傳送，每個串流有獨立流量額度，一支手機卡住不影響其他播放。
- Relay 不存影片、不存帳號或裝置資料。配對與 Cookie 驗證仍由主機上的 engine 執行。
- TLS 在 Relay 前端終止，Relay 能看到明文流量。端對端加密（SNI 轉送＋主機自有憑證）列在後續版本。

## 需要準備

1. 一台有公網 IP 的 Linux 主機（頻寬依同時播放數估算，每路約 3–8 Mbps）。
2. 一個網域，DNS 設定 `relay.example.com` 與 `*.relay.example.com` 指向該主機。
3. 可自動發 wildcard 憑證的 DNS 供應商 API Token（範例使用 Cloudflare）。

## 安裝

```sh
cargo build --release -p video-relay
scp target/release/video-relay server:/usr/local/bin/
# 在伺服器上
sudo cp deploy/relay/video-relay.service /etc/systemd/system/
sudo cp deploy/relay/video-relay.env.example /etc/video-relay.env   # 修改網域與 RELAY_ACCESS
sudo systemctl enable --now video-relay
# Caddy（含 DNS 模組）使用 deploy/relay/Caddyfile，環境變數：RELAY_DOMAIN、ACME_EMAIL、CLOUDFLARE_API_TOKEN
```

健康檢查：`curl https://relay.example.com/healthz`，會回傳 `ok <在線主機數>`。

## 讓主機 App 使用

建置主機 App 時帶入預設 Relay：

```sh
VIDEO_RELAY_URL=https://relay.example.com VIDEO_RELAY_ACCESS=<RELAY_ACCESS> cargo tauri build
```

也可以在執行時用同名環境變數覆蓋。設定視窗的「外出也能觀看」會出現「開啟連線服務」。

沒有桌面環境的主機（NAS、伺服器）可以直接執行通道：

```sh
RELAY_SERVER=https://relay.example.com RELAY_SECRET=$(openssl rand -hex 32) RELAY_ACCESS=... \
RELAY_LOCAL_PORT=8765 video-relay connect
```

再把印出的 `public address` 加進 engine 的 `VIDEO_PUBLIC_URL` 或 `VIDEO_EXTRA_ORIGINS`。

## Pro 方案與收費（Stripe）

連線服務只開放給 Pro。授權碼由 Relay 簽發（Ed25519），主機連線時出示：

- 授權碼內含到期日與每月中繼流量（預設 200 GB），Relay 每月計量，超過時手機會看到「本月中繼流量已用完」。
- 同 Wi-Fi 或使用 Tailscale 的連線不受限。

1. 產生簽章金鑰：`video-relay license keygen`，把輸出的 `RELAY_LICENSE_KEY` 寫進 `/etc/video-relay.env`。同時設定 `RELAY_DATA=/var/lib/video-relay/relay.json`，用來保存帳號與用量。
2. 在 Stripe 建立月繳產品（NT$149），再建立 Payment Link：
   - 付款後導向：`https://relay.example.com/billing/license?session={CHECKOUT_SESSION_ID}`
3. 啟用 Customer Portal（取消、改卡、查看發票），把登入連結填進 `RELAY_PORTAL_URL`。Payment Link 填進 `RELAY_PAYMENT_LINK`。
4. 新增 Webhook：
   - 端點：`https://relay.example.com/billing/stripe`
   - 事件：`checkout.session.completed`、`invoice.paid`、`customer.subscription.deleted`、`charge.refunded`
   - 把簽章密鑰填進 `RELAY_STRIPE_WEBHOOK_SECRET`。

使用流程：

- 主機 App 設定畫面按「升級 Pro」→ Stripe 付款 → 付款完成頁顯示授權碼 → 貼回 App。
- 每期扣款成功後，App 每 12 小時自動換新授權碼。
- 取消或退款後，Relay 立即停止轉送。
- 換新電腦時，貼上原授權碼即可恢復。

Beta 測試或客服補發：`RELAY_LICENSE_KEY=… video-relay license issue 30 <帳號>`。
