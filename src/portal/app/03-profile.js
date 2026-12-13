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
