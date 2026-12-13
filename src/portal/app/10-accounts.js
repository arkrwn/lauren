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
