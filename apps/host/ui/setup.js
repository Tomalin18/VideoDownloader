const $ = (id) => document.getElementById(id);
const feedback = $("feedback");
let approvalLink = null;
let busy = false;

function render(state) {
  const { config, engine, tailscale } = state;
  $("library").textContent = config.library || t("setup.library_empty");
  $("choose").textContent = t(config.library ? "setup.change" : "setup.choose");
  const ready = state.tools.ytdlp && state.tools.ffmpeg;
  $("tools").textContent = t(ready ? "setup.tools_ready" : "setup.tools_installing");
  $("tailscale").textContent = tailscale.state === "ready"
    ? t("setup.tailscale_ready", { dns: tailscale.dns })
    : t(`setup.tailscale_${tailscale.state}`);
  $("install").hidden = tailscale.state !== "missing";
  $("enable").hidden = tailscale.state !== "ready" || Boolean(config.public_url);
  $("approve").hidden = !approvalLink;
  $("url").textContent = config.public_url ? t("setup.remote_ready", { url: config.public_url }) : "";
  $("relay-box").hidden = !state.relay_available && !config.relay;
  $("relay").hidden = Boolean(config.relay);
  const link = state.relay ? state.relay.state : "";
  $("relay-status").textContent = config.relay
    ? t(`setup.relay_${link || "connecting"}`, { url: config.relay.origin })
    : "";
  const status = t(`engine.${engine.state}`);
  $("service").textContent = t("setup.service", { status })
    + (engine.state === "failed" && engine.detail ? `｜${errorText({ code: engine.detail })}` : "");
  $("plan-box").hidden = !config.relay;
  const license = state.license;
  const expires = license ? new Date(license.expires * 1000).toLocaleDateString("zh-TW") : "";
  $("plan").textContent = license ? t("setup.plan_pro", { date: expires, quota: license.quota_gb }) : t("setup.plan_none");
  $("license").placeholder = t(license ? "setup.license_replace" : "setup.license_placeholder");
  $("upgrade").hidden = Boolean(license);
  $("manage").hidden = !license;
  if (state.relay && state.relay.state === "offline" && state.relay.detail) {
    const code = state.relay.detail.split(":")[0];
    if (t(`errors.${code}`) !== `errors.${code}`) $("relay-status").textContent = t(`errors.${code}`);
  }
  $("pair").disabled = !(config.library && (config.public_url || config.relay));
}

async function refresh() {
  try { render(await invoke("host_state")); } catch (error) { show(feedback, errorText(error)); }
}

async function run(button, action) {
  if (busy) return;
  busy = true;
  button.disabled = true;
  show(feedback, "");
  try { await action(); } catch (error) {
    if (error && error.code === "tailscale_needs_approval") approvalLink = error.detail;
    show(feedback, errorText(error));
  } finally {
    busy = false;
    button.disabled = false;
    refresh();
  }
}

$("choose").addEventListener("click", () => run($("choose"), () => invoke("choose_library")));
$("enable").addEventListener("click", () => run($("enable"), async () => {
  await invoke("enable_remote");
  approvalLink = null;
}));
$("relay").addEventListener("click", () => run($("relay"), () => invoke("enable_relay")));
$("save-license").addEventListener("click", () => run($("save-license"), async () => {
  await invoke("set_license", { code: $("license").value });
  $("license").value = "";
  show(feedback, t("setup.license_saved"), true);
}));
$("upgrade").addEventListener("click", () => invoke("open_billing", { page: "upgrade" }));
$("manage").addEventListener("click", () => invoke("open_billing", { page: "manage" }));
$("recheck").addEventListener("click", () => run($("recheck"), async () => {}));
$("install").addEventListener("click", () => invoke("open_external", { url: "https://tailscale.com/download" }));
$("approve").addEventListener("click", () => approvalLink && invoke("open_external", { url: approvalLink }));
$("pair").addEventListener("click", () => invoke("open_window", { kind: "pair" }));

loadLabels().then(() => {
  document.title = t("windows.setup");
  refresh();
  setInterval(refresh, 2000);
});
