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
const mcpForm = $("mcp-form");
const mcpFields = mcpForm.elements;
const mcpHeaders = $("mcp-headers"), mcpOauth = $("mcp-oauth");
const mcpOauthDraft = "lauren.mcp.oauth.draft.v1";
const mcpOauthCallback = location.origin + "/oauth/mcp/callback";
const mcpOauthUrls = ["resource_metadata","issuer","authorization","token_endpoint"];
$("mcp-oauth-callback").value = mcpOauthCallback;
const mcpTestDialog = $("mcp-test-dialog");
const mcpTestForm = $("mcp-test-form");
let mcpEpoch = 0, mcpSnapshot = null, mcpBusy = false, mcpTesting = false, mcpTestTarget = null;

function mcpStatus(message, isError = false) {
  const node = $("mcp-status");
  node.textContent = message;
  node.classList.toggle("error", isError);
}
function closeMcpForm() {
  mcpForm.reset();
  $("mcp-oauth-callback").value = mcpOauthCallback;
  mcpHeaders.replaceChildren();
  mcpForm.hidden = true;
  syncMcpCredentialFields();
}
function clearMcpSettings() {
  mcpEpoch++;
  mcpSnapshot = null;
  closeMcpForm();
  closeMcpTest();
  $("mcp-add").disabled = true;
  $("mcp-reload").hidden = true;
  $("mcp-list").replaceChildren();
  mcpStatus("");
}
function syncMcpCredentialFields() {
  const oauth = mcpFields.auth.value === "oauth";
  const bearer = mcpFields.auth.value === "bearer";
  mcpOauth.hidden = mcpOauth.disabled = !oauth;
  $("mcp-custom-headers").hidden = oauth;
  $("mcp-custom-headers").disabled = oauth;
  $("mcp-save").textContent = oauth ? "Continue to authorize" : "Save MCP server";
  $("mcp-bearer").hidden = !bearer;
  mcpFields.token.disabled = !bearer;
  mcpFields.token.required = bearer;
  if (!bearer) mcpFields.token.value = "";
  const needsVault = !oauth && (bearer || mcpHeaders.children.length > 0);
  $("mcp-vault").hidden = !needsVault;
  mcpFields.passphrase.disabled = !needsVault;
  mcpFields.passphrase.required = needsVault;
  const vaultConfigured = mcpSnapshot?.vault_configured ?? activeVault;
  $("mcp-confirm").hidden = !needsVault || vaultConfigured;
  mcpFields.confirm.disabled = !needsVault || vaultConfigured;
  mcpFields.confirm.required = needsVault && !vaultConfigured;
  if (!needsVault) mcpFields.passphrase.value = "";
  if (!needsVault || vaultConfigured) mcpFields.confirm.value = "";
  $("mcp-add-header").disabled = mcpHeaders.children.length >= 8;
}
function addMcpHeader(moveFocus = true) {
  if (mcpFields.auth.value === "oauth" || mcpHeaders.children.length >= 8) return;
  const row = document.createElement("div");
  row.className = "mcp-header-row";
  function field(label, type, placeholder, maximum, key) {
    const wrapper = document.createElement("label"), input = document.createElement("input");
    wrapper.append(label, input);
    input.type = type;
    input.placeholder = placeholder;
    input.maxLength = maximum;
    input.required = true;
    input.autocomplete = "off";
    input.spellcheck = false;
    input.dataset.mcpHeader = key;
    row.append(wrapper);
    return input;
  }
  const name = field("Header name", "text", "X-API-Key", 64, "name");
  name.setAttribute("autocapitalize","off");
  const value = field("Header value", "password", "", 4096, "value");
  const remove = document.createElement("button");
  remove.type = "button";
  remove.className = "quiet";
  remove.textContent = "Remove header";
  remove.onclick = () => {
    value.value = "";
    row.remove();
    if (mcpFields.auth.value === "header" && !mcpHeaders.children.length) mcpFields.auth.value = "none";
    syncMcpCredentialFields();
    $("mcp-add-header").focus();
  };
  row.append(remove);
  mcpHeaders.append(row);
  syncMcpCredentialFields();
  if (moveFocus) name.focus();
}
function closeMcpTest() {
  const target = mcpTestTarget;
  mcpTestTarget = null;
  mcpTestForm.reset();
  if (mcpTestDialog.open) {
    mcpTestDialog.close();
    target?.button.focus();
  }
}
$("mcp-test-cancel").onclick = closeMcpTest;
mcpTestDialog.addEventListener("cancel", event=>{
  event.preventDefault();
  event.stopPropagation();
  closeMcpTest();
});
mcpTestForm.onsubmit = event=>{
  event.preventDefault();
  const target = mcpTestTarget, passphrase = mcpTestForm.elements.passphrase.value;
  closeMcpTest();
  if (target) void runMcpTest(target,passphrase);
};
async function runMcpTest({name,revision:rev,id,epoch,button}, passphrase = "") {
  if (mcpBusy || mcpTesting || mcpEpoch !== epoch || selected !== name || panel !== "mcp") return;
  mcpTesting = true;
  button.disabled = true;
  mcpStatus("Testing MCP connection…");
  try {
    const result = await api("mcp/test",{name,revision:rev,id,passphrase},AbortSignal.timeout(35000));
    if (mcpEpoch !== epoch || selected !== name || panel !== "mcp") return;
    if (result.connected !== true) throw Error("Connection not verified.");
    mcpStatus("MCP handshake succeeded. No tools were run.");
  } catch (error) {
    if (mcpEpoch !== epoch || selected !== name || panel !== "mcp") return;
    if (error.status === 409) {
      $("mcp-reload").hidden = false;
      mcpStatus("The saved settings changed. Reload before testing again.", true);
    } else {
      mcpStatus("MCP handshake failed. Check the endpoint, authentication, and Vault passphrase if required.", true);
    }
  } finally {
    mcpTesting = false;
    button.disabled = false;
  }
}
function renderMcpSettings(result) {
  mcpSnapshot = result;
  const list = $("mcp-list");
  list.replaceChildren();
  for (const server of result.servers) {
    const item = document.createElement("li"), name = document.createElement("strong");
    const detail = document.createElement("p"), tools = document.createElement("p");
    name.textContent = server.id;
    detail.textContent = server.transport === "stdio" ? "Local stdio · Configured by the host operator"
      : server.endpoint + (server.transport === "legacy_sse" ? " · Legacy HTTP + SSE" : " · Streamable HTTP");
    tools.textContent = "Allowed tools: " + server.tools.join(", ");
    item.append(name, detail, tools);
    const refs = Object.entries(server.header_env || {}).map(([header,ref])=>header + ": " + ref);
    if (server.token_env) refs.unshift("Bearer: " + server.token_env);
    if (refs.length) {
      const credentials = document.createElement("p");
      credentials.textContent = "Credential references: " + refs.join(", ");
      item.append(credentials);
    }
    const test = document.createElement("button");
    test.type = "button";
    test.className = "quiet";
    test.textContent = "Test connection";
    test.setAttribute("aria-label","Test connection: " + server.id);
    test.onclick = () => {
      if (mcpBusy || mcpTesting || !mcpSnapshot || mcpSnapshot !== result) return;
      const target = {name:result.name,revision:result.revision,id:server.id,epoch:mcpEpoch,button:test};
      if (!(result.vault_configured && refs.length)) {
        void runMcpTest(target);
        return;
      }
      mcpTestTarget = target;
      mcpTestForm.reset();
      $("mcp-test-summary").textContent = "Unlock credentials for " + server.id + ". This does not run any tools.";
      mcpTestDialog.showModal();
      mcpTestForm.elements.passphrase.focus();
    };
    if (server.transport !== "stdio") item.append(test);
    list.append(item);
  }
  $("mcp-add").disabled = result.servers.length >= 8;
  if (!result.servers.length) mcpStatus("No MCP servers configured for this profile.");
}
async function loadMcpSettings() {
  clearMcpSettings();
  const name = selected, epoch = mcpEpoch;
  $("mcp-profile").textContent = "Profile: " + name;
  mcpStatus("Loading MCP server settings…");
  try {
    const result = await api("mcp/list", {name}, AbortSignal.timeout(10000));
    if (mcpEpoch !== epoch || selected !== name || panel !== "mcp" || result.name !== name) return;
    mcpStatus("");
    renderMcpSettings(result);
  } catch {
    if (mcpEpoch !== epoch || selected !== name || panel !== "mcp") return;
    mcpStatus("Could not load MCP settings.", true);
    $("mcp-reload").hidden = false;
  }
}
$("mcp-reload").onclick = loadMcpSettings;
$("mcp-add").onclick = () => {
  closeMcpForm();
  mcpForm.hidden = false;
  mcpStatus("");
  mcpFields.id.focus();
};
$("mcp-cancel").onclick = () => {
  closeMcpForm();
  mcpStatus("");
  $("mcp-add").focus();
};
$("mcp-add-header").onclick = () => addMcpHeader();
mcpFields.auth.onchange = () => {
  if (mcpFields.auth.value === "oauth") {
    for (const input of mcpHeaders.querySelectorAll('[data-mcp-header="value"]')) input.value = "";
    mcpHeaders.replaceChildren();
  }
  if (mcpFields.auth.value === "header" && !mcpHeaders.children.length) addMcpHeader(false);
  syncMcpCredentialFields();
};
mcpForm.onsubmit = async event => {
  event.preventDefault();
  if (mcpBusy || !mcpSnapshot || mcpSnapshot.name !== selected) return;
  const {name,revision:rev} = mcpSnapshot, epoch = mcpEpoch;
  const id = mcpFields.id.value.trim(), endpoint = mcpFields.endpoint.value.trim();
  const tools = [...new Set(mcpFields.tools.value.split(",").map(tool=>tool.trim()).filter(Boolean))];
  const validId = /^[A-Za-z0-9_.-]{1,64}$/;
  const oauth = mcpFields.auth.value === "oauth";
  const headers = oauth ? [] : Array.from(mcpHeaders.children, row => ({
    name:row.querySelector('[data-mcp-header="name"]').value.trim(),
    value:row.querySelector('[data-mcp-header="value"]').value
  }));
  const token = mcpFields.auth.value === "bearer" ? mcpFields.token.value.trim() : "";
  const passphrase = oauth ? "" : mcpFields.passphrase.value, confirm = oauth ? "" : mcpFields.confirm.value;
  if (!validId.test(id) || !tools.length || tools.length > 64 || tools.some(tool=>!validId.test(tool))) {
    mcpStatus("Enter a server ID and 1 to 64 tool names using letters, numbers, dots, dashes, or underscores.", true);
    return;
  }
  if (mcpSnapshot.servers.some(server=>server.id === id)) {
    mcpStatus("This server ID is already configured. Choose another ID.", true);
    return;
  }
  let url;
  try { url = new URL(endpoint); } catch { /* checked below */ }
  if (!url || url.protocol !== "https:" || url.username || url.password || url.search || url.hash) {
    mcpStatus("Enter an HTTPS MCP endpoint without credentials, query parameters, or fragments.", true);
    return;
  }
  if (new Set(headers.map(header=>header.name.toLowerCase())).size !== headers.length) {
    mcpStatus("Each custom header name must be unique.", true);
    return;
  }
  const vaultConfigured = mcpSnapshot.vault_configured ?? activeVault;
  if ((token || headers.length) && (new TextEncoder().encode(passphrase).length < 12 || (!vaultConfigured && passphrase !== confirm))) {
    mcpStatus("Use a Vault passphrase of at least 12 bytes and confirm it if creating Vault.", true);
    return;
  }
  let oauthFields;
  if (oauth) {
    oauthFields = Object.fromEntries([...mcpOauthUrls,"client_id","scope"].map(field=>[field,mcpFields[field].value.trim()]));
    function safeMetadataUrl(raw) {
      try {
        const parsed = new URL(raw);
        return parsed.protocol === "https:" && !parsed.username && !parsed.password && !parsed.search && !parsed.hash;
      } catch { return false; }
    }
    if (!oauthFields.client_id || !mcpOauthUrls.every(field=>safeMetadataUrl(oauthFields[field]))) {
      mcpStatus("Enter a public client ID and valid HTTPS OAuth URLs without credentials, query parameters, or fragments.", true);
      return;
    }
    if (location.protocol !== "https:") {
      mcpStatus("Open Lauren over HTTPS before starting OAuth.", true);
      return;
    }
  }
  const controls = Array.from(mcpForm.querySelectorAll("button,input,select"), el=>[el,el.disabled]);
  mcpBusy = true;
  $("mcp-add").disabled = true;
  controls.forEach(([el])=>el.disabled = true);
  // Clear secrets from the DOM immediately, not only after a successful save.
  mcpFields.token.value = mcpFields.passphrase.value = mcpFields.confirm.value = "";
  for (const input of mcpHeaders.querySelectorAll('[data-mcp-header="value"]')) input.value = "";
  mcpStatus(oauth ? "Starting OAuth…" : "Saving MCP server settings…");
  try {
    if (oauth) {
      if (mcpFields.transport.value !== "http") {
        mcpStatus("OAuth is available only with Streamable HTTP.",true);
        return;
      }
      const result = await api("mcp/oauth/begin",{name,revision:rev,id,endpoint,tools,...oauthFields},AbortSignal.timeout(20000));
      if (mcpEpoch !== epoch || selected !== name || panel !== "mcp") return;
      const authorize = new URL(result.authorize_url), expected = new URL(oauthFields.authorization);
      const state = result.state;
      if (authorize.protocol !== "https:" || authorize.origin !== expected.origin || authorize.pathname !== expected.pathname
          || authorize.username || authorize.password || authorize.hash || typeof state !== "string" || !state || state.length > 512
          || authorize.searchParams.getAll("state").length !== 1 || authorize.searchParams.get("state") !== state
          || authorize.searchParams.getAll("redirect_uri").length !== 1
          || authorize.searchParams.get("redirect_uri") !== mcpOauthCallback
          || authorize.searchParams.get("response_type") !== "code"
          || authorize.searchParams.get("code_challenge_method") !== "S256"
          || result.callback_url !== mcpOauthCallback) {
        throw Error("Unexpected OAuth response.");
      }
      sessionStorage.setItem(mcpOauthDraft,JSON.stringify({name,revision:rev,id,endpoint,tools,state,vault_configured:result.vault_configured === true}));
      location.assign(authorize.href);
      return;
    }
    const result = await api("mcp/settings",{name,revision:rev,id,endpoint,tools,token,headers,passphrase,confirm,transport:mcpFields.transport.value},AbortSignal.timeout(20000));
    if (mcpEpoch !== epoch || selected !== name || panel !== "mcp" || result.name !== name) return;
    if (revision === rev && result.revision === result.written_revision) revision = result.revision;
    if (typeof result.vault_configured === "boolean") activeVault = result.vault_configured;
    closeMcpForm();
    renderMcpSettings(result);
    mcpStatus("Settings saved. Test the connection here, and restart a running gateway to load the new server.");
    if (!$("mcp-add").disabled) $("mcp-add").focus();
  } catch (error) {
    if (mcpEpoch !== epoch || selected !== name || panel !== "mcp") return;
    if (error.status === 409) {
      closeMcpForm();
      $("mcp-reload").hidden = false;
      mcpSnapshot = null;
      mcpStatus("The saved settings changed. Reload MCP settings before trying again.", true);
    } else if (oauth) mcpStatus("Could not start OAuth. Check the URL settings, public client ID, callback registration, and that this tab allows session storage.", true);
    else mcpStatus("Could not save. Check the server ID, endpoint, headers, and Vault passphrase, then re-enter credentials and try again.", true);
  } finally {
    mcpBusy = false;
    if (mcpEpoch === epoch) controls.forEach(([el,disabled])=>el.disabled = disabled);
    syncMcpCredentialFields();
    $("mcp-add").disabled = !mcpSnapshot || mcpSnapshot.servers.length >= 8;
  }
};

