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
