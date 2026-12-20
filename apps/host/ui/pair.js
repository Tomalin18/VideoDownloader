const $ = (id) => document.getElementById(id);
const feedback = $("feedback");
let invitation = null;
let skew = 0;

async function generate() {
  show(feedback, "");
  try {
    invitation = await invoke("create_invitation");
    skew = invitation.now * 1000 - Date.now();
    $("qr").innerHTML = invitation.qr; // SVG generated locally by the host.
    tick();
  } catch (error) {
    invitation = null;
    $("qr").replaceChildren();
    show(feedback, errorText(error));
  }
}

function tick() {
  if (!invitation) return;
  const left = Math.max(0, Math.round(invitation.expires_at - (Date.now() + skew) / 1000));
  const time = `${Math.floor(left / 60)}:${String(left % 60).padStart(2, "0")}`;
  $("expires").textContent = left ? t("pair.expires", { time }) : t("pair.expired");
  $("qr").classList.toggle("muted", !left);
}

async function decide(id, approve, button) {
  button.disabled = true;
  try {
    await invoke("decide_request", { id, approve });
    if (approve) show(feedback, t("pair.paired"), true);
  } catch (error) {
    show(feedback, errorText(error));
  }
  refresh();
}

async function refresh() {
  try {
    const { invitations } = await invoke("device_listing");
    const pending = invitations.filter((item) => item.status === "pending");
    $("empty").hidden = pending.length > 0;
    $("requests").replaceChildren(...pending.map((item) => {
      const approve = el("button", { className: "primary", textContent: t("pair.approve") });
      const reject = el("button", { textContent: t("pair.reject") });
      approve.addEventListener("click", () => decide(item.id, true, approve));
      reject.addEventListener("click", () => decide(item.id, false, reject));
      return el("li", {}, el("span", { className: "grow", textContent: item.name || t("pair.unnamed") }), reject, approve);
    }));
    // Once our code is used and approved, show a fresh one for the next phone.
    if (invitation && !invitations.some((item) => item.id === invitation.id)
        && await invoke("invitation_approved", { id: invitation.id })) {
      show(feedback, t("pair.paired"), true);
      generate();
    }
  } catch (error) {
    show(feedback, errorText(error));
  }
}

$("regenerate").addEventListener("click", generate);
$("copy").addEventListener("click", async () => {
  if (!invitation) return;
  await invoke("copy_text", { text: invitation.url });
  show(feedback, t("pair.copied"), true);
});

loadLabels().then(() => {
  document.title = t("windows.pair");
  generate();
  refresh();
  setInterval(tick, 1000);
  setInterval(refresh, 2000);
});
