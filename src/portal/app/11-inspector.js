// Bot inspector keeps avatars on this browser, never in the portal API.
const inlineBotInspector = window.matchMedia("(min-width: 1100px)");
const defaultBotInspector = window.matchMedia("(min-width: 1180px)");
const botInspector = $("chat-inspector");
const botInspectorToggle = $("chat-inspector-toggle");
let inspectorPhotoKey = "", inspectorPhotoUrl = "", inspectorPhotoChange = 0, inspectorTaskEpoch = 0;
let whatsappInspectorTimer = null, whatsappInspectorRequest = null;
const inspectorChannels = {telegram:"Telegram",slack:"Slack",whatsapp:"WhatsApp"};
const inspectorTaskStates = {running:"Running",scheduled:"Scheduled",complete:"Complete",failed:"Failed",stopped:"Stopped",canceled:"Canceled",cancelled:"Cancelled"};
function setBotInspector(open, focus = false) {
  if (open) {
    window.laurenChatWorkspace?.close();
    $("chat-options").open = false;
    if (!wideChat.matches) setChatSidebar(false);
  }
  botInspector.hidden = !open;
  botInspector.parentElement.classList.toggle("bot-inspector-open",open);
  botInspectorToggle.setAttribute("aria-expanded",String(open));
  if (open && selected) {
    renderBotInspector();
    refreshInspectorWhatsApp();
    void refreshBotInspectorTasks();
  } else {
    ++inspectorTaskEpoch;
    stopInspectorWhatsApp();
  }
  if (focus) (open ? $("bot-inspector-close") : botInspectorToggle).focus({preventScroll:true});
}
let inspectorWide = defaultBotInspector.matches;
function syncInspectorViewport() {
  const next=defaultBotInspector.matches;
  if(next===inspectorWide) return;
  inspectorWide=next;
  setBotInspector(next,!next && botInspector.contains(document.activeElement));
}
function closeInspectorFromInput() {
  syncInspectorViewport();
  setBotInspector(false,true);
}
setBotInspector(inspectorWide);
defaultBotInspector.addEventListener("change",syncInspectorViewport);
botInspectorToggle.onclick = () => {
  // The browser may deliver the breakpoint event after a tap. Apply the
  // current default first, so that later event cannot undo this choice.
  syncInspectorViewport();
  setBotInspector(botInspector.hidden,true);
};
document.addEventListener("lauren:preview", () => {
  if (!botInspector.hidden) setBotInspector(false);
  if (!wideChat.matches && !$("chat-sidebar").hidden) setChatSidebar(false);
});
$("bot-inspector-close").onclick = closeInspectorFromInput;
botInspector.addEventListener("keydown", event => {
  if (event.key !== "Escape") return;
  event.preventDefault();
  event.stopPropagation();
  closeInspectorFromInput();
});
$("chat-sidebar-toggle").addEventListener("click", () => {
  if (!wideChat.matches && !$("chat-sidebar").hidden && !botInspector.hidden) setBotInspector(false);
});
function photoKey() {
  return selected && historyScope ? "laurenBotAvatarV1:" + JSON.stringify([historyScope,selected]) : "";
}
function reportInspectorPhoto(message) {
  const node = $("bot-inspector-photo-status");
  node.textContent = message;
  node.hidden = !message;
}
function inspectorPhotoDimensions(buffer, mime) {
  const bytes = new Uint8Array(buffer), view = new DataView(buffer);
  if (mime === "image/png") {
    if (bytes.length < 33 || view.getUint32(0) !== 0x89504e47 || view.getUint32(4) !== 0x0d0a1a0a ||
        view.getUint32(8) !== 13 || view.getUint32(12) !== 0x49484452) return null;
    return [view.getUint32(16),view.getUint32(20)];
  }
  if (mime !== "image/jpeg" || bytes[0] !== 0xff || bytes[1] !== 0xd8) return null;
  const frames = new Set([0xc0,0xc1,0xc2,0xc3,0xc5,0xc6,0xc7,0xc9,0xca,0xcb,0xcd,0xce,0xcf]);
  for (let i = 2; i < bytes.length;) {
    if (bytes[i++] !== 0xff) return null;
    while (bytes[i] === 0xff) i++;
    const marker = bytes[i++];
    if (marker === 0xda || marker === 0xd9 || i + 2 > bytes.length) break;
    const length = view.getUint16(i);
    if (length < 2 || i + length > bytes.length) return null;
    if (frames.has(marker)) return length >= 8 ? [view.getUint16(i+5),view.getUint16(i+3)] : null;
    i += length;
  }
  return null;
}
function drawBotInspectorPhoto(key) {
  inspectorPhotoKey = key;
  const image = $("bot-inspector-photo");
  if (inspectorPhotoUrl) URL.revokeObjectURL(inspectorPhotoUrl);
  inspectorPhotoUrl = "";
  image.hidden = true;
  image.removeAttribute("src");
  $("bot-inspector-initial").hidden = false;
  $("bot-inspector-photo-remove").hidden = true;
  if (!key) return;
  try {
    const encoded = localStorage.getItem(key);
    if (!encoded || encoded.length > 120000) return;
    const bytes = Uint8Array.from(atob(encoded), char => char.charCodeAt(0));
    const dimensions = inspectorPhotoDimensions(bytes.buffer,"image/png");
    if (!dimensions || dimensions.some(size => size !== 128)) return;
    inspectorPhotoUrl = URL.createObjectURL(new Blob([bytes],{type:"image/png"}));
    image.src = inspectorPhotoUrl;
    image.hidden = false;
    $("bot-inspector-initial").hidden = true;
    $("bot-inspector-photo-remove").hidden = false;
  } catch { /* Unavailable storage or invalid saved photo uses the initial. */ }
}
$("bot-inspector-photo").onerror = () => {
  $("bot-inspector-photo").hidden = true;
  $("bot-inspector-initial").hidden = false;
};
$("bot-inspector-photo-change").onclick = () => $("bot-inspector-file").click();
$("bot-inspector-file").onchange = async event => {
  const file = event.currentTarget.files[0], key = photoKey(), request = ++inspectorPhotoChange;
  event.currentTarget.value = "";
  if (!file || !key) return;
  const isCurrent = () => request === inspectorPhotoChange && photoKey() === key;
  try {
    if (!["image/png","image/jpeg"].includes(file.type) || !file.size || file.size > 3 * 1024 * 1024)
      throw Error("Choose a PNG or JPEG under 3 MB.");
    const buffer = await file.arrayBuffer();
    const dimensions = inspectorPhotoDimensions(buffer,file.type);
    if (!dimensions || dimensions.some(size => size < 1 || size > 4096) || dimensions[0] * dimensions[1] > 8_000_000)
      throw Error("This photo is invalid or too large. Choose a smaller PNG or JPEG.");
    if (!isCurrent()) return;
    if (typeof createImageBitmap !== "function") throw Error("This browser cannot prepare the photo.");
    let bitmap;
    try { bitmap = await createImageBitmap(new Blob([buffer],{type:file.type})); }
    catch { throw Error("This photo could not be read. Try another PNG or JPEG."); }
    let png;
    try {
      const canvas = document.createElement("canvas");
      canvas.width = canvas.height = 128;
      const size = Math.min(bitmap.width,bitmap.height);
      canvas.getContext("2d").drawImage(bitmap,(bitmap.width-size)/2,(bitmap.height-size)/2,size,size,0,0,128,128);
      png = canvas.toDataURL("image/png").slice("data:image/png;base64,".length);
    } finally { bitmap.close(); }
    if (!isCurrent()) return;
    try { localStorage.setItem(key,png); }
    catch { throw Error("This browser could not save the photo."); }
    drawBotInspectorPhoto(key);
    reportInspectorPhoto("Photo saved in this browser.");
  } catch (error) {
    if (isCurrent()) reportInspectorPhoto(error.message);
  }
};
$("bot-inspector-photo-remove").onclick = () => {
  const key = photoKey();
  if (!key) return;
  ++inspectorPhotoChange;
  try { localStorage.removeItem(key); }
  catch { reportInspectorPhoto("This browser could not remove the photo."); return; }
  drawBotInspectorPhoto(key);
  reportInspectorPhoto("Photo removed.");
  $("bot-inspector-photo-change").focus({preventScroll:true});
};
window.addEventListener("storage", event => {
  if (event.key && event.key === photoKey()) drawBotInspectorPhoto(event.key);
});
function renderBotInspector() {
  if (!selected || botInspector.hidden) return;
  if (inspectorPhotoKey !== photoKey()) {
    ++inspectorPhotoChange;
    reportInspectorPhoto("");
    drawBotInspectorPhoto(photoKey());
  }
  $("bot-inspector-name").textContent = selected;
  $("bot-inspector-initial").textContent = selected[0]?.toUpperCase() || "L";
  const channels = $("bot-inspector-channels"), bot = botProfiles.find(item => item.name === selected);
  if (!channels.contains(document.activeElement)) {
    channels.replaceChildren();
    for (const [id,label] of Object.entries(inspectorChannels)) {
      const row = document.createElement("li"), button = document.createElement("button"), status = document.createElement("span");
      button.type = "button";
      button.className = "quiet";
      button.textContent = label;
      button.setAttribute("aria-label","Set up " + label);
      status.textContent = bot ? (bot[id] ? "Configured" : "Not configured") : "Unavailable";
      button.onclick = () => { showPlatform(id); navigate("channels",true,false,button); };
      row.append(button,status);
      channels.append(row);
    }
  }
  renderBotInspectorChatActivity();
}
const inspectorWhatsAppStates = {
  waiting:["Waiting for reply window","Until"],
  queued:["Reply queued","Queued since"],
  follow_up:["Follow-up window open","Until"],
  owner_replied:["Owner reply observed","Observed"],
  reply_attempted:["Bot reply attempted","Attempted"],
  observed:["Message observed","Observed"]
};
function stopInspectorWhatsApp() {
  clearTimeout(whatsappInspectorTimer);
  whatsappInspectorTimer = null;
  whatsappInspectorRequest?.abort();
  whatsappInspectorRequest = null;
}
function refreshInspectorWhatsApp() {
  stopInspectorWhatsApp();
  const name = selected;
  const section = $("bot-inspector-whatsapp"), list = $("bot-inspector-whatsapp-list");
  const status = $("bot-inspector-whatsapp-status");
  const enabled = name && botProfiles.some(bot => bot.name === name && bot.whatsapp);
  section.hidden = !enabled;
  if (!enabled || panel !== "chat" || botInspector.hidden || document.hidden) return;
  list.replaceChildren();
  list.hidden = true;
  status.textContent = "Checking recent sessions…";
  void poll();
  async function poll() {
    if (name !== selected || panel !== "chat" || botInspector.hidden || document.hidden) return;
    const request = new AbortController();
    whatsappInspectorRequest = request;
    const timeout = setTimeout(() => request.abort(),8000);
    const isCurrent = () => whatsappInspectorRequest === request && selected === name &&
      panel === "chat" && !botInspector.hidden && !document.hidden;
    try {
      const data = await api("chat/whatsapp-activity",{name},request.signal);
      if (!isCurrent()) return;
      section.hidden = !data.enabled;
      list.replaceChildren();
      for (const session of data.sessions.slice(0,5)) {
        if (!/^\d{4}$/.test(session.contact_suffix) || !Object.hasOwn(inspectorWhatsAppStates,session.state)) continue;
        const date = new Date(session.at * 1000);
        if (!Number.isFinite(date.getTime())) continue;
        const [label,prefix] = inspectorWhatsAppStates[session.state];
        const row = document.createElement("li"), contact = document.createElement("strong");
        const detail = document.createElement("span"), stamp = document.createElement("time");
        contact.textContent = "•••• " + session.contact_suffix;
        stamp.dateTime = date.toISOString();
        stamp.textContent = prefix + " " + date.toLocaleString();
        detail.append(label," · ",stamp);
        row.append(contact,detail);
        list.append(row);
      }
      list.hidden = !list.childElementCount;
      status.textContent = list.hidden ? "No recent sessions." : "";
    } catch {
      if (isCurrent()) {
        list.replaceChildren();
        list.hidden = true;
        status.textContent = "WhatsApp activity unavailable.";
      }
    } finally {
      clearTimeout(timeout);
      if (isCurrent()) {
        whatsappInspectorRequest = null;
        whatsappInspectorTimer = setTimeout(poll,15000);
      }
    }
  }
}
document.addEventListener("visibilitychange", () => {
  if (document.hidden) stopInspectorWhatsApp();
  else if (panel === "chat" && !botInspector.hidden) refreshInspectorWhatsApp();
});
function renderBotInspectorChatActivity() {
  if (!selected || botInspector.hidden) return;
  const session = botChat(selected);
  const count = session.threads.reduce((sum,thread) => sum + thread.turns.filter(turn => turn[1].trim()).length,0);
  const pending = session.threads.some(thread => thread.pending);
  const bot = botProfiles.find(item => item.name === selected);
  $("bot-inspector-ready").textContent = pending ? "Reply in progress"
    : !bot?.model || providerKeyMissing ? "Model setup needed"
    : providerUnlockMode === "manual" || currentThread(selected).accessFailed
      ? "Provider access needed" : "Model configured";
  $("bot-inspector-chat-activity").textContent = (count ? count + (count === 1 ? " assistant reply" : " assistant replies") + " in this tab."
    : "No assistant replies in this browser tab yet.") + (pending ? " Waiting for a reply." : "");
}
async function refreshBotInspectorTasks() {
  if (!selected || botInspector.hidden) return;
  const name = selected, epoch = ++inspectorTaskEpoch;
  const current = () => selected === name && !botInspector.hidden && epoch === inspectorTaskEpoch;
  const list = $("bot-inspector-tasks"), status = $("bot-inspector-task-status");
  list.hidden = true;
  list.replaceChildren();
  status.textContent = "Checking recent tasks…";
  try {
    const {jobs} = await api("chat/jobs",{name});
    if (!current()) return;
    const latest = jobs.filter(job => Number.isSafeInteger(job.id) && Object.hasOwn(inspectorTaskStates,job.state))
      .sort((a,b) => b.id-a.id).slice(0,3);
    for (const job of latest) {
      const item = document.createElement("li");
      const title = document.createElement("strong"), meta = document.createElement("span");
      const firstLine = typeof job.task === "string" ? job.task.split(/[\r\n]+/).find(line => line.trim())?.trim() : "";
      const titleChars = Array.from(firstLine || "");
      title.textContent = titleChars.length ? titleChars.slice(0,96).join("") + (titleChars.length > 96 ? "…" : "")
        : (job.mode === "consult" ? "Consult " : "Task ") + "#" + job.id;
      meta.textContent = inspectorTaskStates[job.state];
      item.append(title,meta);
      if (Number.isSafeInteger(job.run_at) && job.run_at > 0) {
        const date = new Date(job.run_at * 1000);
        if (Number.isFinite(date.getTime())) {
          const time = document.createElement("time");
          time.dateTime = date.toISOString();
          time.textContent = "Scheduled for " + date.toLocaleString();
          meta.append(" · ",time);
        }
      }
      list.append(item);
    }
    list.hidden = !latest.length;
    status.textContent = latest.length ? "" : "No recent tasks for this profile.";
  } catch {
    if (current()) status.textContent = "Task activity unavailable.";
  }
}

if (ownerAccounts) ownerEntry().catch(error=>{
  $("owner-entry").hidden = false;
  $("owner-form").hidden = true;
  $("owner-status").textContent = error.message;
});
else if (accessProxy || token) list().catch(e => status(e.message, true));
else status("Open the private URL printed by lauren portal. If it expired, restart the portal.", true);
