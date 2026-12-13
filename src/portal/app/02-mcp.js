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

