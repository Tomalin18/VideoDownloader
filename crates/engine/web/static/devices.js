"use strict";

const deviceFeedback = document.querySelector("#device-feedback");
const deviceList = document.querySelector("#paired-devices");
const pendingList = document.querySelector("#pending-devices");
const addDevice = document.querySelector("#add-device");
const pairingDialog = document.querySelector("#pairing-dialog");
const pairingQr = document.querySelector("#pairing-qr");
const pairingExpiry = document.querySelector("#pairing-expiry");
const copyPairing = document.querySelector("#copy-pairing");
const revokeDialog = document.querySelector("#revoke-dialog");
const revokeFeedback = document.querySelector("#revoke-feedback");
let deviceLabels;
let invitation;
let revokeId;
let refreshingDevices = false;
let deviceSignature = "";

function deviceButton(text, action, style = "") {
  const button = document.createElement("button");
  button.type = "button";
  button.className = style;
  button.textContent = text;
  button.addEventListener("click", async () => {
    button.disabled = true;
    try {
      await action();
      deviceFeedback.textContent = "";
      await refreshDevices();
    } catch (error) {
      deviceFeedback.textContent = deviceLabels[error.message] ?? deviceLabels.connection;
    } finally {
      button.disabled = false;
    }
  });
  return button;
}

function deviceRow(name, detail, actions) {
  const row = document.createElement("li");
  row.className = "job";
  const info = document.createElement("div");
  const title = document.createElement("h3");
  title.textContent = name;
  const subtitle = document.createElement("span");
  subtitle.className = "status";
  subtitle.textContent = detail;
  info.append(title, subtitle);
  const controls = document.createElement("div");
  controls.className = "actions";
  controls.append(...actions);
  row.append(info, controls);
  return row;
}

async function refreshDevices() {
  if (refreshingDevices) return;
  refreshingDevices = true;
  try {
    const data = await deviceApi("/api/devices");
    addDevice.disabled = false;
    if (deviceFeedback.textContent === deviceLabels.connection) deviceFeedback.textContent = "";
    if (invitation && !data.invitations.some(item => item.id === invitation.id)) {
      invitation = null;
      pairingDialog.close();
      pairingQr.removeAttribute("src");
    }
    const signature = JSON.stringify(data);
    if (signature === deviceSignature) return;
    deviceSignature = signature;
    const owners = data.devices.filter(device => device.role === "owner").length;
    deviceList.replaceChildren(...data.devices.map(device => {
      const revoke = deviceButton(deviceLabels.revoke_device, () => {
        revokeId = device.id;
        document.querySelector("#revoke-name").textContent = deviceLabels.revoke_confirm.replace("{name}", device.name);
        revokeFeedback.textContent = "";
        revokeDialog.showModal();
      }, "danger");
      const lastOwner = device.role === "owner" && owners === 1;
      revoke.disabled = lastOwner;
      if (lastOwner) revoke.title = deviceLabels.last_owner;
      return deviceRow(device.name, device.id === data.current_id ? deviceLabels.this_device :
        deviceLabels[device.role === "owner" ? "device_owner" : "device_member"], [revoke]);
    }));
    const pending = data.invitations.filter(item => item.status === "pending");
    document.querySelector("#pending-section").hidden = !pending.length;
    pendingList.replaceChildren(...pending.map(item => deviceRow(item.name, "", [
      deviceButton(deviceLabels.approve_device, async () => {
        await deviceApi(`/api/pairing/${item.id}/approve`, {});
      }, "primary"),
      deviceButton(deviceLabels.reject_device, async () => {
        await deviceApi(`/api/pairing/${item.id}/cancel`, {});
      })
    ])));
    // Let the owner review the phone's name as soon as it scans the displayed code.
    if (invitation && pending.some(item => item.id === invitation.id)) pairingDialog.close();
  } catch (error) {
    deviceFeedback.textContent = deviceLabels[error.message] ?? deviceLabels.connection;
    addDevice.disabled = true;
  } finally {
    refreshingDevices = false;
  }
}

