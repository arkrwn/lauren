function drawTelegram() {
  const flow = telegramFlow?.name === selected ? telegramFlow : null;
  const busy = Boolean(flow?.busy);
  $("telegram-connect").hidden = !telegramManager || !activeVault || Boolean(telegramLinked)
    || telegramSavedEnabled || Boolean(flow && !flow.done);
  $("telegram-connect-info").textContent = flow?.message || (telegramLinked
    ? "Connected as @" + telegramLinked + ". Manage replies in Channel settings."
    : (!telegramSavedEnabled && telegramManager && !activeVault
      ? "Set up the vault once to connect in Telegram, or use the manual token option."
      : ""));
  $("telegram-manual").hidden = Boolean(telegramLinked);
  $("telegram-next").hidden = !flow || flow.done || !flow.url;
  $("telegram-cancel").disabled = busy;
  $("telegram-cancel").hidden = !flow || flow.done;
  $("telegram-owner-only").hidden = !Number.isSafeInteger(telegramOwner);
  const link = $("telegram-launch");
  if (flow?.url && !flow.done) {
    link.href = flow.url;
    link.textContent = flow.stage === "create" ? "Create bot in Telegram" : "Open Telegram and tap Start";
  } else {
    link.removeAttribute("href");
  }
  $("telegram-save-link").hidden = !flow || flow.stage !== "ready" || busy;
  if ($("telegram-save-link").hidden && !busy) $("telegram-link-passphrase").value = "";
}
function telegramUrl(value, stage) {
  const url = new URL(value);
  const bot = "[A-Za-z][A-Za-z0-9_]{4,31}";
  const ok = stage === "start" ? new RegExp("^/" + bot + "$").test(url.pathname)
    : new RegExp("^/newbot/" + bot + "/lauren_[0-9a-f]{20}bot$").test(url.pathname);
  if (url.origin !== "https://t.me" || !ok || url.username || url.password) throw Error("Invalid Telegram link.");
  return url.href;
}
function telegramVisible(flow) {
  return flow === telegramFlow && selected === flow.name && panel === "channels" && platform === "telegram";
}
async function telegramRequest(flow, action) {
  if (flow !== telegramFlow || flow.busy) return;
  if (action === "save" && (dirty || fallbackDirty)) {
    flow.message = "Save or discard other profile changes before storing the Telegram connection.";
    drawTelegram();
    return;
  }
  flow.busy = true;
  drawTelegram();
  try {
    let body = {name:flow.name,action};
    if (action === "save") {
      const input = $("telegram-link-passphrase");
      body = {...body, revision, passphrase:input.value};
      input.value = "";
    }
    const result = await api("telegram/connect",body,AbortSignal.timeout(14000));
    if (flow !== telegramFlow) return;
    flow.stage = result.stage;
    flow.url = ["start","create"].includes(result.stage) ? telegramUrl(result.url,result.stage) : "";
    flow.message = {
      start:"Telegram will verify which account owns the new bot.",
      create:"Create the bot in Telegram and keep its suggested username, then return here.",
      ready:"Bot verified. Unlock the vault if needed to save the connection.",
      linked:"Telegram connected. Choose who Lauren can reply to before enabling.",
      idle:"Connection cancelled."
    }[result.stage] || "";
    flow.done = ["linked","idle"].includes(result.stage);
    flow.failures = 0;
    if (result.stage === "linked" && selected === flow.name) {
      telegramLinked = result.username;
      // Refresh saved metadata, not an unsaved access edit.
      await openProfile(flow.name);
      $("telegram-access").open = true;
    }
  } catch (e) {
    if (flow !== telegramFlow) return;
    flow.failures = (flow.failures || 0)+1;
    flow.message = e.message;
    if (action === "begin" || (action === "poll" && flow.failures >= 3)) flow.done = true;
  } finally {
    flow.busy = false;
    if (flow === telegramFlow) drawTelegram();
  }
  scheduleTelegram(flow);
}
function scheduleTelegram(flow) {
  if (flow && telegramVisible(flow) && !flow.done && !flow.busy) {
    if (flow.stage === "ready" && !flow.triedSave) {
      flow.triedSave = true;
      void telegramRequest(flow,"save");
    } else if (["start","create"].includes(flow.stage)) {
      clearTimeout(telegramTimer);
      telegramTimer = setTimeout(() => {
        if (telegramVisible(flow)) void telegramRequest(flow,"poll");
      }, 2200);
    }
  }
}
document.addEventListener("visibilitychange", () => {
  if (!document.hidden) scheduleTelegram(telegramFlow);
});
$("telegram-owner-only").onclick = () => {
  if (!Number.isSafeInteger(telegramOwner)) return;
  profile.elements.telegram_users.value = String(telegramOwner);
  profile.elements.telegram.checked = true;
  dirty = true;
  updateDirty();
};
$("telegram-connect").onclick = () => {
  if (dirty || fallbackDirty) { status("Save or discard other profile changes before connecting Telegram.",true); return; }
  telegramFlow = {name:selected,stage:"",message:"Starting Telegram connection…"};
  void telegramRequest(telegramFlow,"begin");
};
$("telegram-cancel").onclick = () => { if (telegramFlow) void telegramRequest(telegramFlow,"cancel"); };
$("telegram-save-button").onclick = () => { if (telegramFlow) void telegramRequest(telegramFlow,"save"); };
$("telegram-link-passphrase").addEventListener("keydown", event => {
  if (event.key === "Enter") { event.preventDefault(); $("telegram-save-button").click(); }
});
let whatsappLocal = {profile:"",state:"none",enabled:false};
function waNumber(value) { return value.trim().replace(/^\+/, ""); }
function renderWhatsAppSetup() {
  const local = whatsappLocal.profile === selected ? whatsappLocal : {state:"none",enabled:false};
  const account = waNumber(profile.elements.whatsapp_number.value);
  const sameLink = local.state === "linked" && local.account === account;
  const contacts = profile.elements.whatsapp_users.value.split(",").map(waNumber).filter(Boolean);
  const ready = contacts.length > 0 && contacts.length <= 256
    && contacts.every(number => /^[1-9][0-9]{4,14}$/.test(number) && account !== number);
  const toggle = profile.elements.whatsapp;
  toggle.disabled = !toggle.checked && (!ready || (!sameLink && !local.enabled));
  $("whatsapp-link-state").textContent = sameLink
    ? (local.enabled ? "Linked locally · Replies configured" : "Linked locally · Replies paused")
    : local.state === "multiple" ? "Multiple local links found. Enter a handset number to check which link to use."
    : local.state === "unverified" ? "Replies configured · Local link unverified"
    : "No local link verified for this handset.";
  $("pair").textContent = sameLink || local.state === "multiple" ? "Check existing link" : "Show linking QR";
  $("whatsapp-next").textContent = ready
    ? "Enable replies and save, then start or restart Gateway. Send your test message from an allowed contact, not the linked handset."
    : "Replies can stay off without contacts. Add a different WhatsApp number to enable replies; the linked handset cannot be its own allowed contact.";
}
let gatewayObserved = null;
function gatewayChannelLabel(bot, channel) {
  if (!bot[channel]) {
    return channel === "whatsapp" && bot.whatsappLink === "linked" ? "Linked locally · Replies paused"
      : channel === "telegram" && bot.name === selected && telegramLinked ? "Bot linked · Replies paused" : "Off";
  }
  const saved = channel === "whatsapp"
    ? bot.whatsappLink === "linked" ? "Linked locally · Configured" : "Configured · Link unverified"
    : "Configured";
  const map = gatewayObserved?.revision === revision ? gatewayObserved.channels : null;
  const runtime = map && Object.hasOwn(map,bot.name) ? map[bot.name]?.[channel] : null;
  if (!runtime) return saved + " · Transport not observed";
  const transport = {starting:"Connecting",ready:"Transport ready",reconnecting:"Reconnecting",unavailable:"Transport unavailable"};
  const reply = runtime.last_reply === "accepted" ? "Last reply accepted by platform"
    : runtime.last_reply === "unconfirmed" ? "Last reply unconfirmed"
    : runtime.last_inbound ? "Allowed message observed · No reply sent yet" : "No reply observed";
  const displayTime = value => Number.isSafeInteger(value) && value > 0 && value < 8e12
    ? " (" + new Date(value * 1000).toLocaleString() + ")" : "";
  const laterInbound = runtime.last_reply_at && runtime.last_inbound > runtime.last_reply_at
    ? " · Newer allowed message observed" + displayTime(runtime.last_inbound) : "";
  return saved + " · " + (transport[runtime.transport] || "Transport not observed") + " · " + reply + displayTime(runtime.last_reply_at) + laterInbound;
}
function renderWhatsAppSummary() {
  $("gateway-profiles").replaceChildren();
  for (const bot of botProfiles) addRow($("gateway-profiles"),[bot.name,...["telegram","slack","whatsapp"].map(c=>gatewayChannelLabel(bot,c))]);
  const active = botProfiles.find(bot=>bot.name===selected);
  const channels = ["telegram","slack","whatsapp"].filter(c => active?.[c])
    .map(c => ({telegram:"Telegram",slack:"Slack",whatsapp:"WhatsApp"})[c]);
  if (whatsappLocal.state === "linked" && !whatsappLocal.enabled) channels.push("WhatsApp (linked, replies paused)");
  $("overview-channels").textContent = channels.join(", ") || "None";
}
function rememberWhatsAppLink(attempt) {
  if (attempt.name !== selected) return;
  if (whatsappLocal.profile !== selected) whatsappLocal = {profile:selected,enabled:false};
  whatsappLocal = {...whatsappLocal,state:"linked",account:waNumber(attempt.account)};
  const active = botProfiles.find(bot=>bot.name===selected);
  if (active) active.whatsappLink = "linked";
  renderWhatsAppSummary();
  if (pairingVisible(attempt)) $("whatsapp-access").open = true;
}
function pairingVisible(attempt) {
  return attempt && selected === attempt.name && panel === "channels" && platform === "whatsapp";
}
function renderPairing() {
  renderWhatsAppSetup();
  const visible = pairingVisible(pairing);
  $("pair-info").textContent = visible ? pairing.message : "";
  $("pair").disabled = Boolean(pairing && !pairing.done);
  profile.elements.whatsapp_number.readOnly = Boolean(visible && !pairing.done);
  $("cancel").hidden = !visible || pairing.starting || pairing.done;
  $("cancel").disabled = Boolean(visible && pairing.cancelling);
  if (!visible || pairing.done || pairing.cancelling) stopPreview();
}
async function poll(attempt) {
  if (attempt !== pairing || attempt.done) return;
  try {
    const result = await api("qr", {name:attempt.name}, AbortSignal.timeout(5000));
    if (attempt !== pairing || attempt.done) return;
    attempt.failures = 0;
    const visible = pairingVisible(attempt);
    if (visible) stopPreview();
    if (result.img) {
      if (!attempt.cancelling) {
        attempt.message = "Open Linked devices in WhatsApp and scan. Valid for " + result.seconds + " seconds.";
        if (visible) {
          qrUrl = URL.createObjectURL(result.img);
          $("qr").src = qrUrl;
          $("qr").hidden = false;
        }
      }
    } else if (result.done || !attempt.cancelling) {
      attempt.message = result.message;
      attempt.done = result.done;
      attempt.linked = result.linked === true;
      if (attempt.linked) rememberWhatsAppLink(attempt);
    }
  } catch (error) {
    if (attempt !== pairing || attempt.done) return;
    if (pairingVisible(attempt)) stopPreview();
    const retryable = !error.status || error.status >= 500;
    attempt.failures = (attempt.failures || 0) + 1;
    attempt.done = !retryable || attempt.failures > 3;
    attempt.message = attempt.done
      ? (retryable ? "Lost connection to the local portal. Reopen it and select Show linking QR to resume." : error.message)
      : "Reconnecting to the local portal…";
  }
  renderPairing();
  if (!attempt.done) timer = setTimeout(() => poll(attempt), 850);
}
$("pair").onclick = async () => {
  if (pairing && !pairing.done) return;
  const input = profile.elements.whatsapp_number;
  const account = input.value.trim();
  if (!/^\+?[1-9][0-9]{4,14}$/.test(account)) {
    $("pair-info").textContent = "Enter the handset number with its country code, digits only.";
    input.focus();
    return;
  }
  clearTimeout(timer);
  const attempt = {name:selected, account, starting:true, message:"Starting WhatsApp pairing…"};
  pairing = attempt;
  renderPairing();
  try {
    const result = await api("pair", {name:attempt.name, account}, AbortSignal.timeout(5000));
    attempt.message = result.message;
    attempt.done = result.done === true;
    attempt.linked = result.linked === true;
    if (attempt.linked) rememberWhatsAppLink(attempt);
  } catch (error) {
    attempt.message = error.message;
    attempt.done = true;
  }
  attempt.starting = false;
  renderPairing();
  if (!attempt.done) poll(attempt);
};
$("cancel").onclick = async () => {
  const attempt = pairing;
  if (!pairingVisible(attempt) || attempt.starting || attempt.done || attempt.cancelling) return;
  attempt.cancelling = true;
  attempt.message = "Stopping the pairing attempt.";
  renderPairing();
  try {
    const result = await api("cancel", {name:attempt.name}, AbortSignal.timeout(5000));
    if (attempt === pairing && !attempt.done) attempt.message = result.message;
  } catch (error) {
    if (attempt === pairing && !attempt.done) {
      attempt.cancelling = false;
      attempt.message = error.message;
    }
  }
  if (attempt === pairing) renderPairing();
};