function updateProviderNote() {
  const provider = providers[profile.elements.provider.value];
  $("provider-url").textContent = provider ? provider.protocol + " · " + provider.base_url : "";
}
async function list(preferred) {
  const result = await api("profiles");
  revision = result.revision;
  $("profiles").replaceChildren();
  botProfiles = result.profiles;
  $("owner-logout").hidden = false;
  for (const item of result.profiles) {
    const button = document.createElement("button");
    button.textContent = item.name;
    button.dataset.name = item.name;
    button.title = item.name;
    button.type = "button";
    button.onclick = async () => {
      if (item.name === selected) { closeProfiles(true); return; }
      if ((dirty || fallbackDirty) && !confirm("Discard unsaved profile changes?")) return;
      const focusWasInside = profilePicker.contains(document.activeElement);
      $("profile-picker-status").textContent = "";
      try {
        await openProfile(item.name);
        closeProfiles(focusWasInside && profilePicker.contains(document.activeElement));
      } catch (e) { $("profile-picker-status").textContent = e.message; }
    };
    $("profiles").append(button);
  }
  historyScope = result.browser_chat_scope;
  let recent;
  try { recent = sessionStorage.getItem("laurenActiveV1:" + historyScope); } catch {}
  await openProfile(preferred || result.profiles.find(bot=>bot.name===recent)?.name || result.profiles[0].name);
  const offerFirstModel = Boolean(result.offer_setup && selected === "personal");
  $("users-groups-link").hidden = !teamEnabled || !ownerAccounts;
  if (offerFirstModel) {
    $("get-started").hidden = false;
    $("overview-setup").hidden = false;
  }
  if (!ownerAccounts && !preferred && result.offer_setup && panel==="overview") {
    try {
      if (sessionStorage.getItem("laurenSetupSeen:"+historyScope)!=="yes") {
        sessionStorage.setItem("laurenSetupSeen:"+historyScope,"yes");
        $("get-started").click();
      }
    } catch { /* The setup button still works without session storage. */ }
  }
}
async function openProfile(name) {
  stopPreview();
  const request = ++profileRequest;
  const result = await api("profile", {name});
  if (request !== profileRequest) return;
  if (selected !== name) {
    $("references-form").reset();
    $("reference-key").hidden = true;
    $("reference-list").replaceChildren();
    closeGatewayUnlock();
    $("secret").reset();
    $("reference-filter").reset();
    $("reference-create").open = false;
    referenceFilter = {query:"",kind:""};
    referencePage = 1;
    for (const settings of document.querySelectorAll("[data-channel-access]")) settings.open = false;
    showPlatform("telegram");
  }
  if (selected !== name || revision !== result.revision) {
    closeChatCommandPanels();
    if (selected && selected !== name) { currentThread(selected).draft = $("chat-form").elements.prompt.value; saveHistory(selected); }
    window.laurenVoice?.stop();
    $("chat-form").reset();
    $("job-form").reset();
    $("schedule-form").reset();
    $("schedule-create").open = false;
    $("schedule-status").textContent = "";
    $("recurring-form").reset();
    $("recurring-create").open = false;
    $("recurring-status").textContent = "";
    $("job-target").hidden = true;
    setTaskFeedback("");
    lastTaskLaunch = null;
  }
  if (selected !== name) {
    telegramFlow = null;
    learningEpoch++;
    correctionUndo = null;
    $("skill-learning-form").reset();
    $("skill-learning-status").textContent = "";
    $("skill-learning-proposal").replaceChildren();
    $("skill-learning-evidence").replaceChildren();
    $("skill-learning-review").hidden = true;
    $("skill-learning-fixtures").hidden = true;
    $("skill-learning-fixtures").reset();
    $("skill-learning-evaluation-status").textContent = "";
    $("skill-learning-versions").hidden = true;
    $("skill-learning-history").replaceChildren();
    clearTimeout(telegramTimer);
    $("telegram-link-passphrase").value = "";
  }
  selected = name;
  activeVault = result.vault;
  providerUnlockMode = result.provider_unlock || (activeVault ? "manual" : "ready");
  providerCanRemember = Boolean(result.chat_unlock_can_remember);
  providerRemembered = Boolean(result.chat_unlock_remembered);
  tasksRemembered = Boolean(result.task_unlock_remembered);
  chatSessionActive = Boolean(result.chat_session_active);
  telegramManager = result.telegram_manager === true;
  telegramLinked = result.telegram_link?.username || "";
  telegramOwner = result.telegram_link?.owner_user ?? null;
  telegramSavedEnabled = result.settings.telegram;
  drawTelegram();
  providerKeyMissing = result.provider_key_missing;
  refreshChatUnlock();
  $("gateway-unlock").hidden = !activeVault;
  $("chat-route").textContent = result.settings.model + " · " + result.settings.provider;
  $("chat-route").title = $("chat-route").textContent;
  whatsappLocal = {profile:name, enabled:result.settings.whatsapp, ...(result.whatsapp_link || {state:"none"})};
  const summary = botProfiles.find(bot => bot.name === name);
  if (summary) Object.assign(summary,{model:result.settings.model,provider:result.settings.provider,
    telegram:result.settings.telegram,slack:result.settings.slack,whatsapp:result.settings.whatsapp,
    whatsappLink:whatsappLocal.state});
  renderWhatsAppSummary();
  $("credential-unlock").hidden = !activeVault;
  renderProviderAccess();

  renderSystemOne(result.system_one);
  const routeIdentity = JSON.stringify([result.settings.provider,result.settings.model,result.settings.key_ref,result.providers[result.settings.provider]?.base_url]);
  historyScope = result.browser_chat_scope;
  try { sessionStorage.setItem("laurenActiveV1:" + historyScope,name); } catch {}
  if (botChat(name).route && botChat(name).route !== routeIdentity) chats.delete(name);
  if (!botChat(name).route) {
    let saved = null;
    try { saved = JSON.parse(sessionStorage.getItem(historyKey(name)) || "null"); } catch {}
    if (saved?.route === routeIdentity && saved.temporary === true) botChat(name).keep = false;
    else if (saved?.route === routeIdentity && Array.isArray(saved.threads) && saved.threads.length) {
      const threads = saved.threads.slice(0,12).filter(t=>t && typeof t.id==="string" && Array.isArray(t.turns)).map(item=>({
        ...newThread(), id:item.id,title:typeof item.title==="string" ? item.title : "New chat",
        turns:item.turns.slice(-40).filter(t=>Array.isArray(t)&&typeof t[0]==="string"&&typeof t[1]==="string"),
        count:Number.isSafeInteger(item.count)?item.count:0,
        syncRevision:Number.isSafeInteger(item.syncRevision) && item.syncRevision>0 ? item.syncRevision : undefined,
        syncDirty:item.syncDirty===true,syncPaused:item.syncPaused===true,draft:typeof item.draft==="string" ? item.draft.slice(0,8192) : ""
      }));
      if (threads.length) chats.set(name,{threads,current:threads.some(t=>t.id===saved.current)?saved.current:threads[0].id, route:routeIdentity,keep:true});
    } else if (saved) forgetHistory(name);
  }
  botChat(name).route = routeIdentity;
  closeServerChats();
  savedProfileFields = {...result.settings};
  clearProfileImport();
  renderSkills(result.skill_library);
  renderBots();
  renderChat();
  $("reference-folders").textContent = "Markdown folders: profiles/" + name + "/memory/ and profiles/" + name + "/knowledge/ beside lauren.toml.";
  $("knowledge-folder").textContent = "profiles/" + name + "/knowledge/";
  revision = result.revision;
  providers = result.providers;
  providerPresets = result.provider_presets || [];
  renderProviderPresets();
  loadedProvider = result.settings.provider;
  $("catalog-open-vault").hidden = true;
  $("catalog-model-label").hidden = true;
  $("catalog-model").replaceChildren();
  $("catalog-status").textContent = "";
  profile.elements.provider.replaceChildren();
  for (const provider of Object.keys(providers)) {
    const option = document.createElement("option");
    option.value = option.textContent = provider;
    profile.elements.provider.append(option);
  }
  for (const [key,value] of Object.entries(result.settings)) {
    const element = profile.elements.namedItem(key);
    if (element.type === "checkbox") element.checked = value;
    else element.value = value;
  }
  if (!profile.elements.whatsapp_number.value) {
    if (whatsappLocal.state === "linked") profile.elements.whatsapp_number.value = whatsappLocal.account;
    else if (pairing?.name === name && (!pairing.done || pairing.linked)) profile.elements.whatsapp_number.value = pairing.account;
  }
  $("title").textContent = name;
  $("active-profile").setAttribute("aria-label", "Switch profile: " + name);
  $("profile-picker").hidden = false;
  $("welcome").textContent = name === "personal" ? "Your personal workspace" : name;
  $("overview-model").textContent = result.settings.model;
  $("overview-provider").textContent = result.settings.provider;
  $("overview-vault").textContent = result.vault ? "Configured" : "Not configured";

  $("confirm").hidden = result.vault;
  $("vault").hidden = true;
  renderFallback(result.fallback);
  $("tools-info").replaceChildren();
  for (const [type, entries] of Object.entries({MCP:result.mcp, Skills:result.skills, Peers:result.peers,
    "Built-in tools":Object.keys(result.builtins||{}).filter(k=>result.builtins[k])}))
    addRow($("tools-info"),[type,entries.join(", ") || "None"]);
  for (const button of $("profiles").querySelectorAll("button")) button.setAttribute("aria-current", String(button.dataset.name === name));
  $("sections").hidden = false;
  profile.hidden = false;
  $("chat-form").elements.prompt.value = currentThread(name).draft || "";
  window.laurenVoice?.configure(result.speech);
  const needsSetup = !result.settings.model || providerKeyMissing;
  renderOnboarding();
  $("get-started").hidden = !needsSetup;
  $("overview-insight").textContent = needsSetup ? "Connect a model to start using this profile."
    : providerUnlockMode === "manual" ? "Finish connecting this provider in Settings → Model."
    : "Your model and recent activity at a glance.";
  dirty = false;
  updateDirty();
  updateProviderNote();
  showPanel(panel);
  status("");
}
let savedProfileFields = null, profileImport = null, profileImportEpoch = 0;
function clearProfileImport() {
  profileImportEpoch++;
  profileImport = null;
  $("profile-import-file").value = "";
  $("profile-import-preview").disabled = true;
  $("profile-import-apply").hidden = true;
  $("profile-import-diff").hidden = true;
  $("profile-import-diff").replaceChildren();
  $("profile-data-status").textContent = "";
}
$("profile-export").onclick = () => {
  if (!selected || !savedProfileFields) return;
  const value = {format:"lauren-profile-config-v1",profile:selected,settings:savedProfileFields};
  const url = URL.createObjectURL(new Blob([JSON.stringify(value,null,2)],{type:"application/json"}));
  const link = document.createElement("a");
  link.href = url;
  link.download = "lauren-profile-config.json";
  link.click();
  setTimeout(()=>URL.revokeObjectURL(url),5000);
  $("profile-data-status").textContent = "Exported saved configuration without credential values.";
};
$("profile-import-file").onchange = () => {
  profileImportEpoch++;
  profileImport = null;
  $("profile-import-apply").hidden = true;
  $("profile-import-diff").hidden = true;
  $("profile-import-preview").disabled = !$("profile-import-file").files.length;
  $("profile-data-status").textContent = "";
};
$("profile-import-preview").onclick = async () => {
  const file = $("profile-import-file").files[0], name = selected, rev = revision, epoch = ++profileImportEpoch;
  const status = $("profile-data-status"), diff = $("profile-import-diff");
  profileImport = null;
  $("profile-import-apply").hidden = true;
  diff.hidden = true;
  if (!file || file.size > 64*1024) { status.textContent = "Choose a Lauren configuration file under 64 KiB."; return; }
  try {
    const data = JSON.parse(await file.text());
    if (epoch !== profileImportEpoch || selected !== name || revision !== rev || panel !== "data-control") return;
    if (data?.format !== "lauren-profile-config-v1" || !data.settings || Array.isArray(data.settings) ||
        Object.keys(data.settings).length !== Object.keys(savedProfileFields || {}).length)
      throw Error("This is not a supported Lauren profile configuration.");
    const valid = Object.entries(savedProfileFields).every(([key,value])=>
      Object.hasOwn(data.settings,key) && typeof data.settings[key] === typeof value);
    if (!valid) throw Error("This file does not match current profile configuration fields.");
    const keys = Object.keys(savedProfileFields).filter(key=>data.settings[key] !== savedProfileFields[key]);
    if (!keys.length) { status.textContent = "The file matches the saved profile."; return; }
    diff.replaceChildren(...keys.map(key=>{
      const li = document.createElement("li");
      li.textContent = key.replaceAll("_"," ");
      return li;
    }));
    diff.hidden = false;
    profileImport = {name,revision:rev,settings:data.settings};
    $("profile-import-apply").hidden = false;
    status.textContent = keys.length + " fields would change in " + name + ". The file doesn’t add API keys.";
  } catch(error) {
    if (epoch === profileImportEpoch && selected === name && panel === "data-control")
      status.textContent = error instanceof SyntaxError ? "This file is not valid JSON." : error.message;
  }
};
$("profile-import-apply").onclick = async () => {
  const update = profileImport, button = $("profile-import-apply"), status = $("profile-data-status");
  if (!update || update.name !== selected || update.revision !== revision) return;
  if (dirty || fallbackDirty) { status.textContent = "Save or discard other settings edits before importing."; return; }
  if (!confirm("Apply these settings to " + update.name + "? Credential values will not be replaced.")) return;
  button.disabled = true;
  try {
    await api("save",update);
    if (selected === update.name) {
      await openProfile(update.name);
      if (panel === "data-control") status.textContent = "Profile configuration imported. Verify channels before starting the gateway.";
    }
  } catch(error) { if (selected === update.name && panel === "data-control") status.textContent = error.message; }
  finally { button.disabled = false; }
};
async function refreshOverview() {
  const name = selected, epoch = ++overviewEpoch;
  $("overview-replies").textContent = $("overview-tokens").textContent = "-";
  $("overview-threads").textContent = "This profile · last 7 days (UTC)";
  $("overview-token-detail").textContent = "Provider-reported · not billing";
  $("overview-trend").replaceChildren();
  void api("usage",{name}).then(stats=>{
    if (epoch !== overviewEpoch || name !== selected || panel !== "overview") return;
    $("overview-replies").textContent = stats.chat.toLocaleString();
    const days = stats.chat_days;
    const recent = days.slice(-3).reduce((a,b)=>a+b,0);
    for (const [index,value] of days.entries()) {
      const meter = document.createElement("meter");
      meter.min = 0;
      meter.max = Math.max(1,...days);
      meter.value = value;
      meter.setAttribute("aria-label", (index === 6 ? "Today" : (6-index) + " days ago") + ": " + value + " replies");
      meter.title = meter.getAttribute("aria-label");
      $("overview-trend").append(meter);
    }
    $("overview-threads").textContent = recent + " replies in the last 3 days · 7-day view";
    if (stats.input_reports || stats.output_reports) {
      $("overview-tokens").textContent = (stats.input + stats.output).toLocaleString();
      $("overview-token-detail").textContent = stats.input.toLocaleString() + " in · " + stats.output.toLocaleString() + " out · not billing";
    } else $("overview-token-detail").textContent = "No provider totals reported · last 7 days";
  }).catch(()=>{
    if (epoch === overviewEpoch && name === selected && panel === "overview") $("overview-threads").textContent = "Usage unavailable.";
  });
  $("overview-task-count").textContent = "-";
  $("overview-task-detail").textContent = "Current portal run";
  try {
    const {jobs} = await api("chat/jobs",{name});
    if (epoch !== overviewEpoch || name !== selected || panel !== "overview") return;
    const count = state=>jobs.filter(job=>job.state===state).length;
    $("overview-task-count").textContent = String(count("complete")) + " complete";
    $("overview-task-detail").textContent = count("running") + " running · " + count("scheduled") + " scheduled · " + count("failed") + " failed · recent tasks";
  } catch {
    if (epoch === overviewEpoch && name === selected && panel === "overview") $("overview-task-detail").textContent = "Task activity unavailable";
  }
}
function action(form, handler) {
  form.addEventListener("submit", async event => {
    event.preventDefault();
    const button = event.submitter || form.querySelector("button:not([type]),button[type=submit]");
    if (!button || button.disabled) return;
    button.disabled = true;
    try { await handler(event); }
    catch (error) { status(error.message, true); }
    finally { button.disabled = false; }
  });
}
function navigate(view, updateUrl = true, preserveFocus = false, opener = null) {
  if (view !== "chat") closeChatCommandPanels();
  if (view === "settings") view = lastSettingsPage;
  if (view === "tasks" && updateUrl && !settingsDialog.open) taskView = "runs";
  if (!selected || !Object.hasOwn(pages,view)) return;
  const openingSettings = Boolean(settingsGroups[view]) && !settingsDialog.open;
  const closingSettings = settingsDialog.open && !settingsGroups[view];
  if (openingSettings) settingsOpener = opener;
  if (updateUrl && (view !== panel || (view === "tasks" && location.hash !== "#tasks"))) {
    const hash = view === "overview" ? "/" : "#" + view;
    if (settingsDialog.open) history.replaceState(settingsGroups[view] ? history.state : null,"",hash);
    else history.pushState(openingSettings ? {laurenSettingsFrom:location.href} : null,"",hash);
  }
  if (view === "chat" && !closingSettings) status("");
  showPanel(view);
  scheduleTelegram(telegramFlow);
  if (settingsGroups[view]) {
    $("settings-content").scrollTop = 0;
  } else if (closingSettings && preserveFocus) {
    const focus = settingsOpener && profilePicker.contains(settingsOpener) && !profilePicker.open
      ? $("active-profile") : settingsOpener;
    focus?.focus({preventScroll:true});
    if (!focus || document.activeElement !== focus) {
      $("sections").querySelector('[data-panel="settings"]').focus({preventScroll:true});
    }
  } else if (!preserveFocus) {
    $("main").focus({preventScroll:true});
    window.scrollTo(0,0);
  }
  if (closingSettings) settingsOpener = null;
  closeProfiles();
}
const memberPageTargets = [
  ["chat","Chat","team-conversation"],
  ["tasks","Tasks","member-tasks"],
  ["notes","Notes","member-notes"],
  ["files","Files","member-files"],
  ["knowledge","Shared knowledge","team-knowledge"],
  ["tools","Tools","team-tools"]
];
const commandPalette = window.mountCommandPalette({
  ownerAllowed:()=>Boolean(selected) && (!ownerAccounts || document.body.dataset.accountReady === "true"),
  ownerPages:()=>Object.entries(pages).filter(([id,[group]])=>{
    if(group==="Settings") return true;
    const button=$("sections").querySelector(`[data-panel="${id}"]`);
    return button && !button.hidden;
  }).map(([id,[group,title]])=>({id,group,title})),
  memberAllowed:()=>!$("team-entry").hidden && !$("member-palette-open").hidden,
  memberPages:async()=>{
    const {member,authenticated}=await api("account/status");
    if(!authenticated) {goToOwnerLogin();return [];}
    if(member?.phase!==2) return [];
    return memberPageTargets.filter(([key,,id])=>!$(id).hidden && (
      key==="chat" ? member.chat : key==="knowledge" ? member.knowledge :
        key==="tools" ? member.tools?.length :
        key==="notes" ? member.workspace?.some(entry=>entry==="notes"||entry==="files") : member.workspace?.includes(key)
    )).map(([,title,id])=>({id,title,group:"Shared workspace"}));
  },
  navigate(id,mode,opener){
    if(mode==="owner") {
      navigate(id,true,false,opener);
      return;
    }
    const target=$(id);
    if(target && !target.hidden) {
      target.tabIndex=-1;
      target.focus();
      target.scrollIntoView({block:"start"});
    }
  }
});
function closeSettings() {
  if (history.state?.laurenSettingsFrom && routeFromHash() === panel) history.back();
  else navigate(workspacePanel, true, true);
}
$("settings-close").onclick = closeSettings;
settingsDialog.addEventListener("cancel", event => {
  event.preventDefault();
  closeSettings();
});
const profilePicker = $("profile-picker");
function closeProfiles(restoreFocus = false) {
  if (!profilePicker.open) return;
  profilePicker.open = false;
  $("create-panel").open = false;
  if (restoreFocus) $("active-profile").focus({preventScroll:true});
}
profilePicker.addEventListener("toggle", () => {
  if (!profilePicker.open) {
    $("create-panel").open = false;
    $("profile-picker-status").textContent = "";
  }
});
profilePicker.addEventListener("keydown", event => {
  if (event.key !== "Escape" || !profilePicker.open) return;
  event.preventDefault();
  closeProfiles(true);
});
document.addEventListener("click", event => {
  if (!profilePicker.contains(event.target)) closeProfiles();
});
document.addEventListener("click", event => {
  const target = event.target.closest("[data-panel]");
  if (!target || !selected) return;
  event.preventDefault();
  const remembered = lastGroupPage[target.dataset.settingsGroup];
  navigate(remembered || target.dataset.panel, true, Boolean(target.closest("#settings-nav")), target);
});
document.querySelector(".skip-link").onclick = event => {
  event.preventDefault();
  $("main").focus();
};
window.addEventListener("popstate", () => {
  taskView = location.hash === "#prepared" || location.hash === "#task-drafts" ? "drafts" : "runs";
  navigate(routeFromHash(), false, settingsDialog.open && routeFromHash() === workspacePanel);
});
function showPlatform(name) {
  platform = name;
  for (const button of $("channel-tabs").querySelectorAll("button")) {
    button.setAttribute("aria-pressed", String(button.dataset.channel === name));
  }
  for (const fieldset of document.querySelectorAll("[data-platform]")) fieldset.hidden = fieldset.dataset.platform !== name;
  if (name === "whatsapp" && whatsappLocal.profile === selected && whatsappLocal.state === "linked") {
    $("whatsapp-access").open = true;
  }
  renderPairing();
  scheduleTelegram(telegramFlow);
}
$("channel-tabs").onclick = event => {
  const name = event.target.closest("[data-channel]")?.dataset.channel;
  if (name) showPlatform(name);
};
function updateDirty() {
  const pending = dirty || fallbackDirty;
  $("save").dataset.dirty = String(pending);
  $("change-state").textContent = fallbackDirty ? "Unsaved fallback changes" : (dirty ? "Unsaved profile changes" : "No unsaved changes");
  $("discard").hidden = !pending;
}
$("discard").onclick = () => {
  if ((dirty || fallbackDirty) && confirm("Discard unsaved profile and fallback changes?"))
    openProfile(selected).catch(error => status(error.message,true));
};
profile.addEventListener("input", event => {
  if (event.target.closest("#fallback-edit")) { fallbackDirty = true; updateDirty(); return; }
  if (event.target.closest("#catalog")) return;
  if (["whatsapp","whatsapp_number","whatsapp_users"].includes(event.target.name)) renderPairing();
  // Before the channel is enabled, the handset number is only a pairing draft.
  if (event.target === profile.elements.whatsapp_number && !profile.elements.whatsapp.checked) return;
  dirty = true;
  updateDirty();
  updateProviderNote();
});
action(profile, async () => {
  if (!profile.elements.model.value.trim()) {
    navigate("model");
    profile.elements.model.focus();
    throw Error("Enter a model ID.");
  }
  if (fallbackDirty) throw Error("Save fallback changes first, or switch profiles to discard them.");
  const name = selected;
  const settings = Object.fromEntries(Array.from(profile.elements)
    .filter(el => el.name).map(el => [el.name, el.type === "checkbox" ? el.checked : el.value]));
  const result = await api("save",{name, revision, settings});
  if (selected === name) { await openProfile(name); status(result.message); }
});
action($("create"), async () => {
  if ((dirty || fallbackDirty) && !confirm("Discard unsaved profile changes?")) return;
  $("profile-picker-status").textContent = "";
  const name = $("create").elements.namedItem("name").value.trim();
  try {
    const result = await api("create",{name, revision});
    await list(name);
    $("create").reset();
    closeProfiles(profilePicker.contains(document.activeElement));
    status(result.message);
  } catch (error) { $("profile-picker-status").textContent = error.message; }
});
action($("provider"), async () => {
  if ((dirty || fallbackDirty) && !confirm("Discard unsaved profile changes?")) return;
  const {name,protocol,base_url} = Object.fromEntries(new FormData($("provider")));
  const result = await api("provider", {name:name.trim(),revision,provider:{protocol,base_url}});
  $("provider").reset();
  await openProfile(selected);
  status(result.message);
});
action($("secret"), async () => {
  if (dirty || fallbackDirty) throw Error("Save profile and fallback changes first.");
  const fields = Object.fromEntries(new FormData($("secret")));
  $("secret").reset();
  const result = await api("secret",{name:selected,revision,...fields});
  await openProfile(selected);
  status(result.message);
});
let providerPresets = [];
function providerOptions(choices, addCustom = false) {
  const groups = new Map();
  for (const row of choices) {
    if (!groups.has(row.billing)) {
      const group = document.createElement("optgroup");
      group.label = row.billing;
      groups.set(row.billing,group);
    }
    groups.get(row.billing).append(new Option(row.label,row.id));
  }
  return [...(addCustom ? [new Option("Custom endpoint","")] : []),...groups.values()];
}
function renderProviderPresets() {
  const select = $("provider-preset"), chosen = select.value;
  select.replaceChildren(...providerOptions(providerPresets,true));
  if (providerPresets.some(p=>p.id === chosen)) select.value = chosen;
}
$("provider-preset").onchange = event => {
  const preset = providerPresets.find(p=>p.id===event.target.value);
  if (!preset) return;
  const fields = $("provider").elements;
  [fields.namedItem("name").value,fields.protocol.value,fields.base_url.value] = [preset.id,preset.protocol,preset.base_url];
};
const wizard = $("quick-setup"), setup = $("setup-form"), setupFields = setup.elements;
let setupSnapshot = null, setupBusy = false, catalogEpoch = 0;
let onboardingOwnerMfa = false;
function onboardingKey(name) { return "laurenFirstReply:" + historyScope + ":" + name; }
function renderOnboarding() {
  const card = $("overview-setup"), test = $("onboarding-test");
  if (!selected) { card.hidden = true; return; }
  const model = $("overview-model").textContent;
  const missing = !model || providerKeyMissing;
  const locked = !missing && providerUnlockMode === "manual";
  let checked = false;
  try { checked = !missing && !locked && sessionStorage.getItem(onboardingKey(selected)) === revision; } catch {}
  card.hidden = false;
  if (checked) card.open = false;
  $("onboarding-owner").hidden = !ownerAccounts;
  $("onboarding-owner-status").textContent = "Owner signed in.";
  $("onboarding-mfa").hidden = !ownerAccounts;
  $("onboarding-mfa-status").textContent = onboardingOwnerMfa ? "Authenticator enrolled." : "Add an authenticator in Sign-in settings.";
  $("onboarding-model-status").textContent = missing ? (model ? "Save the provider credential before chatting." : "Pick a provider and model.") : "Saved: " + model;
  $("onboarding-reply-status").textContent = checked ? "A reply completed in this tab with these settings."
    : missing ? "Configure a model first." : locked ? "Finish connecting a provider." : "Opens a draft. Nothing is sent until you press Send.";
  $("onboarding-invite").hidden = !teamEnabled || !onboardingOwnerMfa;
  test.disabled = missing;
  test.textContent = locked ? "Open model settings" : "Open test chat";
}
function markOnboardingReply(name, rev) {
  if (!chats.has(name)) return;
  try { sessionStorage.setItem(onboardingKey(name),rev); } catch {}
  if (selected === name) renderOnboarding();
}
$("onboarding-configure").onclick = openSetupWizard;
$("onboarding-test").onclick = () => {
  if (providerUnlockMode === "manual") { navigate("model"); return; }
  const form = $("chat-form");
  navigate("chat");
  const thread = currentThread(selected);
  // No synthetic request, and never replace a draft the owner started.
  if (!thread.pending && !form.elements.prompt.value.trim()) {
    form.elements.prompt.value = thread.draft = "Reply with one short sentence to confirm this chat works.";
    fitChatComposer();
    saveHistory(selected);
  }
  form.elements.prompt.focus();
};
function setupRecovery(message, kind) {
  $("setup-status").textContent = message;
  $("setup-recovery").hidden = !kind;
  $("setup-focus-model").hidden = kind !== "catalog";
  $("setup-open-model").hidden = kind !== "catalog" && kind !== "model";
  $("setup-reload-profile").hidden = kind !== "stale";
}
$("setup-focus-model").onclick = () => setupFields.model.focus();
$("setup-open-model").onclick = () => { wizard.close(); navigate("model"); };
$("setup-reload-profile").onclick = () => location.reload();
function setupStage(onModel) {
  $("setup-welcome").hidden = onModel;
  $("setup-model").hidden = !onModel;
  wizard.setAttribute("aria-labelledby",onModel ? "setup-model-title" : "setup-title");
  (onModel ? $("setup-model-title") : $("setup-title")).focus();
}
function setupCredentialFields() {
  const savingKey = setupFields.secret.value.length > 0;
  $("setup-server-provider-note").hidden = !providerCanRemember;
  $("setup-vault-fields").hidden = !savingKey;
  $("setup-confirm-label").hidden = activeVault;
  setupFields.passphrase.required = savingKey;
  setupFields.confirm.required = savingKey && !activeVault;
  if (!savingKey) {
    setupFields.passphrase.value = "";
    setupFields.confirm.value = "";
  }
}
function setupSelectProvider() {
  catalogEpoch++;
  $("setup-catalog").disabled=false;
  $("setup-model-list").hidden=true;
  setupRecovery("",null);
  const name = setupFields.provider.value;
  const old = setupSnapshot.provider;
  const preset = providerPresets.find(p=>p.id===name && (!providers[name] || providers[name].base_url===p.base_url));
  const endpoint = providers[name]?.base_url || preset?.base_url || "";
  const docs = $("setup-provider-docs");
  docs.hidden = !preset?.docs;
  if (preset?.docs) docs.href = preset.docs;
  else docs.removeAttribute("href");
  $("setup-endpoint").textContent = endpoint;
  const local = name === "ollama" && endpoint === "http://127.0.0.1:11434/v1";
  const same = name === old;
  const keyRequired = !local && (!same || setupSnapshot.keyMissing);
  setupFields.secret.required = keyRequired;
  $("setup-key-help").textContent = preset?.id === "minimax-plan"
    ? "Use your MiniMax subscription key (sk-cp-), not a pay-as-you-go key. No fallback to paid providers."
    : preset?.id === "opencode-go" ? "Use an API key from your OpenCode Go workspace. Turn off Extra Usage in OpenCode to prevent charges to your Console balance."
    : preset?.id === "kimi-code" ? "Use your Kimi Code membership key. For personal interactive coding in Chat only, not Tasks or messaging channels."
    : preset?.id === "synthetic" ? "Use your Synthetic key. Your account and chosen model determine subscription or metered billing."
    : local ? "Leave empty for a local model without authentication."
    : keyRequired ? "Enter the provider API key. Lauren stores it in an encrypted vault."
    : "Enter a new key to replace your saved credential, or leave it unchanged.";
  setupFields.model.value = same ? setupSnapshot.model : preset?.model || "";
  setupFields.secret.value = "";
  setupCredentialFields();
}
function openSetupWizard() {
  if (!selected || setupBusy) return;
  if ((dirty || fallbackDirty) && !confirm("Discard unsaved profile changes?")) return;
  setup.reset();
  setupSnapshot = {name:selected,revision,provider:loadedProvider,model:$("overview-model").textContent,keyMissing:providerKeyMissing};
  const choices = providerPresets.map(p=>providers[p.id] && providers[p.id].base_url!==p.base_url
    ? {...p,label:p.id,billing:"Custom"} : p);
  for (const id of Object.keys(providers)) if (!choices.some(p=>p.id===id)) choices.push({id,label:id,billing:"Custom"});
  setupFields.provider.replaceChildren(...providerOptions(choices));
  setupFields.provider.value = loadedProvider;
  $("setup-status").textContent = "";
  setupSelectProvider();
  // Anchor native dialog focus restoration even when opened automatically.
  $("get-started").focus();
  wizard.showModal();
  setupStage(false);
}
$("get-started").onclick = openSetupWizard;
$("model-setup").onclick = openSetupWizard;
$("setup-next").onclick = () => setupStage(true);
$("setup-account").onclick = () => {
  if (setupBusy) return;
  wizard.close();
  navigate("account", true, false, $("get-started"));
};
$("setup-back").onclick = () => setupStage(false);
$("setup-close").onclick = () => wizard.close();
wizard.addEventListener("cancel", event => { if (setupBusy) event.preventDefault(); });
wizard.addEventListener("close", () => {
  setup.reset();
  setupSnapshot = null;
  catalogEpoch++;
  if (panel === "overview") $("get-started").focus();
});
setupFields.provider.onchange = setupSelectProvider;
setupFields.secret.oninput = setupCredentialFields;
$("setup-catalog").onclick = async () => {
  if (!setupSnapshot || setupBusy) return;
  const chosen = setupFields.provider.value, epoch = ++catalogEpoch, button = $("setup-catalog");
  const {name,revision:rev} = setupSnapshot;
  button.disabled=true;
  setupRecovery("Finding models…",null);
  $("setup-model-list").hidden=true;
  try {
    const {models}=await api("setup/models",{name,revision:rev,provider:chosen,secret:setupFields.secret.value.trim()},AbortSignal.timeout(11000));
    if (epoch !== catalogEpoch) return;
    $("setup-model-picker").replaceChildren(...models.map(value=>{
      const option=document.createElement("option");option.value=option.textContent=value;return option;
    }));
    $("setup-model-picker").selectedIndex=-1;
    $("setup-model-list").hidden=!models.length;
    setupRecovery(models.length ? models.length+" models available. Pick one or enter an ID."
      : "No models found. Enter a model ID from your provider.", models.length ? null : "catalog");
  } catch(error) {
    if (epoch !== catalogEpoch) return;
    if (error.status === 409) setupRecovery("Profile settings changed. Reload before trying again.", "stale");
    else if (error.status === 401 || error.status === 403)
      setupRecovery("Model discovery was not authorized. Check the key or enter a model ID manually.", "catalog");
    else setupRecovery(chosen === "ollama"
      ? "Could not list local models. Check that Ollama is running on the Lauren host, or enter a model ID manually."
      : "Could not list models. Check provider access, or enter a model ID manually.", "catalog");
  } finally {
    if (epoch === catalogEpoch) button.disabled=false;
  }
};
$("setup-model-picker").onchange=event=>{
  if(event.target.value) setupFields.model.value=event.target.value;
};