addDevice.addEventListener("click", async () => {
  addDevice.disabled = true;
  try {
    invitation = await deviceApi("/api/pairing/invitations", {});
    pairingQr.src = invitation.qr;
    pairingQr.hidden = false;
    copyPairing.hidden = false;
    copyPairing.textContent = deviceLabels.copy_pairing;
    deviceFeedback.textContent = "";
    updateExpiry();
    pairingDialog.showModal();
  } catch (error) {
    deviceFeedback.textContent = deviceLabels[error.message] ?? deviceLabels.connection;
  } finally {
    addDevice.disabled = false;
  }
});
document.querySelector("#close-pairing").addEventListener("click", () => pairingDialog.close());
copyPairing.addEventListener("click", async () => {
  if (!invitation) return;
  try {
    await navigator.clipboard.writeText(invitation.url);
    copyPairing.textContent = deviceLabels.copied;
  } catch {
    pairingExpiry.textContent = deviceLabels.copy_failed;
  }
});
function updateExpiry() {
  if (!invitation) return;
  const seconds = Math.max(0, Math.ceil(invitation.expires_at - Date.now() / 1000));
  if (!seconds) {
    pairingExpiry.textContent = deviceLabels.pairing_expired;
    pairingQr.hidden = true;
    pairingQr.removeAttribute("src");
    copyPairing.hidden = true;
    invitation = null;
    return;
  }
  const remaining = `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
  pairingExpiry.textContent = deviceLabels.pairing_expires.replace("{time}", remaining);
}
document.querySelector("#cancel-revoke").addEventListener("click", () => revokeDialog.close());
document.querySelector("#revoke-form").addEventListener("submit", async event => {
  event.preventDefault();
  const button = event.currentTarget.querySelector('button[type="submit"]');
  if (button.disabled) return;
  button.disabled = true;
  try {
    await deviceApi(`/api/devices/${revokeId}/revoke`, {});
    revokeDialog.close();
    await refreshDevices();
  } catch (error) {
    revokeFeedback.textContent = deviceLabels[error.message] ?? deviceLabels.connection;
  } finally {
    button.disabled = false;
  }
});
const addLogin = document.querySelector("#add-login");
const loginFile = document.querySelector("#login-file");
const loginFeedback = document.querySelector("#login-feedback");
function showLogins({sites}) {
  addLogin.disabled = false;
  document.querySelector("#site-logins").replaceChildren(...sites.map(site => {
    const remove = document.createElement("button");
    remove.type = "button";
    remove.className = "danger";
    remove.textContent = deviceLabels.login_remove;
    remove.addEventListener("click", () => changeLogin("/api/logins/remove", {site}, "login_removed"));
    return deviceRow(site, deviceLabels.login_saved, [remove]);
  }));
}
async function changeLogin(path, body, done) {
  addLogin.disabled = true;
  try {
    showLogins(await deviceApi(path, body));
    loginFeedback.textContent = done ? deviceLabels[done] : "";
  } catch (error) {
    loginFeedback.textContent = deviceLabels[error.message] ?? deviceLabels.connection;
  } finally {
    addLogin.disabled = false;
  }
}
addLogin.addEventListener("click", () => loginFile.click());
loginFile.addEventListener("change", async () => {
  const [file] = loginFile.files;
  loginFile.value = "";
  if (!file) return;
  if (file.size > 512 * 1024) {
    loginFeedback.textContent = deviceLabels.login_file_sites;
    return;
  }
  await changeLogin("/api/logins", {cookies: await file.text()}, "login_imported");
});

async function startDevices() {
  try {
    deviceLabels = await deviceApi("/api/labels");
    await refreshDevices();
    await changeLogin("/api/logins");
    setInterval(refreshDevices, 2000);
    setInterval(updateExpiry, 1000);
  } catch {
    setTimeout(startDevices, 2500);
  }
}
startDevices();
