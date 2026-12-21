const $ = (id) => document.getElementById(id);
const feedback = $("feedback");
let armed = null; // Revoking takes two clicks; the second confirms.
let signature = "";

function render(devices) {
  $("empty").hidden = devices.length > 0;
  $("devices").replaceChildren(...devices.map((device) => {
    const date = new Date(device.created_at * 1000).toLocaleDateString("zh-TW");
    const info = el("span", { className: "grow" },
      el("strong", { textContent: device.name }), el("br"),
      el("span", { className: "muted", textContent: `${t(`devices.${device.role}`)}・${t("devices.paired_on", { date })}` }));
    const revoke = el("button", { className: "danger", textContent: t(armed === device.id ? "devices.confirm_revoke" : "devices.revoke") });
    revoke.addEventListener("click", async () => {
      if (armed !== device.id) {
        armed = device.id;
        render(devices);
        return;
      }
      revoke.disabled = true;
      try {
        await invoke("revoke_device", { id: device.id });
        show(feedback, t("devices.revoked"), true);
      } catch (error) {
        show(feedback, errorText(error));
      }
      armed = null;
      refresh(true);
    });
    return el("li", {}, info, revoke);
  }));
}

async function refresh(force = false) {
  try {
    const { devices } = await invoke("device_listing");
    const next = JSON.stringify(devices.map((device) => device.id));
    if (force || next !== signature) {
      signature = next;
      render(devices);
    }
  } catch (error) {
    show(feedback, errorText(error));
  }
}

loadLabels().then(() => {
  document.title = t("windows.devices");
  refresh(true);
  setInterval(refresh, 3000);
});
