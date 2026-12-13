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
