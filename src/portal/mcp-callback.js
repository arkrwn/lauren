"use strict";
(() => {
  const query = new URLSearchParams(location.search);
  history.replaceState(null,"","/oauth/mcp/callback");
  const key = "lauren.mcp.oauth.draft.v1";
  const status = document.getElementById("mcp-oauth-status");
  const form = document.getElementById("mcp-oauth-finish");
  const pass = form.elements.namedItem("passphrase");
  const confirm = form.elements.namedItem("confirm");
  let draft;
  try { draft = JSON.parse(sessionStorage.getItem(key)); sessionStorage.removeItem(key); }
  catch { draft = null; }
  const matchingState = query.getAll("state").length === 1 && draft && query.get("state") === draft.state;
  const valid = matchingState && query.getAll("code").length === 1
    && query.getAll("iss").length <= 1 && !query.has("error");
  if (!valid) {
    status.textContent = "Authorization was denied or expired. Start again from MCP settings.";
    if (matchingState && query.has("error")) fetch("/api/mcp/oauth/finish", {
      method:"POST",headers:{"Content-Type":"application/json"},body:JSON.stringify({...draft,cancel:true}),
      signal:AbortSignal.timeout(5000),
    }).catch(()=>{});
    return;
  }
  const code = query.get("code"), iss = query.get("iss");
  for (const parameter of ["code","state","iss"]) query.delete(parameter);
  const {name,revision,id,endpoint,tools,state} = draft;
  if (!draft.vault_configured) {
    document.getElementById("mcp-vault-confirm").hidden=false;
    confirm.required = true;
  }
  draft=null;
  form.hidden=false;
  status.textContent="Confirm your Vault passphrase to save the authorization.";
  form.addEventListener("submit", async event=>{
    event.preventDefault();
    const button=form.querySelector("button");
    if(button.disabled)return;
    const body={name,revision,id,endpoint,tools,state,code,iss,passphrase:pass.value,confirm:confirm.value};
    pass.value=confirm.value="";
    button.disabled=true;
    try {
      const result=await fetch("/api/mcp/oauth/finish",{
        method:"POST",headers:{"Content-Type":"application/json"},body:JSON.stringify(body),
        signal:AbortSignal.timeout(22000),
      });
      const payload=await result.json();
      if(result.ok && payload.saved){
        form.hidden=true;
        status.textContent="MCP authorization saved. Return to Lauren and restart the gateway to use it.";
      }else if(result.status===400 && ["Could not unlock Vault.","Confirm the new Vault passphrase.","Enter your Vault passphrase."].includes(payload.error)){
        status.textContent="Vault verification failed. Enter the correct Vault passphrase.";
      }else{
        form.hidden=true;
        status.textContent="Could not finish authorization. Return to MCP settings and reconnect.";
      }
    }catch{
      form.hidden=true;
      status.textContent="Could not verify the final result. Check MCP settings before retrying.";
    }finally{
      button.disabled=false;
      body.passphrase=body.confirm=body.code="";
    }
  });
})();
