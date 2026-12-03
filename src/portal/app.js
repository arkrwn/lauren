"use strict";
const $ = id => document.getElementById(id);
const fragment = location.hash.slice(1);
if (/^[a-f0-9]{64}$/.test(fragment)) {
  sessionStorage.setItem("laurenPortal", fragment);
  history.replaceState(null, "", "/");
}
const token = sessionStorage.getItem("laurenPortal");
let selected = "", revision = "", panel = "model", providers = {}, timer = null, qrUrl = "", dirty = false;
const profile = $("profile");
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
  if (!response.ok) throw Error(data.error || "Settings request failed.");
  return data;
}
function stopPreview() {
  clearTimeout(timer);
  timer = null;
  if (qrUrl) URL.revokeObjectURL(qrUrl);
  qrUrl = "";
  $("qr").removeAttribute("src");
  $("qr").hidden = true;
}
function showPanel(view) {
  if (view !== "channels") stopPreview();
  panel = view;
  for (const block of document.querySelectorAll("[data-view]")) block.hidden = block.dataset.view !== view;
  for (const button of $("sections").querySelectorAll("button")) button.setAttribute("aria-current", String(button.dataset.panel === view));
  $("save").hidden = view === "vault";
  $("provider-section").hidden = view !== "model";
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
  for (const item of result.profiles) {
    const button = document.createElement("button");
    button.textContent = item.name;
    button.dataset.name = item.name;
    button.onclick = () => {
      if (dirty && !confirm("Discard unsaved profile changes?")) return;
      openProfile(item.name).catch(e => status(e.message, true));
    };
    $("profiles").append(button);
  }
  await openProfile(preferred || result.profiles[0].name);
}
async function openProfile(name) {
  stopPreview();
  const result = await api("profile", {name});
  selected = name;
  revision = result.revision;
  providers = result.providers;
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
  $("confirm").hidden = result.vault;
  $("vault").hidden = true;
  $("fallbacks").textContent = result.fallbacks + " fallback routes configured in TOML.";
  $("tools-info").textContent = "MCP: " + (result.mcp.join(", ") || "None") + " · Skills: " + (result.skills.join(", ") || "None");
  for (const button of $("profiles").querySelectorAll("button")) button.setAttribute("aria-current", String(button.dataset.name === name));
  $("sections").hidden = false;
  profile.hidden = false;
  $("pair-info").textContent = "";
  $("cancel").hidden = true;
  dirty = false;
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
$("sections").onclick = event => {
  const view = event.target.dataset.panel;
  if (view) showPanel(view);
};
profile.addEventListener("input", () => { dirty = true; updateProviderNote(); });
action(profile, async () => {
  const settings = Object.fromEntries(Array.from(profile.elements)
    .filter(el => el.name).map(el => [el.name, el.type === "checkbox" ? el.checked : el.value]));
  const result = await api("save",{name:selected, revision, settings});
  await openProfile(selected);
  status(result.message);
});
action($("create"), async () => {
  if (dirty && !confirm("Discard unsaved profile changes?")) return;
  const name = $("create").elements.namedItem("name").value.trim();
  const result = await api("create",{name, revision});
  $("create").reset();
  await list(name);
  status(result.message);
});
action($("provider"), async () => {
  if (dirty && !confirm("Discard unsaved profile changes?")) return;
  const {name,protocol,base_url} = Object.fromEntries(new FormData($("provider")));
  const result = await api("provider", {name:name.trim(),revision,provider:{protocol,base_url}});
  $("provider").reset();
  await openProfile(selected);
  status(result.message);
});
action($("secret"), async () => {
  if (dirty) throw Error("Save profile changes first.");
  const fields = Object.fromEntries(new FormData($("secret")));
  $("secret").reset();
  const result = await api("secret",{name:selected,revision,...fields});
  await openProfile(selected);
  status(result.message);
});
async function poll(name) {
  if (name !== selected || panel !== "channels" || $("cancel").hidden) return;
  try {
    const result = await api("qr",{name});
    if (name !== selected || panel !== "channels" || $("cancel").hidden) return;
    stopPreview();
    if (result.img) {
      qrUrl = URL.createObjectURL(result.img);
      $("qr").src = qrUrl;
      $("qr").hidden = false;
      $("pair-info").textContent = "Open Linked devices in WhatsApp and scan. Valid for " + result.seconds + " seconds.";
    } else {
      $("pair-info").textContent = result.message;
      if (result.done) { $("cancel").hidden = true; return; }
    }
    timer = setTimeout(() => poll(name), 850);
  } catch(error) { stopPreview(); $("pair-info").textContent = error.message; }
}
$("pair").onclick = async () => {
  try {
    if (dirty) throw Error("Save WhatsApp settings first.");
    const name = selected;
    const result = await api("pair",{name});
    $("pair-info").textContent = result.message;
    $("cancel").hidden = false;
    poll(name);
  } catch(error) { $("pair-info").textContent = error.message; }
};
$("cancel").onclick = async () => {
  const name = selected;
  stopPreview();
  $("cancel").hidden = true;
  try { $("pair-info").textContent = (await api("cancel",{name})).message; }
  catch(error) { $("pair-info").textContent = error.message; }
};
if (token) list().catch(e => status(e.message, true));
else status("Open the private URL printed by lauren portal. If it expired, restart the portal.", true);