setup.onsubmit = async event => {
  event.preventDefault();
  if (setupBusy || !setupSnapshot || $("setup-model").hidden) return;
  const configured = setupSnapshot;
  const secret = setupFields.secret.value.trim(), passphrase = setupFields.passphrase.value;
  const confirm = setupFields.confirm.value;
  if (secret && (new TextEncoder().encode(passphrase).length < 12 || (!activeVault && passphrase !== confirm))) {
    setupRecovery("Use at least 12 bytes and confirm the new passphrase.",null);
    return;
  }
  const body = {name:configured.name,revision:configured.revision,provider:setupFields.provider.value,
    model:setupFields.model.value.trim(),secret,passphrase,confirm};
  const controls = Array.from(setup.querySelectorAll("button,input,select"));
  setupBusy = true;
  controls.forEach(el => el.disabled = true);
  setupRecovery("Saving your model…",null);
  try {
    await api("setup/model",body,AbortSignal.timeout(20000));
    await openProfile(configured.name);
    wizard.close();
    navigate("chat");
    refreshChatUnlock();
    $("chat-form").elements.prompt.focus();
  } catch (error) {
    if (error.status === 409) setupRecovery("Settings changed. Reload settings before saving; secret fields will be cleared.","stale");
    else {
      const localSetupHelp = {
        "Enter a model ID of up to 256 bytes.":"Check the model ID. Copy the exact ID from your provider and try again.",
        "Enter an API key before opening chat.":"This provider needs a key before Chat can send a message.",
        "Enter an API key when switching to this provider.":"Enter a key that belongs to the new provider, not the previous one.",
        "Invalid API key.":"Check the key for accidental line breaks or whitespace.",
        "Cannot unlock the vault.":"Vault did not open. Enter the existing Vault passphrase, not the owner login password.",
        "Configured vault file is missing. Recover it before saving.":"The configured Vault is missing on the host. Recover it before saving a key."
      };
      setupRecovery(error.status === 429 ? "Setup is busy. Wait a moment and try saving again."
        : Object.hasOwn(localSetupHelp,error.message) ? localSetupHelp[error.message]
        : "The model setup could not be completed. Check the model ID and re-enter any required key and Vault passphrase.","model");
    }
    setupFields.passphrase.value = setupFields.confirm.value = "";
  } finally {
    setupBusy = false;
    setupFields.secret.value = "";
    controls.forEach(el => el.disabled = false);
    setupCredentialFields();
  }
};
function addRow(table,cells) {
  const row = document.createElement("tr");
  for (const [index,value] of cells.entries()) {
    const cell = document.createElement(index === 0 ? "th" : "td");
    if (index === 0) cell.scope = "row";
    cell.textContent = value;
    row.append(cell);
  }
  table.append(row);
}
function renderProviderAccess() {
  $("chat-access-card").hidden = !activeVault;
  $("model-reconnect").hidden = !(providerCanRemember && providerUnlockMode === "manual");
  $("chat-access-end").hidden = !chatSessionActive;
  $("chat-access-note").textContent = chatSessionActive
    ? "Temporary server access is active."
    : providerUnlockMode === "server" ? "Automatic server access is set up."
    : "Allow access here for up to 8 hours or until the server restarts. Chat won’t ask again while access is active.";
  $("chat-remember-row").hidden = !providerCanRemember;
  $("chat-remember-note").hidden = !providerCanRemember;
  $("chat-access-forget").hidden = !providerCanRemember || !providerRemembered;
  $("task-remember-row").hidden = !providerCanRemember;
  $("task-remember-note").hidden = !providerCanRemember;
  $("task-access-forget").hidden = !providerCanRemember || !tasksRemembered;
}
const modelReconnectDialog=$("model-reconnect-dialog"), modelReconnectForm=$("model-reconnect-form");
function openModelReconnect() {
  if (!providerCanRemember) {
    $("catalog-status").textContent="Ask the server operator to configure persistent provider credentials.";
    return;
  }
  modelReconnectForm.reset();
  $("model-reconnect-status").textContent="";
  if(!modelReconnectDialog.open) modelReconnectDialog.showModal();
}
$("model-reconnect").onclick=openModelReconnect;
$("catalog-open-vault").onclick=openModelReconnect;
$("model-reconnect-cancel").onclick=()=>modelReconnectDialog.close();
modelReconnectDialog.addEventListener("close",()=>modelReconnectForm.reset());
action(modelReconnectForm,async ()=>{
  const name=selected, rev=revision, input=modelReconnectForm.elements.passphrase;
  const passphrase=input.value;
  input.value="";
  try {
    await api("credentials",{name,revision:rev,passphrase,chat_unlock:"remember"});
    if (selected!==name) { modelReconnectDialog.close(); return; }
    await openProfile(name);
    modelReconnectDialog.close();
    refreshChatUnlock();
  } catch(error) { $("model-reconnect-status").textContent=error.message; }
});
async function loadCredentials(passphrase, report = $("credential-status"), chatUnlock, taskUnlock, chatSession = false) {
  const name = selected, current = revision;
  $("credential-rows").replaceChildren();
  try {
    const result = await api("credentials",{name,revision:current,passphrase,chat_unlock:chatUnlock,task_unlock:taskUnlock,chat_session:chatSession});
    if (name !== selected || current !== revision || panel !== "vault") return;
    for (const entry of result.entries) {
      const label = {saved:"Saved in vault",locked:"Locked",missing:"Not set",environment:"Set in environment"}[entry.status];
      const rows = $("credential-rows");
      addRow(rows,[entry.reference,label,entry.masked_preview ?? "••••••••",""]);
      if (entry.editable && entry.kind) {
        const button = document.createElement("button");
        button.type = "button";
        button.textContent = entry.status === "missing" ? "Add" : "Edit";
        button.setAttribute("aria-label",button.textContent + " " + entry.reference);
        button.onclick = () => {
          const form = $("secret");
          form.reset();
          if (![...form.elements.kind.options].some(option=>option.value===entry.kind)) {
            const option = new Option(entry.reference,entry.kind);
            option.dataset.credentialEdit = "true";
            form.elements.kind.add(option);
          }
          form.elements.kind.value = entry.kind;
          form.elements.secret.focus();
          form.scrollIntoView({block:"nearest"});
        };
        rows.lastElementChild.lastElementChild.append(button);
      }
    }
    report.textContent = result.locked ? "Vault locked." : result.entries.length
      ? "Credential presence checked." : "No saved credential references.";
    return result;
  } catch(error) {
    if (name === selected && current === revision && panel === "vault") report.textContent = error.message;
  }
}
action($("credential-check"), async () => {
  const field = $("credential-check").elements.passphrase;
  const pass = field.value;
  field.value = "";
  await loadCredentials(pass);
});
$("chat-access-end").onclick = async () => {
  const name = selected, current = revision;
  try {
    await api("credentials",{name,revision:current,end_chat_session:true});
    if (name!==selected || current!==revision) return;
    await openProfile(name);
    $("chat-access-status").textContent = "Temporary access ended.";
  } catch (error) { if(name===selected) $("chat-access-status").textContent=error.message; }
};
action($("chat-access-form"), async event => {
  const fields = $("chat-access-form").elements;
  const name = selected, current = revision, pass = fields.passphrase.value;
  const action = event.submitter?.id;
  const change = action === "chat-access-forget" ? "forget"
    : action !== "task-access-forget" && providerCanRemember && fields.remember.checked ? "remember" : undefined;
  const taskChange = action === "task-access-forget" ? "forget"
    : action !== "chat-access-forget" && providerCanRemember && fields.task_remember.checked ? "remember" : undefined;
  fields.passphrase.value = "";
  if (!pass || !activeVault) return;
  // Apply separately; each write is deliberately scoped to its labeled opt-in.
  let result = await loadCredentials(pass,$("chat-access-status"),change,undefined,!change && !taskChange);
  if (!result || result.locked || selected !== name || current !== revision || panel !== "vault") return;
  if (taskChange) {
    result = await loadCredentials(pass,$("chat-access-status"),undefined,taskChange);
    if (!result || result.locked || selected !== name || current !== revision || panel !== "vault") return;
    tasksRemembered = Boolean(result.task_unlock_remembered);
    fields.task_remember.checked = false;
    renderProviderAccess();
    if (!change) { $("chat-access-status").textContent = tasksRemembered ? "Run Task can now use saved model keys." : "Automatic Task access disabled."; return; }
  }
  chatSessionActive = Boolean(result.chat_session_active);
  if (change) {
    providerRemembered = Boolean(result.chat_unlock_remembered);
    providerUnlockMode = providerRemembered ? "server" : "manual";
    fields.remember.checked = false;
    renderProviderAccess();
    if (change === "forget") {
      $("chat-access-status").textContent = "The saved server unlock was removed.";
      return;
    }
  } else if (result.chat_session_active) {
    providerUnlockMode = "server";
    renderProviderAccess();
  }
  const thread = currentThread(name);
  thread.error = "";
  thread.accessFailed = false;
  thread.accessIssue = "";
  navigate("chat");
  renderChat();
  $("chat-form").elements.prompt.focus({preventScroll:true});
});
const systemOne = $("system-one");
function renderSkills(entries) {
  const table = $("skill-rows");
  table.replaceChildren();
  if (!entries.length) addRow(table,["No skills","-","-"]);
  for (const item of entries) {
    addRow(table,[item.id,item.enabled?"Enabled":"Disabled",""]);
    const controls = table.lastElementChild.lastElementChild;
    const toggle = document.createElement("button");
    toggle.type = "button";
    toggle.textContent = item.enabled ? "Disable" : "Enable";
    toggle.onclick = () => {
      if (!item.enabled && !confirm("Send this skill’s instructions to the selected model on future turns?")) return;
      changeSkill(item.enabled?"disable":"enable",item.id).catch(error=>status(error.message,true));
    };
    controls.append(toggle);
    if (item.editable) {
      const remove = document.createElement("button");
      remove.type="button"; remove.textContent="Remove";
      remove.onclick=()=>{
        if (confirm("Remove this skill from the selected profile?")) changeSkill("remove",item.id).catch(error=>status(error.message,true));
      };
      controls.append(" ",remove);
    }
  }
}
async function changeSkill(action,id,instructions) {
  if (dirty || fallbackDirty) throw Error("Save profile changes before editing skills.");
  const name = selected;
  const result = await api("skills",{name,revision,action,id,instructions});
  if (name === selected) { await openProfile(name); status(result.message); }
}
action($("skill-form"),async ()=>{
  const form = $("skill-form");
  await changeSkill("save",form.elements.skill_id.value,form.elements.instructions.value);
  form.reset();
});
function renderSystemOne(settings) {
  savedSystemOne = settings || null;
  systemOne.reset();
  $("remove-system-one").hidden = !settings;
  if (!settings) return;
  for (const [key,value] of Object.entries(settings)) {
    const el = systemOne.elements.namedItem(key);
    if (!el) continue;
    if (el.type === "checkbox") el.checked = value;
    else el.value = value;
  }
}
async function saveSystemOne(settings) {
  if (dirty || fallbackDirty) throw Error("Save or discard profile and fallback changes first.");
  const name = selected;
  const result = await api("system-one",{name,revision,settings});
  if (name === selected) { await openProfile(name); status(result.message); }
}
action(systemOne, async () => {
  const fields = systemOne.elements;
  await saveSystemOne({enabled:fields.enabled.checked,endpoint:fields.endpoint.value.trim(),
    model:fields.model.value.trim(),token_env:fields.token_env.value.trim(),timeout_ms:Number(fields.timeout_ms.value)});
});
$("remove-system-one").onclick = () => {
  if (confirm("Remove the decision service configuration from this profile?"))
    saveSystemOne(null).catch(error=>status(error.message,true));
};
function fallbackLimits() {
  $("fallback-add").disabled = $("fallback-rows").children.length >= 5;
  $("fallback-retries").disabled = $("fallback-mode").value !== "retry";
}
function fallbackRow(route = {}) {
  const row = document.createElement("fieldset");
  row.dataset.fallbackRow = "true";
  const title = document.createElement("legend");
  title.textContent = "Fallback route";
  row.append(title);
  const provider = document.createElement("select");
  for (const name of Object.keys(providers)) {
    const item = document.createElement("option");
    item.value = item.textContent = name;
    provider.append(item);
  }
  provider.value = route.provider || profile.elements.provider.value;
  const model = document.createElement("input");
  model.value = route.model || "";
  const key = document.createElement("input");
  key.value = route.api_key_env || "";
  key.autocomplete = "off";
  const enabled = document.createElement("input");
  enabled.type = "checkbox";
  enabled.checked = route.enabled !== false;
  for (const [caption, field, part] of [
    ["Fallback provider", provider, "provider"],["Fallback model ID", model, "model"],
    ["Fallback key reference", key, "api_key_env"],["Enable fallback", enabled, "enabled"]
  ]) {
    const label = document.createElement("label");
    label.textContent = caption;
    field.dataset.part = part;
    label.append(field);
    row.append(label);
  }
  const remove = document.createElement("button");
  remove.type = "button";
  remove.textContent = "Remove fallback";
  remove.onclick = () => { row.remove(); fallbackDirty = true; fallbackLimits(); updateDirty(); };
  row.append(remove);
  $("fallback-rows").append(row);
  fallbackLimits();
}
function fallbackCredentials(models) {
  const picker = $("secret").elements.kind;
  const previous = picker.value;
  picker.querySelector('optgroup[data-fallback-credentials]')?.remove();
  const group = document.createElement("optgroup");
  group.label = "Fallback routes";
  group.dataset.fallbackCredentials = "true";
  for (const [index, route] of models.entries()) {
    if (!route.api_key_env) continue;
    const option = document.createElement("option");
    option.value = "fallback-" + (index + 1);
    option.textContent = "Fallback " + (index + 1) + ": " + route.provider + " / " + route.model;
    group.append(option);
  }
  if (group.children.length) picker.append(group);
  if ([...picker.options].some(option => option.value === previous)) picker.value = previous;
}
function renderFallback(fallback) {
  $("fallback-rows").replaceChildren();
  $("fallback-mode").value = fallback?.mode || "stop";
  $("fallback-retries").value = fallback?.retries || 1;
  for (const route of fallback?.models || []) fallbackRow(route);
  fallbackCredentials(fallback?.models || []);
  $("fallback-status").textContent = "";
  fallbackDirty = false;
  fallbackLimits();
}
$("fallback-mode").onchange = fallbackLimits;
$("fallback-add").onclick = () => { fallbackRow(); fallbackDirty = true; updateDirty(); };
$("fallback-save").onclick = async () => {
  const button = $("fallback-save"), message = $("fallback-status");
  const name = selected, loaded = revision;
  const mode = $("fallback-mode").value;
  const retries = mode === "retry" ? Number($("fallback-retries").value) : 0;
  const models = Array.from($("fallback-rows").children, row =>
    Object.fromEntries(Array.from(row.querySelectorAll("[data-part]"), field =>
      [field.dataset.part, field.type === "checkbox" ? field.checked : field.value.trim() || null])));
  if (models.some(route => !route.model || !route.provider) || (mode === "retry" && (retries < 1 || retries > 5 || !Number.isInteger(retries)))) {
    message.textContent = "Each route needs a provider and model. Fixed retries must be between one and five.";
    return;
  }
  button.disabled = true;
  try {
    const result = await api("fallback", {name, revision:loaded, fallback: models.length ? {mode,retries,models} : null});
    if (selected === name && revision === loaded) {
      // Adopt only the revision written by this exact transaction. If an
      // outside editor saved later, the next write will still be rejected.
      revision = result.revision;
      fallbackCredentials(models);
      fallbackDirty = false;
      updateDirty();
      message.textContent = result.message;
    }
  } catch(error) {
    if (selected === name) message.textContent = error.message;
  } finally { button.disabled = false; }
};
$("load-models").onclick = async () => {
  const name = selected, loaded = revision;
  const button = $("load-models"), message = $("catalog-status");
  $("catalog-open-vault").hidden = true;
  if (profile.elements.provider.value !== loadedProvider) {
    message.textContent = "Save the new provider and reference before loading models.";
    return;
  }
  message.textContent = "";
  button.disabled = true;
  try {
    const result = await api("models", {name, revision: loaded});
    if (name !== selected || loaded !== revision || profile.elements.provider.value !== loadedProvider) return;
    const menu = $("catalog-model");
    menu.replaceChildren();
    const empty = document.createElement("option");
    empty.textContent = "Select a model";
    empty.value = "";
    menu.append(empty);
    for (const model of result.models) {
      const option = document.createElement("option");
      option.value = option.textContent = model;
      menu.append(option);
    }
    $("catalog-model-label").hidden = false;
    message.textContent = result.models.length + " models available.";
  } catch(error) {
    if (name === selected && loaded === revision) {
      message.textContent = error.message;
      $("catalog-open-vault").hidden = !/vault/i.test(error.message);
    }
  } finally {
    button.disabled = false;
  }
};
$("catalog-model").onchange = event => {
  if (!event.target.value || profile.elements.provider.value !== loadedProvider) return;
  profile.elements.model.value = event.target.value;
  dirty = true;
  updateDirty();
  $("catalog-status").textContent = "Model selected. Save the profile to use it.";
};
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
function historyKey(name) { return "laurenHistoryV1:" + historyScope + ":" + name; }
function forgetHistory(name) {
  try { sessionStorage.removeItem(historyKey(name)); } catch {}
}
let historyTimer, browserSessionClosing = false;
function saveHistory(name) {
  const state = chats.get(name);
  if (browserSessionClosing || !state?.route || !state.keep) return;
  const threads = state.threads.map(({id,title,turns,count,draft,pendingPrompt,syncRevision,syncDirty,syncPaused})=>({
    id,title,count,turns,syncRevision,syncDirty,syncPaused,draft:draft || pendingPrompt || ""
  }));
  try {
    sessionStorage.setItem(historyKey(name),JSON.stringify({route:state.route,current:state.current,threads}));
  } catch {
    if (selected === name) {
      $("chat-data-status").textContent = "Browser storage is full or unavailable. New changes may not survive refresh.";
      if (panel === "chat") $("chat-history-alert").hidden = false;
    }
  }
}
function setTemporaryHistory(name) {
  const state = botChat(name);
  if (state.threads.some(thread=>thread.syncPending)) {
    $("chat-private-history").checked = !state.keep;
    $("chat-data-status").textContent = "Wait for the current server save to finish.";
    return;
  }
  state.keep = false;
  for (const thread of state.threads) {
    if (thread.syncRevision) thread.syncPaused = true;
    thread.syncNotice = "";
  }
  closeServerChats();
  forgetHistory(name);
  try { sessionStorage.setItem(historyKey(name),JSON.stringify({route:state.route,temporary:true})); } catch {}
}
$("chat-private-history").onchange = event => {
  if (!selected) return;
  $("chat-data-status").textContent = "";
  if (event.target.checked) {
    setTemporaryHistory(selected);
    if (!botChat(selected).keep) $("chat-data-status").textContent =
      "Temporary mode is on. This browser stops keeping chats for this profile after refresh.";
  } else {
    botChat(selected).keep = true;
    saveHistory(selected);
    $("chat-data-status").textContent = "Temporary mode is off. Chats are kept in this browser session again.";
  }
  renderServerChat();
};
window.addEventListener("pagehide", () => {
  if (!selected) return;
  clearTimeout(historyTimer);
  currentThread(selected).draft = $("chat-form").elements.prompt.value;
  saveHistory(selected);
});
function newThread() {
  return {id:crypto.randomUUID(), title:"New chat", turns:[], count:0, pending:false, error:""};
}
function botChat(name) {
  if (!chats.has(name)) {
    const first = newThread();
    chats.set(name,{threads:[first], current:first.id,keep:true});
  }
  return chats.get(name);
}
function currentThread(name) {
  const session = botChat(name);
  return session.threads.find(thread => thread.id === session.current);
}
const wideChat = window.matchMedia("(min-width: 961px)");
function setChatSidebar(open) {
  if (open) $("chat-options").open = false;
  $("chat-sidebar").hidden = !open;
  $("chat-sidebar").classList.toggle("is-open",open);
  $("chat-sidebar").parentElement.classList.toggle("has-sidebar",open);
  $("chat-sidebar-toggle").setAttribute("aria-expanded",String(open));
}
setChatSidebar(wideChat.matches);
wideChat.addEventListener("change", event => setChatSidebar(event.matches));
$("chat-sidebar-toggle").onclick = event => setChatSidebar(event.currentTarget.getAttribute("aria-expanded") !== "true");
$("chat-sidebar").addEventListener("keydown",event => {
  if (event.key !== "Escape" || $("chat-sidebar").hidden) return;
  setChatSidebar(false);
  $("chat-sidebar-toggle").focus({preventScroll:true});
});
function closeChatSidebarAfterSelect() {
  if (wideChat.matches || $("chat-sidebar").hidden) return;
  setChatSidebar(false);
  $("chat-sidebar-toggle").focus({preventScroll:true});
}
function renderBots() {
  $("job-target-select").replaceChildren();
  for (const bot of botProfiles) if (bot.name !== selected) {
    const option = document.createElement("option");
    option.value = option.textContent = bot.name;
    $("job-target-select").append(option);
  }
}
function chooseConversation(id) {
  const session = botChat(selected), thread = currentThread(selected);
  if (thread.id === id || !session.threads.some(candidate => candidate.id === id)) return;
  const form = $("chat-form");
  thread.draft = form.elements.prompt.value;
  window.laurenVoice?.stop();
  session.current = id;
  saveHistory(selected);
  form.reset();
  form.elements.prompt.value = currentThread(selected).draft || "";
  renderChat();
  if (!wideChat.matches && !$("chat-sidebar").hidden) closeChatSidebarAfterSelect();
  else $("conversation").querySelector('[aria-current="true"]')?.focus({preventScroll:true});
}
function renderConversations(session, thread) {
  const list = $("conversation");
  if (list.dataset.thread === thread.id && list.children.length === session.threads.length &&
      session.threads.every((item,i) => list.children[i].firstElementChild?.dataset.threadId === item.id &&
        list.children[i].firstElementChild?.textContent === item.title)) return;
  const focusedId = document.activeElement?.dataset.threadId;
  list.replaceChildren();
  list.dataset.thread = thread.id;
  for (const candidate of session.threads) {
    const row = document.createElement("li"), button = document.createElement("button");
    button.type = "button";
    button.dataset.threadId = candidate.id;
    button.textContent = button.title = candidate.title;
    button.setAttribute("aria-current",String(candidate.id === thread.id));
    button.onclick = () => chooseConversation(candidate.id);
    row.append(button);
    list.append(row);
    if (focusedId === candidate.id) button.focus({preventScroll:true});
  }
}
function refreshChatUnlock() {
  const thread = currentThread(selected);
  const issue = thread.accessRevision === revision ? thread.accessIssue : "";
  const missing = providerKeyMissing || issue === "missing";
  const blocked = !missing && (providerUnlockMode === "manual" || issue === "locked");
  $("chat-provider-access").hidden = !missing && !blocked;
  $("chat-provider-message").textContent = missing ? "The selected model needs a saved credential."
    : "Reconnect this provider once in Model settings. Model browsing is still available.";
  renderBotInspectorChatActivity();
}
$("chat-options").addEventListener("keydown",event => {
  const details = $("chat-options");
  if (event.key !== "Escape" || !details.open) return;
  event.stopPropagation();
  details.open = false;
  details.querySelector("summary").focus({preventScroll:true});
});
function memoryProof(row, sources) {
  const detail = document.createElement("details"), label = document.createElement("summary");
  detail.className = "memory-proof";
  label.textContent = "Memory included in this reply";
  const list = document.createElement("ul"), note = document.createElement("p");
  note.textContent = "These statements were sent as context. This does not prove the model relied on them.";
  for (const source of sources) {
    const item = document.createElement("li"), category = source.kind === "fact" ? "Owner-stated fact" : "Tentative assumption";
    const observed = Number.isSafeInteger(source.observed_at) && source.observed_at > 0
      ? " (" + new Date(source.observed_at*1000).toLocaleDateString() + ")" : "";
    item.textContent = category + " · " + source.source + observed + ": " + source.text;
    list.append(item);
  }
  const manage = document.createElement("button");
  manage.type = "button"; manage.textContent = "Review or correct memory";
  manage.onclick = () => navigate("memory", true, false, manage);
  detail.append(label,note,list,manage); row.append(detail);
}
// Saves a chat reply as a Markdown note in the profile workspace: a new
// note in Chat/, or a section appended to today's Daily/<date>.md.
const pad2 = n => String(n).padStart(2,"0");
function noteSafeName(value) {
  return value.normalize("NFKC").replace(/[\x00-\x1f\x7f\\/:*?"<>|#^[\]]+/g," ")
    .replace(/\s+/g," ").trim().replace(/^\.+/,"").slice(0,60).trim();
}
function quoted(text) {
  return text.split("\n").map(line => line ? "> " + line : ">").join("\n");
}
async function ensureFolder(name, folder) {
  try { await filesRequest({name,op:"mkdir",path:folder}); }
  catch (error) { if (error.status !== 409) throw error; }
}
async function saveReplyToNote(name, prompt, reply, daily) {
  const now = new Date();
  const day = `${now.getFullYear()}-${pad2(now.getMonth()+1)}-${pad2(now.getDate())}`;
  const time = `${pad2(now.getHours())}:${pad2(now.getMinutes())}`;
  if (daily) {
    await ensureFolder(name,"Daily");
    const path = `Daily/${day}.md`;
    let text = `# ${day}\n`, revision;
    try {
      const current = await filesRequest({name,op:"preview",path});
      text = current.text; revision = current.revision;
    } catch (error) { if (error.status !== 404) throw error; }
    const section = `## Chat ${time}\n\n${quoted(prompt)}\n\n${reply.trim()}\n`;
    const next = text.replace(/\s*$/,"") + "\n\n" + section;
    await filesRequest(revision ? {name,op:"write",path,text:next,revision} : {name,op:"write",path,text:next});
    return path;
  }
  await ensureFolder(name,"Chat");
  const title = (noteSafeName(prompt) || "Chat reply") + " " + day + " " + time.replace(":","");
  const text = `---\ntags: [chat]\n---\n# ${title}\n\n${quoted(prompt)}\n\n${reply.trim()}\n`;
  for (let attempt = 1; attempt <= 20; attempt++) {
    const path = `Chat/${title}${attempt > 1 ? " " + attempt : ""}.md`;
    try { await filesRequest({name,op:"write",path,text}); return path; }
    catch (error) { if (error.status !== 409) throw error; }
  }
  throw Error("A note with that name already exists.");
}
function saveToNoteActions(row, prompt, reply) {
  if (!ownerAccounts) return;
  const actions = row.querySelector(".message-actions");
  if (!actions) return;
  const menu = document.createElement("details"), summary = document.createElement("summary");
  menu.className = "save-note-menu";
  summary.className = "quiet"; summary.textContent = "Save to note";
  const panel = document.createElement("div"), feedback = actions.querySelector("[role=status]");
  panel.className = "save-note-options";
  const option = (label, daily) => {
    const button = document.createElement("button");
    button.type = "button"; button.className = "quiet"; button.textContent = label;
    button.onclick = async () => {
      menu.open = false;
      menu.classList.add("is-saving");
      feedback.textContent = "Saving…";
      try {
        const path = await saveReplyToNote(selected,prompt,reply,daily);
        feedback.replaceChildren("Saved to " + path + ". ");
        const open = document.createElement("button");
        open.type = "button"; open.className = "link-button"; open.textContent = "Open";
        open.onclick = () => { ownerNotePending = path; navigate("notes"); };
        feedback.append(open);
      } catch (error) {
        feedback.textContent = error.status === 404 ? "Notes need File Explorer on this server."
          : error.status === 403 ? "This account cannot write notes." : error.message;
      } finally { menu.classList.remove("is-saving"); }
    };
    return button;
  };
  panel.append(option("New note",false),option("Add to today's note",true));
  menu.append(summary,panel);
  actions.insertBefore(menu,feedback);
}
function syncNotesFlags() {
  const form = $("chat-form"), on = form.elements.notes.checked;
  form.elements.notesPrivate.disabled = !on;
  if (!on) form.elements.notesPrivate.checked = false;
}
$("chat-form").elements.notes.addEventListener("change",syncNotesFlags);
$("chat-form").addEventListener("reset",() => setTimeout(syncNotesFlags));
function notesProof(row, sources) {
  const detail = document.createElement("details"), label = document.createElement("summary");
  detail.className = "memory-proof notes-proof";
  label.textContent = sources.length === 1 ? "1 note included in this reply" : sources.length + " notes included in this reply";
  const list = document.createElement("ul"), note = document.createElement("p");
  note.textContent = "These passages were sent as context. This does not prove the model relied on them.";
  for (const source of sources) {
    const item = document.createElement("li"), open = document.createElement("button");
    open.type = "button"; open.className = "link-button";
    open.textContent = source.path.replace(/\.enc$/i,"");
    open.onclick = () => { ownerNotePending = source.path; navigate("notes"); };
    const lines = document.createElement("span");
    lines.className = "notes-proof-lines";
    lines.textContent = source.start_line === source.end_line ? " · line " + source.start_line
      : " · lines " + source.start_line + " to " + source.end_line;
    item.append(open,lines); list.append(item);
  }
  detail.append(label,note,list); row.append(detail);
}
function decisionActivity(parent,state) {
  const text={running:"Running",complete:"Complete",failed:"Blocked or unavailable",interrupted:"Stopped"}[state];
  if(!text) return;
  const entry=document.createElement("div");
  entry.className="chat-tool-activity";
  entry.dataset.state=state;
  entry.setAttribute("role","status");
  entry.textContent="Decision check · "+text;
  parent.append(entry);
}
function renderChat() {
  const session = botChat(selected), thread = currentThread(selected);
  const lines = $("chat-lines");
  const button = $("chat-send");
  renderConversations(session,thread);
  renderServerChat();
  fitChatComposer();
  lines.replaceChildren();
  $("chat-empty").hidden = Boolean(thread.turns.length || thread.pending);
  const presentation = window.laurenChatWorkspace;
  for (const [index,pair] of thread.turns.entries()) {
    const [prompt,reply] = pair;
    const row = appendRecord(lines,"You",prompt);
    presentation?.attachToRow(row,presentation.sent(pair));
    if (!thread.pending) addEditAction(row,selected,thread,index);
    const answer = appendRecord(lines,"Lauren",reply,true,true);
    saveToNoteActions(answer,prompt,reply);
    presentation?.reply(answer,reply,pair);
    if(thread.completedActivity?.pair===pair) decisionActivity(answer,thread.completedActivity.state);
    if (thread.memoryProof?.pair === pair && thread.memoryProof.sources.length) {
      memoryProof(answer,thread.memoryProof.sources);
    }
    if (thread.notesProof?.pair === pair && thread.notesProof.sources.length) {
      notesProof(answer,thread.notesProof.sources);
    }
  }
  if (thread.pendingPrompt) presentation?.attachToRow(appendRecord(lines,"You",thread.pendingPrompt),thread.pendingFiles);
  if(thread.turnActivity || thread.activityFailure) {
    const statusRow=document.createElement("li");
    decisionActivity(statusRow,thread.turnActivity || thread.activityFailure);
    lines.append(statusRow);
  }
  if (thread.partial) {
    const row = appendRecord(lines,"Lauren",thread.partial);
    row.dataset.partial = "true";
  }
  const transcript = $("chat-transcript");
  transcript.scrollTop = transcript.scrollHeight;
  $("chat-status").textContent = thread.error || (thread.pending ? "Waiting for " + selected + "…" : thread.reviewNote || "");
  button.disabled = thread.pending || !!thread.syncPending;
  presentation?.render(thread);
  refreshChatUnlock();
  $("chat-delete").disabled = thread.pending;
  $("chat-stop").hidden = !thread.abort;
  window.laurenArchive?.sync();
}
function addEditAction(row,name,source,index) {
  const actions = document.createElement("div"), edit = document.createElement("button");
  actions.className = "message-actions";
  edit.type = "button";
  edit.className = "quiet";
  edit.textContent = "Edit in new chat";
  edit.onclick = () => {
    if (selected !== name || currentThread(name) !== source || source.pending) return;
    const session = botChat(name), form = $("chat-form");
    if (session.threads.length >= 12) {
      $("chat-status").textContent = "Close a conversation before creating another. The original chat is unchanged.";
      return;
    }
    if (form.elements.prompt.value.trim() && !confirm("Replace the draft in the composer? The original conversation will stay unchanged.")) return;
    window.laurenVoice?.stop();
    const branch = newThread(), prompt = source.turns[index][0];
    branch.title = "Edit · " + Array.from(prompt).slice(0,42).join("");
    branch.turns = source.turns.slice(0,index);
    branch.count = branch.turns.length;
    session.threads.unshift(branch);
    session.current = branch.id;
    form.reset();
    form.elements.prompt.value = branch.draft = prompt;
    saveHistory(name);
    renderChat();
    form.elements.prompt.focus();
    $("chat-status").textContent = "Review the message, then send it when ready. The original chat is unchanged.";
  };
  actions.append(edit);
  row.append(actions);
}
function resetChat() {
  window.laurenVoice?.stop();
  const session = botChat(selected), thread = newThread();
  currentThread(selected).draft = $("chat-form").elements.prompt.value;
  if (session.threads.length >= 12) {
    const last = session.threads.findLastIndex(candidate => !candidate.pending);
    if (last >= 0) session.threads.splice(last,1);
    else return;
  }
  session.threads.unshift(thread);
  session.current = thread.id;
  saveHistory(selected);
  $("chat-form").reset();
  renderChat();
  closeChatSidebarAfterSelect();
  $("chat-form").elements.prompt.focus({preventScroll:true});
}
// Synced conversations are loaded on demand and never feed model context directly.
let serverChatTicket = 0;
const syncChatApi = (name,command) => api("chat/sync",{name,command},AbortSignal.timeout(8000));
function closeServerChats() {
  serverChatTicket++;
  $("server-chat-picker").hidden = true;
  $("server-chat-list").replaceChildren();
}
function renderServerChat() {
  if (!selected) return;
  const state = botChat(selected), thread = currentThread(selected);
  const available = ownerAccounts && state.keep;
  $("server-chat-actions").hidden = !available;
  if (!available && !$("server-chat-picker").hidden) closeServerChats();
  const button = $("server-chat-save");
  button.disabled = !thread.turns.length || thread.pending || !!thread.syncPending;
  button.textContent = thread.syncPaused || thread.syncDirty ? "Save a server copy"
    : thread.syncRevision ? "Synced to server" : "Sync this chat";
  if (thread.syncRevision && !thread.syncPaused && !thread.syncDirty) button.disabled = true;
  $("server-chat-option-status").textContent = !available ? "" : thread.syncNotice || "";
  $("server-chat-feedback").textContent = !available ? "" : thread.syncNotice || "";
}
async function saveServerChat(name,thread,copy=false) {
  const state = chats.get(name);
  if (!ownerAccounts || !state?.keep || thread.syncPending || !state.threads.includes(thread)) return;
  const id = copy ? crypto.randomUUID() : thread.id;
  const revision = copy ? null : thread.syncRevision ?? null;
  const chat = {title:thread.title.replace(/\p{Cc}/gu," ").trim() || "Chat",turns:thread.turns.slice(-40)};
  thread.syncPending = true;
  thread.syncNotice = "Saving to server…";
  if (selected===name) renderChat();
  try {
    const result = await syncChatApi(name,{op:"save",id,revision,chat});
    if (!Number.isSafeInteger(result.revision) || result.revision < 1) throw Error("Server did not confirm the save.");
    if (!state.threads.includes(thread)) return;
    if (state.current === thread.id) state.current = id;
    thread.id = id;
    thread.syncRevision = result.revision;
    thread.syncDirty = false;
    thread.syncPaused = false;
    thread.syncNotice = "Saved on the server.";
  } catch (error) {
    thread.syncDirty = true;
    thread.syncNotice = "Not synced. " + error.message;
  } finally {
    thread.syncPending = false;
    saveHistory(name);
    if (selected===name && state.threads.includes(thread)) renderChat();
  }
}
$("server-chat-save").onclick = () => {
  const name = selected, thread = currentThread(name);
  if (thread.pending || !thread.turns.length) return;
  if (!confirm("Save these completed messages on the server? Server storage is private to the owner but not encrypted at rest. Drafts stay in this tab.")) return;
  saveServerChat(name,thread,thread.syncDirty || thread.syncPaused);
};
$("server-chat-close").onclick = closeServerChats;
$("server-chat-open").onclick = async () => {
  const name = selected, state = botChat(name);
  if (!ownerAccounts || !state.keep) return;
  const ticket = ++serverChatTicket;
  const current = () => ticket===serverChatTicket && name===selected && state===chats.get(name) && state.keep;
  const list = $("server-chat-list"), status = $("server-chat-picker-status");
  $("chat-options").open = false;
  $("server-chat-picker").hidden = false;
  list.replaceChildren();
  status.textContent = "Loading…";
  try {
    const result = await syncChatApi(name,{op:"list"});
    if (!current()) return;
    status.textContent = result.chats.length ? "Only completed messages are saved." : "No server chats yet.";
    for (const item of result.chats) {
      const row = document.createElement("li"), open = document.createElement("button"), remove = document.createElement("button");
      open.type = remove.type = "button";
      open.textContent = item.title;
      remove.textContent = "Remove from server";
      remove.setAttribute("aria-label","Remove " + item.title + " from server");
      open.onclick = async () => {
        const existing = state.threads.find(t=>t.id===item.id);
        if (existing?.pending || existing?.syncPending || existing?.syncDirty || existing?.syncPaused) {
          status.textContent = "A local version has changes. Save a copy or close that local chat before opening the server version.";
          return;
        }
        if (!existing && state.threads.length >= 12 && state.threads.every(t=>t.turns.length || t.draft || t.pending)) {
          status.textContent = "Close a chat in this tab before opening another.";
          return;
        }
        open.disabled = true;
        try {
          const result = await syncChatApi(name,{op:"read",id:item.id});
          if (!current()) return;
          if (existing && (!state.threads.includes(existing) || existing.pending || existing.syncPending || existing.syncDirty || existing.syncPaused)) {
            status.textContent = "The local chat changed. Open the server chat again when it is idle.";
            return;
          }
          if (!existing && state.threads.some(t=>t.id===item.id)) return;
          if (!existing && state.threads.length >= 12) {
            const i = state.threads.findIndex(t=>!t.turns.length && !t.draft && !t.pending && t.id!==state.current);
            if (i<0) { status.textContent = "Close a chat in this tab before opening another."; return; }
            state.threads.splice(i,1);
          }
          const form = $("chat-form"), previous = currentThread(name);
          previous.draft = form.elements.prompt.value;
          const thread = existing || {...newThread(),id:item.id};
          Object.assign(thread,result.chat,{count:result.chat.turns.length,syncRevision:result.revision,syncDirty:false,syncNotice:"Opened from the server."});
          if (!existing) state.threads.unshift(thread);
          state.current = thread.id;
          form.reset();
          form.elements.prompt.value = thread.draft || "";
          closeServerChats();
          saveHistory(name);
          renderChat();
        } catch (error) { if (current()) status.textContent = error.message; }
        finally { open.disabled = false; }
      };
      remove.onclick = async () => {
        if (!confirm("Remove this saved server chat? Copies already open in a tab are kept.")) return;
        remove.disabled = true;
        try {
          await syncChatApi(name,{op:"delete",id:item.id,revision:item.revision});
          if (!current()) return;
          const thread = state.threads.find(t=>t.id===item.id);
          if (thread) {
            // A retained browser copy must be explicitly saved as a new conversation.
            thread.syncPaused = true;
            thread.syncNotice = "Server copy removed. This tab still has a local copy.";
            saveHistory(name);
            renderServerChat();
          }
          row.remove();
          if (!list.children.length) status.textContent = "No server chats yet.";
        } catch (error) { if (current()) status.textContent = error.message; }
        finally { remove.disabled = false; }
      };
      row.append(open,remove);
      list.append(row);
    }
  } catch (error) { if (current()) status.textContent = error.message; }
};
$("chat-delete").onclick = () => {
  const name = selected, session = botChat(name), thread = currentThread(name);
  if (thread.pending || thread.syncPending || !confirm("Delete this conversation from this tab? Any saved server copy is kept.")) return;
  window.laurenVoice?.stop();
  session.threads = session.threads.filter(candidate => candidate.id !== thread.id);
  if (!session.threads.length) session.threads.push(newThread());
  session.current = session.threads[0].id;
  saveHistory(name);
  $("chat-form").reset();
  $("chat-form").elements.prompt.value = currentThread(name).draft || "";
  renderChat();
  $("conversation").querySelector('[aria-current="true"]')?.focus({preventScroll:true});
  $("chat-status").textContent = "Conversation deleted from this tab.";
};
function appendRecord(list, title, value, canCopy = false, formatted = false) {
  const row = document.createElement("li");
  const label = document.createElement("strong");
  const body = document.createElement(formatted ? "div" : "p");
  row.dataset.role = title;
  label.textContent = title;
  if (formatted) {
    body.className = "chat-markdown";
    window.renderChatMarkdown(body,value,{copyCode:canCopy});
  } else body.textContent = value;
  row.append(label, body);
  if (canCopy) {
    const actions = document.createElement("div");
    const copy = document.createElement("button");
    const feedback = document.createElement("span");
    actions.className = "message-actions";
    copy.type = "button";
    copy.className = "quiet";
    copy.textContent = "Copy reply";
    feedback.setAttribute("role","status");
    copy.onclick = async () => {
      try {
        await navigator.clipboard.writeText(value);
        feedback.textContent = "Copied";
      } catch {
        feedback.textContent = "Clipboard unavailable; select the reply to copy it.";
      }
    };
    actions.append(copy,feedback);
    row.append(actions);
  }
  list.append(row);
  return row;
}
function recordUsage(thread, usage) {
  const valid = n=>Number.isSafeInteger(n) && n >= 0 && n <= 4294967295;
  if (!usage || (!valid(usage.input_tokens) && !valid(usage.output_tokens))) return;
  const summary = thread.reportedUsage ??= {input:0,output:0,inputTurns:0,outputTurns:0};
  for (const side of ["input","output"]) {
    const value = usage[side+"_tokens"];
    if (valid(value)) {
      summary[side] += value;
      summary[side+"Turns"]++;
    }
  }
}
function boundedText(value) {
  // Four bytes per scalar is the UTF-8 upper bound.
  return Array.from(value).slice(0,600).join("");
}
$("chat-reset").onclick = resetChat;
const modelDialog = $("chat-model-dialog"), modelQuery = $("chat-model-query");
const modelList = $("chat-model-list"), modelStatus = $("chat-model-status"), modelProvider = $("chat-model-provider");
let modelRequest = null, modelMenu = null, modelCache = null, modelEpoch = 0, usageEpoch = 0;
function closeChatCommandPanels() {
  ++usageEpoch;
  $("chat-usage-panel").hidden = true;
  if (modelDialog.open) modelDialog.close();
  modelRequest?.abort();
  modelMenu = null;
}
modelDialog.addEventListener("close", () => {
  modelRequest?.abort();
  modelMenu = null;
});
$("chat-model-close").onclick = () => modelDialog.close();
$("chat-usage-close").onclick = () => { ++usageEpoch; $("chat-usage-panel").hidden = true; };
function markModel() {
  [...modelList.children].forEach((option,i)=>option.setAttribute("aria-selected",String(i===modelMenu.index)));
  const row = modelList.children[modelMenu.index];
  if (row) modelQuery.setAttribute("aria-activedescendant",row.id);
  else modelQuery.removeAttribute("aria-activedescendant");
}
function renderModelMenu() {
  if (!modelMenu) return;
  $("chat-model-swap").hidden = true;
  const query = modelQuery.value.toLocaleLowerCase().trim().split(/\s+/).filter(Boolean);
  const matches = modelMenu.rows.filter(value=>query.every(word=>value.toLocaleLowerCase().includes(word)));
  modelMenu.shown = matches.slice(0,48);
  modelMenu.index = 0;
  modelList.replaceChildren(...modelMenu.shown.map((name,i)=>{
    const option = document.createElement("li");
    option.setAttribute("role","option");
    option.id = "chat-model-option-"+i;
    option.textContent = name;
    option.title = name;
    option.onpointerdown = event => event.preventDefault();
    option.onclick = () => void pickModel(name);
    return option;
  }));
  modelQuery.setAttribute("aria-expanded",String(Boolean(modelMenu.shown.length)));
  markModel();
  modelStatus.textContent = !matches.length ? "No matching models."
    : matches.length > 48 ? "Showing 48 of "+matches.length+" models. Type to narrow the list."
    : matches.length+" models.";
  if (modelMenu.source === "saved") modelStatus.textContent += " Showing saved models only; the provider catalog is unavailable.";
  if (modelMenu.source === "unconfigured") modelStatus.textContent = "Connect this provider in Model settings to discover its account catalog." + (matches.length ? " Showing saved models only." : "");
  if (modelMenu.source === "public") modelStatus.textContent += " Public catalog. Availability can vary by account.";
}
async function fetchModelMenu(force = false) {
  if (!modelMenu) return;
  const menu = modelMenu, epoch = ++modelEpoch;
  $("chat-model-swap").hidden = true;
  menu.rows = menu.shown = [];
  modelList.replaceChildren();
  modelQuery.setAttribute("aria-expanded","false");
  modelQuery.removeAttribute("aria-activedescendant");
  modelStatus.textContent = "Fetching models from the saved provider…";
  const key = JSON.stringify([menu.name,menu.revision,menu.provider]);
  if (!force && modelCache?.key===key && Date.now()-modelCache.at<60_000) {
    modelRequest?.abort();
    menu.rows = modelCache.rows;
    menu.source = modelCache.source;
    renderModelMenu();
    return;
  }
  modelRequest?.abort();
  const pending = modelRequest = new AbortController();
  try {
    const response = await api("chat/models",{name:menu.name,revision:menu.revision,provider:menu.provider},pending.signal);
    if (modelMenu!==menu || epoch!==modelEpoch || !modelDialog.open) return;
    menu.rows = response.models;
    menu.source = response.source;
    if (menu.source === "public" || menu.source === "provider") modelCache = {key,rows:menu.rows,source:menu.source,at:Date.now()};
    renderModelMenu();
  } catch(error) {
    if (modelMenu===menu && epoch===modelEpoch && !pending.signal.aborted) modelStatus.textContent = error.message;
  }
}
function openModelMenu(query = "") {
  if (!selected || modelDialog.open) return;
  $("chat-options").open = false;
  window.laurenChatWorkspace?.close();
  modelProvider.replaceChildren(...Object.keys(providers).map(name=>new Option(name,name)));
  modelProvider.value = loadedProvider;
  modelProvider.disabled = false;
  modelMenu = {name:selected,revision,provider:loadedProvider,rows:[],shown:[],index:0,saving:false};
  modelQuery.value = query;
  modelDialog.showModal();
  modelQuery.focus({preventScroll:true});
  void fetchModelMenu();
}
const modelTrigger = $("chat-route");
modelTrigger.onclick = () => openModelMenu();
$("chat-model-refresh").onclick = () => void fetchModelMenu(true);
modelProvider.onchange = () => {
  if (!modelMenu || modelMenu.saving) return;
  modelMenu.provider = modelProvider.value;
  void fetchModelMenu();
};
modelQuery.oninput = () => { if (modelMenu?.rows.length) renderModelMenu(); };
modelQuery.onkeydown = event => {
  if (event.isComposing || !modelMenu?.shown.length) return;
  const shown = modelMenu.shown.length;
  if (event.key==="ArrowDown" || event.key==="ArrowUp") {
    event.preventDefault();
    modelMenu.index = (modelMenu.index+(event.key==="ArrowDown"?1:-1)+shown)%shown;
    markModel();
    modelList.children[modelMenu.index].scrollIntoView({block:"nearest"});
  } else if (event.key==="Enter") {
    event.preventDefault();
    void pickModel(modelMenu.shown[modelMenu.index]);
  }
};
async function pickModel(model, swapFallback=false) {
  const menu = modelMenu;
  if (!menu || menu.saving || !menu.rows.includes(model) || selected!==menu.name) return;
  if (botChat(selected).threads.some(thread=>thread.pending || thread.syncPending)) {
    modelStatus.textContent = "Finish the current reply before switching models.";
    return;
  }
  if (menu.provider !== loadedProvider) {
    if (dirty || fallbackDirty) {
      modelStatus.textContent = "Save or discard your Model settings draft before changing providers.";
      return;
    }
    modelDialog.close();
    navigate("model",true,false,modelTrigger);
    profile.elements.provider.value = menu.provider;
    profile.elements.model.value = model;
    profile.elements.key_ref.value = "";
    dirty = true;
    updateDirty();
    updateProviderNote();
    $("catalog").open = true;
    $("catalog-status").textContent = "Choose this provider’s credential (if required) and save. The previous provider’s key was not copied.";
    profile.elements.key_ref.focus();
    return;
  }
  menu.saving = true;
  modelProvider.disabled = true;
  modelStatus.textContent = "Saving model selection…";
  try {
    const saved = await api("chat/model",{name:menu.name,revision:menu.revision,model,swap_fallback:swapFallback});
    if (selected!==menu.name || revision!==menu.revision) return;
    if (saved.requires_fallback_swap) {
      if (modelMenu!==menu) return;
      modelStatus.textContent = model+" is already a fallback. Swapping moves "+saved.previous_model+" into its fallback slot. Credential references stay in their current slots.";
      const swap = $("chat-model-swap");
      swap.hidden = false;
      swap.onclick = () => void pickModel(model,true);
      swap.focus({preventScroll:true});
      return;
    }
    const session = botChat(menu.name);
    const route = JSON.parse(session.route);
    route[1] = saved.model;
    session.route = JSON.stringify(route);
    revision = saved.revision;
    modelCache = menu.source === "saved" ? null : {key:JSON.stringify([menu.name,revision,menu.provider]),rows:menu.rows,source:menu.source,at:Date.now()};
    // Update only the saved model; unrelated forms and draft attachments
    // should never disappear or be submitted by a local command.
    if (profile.elements.model.value === savedProfileFields.model || !dirty) {
      profile.elements.model.value = saved.model;
    }
    savedProfileFields.model = saved.model;
    if (saved.swapped && !fallbackDirty) renderFallback(saved.fallback);
    const bot = botProfiles.find(item=>item.name===menu.name);
    if (bot) bot.model = saved.model;
    modelTrigger.textContent = saved.model + " · " + loadedProvider;
    modelTrigger.title = modelTrigger.textContent;
    saveHistory(menu.name);
    if (modelDialog.open) modelDialog.close();
    renderChat();
    $("chat-status").textContent = "Model selected: "+saved.model;
  } catch(error) {
    if (modelMenu===menu) modelStatus.textContent = error.message;
  } finally { menu.saving = false; modelProvider.disabled = false; }
}
function showChatUsage(name, thread) {
  const epoch = ++usageEpoch, rev = revision;
  const usage = thread.reportedUsage;
  const count = thread.count + " replied turns in this conversation.";
  const input = usage?.inputTurns ? usage.input : "unknown";
  const output = usage?.outputTurns ? usage.output : "unknown";
  $("chat-status").textContent = usage ? count+" Provider-reported in this tab: "+input
    +" input · "+output+" output. Not a billing total."
    : count+" No provider token counts were reported for this tab.";
  $("chat-usage-panel").hidden = false;
  $("chat-usage-profile").textContent = "Loading saved profile usage…";
  $("chat-usage-provider").textContent = "Checking the saved provider…";
  const current = () => epoch===usageEpoch && selected===name && revision===rev;
  api("usage",{name}).then(t=>{
    if (!current()) return;
    const totals = (t.input_reports ? t.input.toLocaleString() : "unknown")+" input · "
      +(t.output_reports ? t.output.toLocaleString() : "unknown")+" output";
    $("chat-usage-profile").textContent = "This profile · last 7 days: "+totals
      +" across "+t.chat+" replies and "+t.tasks+" tasks. Reported-token totals, not billing.";
  },()=>{ if(current()) $("chat-usage-profile").textContent="Saved profile usage unavailable."; });
  const money = (n,c) => n.toLocaleString(undefined,{style:"currency",currency:c,maximumFractionDigits:6});
  api("chat/billing",{name,revision:rev}).then(b=>{
    if (!current()) return;
    let text;
    if (!b.supported) text="This route has no supported balance or spend endpoint.";
    else if (!b.available) text="Provider did not report balance or spend for this key.";
    else if (b.provider==="opencode-go") {
      text = "OpenCode Go: " + b.meters.map(m=>({rolling:"5 hours",weekly:"week",monthly:"month"}[m.window]+" "+m.used+"% used")).join(" · ") + ".";
    }
    else if (b.provider==="deepseek") text = "DeepSeek account balance: "+b.balances.map(a=>money(a.total,a.currency)).join(" · ")+". Balance, not spend.";
    else {
      const periods = [["today","Today"],["week","This week"],["month","This month"],["total","Key total"],["limit_remaining","Key limit remaining"]];
      text = "OpenRouter API-key usage: "+periods.filter(([k])=>typeof b[k]==="number").map(([k,label])=>label+" "+money(b[k],"USD")).join(" · ")+".";
    }
    $("chat-usage-provider").textContent = text;
  },error=>{ if(current()) $("chat-usage-provider").textContent=error.message; });
}
function handleCommand(command,name) {
  const thread = currentThread(name);
  const [verb,...args] = command.trim().split(/\s+/);
  switch (verb.toLowerCase()) {
    case "/new": resetChat(); return;
    case "/activity": navigate("tasks"); return;
    case "/help": $("chat-options").open = true; $("chat-command-list").hidden = false; $("chat-command-list").open = true; return;
    case "/model": openModelMenu(args.join(" ")); return;
    case "/usage": showChatUsage(name,thread); return;
    default: $("chat-status").textContent = "Unknown local command. Try /help.";
  }
}
$("chat-help").onclick = () => handleCommand("/help",selected);
$("chat-stop").onclick = () => currentThread(selected).abort?.abort();
const slashCommands = [
  ["/help","Show commands"], ["/model","Find and select a model"], ["/new","Start a new chat"],
  ["/usage","Show token usage"], ["/activity","Open Tasks"]
];
let slashIndex = 0, slashMatches = [];
const chatPrompt = $("chat-form").elements.prompt;
// Use native textarea sizing where available, with a scroll-height fallback.
const nativeComposerSizing = CSS.supports("field-sizing","content");
function fitChatComposer() {
  if (nativeComposerSizing || !chatPrompt.clientWidth) return;
  chatPrompt.style.height = "auto";
  chatPrompt.style.height = chatPrompt.scrollHeight + "px";
}
if (!nativeComposerSizing) {
  let composerWidth = 0;
  new ResizeObserver(([entry]) => {
    if (entry.contentRect.width === composerWidth) return;
    composerWidth = entry.contentRect.width;
    fitChatComposer();
  }).observe(chatPrompt);
  document.fonts?.ready.then(fitChatComposer);
}

function closeSlashPicker() {
  $("slash-picker").hidden = true;
  chatPrompt.setAttribute("aria-expanded","false");
  chatPrompt.removeAttribute("aria-activedescendant");
}
function displaySlashPicker() {
  const value = chatPrompt.value.trimStart();
  slashMatches = /^\/[a-z]*$/i.test(value) ? slashCommands.filter(([name])=>name.startsWith(value.toLowerCase())) : [];
  if (!slashMatches.length) { closeSlashPicker(); return; }
  slashIndex = 0;
  const list = $("slash-options");
  list.replaceChildren(...slashMatches.map(([name,about],i)=>{
    const item = document.createElement("li"), command = document.createElement("strong"), detail = document.createElement("span");
    item.id = "slash-option-"+i;
    item.setAttribute("role","option");
    command.textContent=name;
    detail.textContent=about;
    item.append(command,detail);
    item.onpointerdown = e => e.preventDefault();
    item.onclick = () => { selectSlash(i); $("chat-form").requestSubmit(); };
    return item;
  }));
  $("slash-picker").hidden = false;
  chatPrompt.setAttribute("aria-expanded","true");
  markSlash();
}
function markSlash() {
  const list = $("slash-options");
  [...list.children].forEach((item,i)=>item.setAttribute("aria-selected",String(i===slashIndex)));
  chatPrompt.setAttribute("aria-activedescendant","slash-option-"+slashIndex);
}
function selectSlash(i) {
  if (!slashMatches[i]) return;
  chatPrompt.value = slashMatches[i][0];
  fitChatComposer();
  currentThread(selected).draft = chatPrompt.value;
  saveHistory(selected);
  closeSlashPicker();
  chatPrompt.focus({preventScroll:true});
}
chatPrompt.oninput = () => {
  fitChatComposer();
  if (!selected) return;
  currentThread(selected).draft = chatPrompt.value;
  clearTimeout(historyTimer);
  const name = selected;
  historyTimer = setTimeout(()=>saveHistory(name),160);
  displaySlashPicker();
};
chatPrompt.onblur = closeSlashPicker;
chatPrompt.addEventListener("focus",displaySlashPicker);
chatPrompt.onkeydown = event => {
  if (event.isComposing || !selected) return;
  if (!$("slash-picker").hidden) {
    if (event.key === "Escape") { event.preventDefault(); closeSlashPicker(); return; }
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      slashIndex = (slashIndex + (event.key === "ArrowDown" ? 1 : -1) + slashMatches.length) % slashMatches.length;
      markSlash();
      return;
    }
    if (event.key === "Tab" && !event.shiftKey) {
      event.preventDefault(); selectSlash(slashIndex); return;
    }
    if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault(); selectSlash(slashIndex); $("chat-form").requestSubmit(); return;
    }
  }
  if (event.key === "Enter" && !event.shiftKey && !event.repeat) {
    event.preventDefault();
    $("chat-form").requestSubmit();
  }
};

