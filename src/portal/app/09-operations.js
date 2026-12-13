const webhookForm = $("webhook-form");
function webhookButtons(state, busy) {
  for (const button of webhookForm.querySelectorAll("[data-webhook-action]")) {
    const action = button.dataset.webhookAction;
    button.disabled = busy || (!state && action !== "status") ||
      (action === "create_key" && state?.key_status !== "missing") ||
      (["save","start"].includes(action) && state?.running) ||
      (action === "start" && state?.key_status !== "ready") ||
      (action === "stop" && !state?.running);
  }
  $("webhook-port").disabled = busy || !state || state.running;
}
async function webhookAction(action) {
  const name = selected, serial = ++webhookRequest;
  const input = $("webhook-port");
  const takesPort = action === "start" || action === "save";
  if (takesPort && !input.reportValidity()) return;
  const port = takesPort ? input.valueAsNumber : undefined;
  const message = $("webhook-status");
  message.textContent = "";
  if (action === "status") {
    $("webhook-state").textContent = "Checking";
    $("webhook-metadata").hidden = true;
  }
  webhookButtons(null,true);
  try {
    const state = await api("webhook/settings",{name,action,...(takesPort ? {port} : {})},AbortSignal.timeout(15000));
    if (serial !== webhookRequest || selected !== name) return;
    input.value = state.port;
    $("webhook-state").textContent = state.running ? "Running locally" : "Stopped";
    $("webhook-key-state").textContent = {ready:"Ready",missing:"Not created",invalid:"Needs server attention"}[state.key_status] || "Unavailable";
    $("webhook-key-file").textContent = state.key_file || "Unavailable";
    $("webhook-url").textContent = state.address || "";
    $("webhook-url-row").hidden = !state.address;
    $("webhook-metadata").hidden = false;
    message.textContent = state.message;
    webhookButtons(state,false);
  } catch (error) {
    if (serial !== webhookRequest || selected !== name) return;
    $("webhook-state").textContent = "Check status";
    message.textContent = error.message;
    webhookButtons(null,false);
  }
}
webhookForm.onsubmit = event => event.preventDefault();
webhookForm.onclick = event => {
  const action = event.target.closest("[data-webhook-action]")?.dataset.webhookAction;
  if (action) void webhookAction(action);
};
let gatewayBusy = false;
let gatewayPrompt = null;
const gatewayUnlock = $("gateway-unlock"), gatewayUnlockForm = $("gateway-unlock-form");
function closeGatewayUnlock() {
  gatewayPrompt = null;
  gatewayUnlockForm.reset();
  $("gateway-unlock-status").textContent = "";
  if (gatewayUnlock.open) gatewayUnlock.close();
}
function requestGatewayUnlock(command, name, replyRevision, opener) {
  if (panel !== "gateway" || name !== selected || revision !== replyRevision) return;
  gatewayPrompt = {command,name,revision:replyRevision,opener};
  $("gateway-unlock-title").textContent = command === "restart" ? "Unlock to restart gateway" : "Unlock to start gateway";
  $("gateway-unlock-confirm").textContent = command === "restart" ? "Unlock and restart" : "Unlock and start";
  if (!gatewayUnlock.open) gatewayUnlock.showModal();
  gatewayUnlockForm.elements.passphrase.focus();
}
async function gatewayAction(command, passphrase = "", pending = null, opener = null) {
  if (gatewayBusy) return;
  const name = selected, replyRevision = revision;
  if (pending && (panel !== "gateway" || pending.name !== name || pending.revision !== replyRevision)) {
    closeGatewayUnlock();
    return;
  }
  const controls = document.querySelectorAll("#gateway-form button,#gateway-unlock-confirm,#gateway-unlock-cancel");
  const message = $("gateway-status");
  gatewayBusy = true;
  controls.forEach(button => button.disabled = true);
  message.textContent = command === "status" ? "Checking gateway…" : "Applying gateway action…";
  try {
    const payload = {action:command,revision:replyRevision};
    if (passphrase) payload.passphrase = passphrase;
    const result = await api("gateway",payload,AbortSignal.timeout(30000));
    if (pending) closeGatewayUnlock();
    $("gateway-state").textContent = result.state[0].toUpperCase() + result.state.slice(1);
    $("gateway-state").dataset.state = result.state;
    message.textContent = result.message;
    gatewayObserved = {revision:replyRevision,channels:result.channels || {}};
    renderWhatsAppSummary();
  } catch(error) {
    if (command === "status") {
      gatewayObserved = null;
      renderWhatsAppSummary();
    }
    if (command === "status") {
      $("gateway-state").textContent = "Unknown";
      $("gateway-state").dataset.state = "unknown";
    }
    if (error.code === "gateway_vault_required" && !pending) {
      message.textContent = "Confirm Vault access to continue.";
      requestGatewayUnlock(command,name,replyRevision,opener);
    } else if (pending && gatewayUnlock.open) {
      $("gateway-unlock-status").textContent = error.message;
    } else {
      message.textContent = error.message;
    }
  } finally {
    passphrase = "";
    controls.forEach(button => button.disabled = false);
    if (pending && !gatewayUnlock.open && panel === "gateway") pending.opener?.focus();
    gatewayBusy = false;
  }
}
$("gateway-form").onclick = event => {
  const button = event.target.closest("button[data-action]");
  if (button) void gatewayAction(button.dataset.action,"",null,button);
};
$("gateway-form").onsubmit = event => event.preventDefault();
gatewayUnlockForm.onsubmit = event => {
  event.preventDefault();
  if (gatewayBusy || !gatewayPrompt) return;
  const passphrase = gatewayUnlockForm.elements.passphrase.value;
  gatewayUnlockForm.reset();
  $("gateway-unlock-status").textContent = "";
  void gatewayAction(gatewayPrompt.command,passphrase,gatewayPrompt);
};
$("gateway-unlock-cancel").onclick = () => {
  const opener = gatewayPrompt?.opener;
  closeGatewayUnlock();
  $("gateway-status").textContent = "Gateway action cancelled.";
  opener?.focus();
};
gatewayUnlock.addEventListener("cancel",event => {
  event.preventDefault();
  if (!gatewayBusy) $("gateway-unlock-cancel").click();
});
