const serverUrlInput = document.getElementById("serverUrl");
const pairingTokenInput = document.getElementById("pairingToken");
const preferredInput = document.getElementById("preferred");
const pausedInput = document.getElementById("paused");
const statusBadge = document.getElementById("statusBadge");
const errorText = document.getElementById("errorText");
const saveBtn = document.getElementById("saveBtn");
const pickBtn = document.getElementById("pickBtn");

async function send(message) {
  const response = await chrome.runtime.sendMessage(message);
  if (!response?.ok) {
    throw new Error(response?.error || "Bridge communication failed");
  }
  return response.result;
}

function renderStatus(data) {
  serverUrlInput.value = data.serverUrl || "http://127.0.0.1:3773";
  pairingTokenInput.value = data.pairingToken || "";
  preferredInput.checked = Boolean(data.preferred);
  pausedInput.checked = Boolean(data.paused);
  statusBadge.textContent =
    data.status === "connected" ? "ON" : data.status === "paused" ? "PAUSE" : "OFF";
  statusBadge.className = `badge ${data.status || "disconnected"}`;
  if (data.lastError) {
    errorText.hidden = false;
    errorText.textContent = data.lastError;
  } else {
    errorText.hidden = true;
    errorText.textContent = "";
  }
}

async function refresh() {
  try {
    const data = await send({ type: "bridge.status" });
    renderStatus(data);
  } catch (error) {
    errorText.hidden = false;
    errorText.textContent = String(error?.message ?? error);
  }
}

saveBtn.addEventListener("click", async () => {
  try {
    await send({
      type: "bridge.saveSettings",
      serverUrl: serverUrlInput.value,
      pairingToken: pairingTokenInput.value,
      preferred: preferredInput.checked,
      paused: pausedInput.checked,
    });
    setTimeout(() => void refresh(), 250);
  } catch (error) {
    errorText.hidden = false;
    errorText.textContent = String(error?.message ?? error);
  }
});

pickBtn.addEventListener("click", async () => {
  try {
    window.close();
    await send({ type: "picker.startNow" });
  } catch (error) {
    errorText.hidden = false;
    errorText.textContent = String(error?.message ?? error);
  }
});

void refresh();