$("chat-form").onsubmit = async event => {
  event.preventDefault();
  const form = event.currentTarget, name = selected, thread = currentThread(name);
  const presentation = window.laurenChatWorkspace;
  if (thread.pending || thread.syncPending || presentation?.busy(thread)) return;
  window.laurenVoice?.stop();

  // Chat uses the saved revision and never submits draft settings.
  closeSlashPicker();
  const prompt = form.elements.prompt.value.trim();
  if (!prompt) return;
  if (prompt.startsWith("/")) {
    if (!slashCommands.some(([verb])=>verb===prompt.split(/\s+/,1)[0].toLowerCase())) {
      $("chat-status").textContent = "Unknown local command. Try /help. Draft kept.";
      return;
    }
    form.elements.prompt.value = thread.draft = "";
    fitChatComposer();
    saveHistory(name);
    handleCommand(prompt,name);
    return;
  }
  if (providerKeyMissing || providerUnlockMode === "manual") {
    thread.draft = form.elements.prompt.value;
    thread.error = providerKeyMissing ? "Draft kept. Save a key for the selected model."
      : "Draft kept. Finish connecting this provider in Settings → Model.";
    $("chat-status").textContent = thread.error;
    refreshChatUnlock();
    saveHistory(name);
    return;
  }
  const body = {name,revision,prompt,conversation:thread.id,
    history:thread.turns.slice(-6).map(([a,b])=>[boundedText(a),boundedText(b)]),
    use_context:form.elements.context.checked,use_knowledge:form.elements.knowledge.checked};
  if (form.elements.notes.checked) {
    body.use_notes = true;
    if (form.elements.notesPrivate.checked) body.notes_private = true;
  }
  const attachments = presentation?.begin(thread) ?? [];
  if (attachments.length) body.attachments = attachments.map(item=>item.payload);
  if (form.elements.reviewFormat.checked) {
    body.review_format = true;
    form.elements.reviewFormat.checked = false;
  }
  form.elements.prompt.value = "";
  thread.draft = "";
  $("chat-options").open = false;
  thread.pending = true;
  thread.abort = new AbortController();
  thread.pendingPrompt = prompt;
  thread.pendingFiles = attachments;
  delete thread.activityFailure;
  saveHistory(name);
  thread.error = "";
  delete thread.reviewNote;
  if (!thread.turns.length) thread.title = Array.from(prompt).slice(0,48).join("");
  renderChat();
  thread.accessFailed = false;
  thread.accessIssue = "";
  try {
    let recalled = [], notesUsed = [];
    const reply = await streamChat(body,value => {
      thread.partial = value;
      if (name !== selected || currentThread(name) !== thread) return;
      presentation?.stage(thread);
      const line = $("chat-lines").querySelector("[data-partial] p");
      if (line) {
        const viewport = $("chat-transcript");
        const following = viewport.scrollHeight - viewport.clientHeight - viewport.scrollTop < 48;
        line.textContent = value;
        if (following) viewport.scrollTop = viewport.scrollHeight;
      } else renderChat();
    },thread.abort.signal,(usage,review,sources,notes)=>{
      if (Array.isArray(notes)) notesUsed = notes.slice(0,4).filter(item => item &&
        typeof item.path === "string" && item.path.length <= 1024 &&
        Number.isSafeInteger(item.start_line) && Number.isSafeInteger(item.end_line));
      if (Array.isArray(sources)) recalled = sources.slice(0,4).filter(item => item &&
        ["fact","assumption"].includes(item.kind) && typeof item.text === "string" && item.text.length <= 300 &&
        typeof item.source === "string" && item.source.length <= 80);
      recordUsage(thread,usage);
      if (body.review_format && typeof review?.note === "string" && review.note.length <= 240) {
        thread.reviewNote = "Format check: " + review.note;
      }
    }, state=>{
      if(browserSessionClosing || (state!=="running" && thread.turnActivity!=="running")) return;
      thread.turnActivity=state;
      if(name===selected && currentThread(name)===thread) renderChat();
    });
    const pair = [prompt,reply];
    if(thread.turnActivity==="complete") thread.completedActivity={pair,state:thread.turnActivity};
    thread.memoryProof = {pair,sources:recalled};
    thread.notesProof = {pair,sources:notesUsed};
    presentation?.success(thread,pair,attachments);
    thread.turns = [...thread.turns,pair].slice(-40);
    thread.count++;
    markOnboardingReply(name,body.revision);
    if (chats.has(name)) saveHistory(name);
    const state = chats.get(name);
    if (ownerAccounts && state?.keep && state.threads.includes(thread) && thread.syncRevision && !thread.syncPaused) {
      thread.syncDirty = true;
      await saveServerChat(name,thread);
    }
  } catch(error) {
    if(thread.turnActivity) thread.activityFailure=thread.turnActivity==="running" ? "interrupted" : thread.turnActivity;
    const missing = error.message === "Save the selected route credential in Vault.";
    const locked = ["Enable model access in Settings → Vault.","Cannot unlock the vault.","The vault is locked.","Automatic vault unlock is unavailable on this server."].includes(error.message);
    thread.accessIssue = missing ? "missing" : locked ? "locked" : "";
    thread.accessRevision = body.revision;
    thread.accessFailed = missing || locked;
    thread.error = thread.abort.signal.aborted ? "Reply stopped. Your draft was kept."
      : missing ? "Draft kept. Save a key for the selected model."
      : locked ? "Draft kept. Check the provider connection in Settings → Model."
      : "No complete reply. Your draft was kept. " + error.message;
    if (!thread.draft) thread.draft = prompt;
    if (name === selected && currentThread(name) === thread && !form.elements.prompt.value) form.elements.prompt.value = thread.draft;
  } finally {
    thread.pending = false;
    delete thread.abort;
    delete thread.pendingPrompt;
    delete thread.pendingFiles;
    delete thread.partial;
    delete thread.turnActivity;
    saveHistory(name);
    if (name === selected && currentThread(name) === thread) {
      renderChat();
    }
  }
};
function chatView(showActivity) {
  if (showActivity) window.laurenChatWorkspace?.close();
  $("conversation-panel").hidden = showActivity;
  $("activity-panel").hidden = !showActivity;
  $("conversation-tab").setAttribute("aria-pressed",String(!showActivity));
  $("activity-tab").setAttribute("aria-pressed",String(showActivity));
  if (showActivity) refreshHandoffs();
  else handoffEpoch++;
}
$("conversation-tab").onclick = () => chatView(false);
$("activity-tab").onclick = () => chatView(true);
const taskWorkspace=window.laurenTaskWorkspace?.mount($("task-workspace"),{cancel:async({profile,id,run_ref,series})=>{
  if(profile!==selected || panel!=="tasks" || taskView!=="runs" || !run_ref) throw Error("Task context changed.");
  await api("chat/jobs/cancel",{name:profile,run_ref,...(series?{series:true}:{})});
  if(profile===selected && panel==="tasks" && taskView==="runs") await refreshTasks();
}});
const notesRequest=body=>api("workspace/notes",body);
const filesRequest=body=>api("workspace/files",body);
const ownerNotes=window.laurenWorkspaceVault?.mount($("owner-notes"),{files:filesRequest,notes:notesRequest,share:body=>api("workspace/share",body)});
const memberNotes=window.laurenWorkspaceVault?.mount($("member-notes"),{files:filesRequest,notes:notesRequest});
const ownerFiles=window.laurenWorkspaceFiles?.mount($("owner-files"),filesRequest,{openNote:path=>{ownerNotePending=path;navigate("notes");}});
const ownerTerminal=window.laurenOwnerTerminal?.mount($("owner-terminal"),(op,body)=>api("workspace/terminal/"+op,body));
const memberFiles=window.laurenWorkspaceFiles?.mount($("member-files"),filesRequest,{openNote:path=>{
  const notes=$("member-notes");
  if(notes.hidden||!memberNotes)return;
  memberNotes.open(notes.dataset.profile,path);
  notes.scrollIntoView({behavior:matchMedia("(prefers-reduced-motion: reduce)").matches?"auto":"smooth",block:"start"});
}});
const memberTasks=window.laurenMemberTasks?.mount($("member-tasks"),body=>api("workspace/tasks",body));
async function refreshTasks() {
  clearTimeout(taskTimer);
  const epoch = ++taskEpoch, name = selected, list = $("job-list"), status = $("job-status");
  const isCurrent = () => panel === "tasks" && taskView === "runs" && epoch === taskEpoch && name === selected;
  if (list.dataset.profile !== name) {
    list.dataset.profile = name;
    list.replaceChildren();
    status.textContent = "";
  }
  try {
    const {jobs,durable_available} = await api("chat/jobs",{name});
    if (!isCurrent()) return;
    $("schedule-durable-row").hidden = !durable_available;
    $("schedule-form").elements.durable.disabled = !durable_available;
    $("recurring-create").hidden = !durable_available;
    list.replaceChildren();
    const rank = job => job.state === "running" ? 0 : job.state === "scheduled" ? 1 : 2;
    jobs.sort((a,b)=>rank(a)-rank(b) || (rank(a) === 1 ? a.run_at-b.run_at : b.id-a.id));
    list.hidden=Boolean(taskWorkspace);
    taskWorkspace?.update({profile:name,jobs});
    for (const job of taskWorkspace ? [] : jobs) {
      const state = job.state === "needs_review" ? "Needs review" : job.state;
      const reference = job.durable ? "Run " + job.run_ref.slice(0,10) : "#" + job.id;
      const phase = {pending:"Pending",claimed:"Dispatch claimed",completed:"Result saved",failed:"No result saved",stopped:"Stopped",interrupted:"Interrupted after claim",missed:"Missed before claim",configuration_changed:"Configuration changed",capacity:"Capacity reached",uncertain:"Outcome uncertain"}[job.checkpoint];
      const title = reference + " · " + (job.mode === "worker" ? "Worker: " + job.target : job.source + " → " + job.target) + " · " + state;
      const time = job.run_at ? "\n\nScheduled for " + new Date(job.run_at * 1000).toLocaleString() + (job.durable && job.state === "scheduled" ? " · Survives portal restart" : "") : "";
      const checkpoint = phase ? "\n\nCheckpoint: " + phase : "";
      const row = appendRecord(list,title,job.task + time + checkpoint + (job.reply ? "\n\nResult: " + job.reply : job.error ? "\n\n" + job.error : ""));
      row.dataset.runRef = job.run_ref;
      if (job.checkpoint) row.dataset.checkpoint = job.checkpoint;
      if (["scheduled","running"].includes(job.state) && job.source === name) {
        const stop = document.createElement("button");
        stop.type = "button";
        stop.textContent = job.state === "scheduled" ? "Cancel schedule" : "Stop task";
        stop.onclick = async () => {
          stop.disabled = true;
          try {
            await api("chat/jobs/cancel",{name,run_ref:job.run_ref});
            if (selected === name && panel === "tasks") {
              status.textContent = (job.state === "scheduled" ? "Schedule " + reference + " cancelled." : "Task " + reference + " stopped locally.");
              await refreshTasks();
            }
          } catch (error) {
            if (selected === name && panel === "tasks") status.textContent = error.message;
          } finally { stop.disabled = false; }
        };
        row.append(stop);
        if (job.series && job.state === "scheduled") {
          const cancelPlan = document.createElement("button");
          cancelPlan.type = "button";
          cancelPlan.textContent = "Cancel future repeats";
          cancelPlan.onclick = async () => {
            cancelPlan.disabled = true;
            try {
              const result = await api("chat/jobs/cancel",{name,run_ref:job.run_ref,series:true});
              if (selected === name && panel === "tasks") {
                status.textContent = "Cancelled " + result.cancelled + " pending runs.";
                await refreshTasks();
              }
            } catch (error) {
              if (selected === name && panel === "tasks") status.textContent = error.message;
            } finally { cancelPlan.disabled = false; }
          };
          row.append(cancelPlan);
        }
      }
    }
    if (lastTaskLaunch?.name === name) {
      const latest = jobs.find(job=>job.run_ref === lastTaskLaunch.runRef);
      if (latest?.state === "failed") {
        setTaskFeedback("Task #" + latest.id + " failed. " + (latest.error || "Check the task result."),true,Boolean(latest.error?.includes("Vault")));
        lastTaskLaunch = null;
      } else if (latest && ["complete","cancelled"].includes(latest.state)) {
        setTaskFeedback("Task #" + latest.id + " " + latest.state + ". See Recent tasks.");
        lastTaskLaunch = null;
      }
    }
    if (!taskWorkspace && !jobs.length) appendRecord(list,"No jobs yet","Start a worker or consultation above.");
    if (jobs.some(j=>["scheduled","running"].includes(j.state))) taskTimer = setTimeout(refreshTasks,1100);
  } catch(error) {
    if (isCurrent()) {if(error.status===401 || error.status===403) taskWorkspace?.clear(); $("job-status").textContent = error.message;}
  }
}
async function refreshPrepared() {
  const name = selected, epoch = ++preparedEpoch, list = $("prepared-list"), status = $("prepared-status");
  const current = () => panel === "tasks" && taskView === "drafts" && selected === name && preparedEpoch === epoch;
  if (list.dataset.profile !== name) {
    list.dataset.profile = name;
    list.replaceChildren();
    status.textContent = "";
  }
  try {
    const {drafts} = await api("chat/prepared",{name});
    if (!current()) return;
    list.replaceChildren();
    if (!drafts.length) {
      status.textContent = "No prepared drafts. Complete a worker task or consultation first.";
      return;
    }
    status.textContent = "";
    for (const item of drafts) {
      const article = document.createElement("article"), heading = document.createElement("h3");
      const source = document.createElement("p"), state = document.createElement("p");
      const draft = document.createElement("div"), buttons = document.createElement("div");
      article.className = "surface prepared-draft";
      heading.textContent = item.requested_task;
      source.className = "note";
      source.textContent = (item.scheduled ? "Scheduled task" : item.mode === "consult" ? "Consultation" : "Worker task") + " · " + item.target + " · " + (item.durable ? "Run " + item.run_ref.slice(0,10) : "#" + item.id);
      state.textContent = {pending:"Needs review",reviewed:"Reviewed locally",dismissed:"Dismissed"}[item.review];
      state.className = "prepared-state";
      draft.className = "prepared-text";
      window.renderChatMarkdown(draft,item.draft);
      buttons.className = "button-row prepared-actions";
      for (const [value,label] of [["reviewed","Mark reviewed"],["dismissed","Dismiss draft"],["pending","Return to review"]]) {
        if (value === item.review) continue;
        const button = document.createElement("button");
        button.type = "button";
        button.textContent = label;
        button.onclick = async () => {
          for (const child of buttons.children) child.disabled = true;
          try {
            await api("chat/prepared/review",{name,run_ref:item.run_ref,review:value});
            if (current()) {
              await refreshPrepared();
              list.querySelector("[data-draft='" + item.id + "'] h3")?.focus({preventScroll:true});
            }
          } catch (error) {
            if (current()) status.textContent = error.message;
          } finally { for (const child of buttons.children) child.disabled = false; }
        };
        buttons.append(button);
      }
      const copy = document.createElement("button");
      copy.type = "button";
      copy.textContent = "Copy draft";
      copy.onclick = async () => {
        try {
          await navigator.clipboard.writeText(item.draft);
          if (current()) status.textContent = "Draft copied.";
        } catch { if (current()) status.textContent = "Clipboard is unavailable. Select the draft text to copy it."; }
      };
      buttons.append(copy);
      article.dataset.draft = item.id;
      heading.tabIndex = -1;
      article.append(heading,source,state,draft,buttons);
      list.append(article);
    }
  } catch(error) {
    if (current()) status.textContent = error.message;
  }
}
$("prepared-refresh").onclick = refreshPrepared;
async function refreshHandoffs() {
  const epoch = ++handoffEpoch, name = selected, list = $("handoff-list");
  const isCurrent = () => panel === "chat" && !$("activity-panel").hidden && epoch === handoffEpoch && name === selected;
  if (list.dataset.profile !== name) {
    list.dataset.profile = name;
    list.replaceChildren();
    $("handoff-status").textContent = "";
  }
  try {
    const {handoffs} = await api("chat/handoffs",{name});
    if (!isCurrent()) return;
    list.replaceChildren();
    $("handoff-status").textContent = handoffs.length ? "" : "No outstanding reviewed handoffs.";
    for (const item of handoffs) appendRecord(list,"#" + item.id + " · " + item.source + " → " + item.target,item.state);
  } catch(error) {
    if (isCurrent()) $("handoff-status").textContent = error.message;
  }
}
$("activity-refresh").onclick = refreshTasks;
function showTaskView(tab, updateUrl = false) {
  taskView = tab;
  const drafts = tab === "drafts";
  if (updateUrl && location.hash !== (drafts ? "#task-drafts" : "#tasks"))
    history.pushState(null,"",drafts ? "#task-drafts" : "#tasks");
  $("task-runs").hidden = drafts;
  $("task-drafts").hidden = !drafts;
  $("task-runs-tab").setAttribute("aria-pressed",String(!drafts));
  $("task-drafts-tab").setAttribute("aria-pressed",String(drafts));
  if (drafts) { clearTimeout(taskTimer); taskEpoch++; taskWorkspace?.clear(); refreshPrepared(); }
  else { preparedEpoch++; refreshTasks(); }
}
$("task-runs-tab").onclick = () => showTaskView("runs",true);
$("task-drafts-tab").onclick = () => showTaskView("drafts",true);
function setTaskFeedback(text, failed = false, needsVault = false) {
  const feedback = $("job-feedback");
  feedback.textContent = text;
  feedback.classList.toggle("error",failed);
  $("job-open-vault").hidden = !needsVault;
}
$("job-form").elements.mode.onchange = event => {
  $("job-target").hidden = event.target.value !== "consult";
  setTaskFeedback("");
};
action($("job-form"), async () => {
  const form = $("job-form");
  if (dirty || fallbackDirty) { setTaskFeedback("Save or discard profile changes first.",true); return; }
  const mode = form.elements.mode.value, source = selected;
  const name = mode === "consult" ? form.elements.target.value : source;
  const prompt = form.elements.prompt.value.trim();
  if (!name || !prompt) { setTaskFeedback("Choose a bot and enter the task to share.",true); return; }
  const body = {name,mode,revision,prompt};
  if (mode === "consult") body.source = source;
  lastTaskLaunch = null;
  setTaskFeedback("Starting task…");
  try {
    const result = await api("chat/jobs/start",body);
    if (selected !== source) return;
    form.elements.prompt.value = "";
    lastTaskLaunch = {name:source,runRef:result.run_ref};
    setTaskFeedback("Task #" + result.id + " started. Follow it in Recent tasks.");
    if (panel === "tasks" && taskView === "runs") await refreshTasks();
  } catch(error) {
    if (selected === source) setTaskFeedback(error.message,true,error.message.includes("Vault"));
  }
});
action($("schedule-form"), async () => {
  const form = $("schedule-form"), name = selected, feedback = $("schedule-status");
  const runAt = Math.floor(new Date(form.elements.run_at.value).getTime() / 1000);
  const prompt = form.elements.prompt.value.trim();
  if (dirty || fallbackDirty) { feedback.textContent = "Save or discard profile changes first."; return; }
  if (!form.elements.confirmed.checked || !prompt || !Number.isFinite(runAt)) {
    feedback.textContent = "Enter a task and future time, then confirm the model can run.";
    return;
  }
  try {
    const result = await api("chat/jobs/schedule",{name,revision,prompt,run_at:runAt,durable:!form.elements.durable.disabled && form.elements.durable.checked});
    if (name !== selected || panel !== "tasks") return;
    form.reset();
    feedback.textContent = "Task #" + result.id + " scheduled.";
    await refreshTasks();
  } catch (error) {
    if (name === selected && panel === "tasks") feedback.textContent = error.message;
  }
});
action($("recurring-form"), async () => {
  const form = $("recurring-form"), name = selected, feedback = $("recurring-status");
  const runAt = Math.floor(new Date(form.elements.run_at.value).getTime() / 1000);
  const prompt = form.elements.prompt.value.trim();
  if (dirty || fallbackDirty) { feedback.textContent = "Save or discard profile changes first."; return; }
  if (!form.elements.confirmed.checked || !prompt || !Number.isFinite(runAt)) {
    feedback.textContent = "Enter a task and first run, then confirm the plan.";
    return;
  }
  try {
    const {ids} = await api("chat/jobs/plan",{name,revision,prompt,run_at:runAt,
      interval:form.elements.interval.value,count:Number(form.elements.count.value)});
    if (name !== selected || panel !== "tasks") return;
    form.reset();
    feedback.textContent = ids.length + " runs scheduled.";
    await refreshTasks();
  } catch (error) {
    if (name === selected && panel === "tasks") feedback.textContent = error.message;
  }
});
let automaticEpoch = 0;
let learningEpoch = 0;
const learningForm = $("skill-learning-form");
async function skillLearning(action, values = {}) {
  const name = selected, epoch = ++learningEpoch;
  const status = $("skill-learning-status"), proposal = $("skill-learning-proposal");
  const evidence = $("skill-learning-evidence"), review = $("skill-learning-review");
  const fixtures = $("skill-learning-fixtures"), evaluation = $("skill-learning-evaluation-status");
  const versions = $("skill-learning-versions"), history = $("skill-learning-history");
  const current = () => name === selected && epoch === learningEpoch;
  review.hidden = fixtures.hidden = versions.hidden = true;
  history.replaceChildren(); evaluation.textContent = "";
  proposal.replaceChildren();
  evidence.replaceChildren();
  status.textContent = "Loading workflow evidence…";
  try {
    const result = await api("skills/learning", {name, action,
      workflow:learningForm.elements.workflow.value.trim(), ...values});
    if (!current()) return;
    const states = {insufficient:"Needs three distinct successful runs.",
      inconsistent:"The runs do not agree on a clear procedure.",
      counterexample:"A counterexample blocks the proposal.",
      ready:result.reviewed ? "Proposal reviewed; not enabled." :
        result.evaluation?.passed ? "Proposal ready to review." : "Check this proposal with offline fixtures."};
    status.textContent = result.deleted ? "No evidence remains." : states[result.state] || "No workflow evidence.";
    for (const step of result.proposal || []) {
      const item = document.createElement("li");
      item.textContent = step;
      proposal.append(item);
    }
    for (const record of result.observations || []) {
      const item = appendRecord(evidence, record.run + " · " + record.outcome, record.steps.join("\n"));
      const forget = document.createElement("button");
      forget.textContent = "Forget run";
      forget.onclick = () => skillLearning("forget",{workflow:result.workflow,run:record.run,revision:result.revision});
      item.append(forget);
    }
    const lines = value => value.split(/\r?\n/).map(s=>s.trim()).filter(Boolean);
    fixtures.hidden = result.state !== "ready" || result.reviewed;
    fixtures.elements.positive.value = result.evaluation?.positive?.join("\n") ?? "";
    fixtures.elements.negative.value = result.evaluation?.negative?.join("\n") ?? "";
    fixtures.onsubmit = event => {
      event.preventDefault();
      void skillLearning("evaluate", {workflow:result.workflow,revision:result.revision,
        positive:lines(fixtures.elements.positive.value),negative:lines(fixtures.elements.negative.value)});
    };
    if (result.evaluation) {
      evaluation.textContent = "Positive fixture: " + (result.evaluation.positive_ok ? "pass" : "fail") +
        " · Negative fixture: " + (result.evaluation.negative_ok ? "pass" : "fail");
    }
    review.hidden = result.state !== "ready" || result.reviewed || !result.evaluation?.passed;
    review.onclick = () => skillLearning("review",{workflow:result.workflow,revision:result.revision});
    versions.hidden = !result.versions?.length;
    for (const version of result.versions ?? []) {
      const chosen = version.revision === result.reference;
      const item = appendRecord(history,(chosen ? "Reference draft" : "Reviewed version") + " · " +
        new Date(version.reviewed_at * 1000).toLocaleString(),version.steps.join("\n"));
      const restore = document.createElement("button");
      restore.type = "button"; restore.textContent = "Reopen for review";
      restore.disabled = chosen;
      restore.onclick = () => {
        if (confirm("Reopen this version as a comparison draft? Current approval and fixture results will reset.")) {
          void skillLearning("rollback",{workflow:result.workflow,revision:result.revision,version:version.revision});
        }
      };
      item.append(restore);
    }
    if (action === "observe") {
      learningForm.elements.run.value = "";
      learningForm.elements.steps.value = "";
    }
  } catch (error) {
    if (current()) status.textContent = error.message;
  }
}
learningForm.onsubmit = event => {
  event.preventDefault();
  skillLearning("observe",{run:learningForm.elements.run.value.trim(),
    outcome:learningForm.elements.outcome.value,
    steps:learningForm.elements.steps.value.split(/\r?\n/).map(line=>line.trim()).filter(Boolean)});
};
$("skill-learning-load").onclick = () => skillLearning("inspect");
let correctionUndo = null;
async function updateAutomaticMemory(change = {}) {
  const name = selected, epoch = ++automaticEpoch;
  const toggle = $("automatic-memory-toggle");
  const clear = $("automatic-memory-clear");
  const list = $("automatic-memory-list");
  const label = $("automatic-memory-status");
  const renderable = () => name === selected && epoch === automaticEpoch;
  toggle.disabled = clear.disabled = true;
  $("studio-memory-form").querySelector("button").disabled = true;
  list.replaceChildren();
  label.textContent = "Loading automatic memory…";
  try {
    const result = await api("memory/automatic", {name, revision, ...change});
    if (!renderable()) return;
    if (change.clear || change.forget || change.enabled === false) {
      correctionUndo = null;
      for (const thread of chats.get(name)?.threads ?? []) delete thread.memoryProof;
    }
    toggle.checked = result.enabled;
    toggle.disabled = false;
    clear.disabled = !result.records.length;
    renderStudioMemory(result.records, name, renderable);
    if (change.remember) {
      $("studio-memory-form").reset();
      $("studio-memory-add").open = false;
    }
  } catch (error) {
    if (!renderable()) return;
    label.textContent = error.message;
    if (Object.keys(change).length) {
      const reload = document.createElement("button");
      reload.type = "button";
      reload.textContent = "Reload memory";
      reload.onclick = () => updateAutomaticMemory();
      label.append(" ",reload);
    }
  } finally {
    if (renderable()) $("studio-memory-form").querySelector("button").disabled = false;
  }
}
let studioMemoryRender = () => {};
function renderStudioMemory(records, name, renderable) {
    const list = $("automatic-memory-list"), label = $("automatic-memory-status");
    studioMemoryRender = () => { if (renderable()) renderStudioMemory(records, name, renderable); };
    list.replaceChildren();
    const query = $("studio-memory-query").value.trim().toLocaleLowerCase();
    const kind = $("studio-memory-kind").value;
    const matches = records.filter(row => (!kind || kind === row.kind) &&
      (!query || row.text.toLocaleLowerCase().includes(query)));
    label.textContent = records.length ? records.length + " retained statements." : "No retained statements.";
    if ((kind || query) && matches.length !== records.length) label.textContent += " " + matches.length + " matches.";
    if (correctionUndo?.name === name) {
      const undo = document.createElement("button"), candidate = correctionUndo;
      undo.type = "button"; undo.textContent = "Undo last correction";
      undo.onclick = async () => {
        if (candidate !== correctionUndo) return;
        correctionUndo = null;
        await updateAutomaticMemory({correct:{id:candidate.id, expected:candidate.corrected,
          text:candidate.previous, expected_version:candidate.version}});
      };
      label.append(" ",undo);
    }
    for (const row of matches) {
      const title = (row.kind === "fact" ? "Owner-stated fact" : "Tentative assumption") + " · " + row.observations + " observations";
      const item = appendRecord(list, title, row.text);
      const explain = document.createElement("details");
      const summary = document.createElement("summary");
      summary.textContent = "Why remembered?";
      const provenance = document.createElement("p");
      const date = value => new Date(value * 1000).toLocaleDateString();
      provenance.textContent = row.reason + " Source: " + row.source +
        ". Last observed " + date(row.observed_at) + "; expires " + date(row.expires_at) + ".";
      explain.append(summary, provenance);
      const editor = document.createElement("form");
      editor.hidden = true;
      const field = document.createElement("textarea");
      field.setAttribute("aria-label", "Corrected owner statement");
      field.value = row.text;
      field.required = true;
      field.maxLength = 300;
      const save = document.createElement("button");
      save.textContent = "Save correction";
      const cancel = document.createElement("button");
      cancel.type = "button";
      cancel.textContent = "Cancel";
      cancel.onclick = () => { field.value = row.text; editor.hidden = true; };
      const notice = document.createElement("p");
      notice.setAttribute("role","status");
      editor.append(field, save, cancel, notice);
      editor.onsubmit = async event => {
        event.preventDefault();
        save.disabled = true;
        try {
          const corrected = field.value.trim();
          const result = await api("memory/automatic", {name, revision,
            correct:{id:row.id, expected:row.text, text:corrected}});
          if (renderable()) {
            correctionUndo = typeof result.correction_version === "string"
              ? {name,id:row.id,previous:row.text,corrected,version:result.correction_version}
              : null;
            await updateAutomaticMemory();
          }
        } catch (error) {
          if (renderable()) notice.textContent = error.message;
        } finally { save.disabled = false; }
      };
      const edit = document.createElement("button");
      edit.type = "button";
      edit.textContent = "Correct";
      edit.onclick = () => { editor.hidden = !editor.hidden; if (!editor.hidden) field.focus(); };
      const forget = document.createElement("button");
      forget.type = "button";
      forget.textContent = "Forget";
      forget.onclick = () => {
        if (confirm("Forget this statement?")) updateAutomaticMemory({forget:row.id});
      };
      item.append(explain,edit,forget,editor);
    }
}
$("studio-memory-query").oninput = $("studio-memory-kind").onchange = () => studioMemoryRender();
$("studio-memory-form").onsubmit = event => {
  event.preventDefault();
  void updateAutomaticMemory({remember:event.currentTarget.elements.statement.value});
};
$("automatic-memory-toggle").onchange = event => updateAutomaticMemory({enabled:event.target.checked});
$("automatic-memory-clear").onclick = () => {
  if (confirm("Clear all automatically retained statements for this profile?")) updateAutomaticMemory({clear:true});
};
let knowledgeEpoch = 0;
async function updateIndexedKnowledge(rebuild = false, models) {
  const name = selected, epoch = ++knowledgeEpoch;
  const form = $("indexed-knowledge");
  const label = $("knowledge-status");
  const results = $("knowledge-results");
  const settings = $("knowledge-models");
  const modelStatus = $("knowledge-model-status");
  const controls = [...form.querySelectorAll("button"), ...settings.querySelectorAll("button, input")];
  const renderable = () => name === selected && epoch === knowledgeEpoch;
  controls.forEach(button => button.disabled = true);
  results.replaceChildren();
  label.textContent = rebuild ? "Indexing profile documents…" : "Checking local index…";
  try {
    const query = models ? "" : form.elements.query.value;
    const result = await api("knowledge", {name, revision, rebuild, query, models});
    if (!renderable()) return;
    label.textContent = result.last_indexed_at === null ? "No index yet." :
      result.documents + " documents · " + result.chunks + " excerpts." +
      (query && !result.hits.length ? " No matching excerpts." : "") +
      (result.semantic_hits ? " Semantic matches included." : "") +
      (result.reranked ? " Locally reranked." : "");
    for (const kind of ["embedding","reranker"]) {
      const option = result.models[kind];
      settings.elements[kind + "_enabled"].checked = Boolean(option);
      settings.elements[kind + "_port"].value = option?.port ?? "";
      settings.elements[kind + "_name"].value = option?.name ?? "";
    }
    modelStatus.textContent = models
      ? "Saved. Rebuild the index after changing embeddings." : "";
    for (const hit of result.hits) {
      const row = appendRecord(results, hit.source + ":" + hit.start_line + "-" + hit.end_line, hit.excerpt);
      if (hit.source.startsWith("/portal/")) row.append(studioButton("Open document", () => studioRead(hit.source.slice(8))));
    }
  } catch (error) {
    if (renderable()) (models ? modelStatus : label).textContent = error.message;
  } finally {
    if (renderable()) controls.forEach(button => button.disabled = false);
  }
}
$("indexed-knowledge").onsubmit = event => { event.preventDefault(); updateIndexedKnowledge(); };
$("knowledge-rebuild").onclick = () => updateIndexedKnowledge(true);
$("knowledge-models").onsubmit = event => {
  event.preventDefault();
  const elements = event.currentTarget.elements;
  for (const kind of ["embedding","reranker"]) {
    if (!elements[kind+"_enabled"].checked) continue;
    const port = Number(elements[kind+"_port"].value);
    if (!Number.isInteger(port) || port < 1024 || port > 65535 || !elements[kind+"_name"].value.trim()) {
      $("knowledge-model-status").textContent = "Enter a port from 1024 to 65535 and a model name for each enabled service.";
      elements[kind+"_port"].focus();
      return;
    }
  }
  const models = Object.fromEntries(["embedding","reranker"].map(kind => [kind,
    elements[kind+"_enabled"].checked
      ? {port:Number(elements[kind+"_port"].value),name:elements[kind+"_name"].value.trim()}
      : null
  ]));
  updateIndexedKnowledge(false,models);
};
let studioTab = "current", studioProfile = null, studioDocEpoch = 0, studioBrainEpoch = 0;
let studioFiles = [], studioDocument = null;
const studioForm = $("studio-doc-form");
function studioButton(text, run) {
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = text;
  button.onclick = run;
  return button;
}
function studioSelect(tab) {
  studioTab = tab;
  for (const button of document.querySelectorAll("[data-studio-tab]")) {
    button.setAttribute("aria-pressed", String(button.dataset.studioTab === tab));
  }
  for (const panel of document.querySelectorAll("[data-studio-view]")) {
    panel.hidden = panel.dataset.studioView !== tab;
  }
  if (tab === "current") void updateAutomaticMemory();
  if (tab === "knowledge") {
    void updateIndexedKnowledge();
    void studioList();
  }
  if (tab === "references") void refreshReferences();
  if (tab === "brain") void studioMap();
}
function studioResetDocument(open) {
  studioDocument = null;
  studioForm.reset();
  studioForm.elements.title.readOnly = false;
  studioForm.elements.file.closest("label").hidden = false;
  $("studio-doc-editor").hidden = !open;
  $("studio-doc-editor").open = open;
}
function openStudio() {
  if (studioProfile !== selected) {
    studioProfile = selected;
    ++studioDocEpoch;
    studioResetDocument(false);
    $("studio-doc-status").textContent = "";
    $("studio-doc-filter").value = "";
    $("studio-memory-query").value = "";
    $("studio-memory-kind").value = "";
    $("studio-memory-form").reset();
    $("studio-memory-add").open = false;
    $("indexed-knowledge").reset();
    $("reference-filter").reset();
    referenceFilter = {query:"",kind:""};
    referencePage = 1;
    skyPage = 0;
    skyQuery = "";
    skySearch.reset();
    skyReset();
    studioTab = "current";
  }
  studioSelect(studioTab);
}
for (const button of document.querySelectorAll("[data-studio-tab]")) {
  button.onclick = () => studioSelect(button.dataset.studioTab);
}
function studioRenderFiles() {
  const list = $("studio-doc-list");
  list.replaceChildren();
  const query = $("studio-doc-filter").value.trim().toLocaleLowerCase();
  for (const title of studioFiles.filter(item => item.toLocaleLowerCase().includes(query))) {
    const li = document.createElement("li");
    const label = document.createElement("strong");
    label.textContent = title;
    li.append(label, " ", studioButton("Open", () => studioRead(title)));
    list.append(li);
  }
}
async function studioList() {
  const name = selected;
  studioFiles = [];
  studioRenderFiles();
  try {
    const result = await api("knowledge", {name,document:{action:"list"}});
    if (name !== selected) return;
    studioFiles = result.files;
    studioRenderFiles();
    if (!studioFiles.length) $("studio-doc-status").textContent = "No documents managed from this portal yet.";
  } catch (error) {
    if (name === selected) $("studio-doc-status").textContent = error.message;
  }
}
async function studioRead(title) {
  if (studioForm.querySelector('[type=submit]').disabled) return;
  const name = selected, epoch = ++studioDocEpoch;
  studioResetDocument(false);
  try {
    const result = await api("knowledge", {name,document:{action:"read",title}});
    if (name !== selected || epoch !== studioDocEpoch) return;
    studioDocument = result;
    studioForm.elements.title.value = title;
    studioForm.elements.title.readOnly = true;
    studioForm.elements.content.value = result.text;
    studioForm.elements.file.closest("label").hidden = true;
    $("studio-doc-editor").hidden = false;
    $("studio-doc-editor").open = true;
    studioForm.elements.content.focus();
    $("studio-doc-status").replaceChildren(
      "Editing " + title + ". ",
      studioButton("Copy into Notes", async () => {
        if(!ownerAccounts || !confirm("Copy this saved Knowledge document to your private Notes?"))return;
        try{
          await api("workspace/notes",{op:"copy_knowledge",name,title,revision:result.revision});
          if(name===selected && epoch===studioDocEpoch) navigate("notes");
        }catch(error){if(name===selected && epoch===studioDocEpoch) $("studio-doc-status").textContent=error.message;}
      }),
      studioButton("Delete document", () => {
        if (confirm("Delete this document and its indexed excerpts?")) {
          void studioSave({action:"delete",title,expected:result.revision});
        }
      })
    );
  } catch (error) {
    if (name === selected && epoch === studioDocEpoch) $("studio-doc-status").textContent = error.message;
  }
}
async function studioSave(document) {
  const name = selected, epoch = ++studioDocEpoch;
  const submit = studioForm.querySelector('[type=submit]');
  if (submit.disabled) return;
  submit.disabled = true;
  $("studio-doc-status").textContent = "Updating the local index…";
  try {
    await api("knowledge", {name,revision,document});
    if (name !== selected || epoch !== studioDocEpoch) return;
    studioResetDocument(false);
    await Promise.all([studioList(),updateIndexedKnowledge()]);
    if (name === selected && epoch === studioDocEpoch) {
      $("studio-doc-status").textContent = document.action === "delete" ? "Document deleted." : "Document saved and indexed.";
    }
  } catch (error) {
    if (name === selected && epoch === studioDocEpoch) $("studio-doc-status").textContent = error.message;
  } finally { submit.disabled = false; }
}
$("studio-doc-filter").oninput = studioRenderFiles;
$("studio-doc-new").onclick = () => {
  if (studioForm.querySelector('[type=submit]').disabled) return;
  ++studioDocEpoch;
  studioResetDocument(true);
  $("studio-doc-status").textContent = "";
  studioForm.elements.title.focus();
};
$("studio-doc-cancel").onclick = () => {
  if (studioForm.querySelector('[type=submit]').disabled) return;
  ++studioDocEpoch;
  studioResetDocument(false);
  $("studio-doc-status").textContent = "";
};
studioForm.elements.file.onchange = async () => {
  const file = studioForm.elements.file.files?.[0], epoch = ++studioDocEpoch;
  if (!file) return;
  try {
    if (file.size > 256 * 1024) throw Error("File exceeds 256 KiB.");
    const text = new TextDecoder("utf-8",{fatal:true}).decode(await file.arrayBuffer());
    if (epoch !== studioDocEpoch) return;
    studioForm.elements.title.value = file.name;
    studioForm.elements.content.value = text;
    $("studio-doc-status").textContent = "File loaded. Save and index to import it.";
  } catch (error) {
    if (epoch === studioDocEpoch) $("studio-doc-status").textContent = error.message;
  }
};
studioForm.onsubmit = event => {
  event.preventDefault();
  const text = studioForm.elements.content.value;
  if (new TextEncoder().encode(text).length > 256 * 1024) {
    $("studio-doc-status").textContent = "Document exceeds 256 KiB.";
    return;
  }
  void studioSave({action:"save",title:studioForm.elements.title.value.trim(),text,expected:studioDocument?.revision});
};
const sky = $("universe-sky"), skyLayer = $("universe-layer"), skySearch = $("universe-search");
const details = $("universe-details");
const universeGroups = [
  {kind:"facts", label:"Facts", x:200, y:161},
  {kind:"assumptions", label:"Assumptions", x:200, y:435},
  {kind:"knowledge", label:"Knowledge", x:559, y:303}
];
const universeStopWords = new Set(("about after again also another before could does from have here into " +
  "just like more only other same should some than that their them then there these they this through " +
  "under used very want what when where which while with work would your buat dalam dari dengan jadi " +
  "kalau karena lagi lebih pada pakai punya rasa sama saya sudah supaya tanpa terus tidak untuk yang").split(" "));
