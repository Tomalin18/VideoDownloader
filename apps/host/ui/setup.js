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
  $("open-library").disabled = $("pair").disabled;
}

async function refresh() {
  try { render(await invoke("host_state")); } catch (error) { show(feedback, errorText(error)); }
}

const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** Runs a button's action with a spinner on the button; errors go to `where`. */
async function run(button, action, where = feedback) {
  if (busy) return;
  busy = true;
  button.disabled = true;
  button.classList.add("busy");
  show(where, "");
  try { await action(); } catch (error) {
    if (error && error.code === "tailscale_needs_approval") approvalLink = error.detail;
    show(where, errorText(error));
  } finally {
    busy = false;
    button.disabled = false;
    button.classList.remove("busy");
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
$("recheck").addEventListener("click", () => run($("recheck"), async () => {
  // A short minimum so the check is visibly done, even when the answer comes back at once.
  const [state] = await Promise.all([invoke("host_state"), pause(600)]);
  render(state);
  const time = new Date().toLocaleTimeString("zh-TW", { hour: "2-digit", minute: "2-digit", second: "2-digit" });
  show($("remote-feedback"), t("setup.rechecked", { time }), true);
}, $("remote-feedback")));
$("check-update").addEventListener("click", () => run($("check-update"), async () => {
  const [result] = await Promise.all([invoke("check_update"), pause(600)]);
  $("install-update").hidden = !result.latest;
  if (!result.enabled) show($("update-feedback"), t("setup.update_dev"), true);
  else if (result.latest) show($("update-feedback"), t("setup.update_found", { version: result.latest }), true);
  else show($("update-feedback"), t("setup.update_none"), true);
}, $("update-feedback")));
$("install-update").addEventListener("click", () => run($("install-update"), async () => {
  show($("update-feedback"), t("setup.update_installing"), true);
  // Restarts the app when done; returns only when there was nothing to install.
  await invoke("install_update");
}, $("update-feedback")));
$("install").addEventListener("click", () => invoke("open_external", { url: "https://tailscale.com/download" }));
$("approve").addEventListener("click", () => approvalLink && invoke("open_external", { url: approvalLink }));
$("pair").addEventListener("click", () => invoke("open_window", { kind: "pair" }));
$("open-library").addEventListener("click", () => invoke("open_window", { kind: "library" }));

loadLabels().then(() => {
  document.title = t("windows.setup");
  window.__TAURI__.app.getVersion().then((version) => { $("version").textContent = t("setup.version_current", { version }); });
  refresh();
  setInterval(refresh, 2000);
});
