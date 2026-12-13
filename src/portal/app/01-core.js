"use strict";
const $ = id => document.getElementById(id);
const themeStorage = "laurenTheme";
const themeToggle = $("theme-toggle");
function applyTheme(mode) {
  const light = mode === "light";
  document.documentElement.dataset.theme = light ? "light" : "dark";
  themeToggle.setAttribute("aria-pressed",String(light));
  themeToggle.setAttribute("aria-label",light ? "Switch to dark mode" : "Switch to light mode");
  themeToggle.querySelector(".theme-label").textContent = light ? "Dark mode" : "Light mode";
  $("appearance-theme").value = light ? "light" : "dark";
}
let preferredTheme = "dark";
try { preferredTheme = localStorage.getItem(themeStorage) || "dark"; } catch {}
applyTheme(preferredTheme);
function saveTheme(value) {
  const mode = value === "light" ? "light" : "dark";
  applyTheme(mode);
  try { localStorage.setItem(themeStorage,mode); } catch {}
}
themeToggle.onclick = () => saveTheme(document.documentElement.dataset.theme === "light" ? "dark" : "light");
const appearanceStorage = "laurenAppearanceV1";
const fontChoices = {
  system: 'system-ui,-apple-system,"Segoe UI",sans-serif',
  sans: 'Arial,sans-serif',
  serif: 'Georgia,serif',
  mono: 'ui-monospace,monospace'
};
const textSizes = new Set(["small","normal","medium","large","x-large"]);
const defaultAppearance = {font:"system",size:"normal",custom:""};
function fontName(value) {
  return typeof value === "string" && value.length <= 64 && /^[\p{L}\p{M}\p{N} ._()'\-]+$/u.test(value) && value.trim().length > 0;
}
function cleanAppearance(value) {
  const font = value?.font === "custom" && fontName(value?.custom) ? "custom"
    : Object.hasOwn(fontChoices,value?.font) ? value.font : "system";
  return {font,size:textSizes.has(value?.size) ? value.size : "normal",custom:font === "custom" ? value.custom.trim() : ""};
}
let appearance = defaultAppearance;
try { appearance = cleanAppearance(JSON.parse(localStorage.getItem(appearanceStorage))); } catch {}
function applyAppearance(value) {
  const root = document.documentElement;
  root.dataset.textSize = value.size;
  if (value.font === "system") root.style.removeProperty("--ui-font-family");
  else root.style.setProperty("--ui-font-family",value.font === "custom"
    ? '"' + value.custom + '",' + fontChoices.system : fontChoices[value.font]);
}
function syncAppearanceForm() {
  $("appearance-font").value = appearance.font;
  $("appearance-size").value = appearance.size;
  $("appearance-custom").value = appearance.custom;
  $("appearance-custom-field").hidden = appearance.font !== "custom";
  previewAppearance();
}
function saveAppearance(value,text) {
  appearance = value;
  applyAppearance(value);
  syncAppearanceForm();
  try {
    localStorage.setItem(appearanceStorage,JSON.stringify(value));
    $("appearance-status").textContent = text;
  } catch {
    $("appearance-status").textContent = "Applied for this tab. Browser storage is unavailable.";
  }
}
applyAppearance(appearance);
syncAppearanceForm();
let savedSystemOne = null;
// The preview follows the form before it is saved; the page itself changes on Save.
function previewAppearance() {
  const preview = document.querySelector(".appearance-preview");
  const font = $("appearance-font").value, custom = $("appearance-custom").value.trim();
  preview.dataset.size = $("appearance-size").value;
  if (font === "custom" && fontName(custom))
    preview.style.setProperty("font-family",'"' + custom + '",' + fontChoices.system);
  else if (Object.hasOwn(fontChoices,font) && font !== "system") preview.style.setProperty("font-family",fontChoices[font]);
  else preview.style.removeProperty("font-family");
}
$("appearance-font").onchange = () => {
  $("appearance-custom-field").hidden = $("appearance-font").value !== "custom";
};
$("appearance-form").addEventListener("input",previewAppearance);
$("appearance-form").addEventListener("change",previewAppearance);
// Leaving a settings page drops edits that were never saved, so the page
// shows the saved values again the next time it opens.
function resetSettingsDrafts(page) {
  if (page === "appearance") {
    syncAppearanceForm();
    $("appearance-theme").value = document.documentElement.dataset.theme === "light" ? "light" : "dark";
    $("appearance-status").textContent = "";
    previewAppearance();
  }
  if (page === "voice") window.laurenVoice?.revert?.();
  if (page === "advanced") renderSystemOne(savedSystemOne);
}
$("appearance-form").onsubmit = event => {
  event.preventDefault();
  const font = $("appearance-font").value, size = $("appearance-size").value, custom = $("appearance-custom").value.trim();
  if (font === "custom" && !fontName(custom)) {
    $("appearance-status").textContent = "Enter the name of an installed font, up to 64 characters.";
    $("appearance-custom").focus();
    return;
  }
  saveTheme($("appearance-theme").value);
  saveAppearance(cleanAppearance({font,size,custom}),"Appearance saved in this browser.");
};
$("appearance-reset").onclick = () => {
  saveTheme("dark");
  saveAppearance(defaultAppearance,"Default appearance restored.");
};
const accessProxy = document.documentElement.dataset.accessProxy === "true";
const ownerAccounts = document.documentElement.dataset.ownerAccounts === "true";
const fragment = location.hash.slice(1);
const freshToken = /^[a-f0-9]{64}$/.test(fragment) ? fragment : null;
let setupClaim = ownerAccounts && /^claim=[a-f0-9]{64}$/.test(fragment) ? fragment.slice(6) : "";
let token = accessProxy ? null : freshToken;
try {
  if (accessProxy) sessionStorage.removeItem("laurenPortal");
  else if (freshToken) sessionStorage.setItem("laurenPortal", freshToken);
  else token = sessionStorage.getItem("laurenPortal");
} catch { /* The initial token still works when browser storage is unavailable. */ }
if (freshToken || setupClaim) history.replaceState(null, "", "/");
function portalHeaders() {
  const headers = {"Content-Type":"application/json"};
  if (token && !accessProxy) headers.Authorization = "Bearer " + token;
  return headers;
}
const pages = {
  overview:["Workspace","Overview","Model, Vault, and channel status."],
  chat:["Workspace","Chat","Open a conversation."],
  tasks:["Workspace","Tasks","Work in progress and scheduled runs."],
  notes:["Workspace","Notes","Private Markdown notes."],
  files:["Workspace","Files","Browse and preview files shared with this profile."],
  terminal:["Workspace","Terminal","Manage this host with the owner’s private console."],
  memory:["Settings","Memory & knowledge","Manage the local references this profile can use in chat."],
  model:["Settings","Model","Provider, model, and fallbacks."],
  persona:["Settings","Persona","Control the identity and behavior files for this profile."],
  vault:["Settings","Vault","Save encrypted provider and messaging credentials."],
  channels:["Settings","Channels","Messaging platforms and allowlists."],
  voice:["Settings","Voice","Connect a speech service for optional Live Mode."],
  webhook:["Settings","Webhook","Manage signed agent messages for this profile."],
  mcp:["Settings","MCP servers","Configure tools from MCP servers for the active profile."],
  gateway:["Settings","Gateway","Start, stop, or restart messaging without leaving the dashboard."],
  advanced:["Settings","Tools & handoff","See configured tools and control which profiles may receive handoffs."],
  appearance:["Settings","Appearance","Theme, fonts, and text size."],
  "data-control":["Settings","Data Control","Manage chat history and portable backups."],
  account:["Settings","Account","Manage sign-in and security."],
  "users-groups":["Settings","Users and Groups","Manage members and profile permissions."]
};
const settingsGroups = {
  model:"configurations",persona:"configurations",vault:"configurations",memory:"configurations",
  channels:"operations",gateway:"operations",webhook:"operations",voice:"operations",advanced:"operations",mcp:"operations",
  appearance:"appearance","data-control":"data",account:"account","users-groups":"team"
};
const settingsDialog = $("settings-modal");
let settingsOpener = null, lastSettingsPage = "model";
function showSettingsNav(view) {
  const group = settingsGroups[view];
  const nav = $("settings-nav");
  for (const category of nav.querySelectorAll("[data-settings-group]")) {
    category.setAttribute("aria-pressed",String(category.dataset.settingsGroup === group));
  }
  for (const list of nav.querySelectorAll("[data-settings-pages]")) {
    list.hidden = list.dataset.settingsPages !== group;
    for (const button of list.querySelectorAll("[data-panel]")) {
      if (button.dataset.panel === view) {
        button.setAttribute("aria-current","page");
        if (!list.hidden) button.scrollIntoView({block:"nearest",inline:"nearest"});
      } else button.removeAttribute("aria-current");
    }
  }
}

const settingsAliases = {
  model:"llm routing provider fallback catalog",vault:"credentials key secret token passphrase",
  memory:"brain map brainmap graph knowledge facts assumptions references index",
  persona:"soul rules identity instructions",gateway:"start stop restart messaging runtime daemon",
  webhook:"signed agent hmac port endpoint",voice:"speech live mode tts stt microphone",
  account:"password login mfa 2fa totp passkey sign in security",channels:"slack telegram whatsapp discord",
  "users-groups":"team member permissions access",advanced:"skills tools automation handoff peers system one decision",
  mcp:"tools integration servers oauth",
  appearance:"theme dark light font size text", "data-control":"history backup import export privacy temporary archive"
};
function renderSettingsMatches() {
  const terms=$("settings-query").value.trim().toLocaleLowerCase().split(/\s+/).filter(Boolean);
  const results=$("settings-matches");
  results.replaceChildren();
  for(const [id,[group,title,description]] of Object.entries(pages)){
    if(!terms.length || group!=="Settings" || (id==="users-groups" && !teamEnabled))continue;
    const haystack=[title,description,settingsAliases[id]||""].join(" ").toLocaleLowerCase();
    if(!terms.every(term=>haystack.includes(term)))continue;
    const row=document.createElement("li"), button=document.createElement("button");
    button.type="button";button.textContent=title;button.dataset.panel=id;
    row.append(button);results.append(row);
  }
  results.hidden=!results.childElementCount;
  $("settings-no-matches").hidden=!terms.length || !results.hidden;
}
$("settings-query").addEventListener("input",renderSettingsMatches);
$("settings-query").addEventListener("keydown",event => {
  if (event.key !== "Enter") return;
  event.preventDefault();
  $("settings-matches").querySelector("button")?.click();
});
// Each category reopens on the page last used inside it.
const lastGroupPage = {};

function routeFromHash() {
  const value = location.hash.slice(1);
  if (value === "settings") return "model";
  if (value === "apps") return "channels";
  if (value === "prepared" || value === "task-drafts") return "tasks";
  return Object.hasOwn(pages,value) ? value : "overview";
}
let selected = "", revision = "", panel = routeFromHash(), providers = {}, timer = null, qrUrl = "", dirty = false;
let workspacePanel = settingsGroups[panel] ? "overview" : panel;
const profile = $("profile");
let profileRequest = 0, pairing = null, loadedProvider = "", fallbackDirty = false;
let referenceEpoch = 0, activeVault = false, botProfiles = [], providerKeyMissing = false;
let providerUnlockMode = "ready", providerCanRemember = false, providerRemembered = false, tasksRemembered = false, chatSessionActive = false;
let telegramManager = false, telegramLinked = "", telegramSavedEnabled = false, telegramOwner = null;
let telegramFlow = null, telegramTimer = null;
const chats = new Map();
let taskEpoch = 0, taskTimer = null, handoffEpoch = 0, preparedEpoch = 0, historyScope = "";
let referencePage = 1, referenceFilter = {query:"",kind:""}, platform = "telegram";
let taskView = ["#prepared","#task-drafts"].includes(location.hash) ? "drafts" : "runs", overviewEpoch = 0, lastTaskLaunch = null;
function status(text, isError = false) {
  const node = $("status");
  node.textContent = text;
  node.classList.toggle("error", isError);
}
async function api(route, body = {}, signal) {
  const response = await fetch("/api/" + route, {
    method: "POST", cache: "no-store", signal,
    headers: portalHeaders(),
    body: JSON.stringify(body)
  });
  if (response.headers.get("content-type") === "image/svg+xml") {
    return {img: await response.blob(), seconds: response.headers.get("x-qr-seconds")};
  }
  const data = await response.json();
  if (!response.ok) {
    if (ownerAccounts && data.code === "owner_session_required") goToOwnerLogin();
    const error = Error(data.error || "Settings request failed.");
    error.status = response.status;
    error.code = data.code;
    throw error;
  }
  return data;
}
async function streamChat(body, update, signal, complete, activity) {
  const timeout = AbortSignal.timeout(72000);
  const response = await fetch("/api/chat/stream",{
    method:"POST",cache:"no-store",signal:signal ? AbortSignal.any([signal,timeout]) : timeout,
    headers:portalHeaders(),
    body:JSON.stringify(body)
  });
  if (!response.ok) {
    const failure = await response.json();
    if (ownerAccounts && failure.code === "owner_session_required") goToOwnerLogin();
    throw Error(failure.error || "Chat request failed.");
  }
  const reader = response.body.getReader(), decoder = new TextDecoder();
  let buffered = "", text = "", done = false, usage = null, review = null, memorySources = null, noteSources = null;
  try {
    while (true) {
      const packet = await reader.read();
      if (packet.done) break;
      buffered += decoder.decode(packet.value,{stream:true});
      let end;
      while ((end=buffered.indexOf("\n")) !== -1) {
        const line = JSON.parse(buffered.slice(0,end));
        buffered = buffered.slice(end+1);
        if (line.error) throw Error(line.error);
        if (line.done) { done=true; usage=line.usage; review=line.review; memorySources=line.memory_sources; noteSources=line.note_sources; break; }
        if(line.activity?.id==="decision-check" &&
          ["running","complete","failed"].includes(line.activity.state)) {
          activity?.(line.activity.state);
          continue;
        }
        if (typeof line.delta !== "string") throw Error("Invalid chat stream.");
        text += line.delta;
        update(text);
      }
      if (done) break;
      if (buffered.length > 2_100_000) throw Error("Chat response is too large.");
    }
  } finally {
    await reader.cancel().catch(()=>{});
    reader.releaseLock();
  }
  if (!done || !text.trim()) throw Error("The response ended before a complete reply arrived.");
  complete?.(usage,review,memorySources,noteSources);
  return text;
}
function stopPreview() {
  if (qrUrl) URL.revokeObjectURL(qrUrl);
  qrUrl = "";
  $("qr").removeAttribute("src");
  $("qr").hidden = true;
}
// A note the File Explorer asked Notes to open next.
let ownerNotePending = null;
function showPanel(view) {
  if (view !== "chat") stopInspectorWhatsApp();
  if (view !== "chat") window.laurenChatWorkspace?.close();
  const settingsGroup = settingsGroups[view];
  const previousWorkspace = workspacePanel;
  const previousPanel = panel;
  if (view !== "channels") stopPreview();
  if (view !== panel) resetSettingsDrafts(panel);
  panel = view;
  if (!settingsGroup) workspacePanel = view;
  document.body.dataset.workspaceView = workspacePanel;
  if (workspacePanel !== "chat" && !settingsGroup && previousWorkspace !== workspacePanel) {
    closeSlashPicker();
    window.laurenVoice?.stop();
    $("chat-options").open = false;
    if (!wideChat.matches) setChatSidebar(false);
    if (!inlineBotInspector.matches) setBotInspector(false);
    handoffEpoch++;
  }
  if (view !== "data-control") {
    window.laurenArchive?.clear();
    clearProfileImport();
  }
  if (view !== "tasks") {
    preparedEpoch++;
    clearTimeout(taskTimer);
    taskEpoch++;
    taskWorkspace?.clear();
  }
  if (view !== "notes") ownerNotes?.clear();
  if (view !== "files") ownerFiles?.clear();
  if (view !== "terminal") ownerTerminal?.clear();
  if (view !== "gateway") closeGatewayUnlock();
  if (view !== "vault") {
    $("secret").reset();
    $("credential-check").reset();
    $("chat-access-form").reset();
    $("chat-access-status").textContent = "";
    $("credential-rows").replaceChildren();
  }
  const [,title,description] = pages[view];
  const [workspaceGroup,workspaceTitle,workspaceDescription] = pages[workspacePanel];
  if (settingsGroup) {
    lastSettingsPage = view;
    lastGroupPage[settingsGroup] = view;
    showSettingsNav(view);
    $("settings-page-title").textContent = title;
    $("settings-page-description").textContent = description;
    if (view !== previousPanel) status("");
    if (!settingsDialog.open) {
      status("");
      $("settings-feedback").append($("status"));
      settingsDialog.showModal();
      $("settings-title").focus({preventScroll:true});
    }
  } else if (settingsDialog.open) {
    status("");
    document.querySelector("#main > .page-heading").after($("status"));
    $("settings-query").value="";
    renderSettingsMatches();
    settingsDialog.close();
  }
  $("page-group").textContent = workspaceGroup;
  $("page-title").textContent = workspaceTitle;
  $("page-description").textContent = workspaceDescription;
  if (!settingsGroup) $("page-help").open = false;
  $("breadcrumb").textContent = workspaceTitle;
  document.title = (settingsGroup ? title + " · Settings" : workspaceTitle) + " · Lauren";
  for (const block of document.querySelectorAll("[data-view]")) {
    block.hidden = block.dataset.view !== (settingsDialog.contains(block) ? view : workspacePanel);
  }
  for (const button of $("sections").querySelectorAll("button[data-panel]")) {
    const current = settingsGroup ? button.dataset.panel === "settings" : button.dataset.panel === workspacePanel;
    if (current) button.setAttribute("aria-current","page");
    else button.removeAttribute("aria-current");
  }
  $("save").hidden = !["model","persona","channels","advanced"].includes(view);
  $("provider-section").hidden = view !== "model";
  $("model-setup").hidden = view !== "model";
  renderPairing();
  if (view === "memory" && selected) {
    openStudio();
  }
  if (view === "vault" && selected) loadCredentials("");
  if (view === "gateway" && selected) gatewayAction("status");
  if (view === "webhook" && selected) void webhookAction("status");
  if (view === "mcp" && selected) {
    if (previousPanel !== "mcp" || mcpSnapshot?.name !== selected) void loadMcpSettings();
  } else if (previousPanel === "mcp") clearMcpSettings();
  if (view === "overview" && selected) refreshOverview();
  if (view === "data-control" && selected) {
    if (previousPanel !== "data-control") $("chat-data-status").textContent = "";
    $("chat-private-history").checked = !botChat(selected).keep;
    window.laurenArchive?.sync();
  }
  if (view === "account") {
    $("account-mode").textContent = ownerAccounts ? "Lauren owner session active."
      : accessProxy ? "Using the deployment’s external sign-in. Lauren accounts are not enabled here."
      : "Using the local private session. Lauren owner login isn’t enabled here.";
    $("account-owner-guide").hidden = ownerAccounts;
    $("account-owner-next").hidden = !ownerAccounts;
    if (ownerAccounts) refreshAccountSecurity();
  } else clearAccountSecrets();
  if (view === "users-groups") void loadTeamSettings();
  if (view === "tasks" && selected) showTaskView(taskView);
  if (view === "notes" && selected && ownerAccounts) {
    ownerNotes?.open(selected, ownerNotePending);
    ownerNotePending = null;
  }
  if (view === "files" && selected && ownerAccounts) ownerFiles?.open(selected);
  if (view === "terminal" && selected && ownerAccounts) void ownerTerminal?.check();
  if (view === "chat" && selected) {
    renderBotInspector();
    refreshInspectorWhatsApp();
    if (!$("chat-inspector").hidden) void refreshBotInspectorTasks();
    if (!$("activity-panel").hidden) refreshHandoffs();
    else {
      const transcript = $("chat-transcript");
      transcript.scrollTop = transcript.scrollHeight;
    }
  }
}