let skyPage = 0, skyQuery = "", skySelection = null;
let skyView = {x:0, y:0, scale:1}, skyDrag = null;
function svgNode(tag, attributes = {}) {
  const el = document.createElementNS("http://www.w3.org/2000/svg",tag);
  for (const [key,value] of Object.entries(attributes)) el.setAttribute(key,String(value));
  return el;
}
for (let i=0; i<100; i++) {
  $("universe-stars").append(svgNode("circle", {
    cx:(i*157.37 + 11)%760, cy:(i*71.77 + 19)%610, r:i%11===0?1.7:.75,
    fill:"#ddd2ff",opacity:i%11===0?.65:.24
  }));
}
function skyTransform() {
  skyLayer.setAttribute("transform", "translate("+skyView.x+" "+skyView.y+") scale("+skyView.scale+")");
}
function skyZoom(factor, x=380, y=305) {
  const next = Math.min(4,Math.max(.65,skyView.scale*factor));
  const ratio = next/skyView.scale;
  skyView = {x:x-(x-skyView.x)*ratio,y:y-(y-skyView.y)*ratio,scale:next};
  skyTransform();
}
function skyReset() {
  skyView = {x:0,y:0,scale:1};
  skyTransform();
}
function skyPoint(event) {
  const matrix = sky.getScreenCTM();
  if (!matrix) return new DOMPoint(380,305);
  return new DOMPoint(event.clientX,event.clientY).matrixTransform(matrix.inverse());
}
$("universe-zoom-in").onclick = () => skyZoom(1.25);
$("universe-zoom-out").onclick = () => skyZoom(.8);
$("universe-fit").onclick = skyReset;
sky.addEventListener("wheel", event => {
  // Plain wheel scroll still moves Settings. Pinch/modified wheel zooms here.
  if (!event.ctrlKey && !event.metaKey) return;
  event.preventDefault();
  const point = skyPoint(event);
  skyZoom(event.deltaY < 0 ? 1.12 : .89,point.x,point.y);
},{passive:false});
// One pointer pans the map. Two pointers (a pinch on a phone) zoom and pan together.
const skyPointers = new Map();
let skyPinch = null;
function skyPinchState() {
  const [a,b] = [...skyPointers.values()];
  return {distance:Math.hypot(a.x-b.x,a.y-b.y) || 1, mid:{x:(a.x+b.x)/2, y:(a.y+b.y)/2}};
}
sky.onpointerdown = event => {
  if (event.button !== 0) return;
  if (!skyPointers.size && event.target.closest(".universe-node")) return;
  if (skyPointers.size >= 2) return;
  skyPointers.set(event.pointerId, skyPoint(event));
  sky.setPointerCapture(event.pointerId);
  if (skyPointers.size === 2) {
    skyDrag = null;
    skyPinch = skyPinchState();
  } else skyDrag = {id:event.pointerId, point:skyPointers.get(event.pointerId)};
  sky.classList.add("is-panning");
};
sky.onpointermove = event => {
  if (!skyPointers.has(event.pointerId)) return;
  const point = skyPoint(event);
  skyPointers.set(event.pointerId, point);
  if (skyPinch && skyPointers.size === 2) {
    const next = skyPinchState();
    skyView.x += next.mid.x-skyPinch.mid.x;
    skyView.y += next.mid.y-skyPinch.mid.y;
    skyZoom(next.distance/skyPinch.distance,next.mid.x,next.mid.y);
    skyPinch = next;
    return;
  }
  if (skyDrag?.id !== event.pointerId) return;
  skyView.x += point.x-skyDrag.point.x;
  skyView.y += point.y-skyDrag.point.y;
  skyDrag.point = point;
  skyTransform();
};
for (const type of ["pointerup","pointercancel","lostpointercapture"]) {
  sky.addEventListener(type,event => {
    if (!skyPointers.delete(event.pointerId)) return;
    skyPinch = null;
    const [rest] = skyPointers.entries();
    skyDrag = rest ? {id:rest[0], point:rest[1]} : null;
    if (!skyPointers.size) sky.classList.remove("is-panning");
  });
}
// Keyboard: arrows pan, plus and minus zoom, 0 resets. Works while the map or a node has focus.
sky.addEventListener("keydown", event => {
  if (event.altKey || event.ctrlKey || event.metaKey) return;
  const step = event.shiftKey ? 90 : 35;
  const pan = {ArrowLeft:[step,0],ArrowRight:[-step,0],ArrowUp:[0,step],ArrowDown:[0,-step]}[event.key];
  if (pan) {
    skyView.x += pan[0];
    skyView.y += pan[1];
    skyTransform();
  } else if (event.key === "+" || event.key === "=") skyZoom(1.25);
  else if (event.key === "-" || event.key === "_") skyZoom(.8);
  else if (event.key === "0") skyReset();
  else return;
  event.preventDefault();
});
function universeWords(text) {
  return new Set((text.toLocaleLowerCase().match(/[\p{L}\p{N}]{4,}/gu) ?? [])
    .filter(w => /\p{L}/u.test(w) && !universeStopWords.has(w)).slice(0,80));
}
function universeSatellites(records, group) {
  return records.map((item,i) => {
    const middle = i < 8;
    const n = Math.min(middle ? 8 : 16, middle ? records.length : records.length - 8);
    const angle = ((middle ? i : i-8)*2*Math.PI/Math.max(n,4)) - Math.PI/2 + (middle ? .12 : .31);
    const radius = middle ? 76 : 125;
    return {...item, x:group.x+radius*Math.cos(angle), y:group.y+radius*Math.sin(angle)};
  });
}
let skyEdges = [];
function universeDetail(node, graphNode, links) {
  skySelection?.removeAttribute("data-selected");
  skySelection = graphNode;
  graphNode.setAttribute("data-selected","");
  for (const edge of skyEdges) edge.el.classList.toggle("is-active", edge.a === node || edge.b === node);
  sky.classList.add("has-selection");
  details.replaceChildren();
  const heading = document.createElement("h3");
  heading.textContent = node.label;
  details.append(heading);
  if (node.kind === "root" || node.hub) {
    const intro = document.createElement("p");
    intro.textContent = node.intro;
    details.append(intro);
    return;
  }
  const caption = document.createElement("p");
  const body = document.createElement("p");
  if (node.memory) {
    caption.textContent = (node.kind === "facts" ? "Owner-stated fact" : "Assumption") +
      " · "+node.memory.source+" · "+node.memory.reason;
    body.textContent = node.memory.text;
  } else {
    caption.textContent = node.hit.source+":"+node.hit.start_line+"-"+node.hit.end_line;
    body.textContent = node.hit.excerpt;
  }
  details.append(caption,body);
  const related = links.filter(l => l.a===node || l.b===node);
  if (related.length) {
    const summary = document.createElement("p");
    summary.textContent = "Shared words: "+Array.from(new Set(related.flatMap(l=>l.words))).join(", ")+".";
    details.append(summary);
    for (const edge of related) {
      const peer = edge.a===node ? edge.b : edge.a;
      details.append(studioButton("Inspect "+peer.label, () => peer.el.dispatchEvent(new MouseEvent("click"))));
    }
  }
  if (node.memory) details.append(studioButton("Manage this memory", () => {
    $("studio-memory-query").value = node.memory.text;
    $("studio-memory-kind").value = node.memory.kind;
    studioSelect("current");
  }));
  else if (node.hit.source.startsWith("/portal/")) details.append(studioButton("Open managed document", () => {
    studioSelect("knowledge");
    void studioRead(node.hit.source.slice(8));
  }));
}
function drawUniverse(profile, groups) {
  const root = {kind:"root",label:profile,x:380,y:305,hub:true,
    intro:"This profile's facts, assumptions and indexed knowledge share one map."};
  const nodes = [root], lines = [], orbits = [], links = [];
  for (const [group,records] of groups) {
    const hub = {...group, hub:true, label:group.label+" ("+records.length+")",
      intro:records.length ? records.length+" records shown in this cluster on this page."
        : "Nothing in this cluster on this page."};
    // Rings match where universeSatellites places nodes: 8 inside, the rest outside.
    if (records.length) orbits.push(svgNode("circle",{cx:hub.x,cy:hub.y,r:76,class:"universe-orbit"}));
    if (records.length > 8) orbits.push(svgNode("circle",{cx:hub.x,cy:hub.y,r:125,class:"universe-orbit"}));
    nodes.push(hub);
    lines.push([root,hub]);
    for (const node of universeSatellites(records,group)) {
      nodes.push(node);
      lines.push([hub,node]);
    }
  }
  const relatedWords = new Map();
  for (const node of nodes.filter(n => n.hit)) {
    for (const word of universeWords(node.hit.source+" "+node.hit.excerpt)) {
      if (!relatedWords.has(word)) relatedWords.set(word, []);
      relatedWords.get(word).push(node);
    }
  }
  for (const node of nodes.filter(n => n.memory)) {
    const relevance = new Map();
    for (const word of universeWords(node.memory.text)) {
      const peers = relatedWords.get(word) ?? [];
      // Ignore ubiquitous words within the visible knowledge page.
      if (peers.length > 3) continue;
      for (const peer of peers) {
        if (!relevance.has(peer)) relevance.set(peer,[]);
        relevance.get(peer).push(word);
      }
    }
    for (const [peer,words] of [...relevance].sort((a,b)=>b[1].length-a[1].length).slice(0,2)) {
      links.push({a:node,b:peer,words});
    }
  }
  skyEdges = [...lines.map(([a,b])=>({a,b,kind:""})),...links.map(({a,b})=>({a,b,kind:" universe-edge-link"}))];
  for (const edge of skyEdges) {
    edge.el = svgNode("line",{x1:edge.a.x,y1:edge.a.y,x2:edge.b.x,y2:edge.b.y,class:"universe-edge"+edge.kind});
  }
  skyLayer.replaceChildren(...orbits,...skyEdges.map(edge=>edge.el));
  for (const node of nodes) {
    const radius = node.kind === "root" ? 25 : node.hub ? 19 : 8;
    const el = svgNode("g",{class:"universe-node star-"+node.kind+(node.hub?" universe-hub":""),
      role:"button",tabindex:"0","aria-label":node.label,transform:"translate("+node.x+" "+node.y+")"});
    const title = svgNode("title");
    title.textContent = node.label;
    const label = svgNode("text",{y:radius+23});
    label.textContent = node.label.length > 30 ? node.label.slice(0,28)+"…" : node.label;
    el.append(title,svgNode("circle",{r:radius+6,class:"universe-halo"}),svgNode("circle",{r:radius}),label);
    el.onclick = () => universeDetail(node,el,links);
    el.onkeydown = event => {
      if (event.key !== "Enter" && event.key !== " ") return;
      event.preventDefault();
      universeDetail(node,el,links);
    };
    node.el = el;
    skyLayer.append(el);
  }
  skySelection = null;
  sky.classList.remove("has-selection");
  details.textContent = "Select a node to inspect it.";
}
async function studioMap() {
  const name = selected, epoch = ++studioBrainEpoch, page = skyPage;
  const kind = skySearch.elements.kind.value;
  const status = $("studio-brain-status");
  const prev = $("universe-prev"), next = $("universe-next");
  prev.disabled = next.disabled = true;
  skyLayer.replaceChildren();
  skyEdges = [];
  skySelection = null;
  sky.classList.remove("has-selection");
  details.textContent = "Select a node to inspect it.";
  status.textContent = "Charting this profile…";
  const current = () => name === selected && epoch === studioBrainEpoch && studioTab === "brain";
  try {
    const [memory,knowledge] = await Promise.all([
      kind === "knowledge" ? {records:[]} : api("memory/automatic",{name}),
      kind && kind !== "knowledge" ? {sources:[],more:false} :
        api("knowledge",{name,query:skyQuery,document:{action:"graph",page}})
    ]);
    if (!current()) return;
    const contains = text => text.toLocaleLowerCase().includes(skyQuery.toLocaleLowerCase());
    const sizes = [];
    const groups = universeGroups.filter(group=>!kind || kind===group.kind).map(group=>{
      if (group.kind === "knowledge") return [group,knowledge.sources.map(hit => ({
        hit, kind:group.kind, label:hit.source.startsWith("/portal/") ? hit.source.slice(8) : hit.source
      }))];
      const records = memory.records.filter(row=>row.kind===(group.kind==="facts"?"fact":"assumption") && contains(row.text));
      sizes.push(records.length);
      return [group,records.slice(page*12,page*12+12).map(row => ({memory:row,label:row.text,kind:group.kind}))];
    });
    const count = groups.reduce((n,[,records])=>n+records.length,0);
    drawUniverse(name,groups);
    prev.disabled = page===0;
    next.disabled = !knowledge.more && !sizes.some(n=>n>(page+1)*12);
    status.textContent = count ? count+" records on page "+(page+1)+"." :
      (skyQuery ? "No matching nodes." : "No indexed or retained records on this page.");
  } catch (error) {
    if (current()) status.textContent = error.message;
  }
}
skySearch.onsubmit = event => {
  event.preventDefault();
  skyQuery = skySearch.elements.query.value.trim();
  skyPage = 0;
  skyReset();
  void studioMap();
};
skySearch.elements.kind.onchange = () => skySearch.requestSubmit();
$("universe-prev").onclick = () => { skyPage = Math.max(0,skyPage-1); skyReset(); void studioMap(); };
$("universe-next").onclick = () => { skyPage++; skyReset(); void studioMap(); };
async function refreshReferences(page = referencePage) {
  const epoch = ++referenceEpoch, name = selected;
  $("reference-list").replaceChildren();
  $("reference-prev").disabled = true;
  $("reference-next").disabled = true;
  $("reference-total").textContent = "";
  $("reference-status").textContent = "Loading profile references…";
  try {
    const result = await api("references", {name, page, ...referenceFilter});
    if (name !== selected || epoch !== referenceEpoch) return;
    referencePage = result.page;
    const pages = Math.max(1,Math.ceil(result.total/result.page_size));
    const start = (result.page-1)*result.page_size+1;
    $("reference-total").textContent = result.total ? start + " to " + (start+result.records.length-1) + " of " + result.total + " records" : "";
    $("reference-page").textContent = "Page " + result.page + " of " + pages;
    $("reference-prev").disabled = result.page === 1;
    $("reference-next").disabled = result.page === pages;
    $("reference-pages").hidden = pages === 1;
    for (const item of result.records) {
      const title = item.kind === "knowledge"
        ? item.key + " · v" + item.version : item.kind + " memory #" + item.id;
      appendRecord($("reference-list"),title,item.text);
    }
    $("reference-status").textContent = result.total ? "" :
      (referenceFilter.query || referenceFilter.kind ? "No references match this filter." : "No local-owner records yet. Add a reference above.");
  } catch(error) {
    if (name === selected && epoch === referenceEpoch) $("reference-status").textContent = error.message;
  }
}
$("reference-filter").onsubmit = event => {
  event.preventDefault();
  referenceFilter = Object.fromEntries(new FormData(event.currentTarget));
  refreshReferences(1);
};
$("reference-prev").onclick = () => { if (referencePage > 1) refreshReferences(referencePage - 1); };
$("reference-next").onclick = () => refreshReferences(referencePage + 1);
const referencesForm = $("references-form");
referencesForm.elements.kind.onchange = () => {
  $("reference-key").hidden = referencesForm.elements.kind.value !== "knowledge";
};
action(referencesForm, async () => {
  const name = selected;
  const fields = Object.fromEntries(new FormData(referencesForm));
  try {
    const result = await api("references/save", {name,revision,...fields});
    if (name !== selected) return;
    referencesForm.elements.text.value = "";
    $("reference-filter").reset();
    referenceFilter = {query:"",kind:""};
    await refreshReferences(1);
    if (name === selected) $("reference-status").textContent = result.message;
  } catch(error) {
    if (name === selected) $("reference-status").textContent = error.message;
  }
});
let webhookRequest = 0;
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
const ownerForm = $("owner-form");
let registrationOpen=false, registeringOwner=false, ownerSecondFactor=null, ownerSecondFactorTimer=null;
function clearOwnerSecondFactor(){ownerSecondFactor=null;clearTimeout(ownerSecondFactorTimer);}
function showOwnerSecondFactor(primary,methods){
  clearOwnerSecondFactor();ownerSecondFactor={primary,methods};
  ownerSecondFactorTimer=setTimeout(()=>{ownerMode(false,true);$("owner-status").textContent="Sign-in attempt expired. Enter your password again.";},120000);
  for(const field of [ownerForm.elements.username,ownerForm.elements.password]){field.closest("label").hidden=true;field.disabled=true;}
  $("owner-heading").textContent="Verify your sign-in";
  $("owner-entry-info").textContent="Password verified. Use your authenticator or registered passkey.";
  $("owner-code-row").hidden=!methods.totp;ownerForm.elements.code.required=Boolean(methods.totp);
  $("owner-submit").hidden=!methods.totp;$("owner-submit").textContent="Verify code";
  $("owner-passkey-signin").hidden=!methods.passkey || !passkeySupported();
  $("owner-mode").hidden=false;$("owner-mode").textContent="Back to sign in";
  history.replaceState(null,"","/login#mfa");
  if(methods.totp) ownerForm.elements.code.focus();
  else if(methods.passkey && passkeySupported()) $("owner-passkey-signin").focus();
  else $("owner-status").textContent="Use a browser that supports your registered passkey.";
}
function clearBrowserSession() {
  clearMcpSettings();
  taskWorkspace?.clear();
  ownerNotes?.clear();
  memberNotes?.clear();
  ownerFiles?.clear();
  ownerTerminal?.clear();
  memberFiles?.clear();
  memberTasks?.clear();
  correctionUndo = null;
  for (const state of chats.values()) for (const thread of state.threads) delete thread.memoryProof;
  document.querySelectorAll(".memory-proof").forEach(node=>node.remove());
  window.laurenChatWorkspace?.clear();
  commandPalette.clear();
  browserSessionClosing = true;
  document.body.dataset.accountReady = "false";
  clearAccountSecrets();
  ownerForm.reset();
  closeGatewayUnlock();
  closeChatCommandPanels();
  window.laurenArchive?.clear();
  window.laurenVoice?.stop();
  try {
    sessionStorage.removeItem("laurenPortal");
    sessionStorage.removeItem(mcpOauthDraft);
    for (const key of Object.keys(sessionStorage)) {
      if (key.startsWith("laurenHistoryV1:") || key.startsWith("laurenActiveV1:") || key.startsWith("laurenFirstReply:"))
        sessionStorage.removeItem(key);
    }
  } catch {}
}
function goToOwnerLogin() {
  clearBrowserSession();
  location.replace("/login");
}
function ownerMode(register, replaceUrl = false) {
  clearOwnerSecondFactor();ownerForm.elements.code.required=false;$("owner-submit").hidden=false;
  for(const field of [ownerForm.elements.username,ownerForm.elements.password]){field.closest("label").hidden=false;field.disabled=false;}
  registeringOwner = Boolean(register && registrationOpen);
  $("owner-heading").textContent = registeringOwner ? "Register owner" : "Sign in";
  $("owner-submit").textContent = registeringOwner ? "Register owner" : "Sign in";
  $("owner-mode").textContent = registeringOwner ? "Back to sign in" : "Register owner";
  $("owner-mode").hidden = !registrationOpen;
  $("owner-entry-info").textContent = registeringOwner
    ? "Create the one owner login for this workspace. Use the private setup code from your host operator and a password of at least 15 characters."
    : "Sign in with your Lauren account.";
  $("owner-setup-code").hidden = !registeringOwner;
  $("owner-repeat-row").hidden = !registeringOwner;
  for (const field of [ownerForm.elements.setup_code,ownerForm.elements.repeat]) {
    field.required = registeringOwner;
    field.disabled = !registeringOwner;
  }
  $("owner-code-row").hidden=true;
  $("owner-passkey-signin").hidden=true;
  ownerForm.elements.code.value = "";
  ownerForm.elements.password.minLength = registeringOwner ? 15 : 1;
  ownerForm.elements.password.autocomplete = registeringOwner ? "new-password" : "current-password";
  ownerForm.elements.password.value = ownerForm.elements.setup_code.value = ownerForm.elements.repeat.value = "";
  if(registeringOwner && setupClaim) ownerForm.elements.setup_code.value=setupClaim;
  if (replaceUrl) history.replaceState(null,"",registeringOwner ? "/register" : "/login");
}
async function ownerEntry() {
  const info = await api("account/status");
  teamEnabled=Boolean(info.team);
  onboardingOwnerMfa=Boolean(info.totp_enabled || info.passkey_enabled);
  if (info.authenticated) {
    if (info.member) {
      showTeamEntry(info);
      return;
    }
    if (location.pathname === "/login" || location.pathname === "/register") history.replaceState(null,"","/"+location.hash);
    await list();
    document.body.dataset.accountReady = "true";
    $("owner-palette-open").hidden=false;
    if (panel === "account") $("settings-title").focus({preventScroll:true});
    $("owner-logout").hidden = false;
    document.querySelector('#sections [data-panel="notes"]').hidden=false;
    document.querySelector('#sections [data-panel="files"]').hidden=false;
    document.querySelector('#sections [data-panel="terminal"]').hidden=false;
    return;
  }
  registrationOpen = Boolean(info.registration_open);
  // A fresh, explicitly staged deployment already has its one-time setup
  // code. Direct visitors should see registration before the model wizard.
  ownerMode(registrationOpen && location.pathname !== "/login",true);
  $("owner-entry").hidden = false;
  $("owner-heading").focus();
}
$("owner-mode").onclick = () => {
  ownerMode(ownerSecondFactor ? false : !registeringOwner,true);
  $("owner-status").textContent = "";
  $("owner-heading").focus();
};
action(ownerForm, async () => {
  const isRegistration = registeringOwner;
  const endpoint = isRegistration ? "register" : "login";
  const fields = ownerForm.elements;
  if (isRegistration && fields.repeat.value !== fields.password.value) {
    $("owner-status").textContent = "Passwords do not match. Confirm the new owner password.";
    fields.repeat.value = "";
    fields.repeat.focus();
    return;
  }
  const pending=ownerSecondFactor;
  const data=pending?{...pending.primary,code:fields.code.value}:{username:fields.username.value,password:fields.password.value};
  if(registeringOwner)data.setup_code=fields.setup_code.value;
  fields.password.value = fields.setup_code.value = fields.code.value = fields.repeat.value = "";
  $("owner-status").textContent = "";
  try {
    const result = await api("account/"+endpoint,data);
    if(isRegistration){if(!result.registered)throw Error("Owner registration did not complete.");setupClaim="";location.replace("/login");return;}
    if(!pending && result.mfa_required){showOwnerSecondFactor(data,result.methods);return;}
    if(!result.authenticated)throw Error("Could not sign in.");
    clearOwnerSecondFactor();setupClaim="";location.replace("/");
  } catch(error) { $("owner-status").textContent = error.message; }
});
function renderTotpQr(id,qr){
  const c=$(id),ctx=c.getContext("2d");ctx.clearRect(0,0,c.width,c.height);c.hidden=true;
  if(!Array.isArray(qr)||qr.length<21||qr.length>177||!qr.every(row=>typeof row==="string"&&row.length===qr.length&&/^[01]+$/.test(row)))return;
  const unit=4,quiet=4;c.width=c.height=(qr.length+quiet*2)*unit;
  ctx.fillStyle="#fff";ctx.fillRect(0,0,c.width,c.height);ctx.fillStyle="#000";
  qr.forEach((row,y)=>{for(let x=0;x<row.length;x++)if(row[x]==="1")ctx.fillRect((x+quiet)*unit,(y+quiet)*unit,unit,unit);});
  c.hidden=false;
}
const teamHeading=$("team-heading"), teamStatus=$("team-entry-status");
const teamChange=$("team-change"), teamTotp=$("team-totp");
let teamOwner=false, teamSeedActive=false, teamEnabled=false;
const teamToolLabels=Object.freeze({text_stats:"Text statistics",format_json:"Format JSON"});
function showTeamEntry(info) {
  teamOwner=Boolean(info.owner_totp_required);
  const member=info.member, phase=teamOwner?1:member.phase;
  $("owner-entry").hidden=true;
  $("team-entry").hidden=false;
  $("member-palette-open").hidden=phase!==2;
  $("team-change").hidden=phase!==0;
  $("team-totp").hidden=phase!==1;
  $("team-current-row").hidden=!teamOwner;
  teamTotp.elements.current.required=teamOwner;
  $("team-chat").hidden=phase!==2 || !member?.chat;
  $("team-conversation").hidden=$("team-chat").hidden;
  if (!$("team-chat").hidden) void teamChatOperation(async()=> {
    await teamChatList();
    const first=teamChatRows[0];
    if(first) await teamChatOpen(first.id);
  });
  $("team-knowledge").hidden=phase!==2 || !member?.knowledge;
  $("member-notes").hidden=phase!==2 || !(member?.workspace?.includes("notes") || member?.workspace?.includes("files"));
  $("member-notes").dataset.profile=member?.profile??"";
  if(!$("member-notes").hidden) memberNotes?.open(member.profile);
  else memberNotes?.clear();
  $("member-files").hidden=phase!==2 || !member?.workspace?.includes("files");
  if(!$("member-files").hidden) memberFiles?.open(member.profile);
  else memberFiles?.clear();
  $("member-tasks").hidden=phase!==2 || !member?.workspace?.includes("tasks");
  if(!$("member-tasks").hidden) memberTasks?.open(member.profile,Boolean(member.chat));
  else memberTasks?.clear();
  const granted=phase===2 ? (member?.tools ?? []).filter(t=>Object.hasOwn(teamToolLabels,t)) : [];
  $("team-tools").hidden=!granted.length;
  $("team-tools").elements.tool.replaceChildren(...granted.map(t=>new Option(teamToolLabels[t],t)));
  teamHeading.textContent=phase===0?"Choose your password":phase===1?"Protect your account":"Shared workspace";
  $("team-entry-note").textContent=phase===0?"Replace your temporary password to continue.":phase===1
    ?"Connect your authenticator before opening Lauren."
    : "Signed in as "+member.username+". Your group controls what you can use.";
  teamHeading.focus();
}
action(teamChange,async()=>{
  const fields=teamChange.elements;
  if (fields.password.value!==fields.repeat.value) { teamStatus.textContent="Passwords do not match."; return; }
  const password=fields.password.value;
  teamChange.reset();
  try { await api("team/enroll",{op:"change",password}); location.reload(); }
  catch(e) { teamStatus.textContent=e.message; }
});
action(teamTotp,async()=>{
  const fields=teamTotp.elements, current=fields.current.value, code=fields.code.value;
  try {
    if (!teamSeedActive) {
      const response=teamOwner?await api("account/totp/begin",{current}):await api("team/enroll",{op:"begin_mfa"});
      $("team-seed").textContent=response.secret; renderTotpQr("team-totp-qr",response.qr);
      $("team-enrollment").hidden=false;
      $("team-totp-submit").textContent="Verify and continue";
      fields.code.required=true;
      teamSeedActive=true;
      fields.code.focus();
    } else {
      fields.code.value="";
      if(teamOwner) await api("account/totp/confirm",{current,code});
      else await api("team/enroll",{op:"confirm_mfa",code});
      $("team-seed").textContent=""; renderTotpQr("team-totp-qr",null);
      teamTotp.reset();
      history.replaceState(null,"",teamOwner?"/#account":"/");
      location.reload();
    }
    teamStatus.textContent="";
  } catch(e) { teamStatus.textContent=e.message; }
});
$("team-signout").onclick=async()=>{
  try {
    await api("account/logout");
    ++teamChatEpoch;
    $("team-chat").reset();
    teamChatShow(null);
    clearBrowserSession();
    location.replace("/login");
  }
  catch(e) { teamStatus.textContent=e.message; }
};
const teamChatForm=$("team-chat"), teamChatSelect=$("team-chat-list");
const teamChatRename=$("team-chat-title");
let teamChatCurrent=null, teamChatRows=[], teamChatBusy=false, teamChatEpoch=0;
const teamChatRequest=(op,fields={})=>api("team/workspace",{op,...fields});
function teamChatOptions() {
  teamChatSelect.replaceChildren(new Option("New conversation",""),
    ...teamChatRows.map(row=>new Option(row.title,row.id)));
  teamChatSelect.value=teamChatCurrent?.id||"";
}
function teamChatShow(chat) {
  teamChatCurrent=chat;
  teamChatRename.hidden=!chat;
  teamChatRename.elements.title.value=chat?.title||"";
  $("team-chat-retention").hidden=!chat?.omitted;
  const nodes=(chat?.turns||[]).map(([prompt,reply])=>{
    const article=document.createElement("article"), user=document.createElement("p"),
      assistant=document.createElement("p"), input=document.createElement("pre"),
      output=document.createElement("pre");
    user.textContent="You"; assistant.textContent="Lauren";
    input.textContent=prompt; output.textContent=reply;
    article.append(user,input,assistant,output);
    return article;
  });
  const transcript=$("team-chat-reply");
  transcript.replaceChildren(...nodes);
  transcript.scrollTop=transcript.scrollHeight;
  teamChatOptions();
}
async function teamChatOperation(work) {
  if(teamChatBusy) return;
  teamChatBusy=true;
  const epoch=teamChatEpoch;
  const controls=[teamChatSelect,$("team-chat-new"),$("team-chat-delete"),
    ...teamChatRename.querySelectorAll("button,input"),
    ...teamChatForm.querySelectorAll("button,input,textarea")];
  controls.forEach(node=>node.disabled=true);
  try {
    teamStatus.textContent="";
    await work(epoch);
  } catch(error) {
    if(epoch!==teamChatEpoch) return;
    teamStatus.textContent=error.message;
    if(error.status===401||error.status===403) {
      teamChatRows=[];
      teamChatShow(null);
      teamChatForm.reset();
      $("team-conversation").hidden=teamChatForm.hidden=true;
    }
  } finally {
    controls.forEach(node=>node.disabled=false);
    teamChatBusy=false;
  }
}
async function teamChatList() {
  const epoch=teamChatEpoch;
  const list=await teamChatRequest("chat_list");
  if(epoch!==teamChatEpoch) return;
  teamChatRows=list.chats;
  teamChatOptions();
}
async function teamChatOpen(id) {
  const epoch=teamChatEpoch;
  const chat=await teamChatRequest("chat_read",{id});
  if(epoch===teamChatEpoch) teamChatShow(chat);
}
const teamChatReference=()=>({id:teamChatCurrent.id,revision:teamChatCurrent.revision});
function teamChatDiscardDraft() {
  return !teamChatForm.elements.prompt.value.trim() || window.confirm("Discard this unsent draft?");
}
teamChatSelect.onchange=()=>{
  const id=teamChatSelect.value;
  if(!teamChatDiscardDraft()) {teamChatOptions();return;}
  void teamChatOperation(async()=>{
    if(id) await teamChatOpen(id);
    else teamChatShow(null);
    teamChatForm.reset();
  });
};
$("team-chat-new").onclick=()=>{
  if(!teamChatDiscardDraft()) return;
  teamChatForm.reset();
  teamChatShow(null);
  teamChatForm.elements.prompt.focus();
};
teamChatRename.addEventListener("submit",event=>{
  event.preventDefault();
  void teamChatOperation(async epoch=>{
    if(!teamChatCurrent) return;
    const updated=await teamChatRequest("chat_rename",{
      conversation:teamChatReference(),title:teamChatRename.elements.title.value
    });
    if(epoch!==teamChatEpoch) return;
    teamChatShow({...teamChatCurrent,...updated});
    await teamChatList();
  });
});
$("team-chat-refresh").onclick=()=>{
  if(!teamChatCurrent) return;
  void teamChatOperation(async()=> {
    await teamChatOpen(teamChatCurrent.id);
    await teamChatList();
  });
};
$("team-chat-delete").onclick=()=>{
  if(!teamChatCurrent || !window.confirm("Delete this saved conversation from all your devices?")) return;
  void teamChatOperation(async epoch=>{
    await teamChatRequest("chat_delete",{conversation:teamChatReference()});
    if(epoch!==teamChatEpoch) return;
    teamChatForm.reset();
    teamChatShow(null);
    await teamChatList();
  });
};
teamChatForm.addEventListener("submit",event=>{
  event.preventDefault();
  const prompt=teamChatForm.elements.prompt.value.trim();
  const include_recent=teamChatForm.elements.recent.checked;
  if(!prompt) return;
  void teamChatOperation(async epoch=>{
    if(!teamChatCurrent) {
      const chat=await teamChatRequest("chat_create",{title:"New conversation"});
      if(epoch!==teamChatEpoch) return;
      teamChatRows.unshift(chat);
      teamChatShow(chat);
    }
    const conversation=teamChatReference();
    const result=await teamChatRequest("chat",{prompt,conversation,include_recent});
    if(epoch!==teamChatEpoch) return;
    teamChatForm.reset();
    const saved=result.conversation;
    // Reopen only when the server evicted old turns, to reflect the retained
    // window without sending a prompt or asking the model to replay it.
    if(saved.omitted) await teamChatOpen(saved.id);
    else teamChatShow({...teamChatCurrent,revision:saved.revision,title:saved.title,
      turns:[...teamChatCurrent.turns,[prompt,saved.retained]],omitted:saved.omitted});
    await teamChatList();
  });
});
window.addEventListener("pageshow",event=>{
  if(event.persisted && !$("team-conversation").hidden) {
    teamChatRows=[];
    teamChatShow(null);
    teamChatForm.reset();
    location.reload();
  }
});
action($("team-knowledge"),async()=>{
  try {
    const r=await api("team/workspace",{op:"search",query:$("team-knowledge").elements.query.value});
    const rows=r.results.map(row=>{
      const li=document.createElement("li"), source=document.createElement("strong"), excerpt=document.createElement("p");
      source.textContent=row.source;
      excerpt.textContent=row.excerpt;
      li.append(source,excerpt);
      return li;
    });
    $("team-search-results").replaceChildren(...rows);
    teamStatus.textContent=r.results.length?"":"No matching knowledge.";
  } catch(e) { teamStatus.textContent=e.message; }
});
action($("team-tools"),async()=>{
  const form=$("team-tools"), output=$("team-tool-output");
  output.textContent="";
  try {
    const result=await api("team/workspace",{op:"tool",tool:form.elements.tool.value,input:form.elements.input.value});
    output.textContent=result.formatted ?? JSON.stringify(result,null,2);
    teamStatus.textContent="";
  } catch(e) { teamStatus.textContent=e.message; }
});
function adminOptions(select,items) {
  const value=select.value;
  select.replaceChildren(...items.map(s=>new Option(s,s)));
  if(items.includes(value)) select.value=value;
}
function hideInvitePassword() {
  $("team-invitation").hidden=true;
  $("team-invite-password").textContent="";
}
$("team-invite-clear").onclick=hideInvitePassword;
let adminGeneration=0, accessPreviewEpoch=0, accessPreviewOpener=null;
function closeAccessPreview(restore=false) {
  accessPreviewEpoch++;
  $("team-access-preview").hidden=true;
  $("team-access-summary").textContent="";
  $("team-access-details").replaceChildren();
  if (restore && accessPreviewOpener?.isConnected) accessPreviewOpener.focus();
  accessPreviewOpener=null;
}
$("team-access-close").onclick=()=>closeAccessPreview(true);
async function previewAccess(payload, opener) {
  const epoch=++accessPreviewEpoch;
  accessPreviewOpener=opener;
  $("team-access-preview").hidden=false;
  $("team-access-title").focus();
  $("team-access-summary").textContent="Checking saved permissions…";
  $("team-access-details").replaceChildren();
  try {
    const item=await api("team/admin",{op:"preview",...payload});
    if(epoch!==accessPreviewEpoch || panel!=="users-groups") return;
    const label={proposed:"Available after password and MFA setup",active:"Active member policy",disabled:"Blocked: account disabled",
      expired:"Blocked: temporary password expired",password_pending:"Blocked until temporary password is changed and enrollment is complete",
      mfa_pending:"Blocked until MFA is enrolled"}[item.state];
    const allowed=item.state==="active" || item.state==="proposed";
    $("team-access-summary").textContent=(payload.username ? payload.username+" · " : "")+(label || "Access unavailable");
    const line=(name,value)=>{
      const li=document.createElement("li");
      const term=document.createElement("strong");
      term.textContent=name+": ";
      li.append(term,document.createTextNode(value));
      return li;
    };
    const choices=[
      line("Group",item.group),
      line("Profile",item.profile),
      line("Chat",!allowed ? "Unavailable at current enrollment state" : item.chat ? "Allowed by group" : "Blocked by group"),
      line("Knowledge",!allowed ? "Unavailable at current enrollment state" : !item.knowledge ? "Blocked by group" :
        !item.sources.length ? "No sources selected" : item.sources.join(", ")),
      ...Object.entries(teamToolLabels).map(([id,name])=>line(name,
        !item.group_tools.includes(id) ? "Blocked by group" : !item.tools.includes(id) ? "Blocked for this user" :
        !allowed ? "Unavailable at current enrollment state" : "Allowed"))
    ];
    $("team-access-details").replaceChildren(...choices);
  } catch (error) {
    if(epoch===accessPreviewEpoch && panel==="users-groups") $("team-access-summary").textContent=error.message;
  }
}
$("team-preview-group").onclick=event=>{
  const group=$("team-invite").elements.group.value;
  if(group) void previewAccess({group},event.currentTarget);
};
$("team-invite").elements.group.addEventListener("change",()=>closeAccessPreview());
function applyAdminPassword(result) {
  if(result.temporary_password && panel==="users-groups") {
    $("team-invite-password").textContent=result.username+": "+result.temporary_password;
    $("team-invitation").hidden=false;
  }
}
async function loadTeamSettings() {
  $("team-admin").hidden = true;
  $("team-gate").hidden = true;
  try {
    const info = await api("account/status");
    if (panel !== "users-groups") return;
    if (info.team && info.authenticated && !info.member && (info.totp_enabled || info.passkey_enabled)) await refreshTeamAdmin();
    else $("team-gate").hidden = false;
  } catch {
    if (panel === "users-groups") $("team-gate").hidden = false;
  }
}
function teamRow(values) {
  const row = document.createElement("tr");
  values.forEach((value,index)=>{
    const cell=document.createElement(index===0?"th":"td");
    if(index===0)cell.scope="row";
    cell.textContent=value; row.append(cell);
  });
  return row;
}
$("team-add-group").onclick=()=>{
  const form=$("team-group");
  form.reset(); form.elements.namedItem("name").readOnly=false;
  $("team-group-editor").open=true;
  form.elements.namedItem("name").focus();
};
const workspaceLabels=Object.freeze({notes:"Notes",files:"Files",files_write:"Edit files",tasks:"Tasks"});
function workspaceChecks(parent,current,legend) {
  const section=document.createElement("fieldset"), heading=document.createElement("legend"), fields=new Map();
  heading.textContent=legend;section.append(heading);
  for(const [key,label] of Object.entries(workspaceLabels)){
    const checkbox=document.createElement("input"), group=document.createElement("label");
    checkbox.type="checkbox";checkbox.checked=current?.includes(key) ?? false;
    fields.set(key,checkbox);group.append(checkbox,document.createTextNode(" "+label));section.append(group);
  }
  parent.append(section);
  return ()=>[...fields].filter(([,checkbox])=>checkbox.checked).map(([name])=>name);
}
async function refreshTeamAdmin() {
  const generation=++adminGeneration;
  const result=await api("team/admin",{op:"list"});
  if(generation!==adminGeneration || panel!=="users-groups") return;
  $("team-admin").hidden=false;
  const gf=$("team-group").elements;
  adminOptions(gf.profile,botProfiles.map(p=>p.name));
  adminOptions($("team-invite").elements.group,result.groups.map(g=>g.name));
  $("team-groups").replaceChildren(...result.groups.map(g=>{
    const row=teamRow([g.name,g.profile,[g.chat?"Chat":"",g.knowledge?"Knowledge":"",...(g.tools??[])].filter(Boolean).join(", ") || "None"]), edit=document.createElement("button");
    edit.type="button"; edit.textContent="Edit "+g.name;
    edit.onclick=()=>{
      $("team-group-editor").open=true;
      gf.namedItem("name").focus();
      gf.namedItem("name").readOnly=true;
      gf.namedItem("name").value=g.name;gf.profile.value=g.profile;gf.chat.checked=g.chat;gf.knowledge.checked=g.knowledge;
      gf.sources.value=(g.sources ?? []).join("\n");
      for (const name of Object.keys(teamToolLabels)) gf[name].checked=g.tools?.includes(name) ?? false;
    };
    const cell=row.insertCell();
    const options=document.createElement("details"), summary=document.createElement("summary");
    summary.textContent="Workspace access"; options.append(summary);
    const read=workspaceChecks(options,g.workspace,"Group can access");
    const apply=document.createElement("button");apply.type="button";apply.textContent="Save workspace access";
    apply.onclick=()=>{if(confirm("Change workspace access for "+g.name+"? This signs out its members."))
      void runTeamAdmin({op:"save_workspace",group:g.name,allowed:read()});};
    options.append(apply);cell.append(edit,options);return row;
  }));
  $("team-users").replaceChildren(...result.members.map(m=>{
    const tr=teamRow([m.username,m.group,(m.enabled?"Enabled":"Disabled")+" · "+["Temporary password","MFA setup","Active"][m.phase]]);
    const row=document.createElement("details"), summary=document.createElement("summary");
    summary.textContent="Edit"; summary.setAttribute("aria-label","Edit "+m.username);
    row.append(summary); tr.insertCell().append(row);
    const select=document.createElement("select");select.setAttribute("aria-label","Group for "+m.username);
    adminOptions(select,result.groups.map(g=>g.name));select.value=m.group;
    row.append(select);
    const restrictions=document.createElement("fieldset"), title=document.createElement("legend"), disallow={};
    title.textContent="Tool restrictions for "+m.username;restrictions.append(title);
    for(const [tool,label] of Object.entries(teamToolLabels)) {
      const check=document.createElement("input"), item=document.createElement("label");
      check.type="checkbox";check.checked=m.denied_tools?.includes(tool) ?? false;
      disallow[tool]=check;item.append(check,document.createTextNode(" Block "+label));restrictions.append(item);
    }
    row.append(restrictions);
    const readBlockedWorkspace=workspaceChecks(row,m.denied_workspace,"Block workspace features for this user");
    const preview=document.createElement("button");
    preview.type="button";
    preview.textContent="Preview access";
    preview.setAttribute("aria-label","Preview access for "+m.username);
    preview.onclick=()=>{void previewAccess({username:m.username},preview);};
    row.append(preview);
    const buttons=[
      ["Assign group",()=>({op:"assign",group:select.value})],
      ["Save tool restrictions",()=>({op:"restrict_tools",denied_tools:Object.keys(disallow).filter(t=>disallow[t].checked)})],
      ["Save workspace restrictions",()=>({op:"restrict_workspace",denied:readBlockedWorkspace()})],
      ["Reset password",()=>({op:"reset"})],
      [m.enabled?"Disable user":"Enable user",()=>({op:"set_enabled",enabled:!m.enabled})],
      ...(m.phase===2?[[m.mfa_required?"Exempt from MFA":"Require MFA",()=>({op:"require_mfa",required:!m.mfa_required})]]:[]),
    ];
    for (const [label,payload] of buttons) {
      const button=document.createElement("button");button.type="button";button.textContent=label;
      button.onclick=async()=>{
        if (!confirm(label+" for "+m.username+"? This signs out the user.")) return;
        await runTeamAdmin({username:m.username,...payload()});
      };
      row.append(button);
    }
    return tr;
  }));
}
async function runTeamAdmin(payload) {
  closeAccessPreview();
  hideInvitePassword();
  $("team-admin-status").textContent="";
  try {
    const result=await api("team/admin",payload);
    if(panel!=="users-groups") return;
    applyAdminPassword(result);
    await refreshTeamAdmin();
    $("team-admin-status").textContent="Saved.";
  } catch(e) { $("team-admin-status").textContent=e.message; }
}
action($("team-group"),async()=>{
  const f=$("team-group").elements;
  const sources=f.knowledge.checked ? f.sources.value.split(/\r?\n/).map(s=>s.trim()).filter(Boolean) : [];
  const tools=Object.keys(teamToolLabels).filter(t=>f[t].checked);
  await runTeamAdmin({op:"save_group",name:f.namedItem("name").value,profile:f.profile.value,chat:f.chat.checked,knowledge:f.knowledge.checked,sources,tools});
});
action($("team-invite"),async()=>{
  const f=$("team-invite").elements;
  await runTeamAdmin({op:"invite",username:f.username.value,group:f.group.value});
});
const accountPasswordForm = $("account-password-form"), accountTotpForm = $("account-totp-form"), accountPasskeyForm = $("account-passkey-form");
let passkeyRevoking = "";
const securityForms = {password:accountPasswordForm,totp:accountTotpForm,passkey:accountPasskeyForm};
function closeSecurityEditor(kind) {
  const form = securityForms[kind];
  form.reset(); form.hidden = true;
  if(kind==="totp") {
    accountTotpSetup=false;
    $("account-totp-seed").textContent="";
    renderTotpQr("account-totp-qr",null);
    $("account-totp-setup").hidden=true;
    renderAccountTotp();
  }
  if(kind==="passkey") passkeyAbort?.abort();
}
function openSecurityEditor(kind, revoke="") {
  for (const id of Object.keys(securityForms)) closeSecurityEditor(id);
  accountSecurityEpoch++;
  if(kind==="passkey") {
    passkeyRevoking=revoke;
    $("account-passkey-action").hidden=revoke;
    $("account-passkey-remove").hidden=!revoke;
  }
  $("account-"+kind+"-status").textContent="";
  securityForms[kind].hidden=false;
  securityForms[kind].elements.current.focus();
}
for (const kind of Object.keys(securityForms)) {
  $("account-"+kind+"-open").onclick=()=>openSecurityEditor(kind);
  document.querySelector('[data-close-security="'+kind+'"]').onclick=()=>{
    accountSecurityEpoch++;
    closeSecurityEditor(kind);
    $("account-"+kind+"-open").focus();
  };
}

