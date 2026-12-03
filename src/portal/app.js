"use strict";
const $ = id => document.getElementById(id);
const fragment = location.hash.slice(1);
const freshToken = /^[a-f0-9]{64}$/.test(fragment) ? fragment : null;
let token = freshToken;
try {
  if (freshToken) sessionStorage.setItem("laurenPortal", freshToken);
  else token = sessionStorage.getItem("laurenPortal");
} catch { /* The initial token still works when browser storage is unavailable. */ }
if (freshToken) history.replaceState(null, "", "/");
const pages = {
  overview:["Workspace","Overview","Set up your profile, then test it before connecting a messaging platform."],
  chat:["Workspace","Chat","Talk to your selected profile locally."],
  memory:["Workspace","Memory & knowledge","Manage the local references this profile can use in chat."],
  model:["Configuration","Model","Choose a provider, a primary model, and optional fallbacks."],
  persona:["Configuration","Persona","Control the identity and behavior files for this profile."],
  vault:["Configuration","Vault","Save encrypted provider and messaging credentials."],
  channels:["Operations","Channels","Configure the platforms and people that may reach this profile."],
  gateway:["Operations","Gateway","Start, stop, or restart messaging without leaving the dashboard."],
  advanced:["Operations","Tools & handoff","See configured tools and control which profiles may receive handoffs."]
};
function routeFromHash() {
  const value = location.hash.slice(1);
  return Object.hasOwn(pages,value) ? value : "overview";
}
let selected = "", revision = "", panel = routeFromHash(), providers = {}, timer = null, qrUrl = "", dirty = false;
const profile = $("profile");
let profileRequest = 0, pairing = null, loadedProvider = "", fallbackDirty = false;
let historyPairs = [], chatEpoch = 0, referenceEpoch = 0, activeVault = false;
let referencePage = 1, referenceFilter = {query:"",kind:""}, platform = "telegram";
function status(text, isError = false) {
  $("status").textContent = text;
  $("status").classList.toggle("error", isError);
}
async function api(route, body = {}, signal) {
  const response = await fetch("/api/" + route, {
    method: "POST", cache: "no-store", signal,
    headers: {"Authorization": "Bearer " + token, "Content-Type": "application/json"},
    body: JSON.stringify(body)
  });
  if (response.headers.get("content-type") === "image/svg+xml") {
    return {img: await response.blob(), seconds: response.headers.get("x-qr-seconds")};
  }
  const data = await response.json();
  if (!response.ok) {
    const error = Error(data.error || "Settings request failed.");
    error.status = response.status;
    throw error;
  }
  return data;
}
function stopPreview() {
  if (qrUrl) URL.revokeObjectURL(qrUrl);
  qrUrl = "";
  $("qr").removeAttribute("src");
  $("qr").hidden = true;
}
function showPanel(view) {
  if (view !== "channels") stopPreview();
  if (view !== "model") $("catalog-pass").value = "";
  panel = view;
  if (view !== "chat") $("chat-form").elements.passphrase.value = "";
  if (view !== "gateway") $("gateway-form").elements.passphrase.value = "";
  if (view !== "vault") $("secret").reset();
  const [group,title,description] = pages[view];
  $("page-group").textContent = group;
  $("page-title").textContent = title;
  $("page-description").textContent = description;
  $("breadcrumb").textContent = title;
  $("mobile-current").textContent = title;
  document.title = title + " · Lauren";
  for (const block of document.querySelectorAll("[data-view]")) block.hidden = block.dataset.view !== view;
  for (const button of $("sections").querySelectorAll("button[data-panel]")) {
    if (button.dataset.panel === view) button.setAttribute("aria-current","page");
    else button.removeAttribute("aria-current");
  }
  $("save").hidden = !["model","persona","channels","advanced"].includes(view);
  $("provider-section").hidden = view !== "model";
  renderPairing();
  if (view === "memory" && selected) refreshReferences();
  if (view === "gateway" && selected) gatewayAction("status");
}
function updateProviderNote() {
  const provider = providers[profile.elements.provider.value];
  $("provider-url").textContent = provider ? provider.protocol + " · " + provider.base_url : "";
}
async function list(preferred) {
  const result = await api("profiles");
  revision = result.revision;
  $("profiles").replaceChildren();
  $("create").hidden = false;
  $("create-panel").hidden = false;
  for (const item of result.profiles) {
    const button = document.createElement("button");
    button.textContent = item.name;
    button.dataset.name = item.name;
    button.title = item.name;
    button.onclick = () => {
      if ((dirty || fallbackDirty) && !confirm("Discard unsaved profile changes?")) return;
      openProfile(item.name).catch(e => status(e.message, true));
    };
    $("profiles").append(button);
  }
  await openProfile(preferred || result.profiles[0].name);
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
    $("gateway-form").reset();
    $("secret").reset();
    $("reference-filter").reset();
    $("reference-create").open = false;
    referenceFilter = {query:"",kind:""};
    referencePage = 1;
    showPlatform("telegram");
  }
  if (selected !== name || revision !== result.revision) resetChat();
  selected = name;
  activeVault = result.vault;
  $("chat-unlock").hidden = !activeVault;
  $("gateway-unlock").hidden = !activeVault;
  $("chat-route").textContent = result.settings.model + " · " + result.settings.provider;
  $("reference-folders").textContent = "Markdown folders: profiles/" + name + "/memory/ and profiles/" + name + "/knowledge/ beside lauren.toml.";
  revision = result.revision;
  providers = result.providers;
  loadedProvider = result.settings.provider;
  $("catalog-pass").value = "";
  $("catalog-vault").hidden = !result.vault || !result.settings.key_ref;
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
  $("title").textContent = name;
  $("active-profile").hidden = false;
  $("welcome").textContent = name === "personal" ? "Your personal workspace" : name;
  $("overview-model").textContent = result.settings.model;
  $("overview-provider").textContent = result.settings.provider;
  $("overview-vault").textContent = result.vault ? "Configured" : "Not configured";
  $("overview-channels").textContent = ["telegram","slack","whatsapp"].filter(c => result.settings[c])
    .map(c => ({telegram:"Telegram",slack:"Slack",whatsapp:"WhatsApp"})[c]).join(", ") || "None";
  $("confirm").hidden = result.vault;
  $("vault").hidden = true;
  renderFallback(result.fallback);
  $("tools-info").textContent = "MCP: " + (result.mcp.join(", ") || "None") + " · Skills: " + (result.skills.join(", ") || "None");
  for (const button of $("profiles").querySelectorAll("button")) button.setAttribute("aria-current", String(button.dataset.name === name));
  $("sections").hidden = false;
  $("mobile-menu").hidden = false;
  profile.hidden = false;
  dirty = false;
  updateDirty();
  updateProviderNote();
  showPanel(panel);
  status("");
}
function action(form, handler) {
  form.addEventListener("submit", async event => {
    event.preventDefault();
    const button = form.querySelector("button:not([type]),button[type=submit]");
    if (button.disabled) return;
    button.disabled = true;
    try { await handler(); }
    catch (error) { status(error.message, true); }
    finally { button.disabled = false; }
  });
}
function navigate(view, updateUrl = true) {
  if (!selected || !Object.hasOwn(pages,view)) return;
  if (updateUrl && view !== panel) history.pushState(null,"",view === "overview" ? "/" : "#" + view);
  showPanel(view);
  $("main").focus({preventScroll:true});
  window.scrollTo(0,0);
  mobileMenu(false);
}
function mobileMenu(open) {
  $("mobile-menu").setAttribute("aria-expanded",String(open));
  $("sections").classList.toggle("is-open",open);
}
$("mobile-menu").onclick = () => mobileMenu($("mobile-menu").getAttribute("aria-expanded") !== "true");
$("sections").addEventListener("keydown", event => {
  if (event.key === "Escape" && $("mobile-menu").getAttribute("aria-expanded") === "true") {
    mobileMenu(false);
    $("mobile-menu").focus();
  }
});
document.addEventListener("click", event => {
  const target = event.target.closest("[data-panel]");
  if (!target || !selected) return;
  event.preventDefault();
  navigate(target.dataset.panel);
});
document.querySelector(".skip-link").onclick = event => {
  event.preventDefault();
  $("main").focus();
};
window.addEventListener("popstate", () => navigate(routeFromHash(),false));
function showPlatform(name) {
  platform = name;
  for (const button of $("channel-tabs").querySelectorAll("button")) {
    button.setAttribute("aria-pressed", String(button.dataset.channel === name));
  }
  for (const fieldset of document.querySelectorAll("[data-platform]")) fieldset.hidden = fieldset.dataset.platform !== name;
  renderPairing();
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
  dirty = true;
  updateDirty();
  updateProviderNote();
});
action(profile, async () => {
  if (!profile.elements.model.value.trim()) {
    showPanel("model");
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
  const name = $("create").elements.namedItem("name").value.trim();
  const result = await api("create",{name, revision});
  $("create").reset();
  $("create-panel").open = false;
  await list(name);
  status(result.message);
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
  const passphrase = $("catalog-pass").value;
  $("catalog-pass").value = "";
  if (profile.elements.provider.value !== loadedProvider) {
    message.textContent = "Save the new provider and reference before loading models.";
    return;
  }
  message.textContent = "";
  button.disabled = true;
  try {
    const result = await api("models", {name, revision: loaded, passphrase});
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
    if (name === selected && loaded === revision) message.textContent = error.message;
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
function pairingVisible(attempt) {
  return attempt && selected === attempt.name && panel === "channels" && platform === "whatsapp";
}
function renderPairing() {
  const visible = pairingVisible(pairing);
  $("pair-info").textContent = visible ? pairing.message : "";
  $("pair").disabled = Boolean(pairing && !pairing.done);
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
  if (dirty || fallbackDirty) {
    $("pair-info").textContent = "Save profile changes before linking WhatsApp.";
    return;
  }
  clearTimeout(timer);
  const attempt = {name:selected, starting:true, message:"Starting WhatsApp pairing…"};
  pairing = attempt;
  renderPairing();
  try {
    const result = await api("pair", {name:attempt.name}, AbortSignal.timeout(5000));
    attempt.message = result.message;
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
function resetChat() {
  chatEpoch++;
  historyPairs = [];
  $("chat-lines").replaceChildren();
  $("chat-empty").hidden = false;
  $("chat-status").textContent = "";
  $("chat-form").reset();
}
function appendRecord(list, title, value) {
  const row = document.createElement("li");
  const label = document.createElement("strong");
  const body = document.createElement("p");
  row.dataset.role = title;
  label.textContent = title;
  body.textContent = value;
  row.append(label, body);
  list.append(row);
}
function boundedText(value) {
  // Four bytes per scalar is the UTF-8 upper bound.
  return Array.from(value).slice(0,600).join("");
}
$("chat-reset").onclick = resetChat;
action($("chat-form"), async () => {
  const form = $("chat-form"), name = selected, epoch = chatEpoch;
  if (dirty || fallbackDirty) throw Error("Save or discard settings changes before starting a model turn.");
  const prompt = form.elements.prompt.value.trim();
  if (!prompt) return;
  const body = {name,revision,prompt,history:historyPairs,use_context:form.elements.context.checked,
    passphrase:form.elements.passphrase.value};
  form.elements.passphrase.value = "";
  $("chat-status").textContent = "Waiting for the selected provider…";
  try {
    const result = await api("chat", body, AbortSignal.timeout(72000));
    if (epoch !== chatEpoch || name !== selected) return;
    $("chat-empty").hidden = true;
    appendRecord($("chat-lines"),"You",prompt);
    appendRecord($("chat-lines"),"Lauren",result.reply);
    $("chat-lines").lastChild.scrollIntoView({block:"nearest"});
    historyPairs = [...historyPairs,[boundedText(prompt),boundedText(result.reply)]].slice(-6);
    if (form.elements.prompt.value.trim() === prompt) form.elements.prompt.value = "";
    $("chat-status").textContent = "";
  } catch(error) {
    if (epoch === chatEpoch && name === selected) $("chat-status").textContent = error.message;
  }
});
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
    $("reference-total").textContent = result.total ? start + "–" + (start+result.records.length-1) + " of " + result.total + " records" : "";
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
let gatewayBusy = false;
async function gatewayAction(command) {
  if (gatewayBusy) return;
  const form = $("gateway-form");
  const controls = form.querySelectorAll("button");
  const changing = command === "start" || command === "restart";
  const message = $("gateway-status");
  if (changing && (dirty || fallbackDirty)) {
    message.textContent = "Save or discard settings changes first.";
    return;
  }
  gatewayBusy = true;
  controls.forEach(b => b.disabled = true);
  message.textContent = "Checking gateway…";
  try {
    const payload = {action:command,revision};
    if (changing) {
      payload.passphrase = form.elements.passphrase.value;
      form.elements.passphrase.value = "";
    }
    const result = await api("gateway",payload,AbortSignal.timeout(30000));
    $("gateway-state").textContent = result.state[0].toUpperCase() + result.state.slice(1);
    $("gateway-state").dataset.state = result.state;
    message.textContent = result.message;
  } catch(error) {
    if (command === "status") {
      $("gateway-state").textContent = "Unknown";
      $("gateway-state").dataset.state = "unknown";
    }
    message.textContent = error.message;
  }
  finally {
    controls.forEach(b => b.disabled = false);
    gatewayBusy = false;
  }
}
$("gateway-form").onclick = event => {
  if (event.target.dataset.action) gatewayAction(event.target.dataset.action);
};
$("gateway-form").onsubmit = event => event.preventDefault();
if (token) list().catch(e => status(e.message, true));
else status("Open the private URL printed by lauren portal. If it expired, restart the portal.", true);