let passkeyAbort = null;
let accountTotpActive = false, accountTotpSetup = false, accountSecurityEpoch = 0;
function clearAccountSecrets() {
  adminGeneration++;
  closeAccessPreview();
  hideInvitePassword();
  accountSecurityEpoch++;
  for(const kind of Object.keys(securityForms)) closeSecurityEditor(kind);
}
function renderAccountTotp() {
  $("account-totp-state").textContent = accountTotpActive ? "Authenticator is on." : "Authenticator is off.";
  $("account-totp-open").textContent = accountTotpActive ? "Revoke" : "Set up";
  $("account-totp-action").textContent = accountTotpActive ? "Remove authenticator" : accountTotpSetup ? "Verify and enable" : "Set up authenticator";
  const asksCode = accountTotpActive || accountTotpSetup;
  $("account-totp-code").hidden = !asksCode;
  accountTotpForm.elements.code.required = asksCode;
}
async function refreshAccountSecurity() {
  const epoch = ++accountSecurityEpoch;
  try {
    const info = await api("account/status");
    if (epoch !== accountSecurityEpoch || panel !== "account") return;
    if (!info.authenticated) { goToOwnerLogin(); return; }
    $("account-password-card").hidden = false;
    $("account-password-state").textContent = "Last password change: " + (info.password_changed_at ? new Intl.DateTimeFormat(undefined,{dateStyle:"medium",timeStyle:"short"}).format(info.password_changed_at*1000) : "Not recorded");
    $("account-totp-host-note").hidden = Boolean(info.totp_available);
    $("account-passkey-host-note").hidden = Boolean(info.passkey_available);
    $("account-totp-card").hidden = !info.totp_available;
    accountTotpActive = Boolean(info.totp_enabled);
    onboardingOwnerMfa = accountTotpActive || Boolean(info.passkey_enabled);
    renderOnboarding();
    $("account-passkey-card").hidden = !info.passkey_available;
    $("account-passkey-code").hidden = !accountTotpActive;
    accountPasskeyForm.elements.code.required = accountTotpActive;
    const keys=info.passkeys ?? [];
    $("account-passkeys-list").replaceChildren(...keys.map((id,i)=>{
      const item=document.createElement("li"), label=document.createElement("span"), button=document.createElement("button");
      label.textContent="Passkey "+(i+1)+" · "+id.slice(0,8);
      button.type="button"; button.textContent="Revoke";
      button.setAttribute("aria-label","Revoke passkey "+(i+1));
      button.onclick=()=>openSecurityEditor("passkey",id);
      item.append(label,button); return item;
    }));
    $("account-passkey-open").disabled = !passkeySupported() || keys.length >= 16;

    $("account-passkey-action").disabled = !passkeySupported();

    $("account-passkey-state").textContent = keys.length ? keys.length + (keys.length === 1 ? " passkey on" : " passkeys on") : "No passkeys enrolled.";
    if (info.passkey_available && !passkeySupported()) $("account-passkey-status").textContent = "This browser does not provide passkeys.";
    $("change-password-code").hidden = !accountTotpActive;
    accountPasswordForm.elements.code.required = accountTotpActive;
    renderAccountTotp();
  } catch(error) {
    if (epoch === accountSecurityEpoch && panel === "account") $("account-status").textContent = error.message;
  }
}
action(accountPasswordForm, async () => {
  const fields = accountPasswordForm.elements, status = $("account-password-status");
  const attempt = {current:fields.current.value,new_password:fields.new_password.value,code:fields.code.value};
  const matched = attempt.new_password === fields.repeat.value;
  accountPasswordForm.reset();
  if (!matched) { status.textContent = "New passwords do not match."; return; }
  try {
    await api("account/password",attempt);
    if (panel === "account") {closeSecurityEditor("password"); status.textContent = "Password changed. Other sessions were signed out."; await refreshAccountSecurity();}
  } catch(error) { if (panel === "account") status.textContent = error.message; }
});
action(accountTotpForm, async () => {
  const fields = accountTotpForm.elements, status = $("account-totp-status");
  const operation = accountTotpActive ? "disable" : accountTotpSetup ? "confirm" : "begin";
  const epoch = accountSecurityEpoch;
  if (operation === "disable" && !confirm("Remove the authenticator requirement for this account?")) return;
  const attempt={current:fields.current.value,code:fields.code.value};
  accountTotpForm.reset();
  try {
    const result=await api("account/totp/"+operation,attempt);
    if (epoch !== accountSecurityEpoch || panel !== "account") return;
    if (operation === "begin") {
      $("account-totp-seed").textContent=result.secret; renderTotpQr("account-totp-qr",result.qr);
      $("account-totp-setup").hidden=false;
      accountTotpSetup=true;
      renderAccountTotp();
      status.textContent="Scan the QR code or enter the setup key, then enter the six-digit code from your authenticator.";
    } else {
      clearAccountSecrets();
      status.textContent=operation === "confirm" ? "Authenticator enabled. Other sessions were signed out." : "Authenticator removed. Other sessions were signed out.";
      await refreshAccountSecurity();
    }
  } catch(error) { if (epoch === accountSecurityEpoch && panel === "account") status.textContent = error.message; }
});
function passkeySupported() {
  return Boolean(window.PublicKeyCredential?.parseRequestOptionsFromJSON &&
    window.PublicKeyCredential?.parseCreationOptionsFromJSON && navigator.credentials?.get);
}
async function readPasskey(options, create, signal) {
  if (!passkeySupported()) throw Error("This browser does not provide passkeys.");
  const publicKey = create ? PublicKeyCredential.parseCreationOptionsFromJSON(options) : PublicKeyCredential.parseRequestOptionsFromJSON(options);
  const credential = await navigator.credentials[create?"create":"get"]({publicKey,signal});
  if (!credential?.toJSON) throw Error("This authenticator did not return a usable passkey.");
  return credential.toJSON();
}
$("owner-passkey-signin").onclick = async event => {
  const button=event.currentTarget, status=$("owner-status");
  button.disabled=true;
  status.textContent="Choose your passkey when the browser asks.";
  try {
    const pending=ownerSecondFactor;
    if(!pending?.methods?.passkey)throw Error("Enter your username and password first.");
    const options=await api("account/passkey/login/begin",pending.primary);
    const credential=await readPasskey(options.publicKey,false,AbortSignal.timeout(120000));
    const result=await api("account/passkey/login/finish",{attempt:options.attempt,credential});
    if (!result.authenticated) throw Error("Could not sign in with that passkey.");
    clearOwnerSecondFactor();
    location.replace("/");
  } catch(error) {
    status.textContent=error.name==="NotAllowedError" ? "Passkey cancelled or unavailable. Try again or use your authenticator app if enabled." : error.message;
  } finally { button.disabled=false; }
};
action(accountPasskeyForm,async event=>{
  const removing=passkeyRevoking;
  const fields=accountPasskeyForm.elements, status=$("account-passkey-status"), epoch=accountSecurityEpoch;
  if (removing && !confirm("Remove the enrolled passkey? You can still use your password.")) return;
  const attempt={current:fields.current.value,code:fields.code.value};
  accountPasskeyForm.reset();
  try {
    if (removing) {
      await api("account/passkey/remove",{...attempt,key_id:removing});
      if (epoch===accountSecurityEpoch && panel==="account") {
        closeSecurityEditor("passkey");
        status.textContent="Passkey removed. Other sessions were signed out.";
        await refreshAccountSecurity();
      }
      return;
    }
    passkeyAbort=new AbortController();
    const signal=AbortSignal.any([passkeyAbort.signal,AbortSignal.timeout(120000)]);
    const start=await api("account/passkey/register/begin",attempt,signal);
    if (epoch!==accountSecurityEpoch || panel!=="account") return;
    status.textContent="Save the passkey in Bitwarden or another authenticator.";
    const credential=await readPasskey(start.publicKey,true,signal);
    const activation=await api("account/passkey/register/finish",{attempt:start.attempt,enrollment:start.enrollment,credential},signal);
    if (epoch!==accountSecurityEpoch || panel!=="account") return;
    status.textContent="Choose the same passkey once more to verify it.";
    const assertion=await readPasskey(activation.publicKey,false,signal);
    await api("account/passkey/activate",{attempt:activation.attempt,enrollment:activation.enrollment,credential:assertion},signal);
    if (epoch===accountSecurityEpoch && panel==="account") {
      closeSecurityEditor("passkey");
      status.textContent="Passkey enrolled. Other sessions were signed out.";
      await refreshAccountSecurity();
    }
  } catch(error) {
    if (epoch===accountSecurityEpoch && panel==="account") status.textContent=error.name==="NotAllowedError" ? "Passkey setup didn’t finish. Your existing sign-in methods are unchanged." : error.message;
  } finally { passkeyAbort=null; }
});
async function signOut() {
  try {
    if (ownerAccounts) await api("account/logout");
    clearBrowserSession();
    location.replace(accessProxy && !teamEnabled ? "/cdn-cgi/access/logout" : ownerAccounts ? "/login" : "/");
  } catch (error) {
    $("topbar-action-status").hidden = false;
    $("topbar-action-status").textContent = error.message;
    $("account-status").textContent = error.message;
  }
}
$("owner-logout").onclick = signOut;

for (const copy of document.querySelectorAll("[data-setting-help],#settings-content [data-view] .section-intro>p:not([id])")) {
  if (copy.closest('[data-view="chat"],[data-view="overview"],[data-view="tasks"]') || !copy.textContent.trim()) continue;
  const button = document.createElement("button");
  button.type = "button";
  button.className = "info-tip icon-button";
  button.textContent = "ⓘ";
  button.setAttribute("aria-label","More information");
  button.setAttribute("aria-description",copy.textContent.trim());
  button.dataset.tip = copy.textContent.trim();
  const heading = copy.previousElementSibling;
  if (heading && /^H[1-4]$/.test(heading.tagName)) {
    const parent = document.createElement("div");
    parent.className = "info-heading";
    heading.before(parent);
    parent.append(heading,button);
    copy.remove();
  } else copy.replaceWith(button);
}
document.addEventListener("click", event=>{
  const current = event.target.closest(".info-tip");
  for (const other of document.querySelectorAll(".info-tip.is-open")) if (other !== current) other.classList.remove("is-open");
  if (current) current.classList.toggle("is-open");
});
document.addEventListener("keydown", event=>{
  if (event.key === "Escape") document.querySelectorAll(".info-tip.is-open").forEach(tip=>tip.classList.remove("is-open"));
});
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
