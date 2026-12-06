"use strict";

// Composer, transcript and artifact panel adapted from Astryx AI Chat
// Conversation, Copyright (c) Meta Platforms, Inc. and affiliates.
// See LICENSES/Astryx-MIT.txt.
(() => {
  const $ = id => document.getElementById(id);
  const form = $("chat-form"), input = $("chat-file-input"), field = form.elements.prompt;
  const chips = $("chat-file-chips"), fileNotice = $("chat-file-note");
  const dialog = $("chat-artifact"), previewBody = $("chat-artifact-body"), close = $("chat-artifact-close");
  const layout = dialog.parentElement;
  const split = matchMedia("(min-width: 1100px)");
  const progress = $("chat-progress");
  let draftFiles = new WeakMap(), sentFiles = new WeakMap(), revisions = new WeakMap();
  const textBudget = 8192, imageBudget = 512 * 1024;
  const utf8 = new TextEncoder();
  let current = null, fileSequence = 0, preview, trigger, previewUrl;
  const cached = new Map();
  let cacheSize = 0;
  const types = /.(?:txt|md|markdown|csv|tsv|json|log|yaml|yml|xml)$/i;
  function button(text, action, label) {
    const b = document.createElement("button");
    b.className = "quiet";
    b.type = "button";
    b.textContent = text;
    if (label) b.setAttribute("aria-label",label);
    b.onclick = action;
    return b;
  }
  function files(thread) {
    if (!draftFiles.has(thread)) draftFiles.set(thread,{items:[],reading:false,status:""});
    return draftFiles.get(thread);
  }
  function meta(item) {
    return {id:item.id,name:item.payload.name,size:item.size,mime:item.payload.mime,kind:item.payload.kind};
  }
  function drawFiles(thread) {
    if (current !== thread) return;
    const state = files(thread);
    input.disabled = $("chat-file-pick").disabled = thread.pending || state.reading;
    $("chat-send").disabled = thread.pending || !!thread.syncPending || state.reading;
    chips.replaceChildren();
    chips.hidden = !state.items.length;
    for (const item of state.items) {
      const row = document.createElement("li");
      const label = button(item.payload.name, event => showFile(item,event.currentTarget),
        "Preview "+item.payload.name);
      label.title = item.payload.name;
      const remove = button("×", () => {
        if (current !== thread || state.reading || thread.pending) return;
        if (preview?.id === item.id) hidePreview();
        state.items = state.items.filter(x=>x!==item);
        state.status = "";
        drawFiles(thread);
      },"Remove "+item.payload.name);
      remove.disabled = thread.pending || state.reading;
      row.append(label,remove);
      chips.append(row);
    }
    const hint = state.status || (state.items.length
      ? "Files go only to this turn’s selected model. They are not saved or synced." : "");
    fileNotice.textContent = hint;
    fileNotice.hidden = !hint;
  }
  function imageBase64(bytes) {
    let raw = "";
    for (let i=0;i<bytes.length;i+=16384) raw += String.fromCharCode(...bytes.subarray(i,i+16384));
    return btoa(raw);
  }
  async function readFile(file) {
    if (utf8.encode(file.name).length > 180 || /[\\/\u0000-\u001f\u007f]/.test(file.name)) throw Error("Attachment filename is invalid or too long.");
    const png = /\.png$/i.test(file.name), jpeg = /\.jpe?g$/i.test(file.name);
    if (!file.size) throw Error("Empty files cannot be attached.");
    const id = ++fileSequence, name = file.name, size = file.size;
    if (png || jpeg) {
      if (file.size > imageBudget) throw Error("Image exceeds 512 KiB.");
      const bytes = new Uint8Array(await file.arrayBuffer());
      const magic = png ? [137,80,78,71,13,10,26,10] : [255,216,255];
      if (!magic.every((b,i)=>bytes[i]===b)) throw Error("Image does not match its PNG or JPEG filename.");
      const mime = png ? "image/png" : "image/jpeg";
      return {id,size,payload:{kind:"image",name,mime,data:imageBase64(bytes)},blob:new Blob([bytes],{type:mime})};
    }
    if (!types.test(file.name)) throw Error("Choose PNG, JPEG, or a supported UTF-8 text file.");
    if (file.size > textBudget) throw Error("Text attachments have an 8 KiB total limit.");
    let text;
    try { text = new TextDecoder("utf-8",{fatal:true}).decode(await file.arrayBuffer()); }
    catch { throw Error("Text attachments must be valid UTF-8."); }
    if (!text.trim() || /[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/.test(text)) throw Error("Text attachment is empty or contains binary data.");
    return {id,size,payload:{kind:"text",name,text}};
  }
  async function addFiles(incoming) {
    const thread = current;
    if (!thread || thread.pending || !incoming.length) return;
    const state = files(thread);
    if (state.reading) return;
    if (incoming.length > 3-state.items.length) {
      state.status = "Attach up to 3 files.";
      drawFiles(thread);
      return;
    }
    state.reading = true;
    state.status = "Reading files locally…";
    drawFiles(thread);
    try {
      const newFiles = [];
      for (const file of incoming) newFiles.push(await readFile(file));
      const all = [...state.items,...newFiles];
      if (all.filter(item=>item.payload.kind==="image").length > 1) throw Error("Attach at most one image per turn.");
      if (all.reduce((n,item)=>n+(item.payload.kind==="text"?item.size:0),0)>textBudget) throw Error("Text attachments have an 8 KiB total limit.");
      state.items = all;
      state.status = "";
    } catch(error) {
      state.status = error.message;
    } finally {
      state.reading = false;
      drawFiles(thread);
    }
  }
  function sizeLabel(size) { return size < 1024 ? size+" B" : (size/1024).toFixed(1)+" KiB"; }
  function revokePreview() {
    if (previewUrl) URL.revokeObjectURL(previewUrl);
    previewUrl = null;
  }
  function hidePreview(restore = true) {
    if (dialog.open) dialog.close();
    revokePreview();
    preview = null;
    layout.classList.remove("chat-artifact-open");
    previewBody.replaceChildren();
    if (restore && trigger?.isConnected) trigger.focus({preventScroll:true});
    trigger = null;
  }
  function show(value, caller) {
    document.dispatchEvent(new Event("lauren:preview"));
    revokePreview();
    preview = value;
    trigger = caller;
    $("chat-artifact-title").textContent = value.name;
    $("chat-artifact-kind").textContent = value.caption;
    $("chat-artifact-status").textContent = "";
    const canRevise = value.reply && current && !current.pending && utf8.encode(value.text).length <= textBudget;
    $("chat-artifact-revise").hidden = !canRevise;
    $("chat-artifact-versions-label").hidden = !value.versions;
    $("chat-artifact-version").value = value.which || "current";
    $("chat-artifact-copy").hidden = typeof value.text !== "string";
    $("chat-artifact-download").hidden = !value.blob && typeof value.text !== "string";
    previewBody.replaceChildren();
    if (value.blob) {
      const img = document.createElement("img");
      previewUrl = URL.createObjectURL(value.blob);
      img.src = previewUrl;
      img.alt = value.name;
      previewBody.append(img);
    } else if (typeof value.text !== "string") {
      previewBody.textContent = "This file is no longer cached in this browser tab.";
    } else if (value.markdown) {
      window.renderChatMarkdown(previewBody,value.text);
    } else {
      const pre = document.createElement("pre");
      pre.textContent = value.text;
      previewBody.append(pre);
    }
    if (!dialog.open) {
      if (split.matches) dialog.show();
      else dialog.showModal();
    }
    layout.classList.toggle("chat-artifact-open",split.matches);
    close.focus({preventScroll:true});
  }
  function showFile(item, caller) {
    const f = item.payload ? meta(item) : item;
    const data = item.payload ? item : cached.get(f.id);
    show({id:f.id,name:f.name,caption:"Attachment · "+sizeLabel(f.size),
      text:data?.payload.text,blob:data?.blob,markdown:/\.m(?:d|arkdown)$/i.test(f.name)},caller);
  }
  close.onclick = () => hidePreview();
  dialog.addEventListener("cancel",event=>{event.preventDefault();hidePreview();});
  dialog.addEventListener("keydown", event => {
    if (event.key==="Escape" && split.matches) { event.preventDefault(); hidePreview(); }
  });
  split.addEventListener("change",()=> { if (dialog.open) hidePreview(); });
  $("chat-artifact-width").oninput = event =>
    layout.style.setProperty("--chat-artifact-width",event.currentTarget.value+"%");
  $("chat-artifact-version").onchange = event => {
    const value = preview, which = event.currentTarget.value;
    if (value?.versions) show({...value,which,text:value.versions[which]},trigger);
  };
  $("chat-artifact-revise").onclick = () => {
    const value = preview, thread = current;
    if (!value?.reply || !thread || thread.pending) return;
    const state = files(thread), size = utf8.encode(value.text).length;
    if (state.reading || state.items.length || field.value.trim()) {
      $("chat-artifact-status").textContent = "Send or clear the current draft and attachments before starting a revision.";
      return;
    }
    if (size > textBudget) return;
    state.items = [{id:++fileSequence,size,revisionSource:value.text,
      payload:{kind:"text",name:"previous-reply.md",text:value.text}}];
    state.status = "";
    hidePreview(false);
    field.value = "Revise the attached reply: ";
    field.dispatchEvent(new Event("input",{bubbles:true}));
    drawFiles(thread);
    field.focus({preventScroll:true});
  };
  $("chat-artifact-copy").onclick = async () => {
    const value = preview;
    try {
      await navigator.clipboard.writeText(value.text);
      if (preview===value) $("chat-artifact-status").textContent = "Copied.";
    } catch {
      if (preview===value) $("chat-artifact-status").textContent = "Clipboard unavailable.";
    }
  };
  $("chat-artifact-download").onclick = () => {
    if (!preview) return;
    const url = URL.createObjectURL(preview.blob || new Blob([preview.text],{type:"text/plain;charset=utf-8"}));
    const link = document.createElement("a");
    link.href = url;
    link.download = preview.name;
    link.click();
    setTimeout(()=>URL.revokeObjectURL(url),1000);
  };
  $("chat-file-pick").onclick = () => input.click();
  input.onchange = () => { const picked = [...input.files]; input.value = ""; void addFiles(picked); };
  field.addEventListener("paste",event=>{
    const picked = Array.from(event.clipboardData?.files ?? []);
    if (picked.length) { event.preventDefault(); void addFiles(picked); }
  });
  form.addEventListener("dragover",event=>{
    if (event.dataTransfer.types.includes("Files")) {
      event.preventDefault();
      form.classList.add("chat-file-drop");
    }
  });
  form.addEventListener("dragleave",event=>{
    if (!form.contains(event.relatedTarget)) form.classList.remove("chat-file-drop");
  });
  form.addEventListener("drop",event=>{
    if (!event.dataTransfer.files.length) return;
    event.preventDefault();
    form.classList.remove("chat-file-drop");
    void addFiles([...event.dataTransfer.files]);
  });
  for (const starter of document.querySelectorAll("[data-chat-starter]")) {
    starter.onclick = () => {
      if (field.value.trim() || current?.pending) { field.focus(); return; }
      field.value = starter.dataset.chatStarter;
      field.dispatchEvent(new Event("input",{bubbles:true}));
      field.focus();
      if (starter.textContent==="Summarize a file") input.click();
    };
  }
  function stage(thread) {
    if (current !== thread) return;
    progress.hidden = !thread.pending;
    if (!thread.pending) { progress.open=false; return; }
    $("chat-progress-label").textContent = thread.partial ? "Receiving reply…" : "Waiting for model…";
    $("chat-progress-detail").textContent = thread.partial
      ? "Text is arriving from the model. You can stop the reply."
      : "No reply text yet. Files, if attached, are sent only to the selected route.";
  }
  window.laurenChatWorkspace = {
    render(thread) {
      if (current !== thread) hidePreview(false);
      current = thread;
      drawFiles(thread);
      stage(thread);
    },
    busy(thread) { return files(thread).reading; },
    begin(thread) {
      const items = files(thread).items;
      files(thread).status = "";
      return items;
    },
    success(thread,pair,items) {
      files(thread).items = [];
      if (!items.length) return;
      sentFiles.set(pair,items.map(meta));
      const prior = items.find(item=>item.revisionSource)?.revisionSource;
      if (prior) revisions.set(pair,prior);
      for (const item of items) {
        cached.set(item.id,item);
        cacheSize += item.size;
      }
      while (cached.size>12 || cacheSize>2*1024*1024) {
        const first = cached.keys().next().value;
        cacheSize -= cached.get(first).size;
        cached.delete(first);
      }
    },
    clear() {
      hidePreview(false); cached.clear(); cacheSize=0; current=null;
      draftFiles=new WeakMap(); sentFiles=new WeakMap(); revisions=new WeakMap();
    },
    close() { hidePreview(false); },
    stage,
    attachToRow(row,items) {
      if (!items?.length) return;
      const group = document.createElement("div");
      group.className = "chat-sent-files";
      for (const item of items) {
        const f = item.payload ? meta(item) : item;
        group.append(button(f.name,event=>showFile(item,event.currentTarget),"Preview attachment "+f.name));
      }
      row.append(group);
    },
    sent(pair) { return sentFiles.get(pair); },
    reply(row,text,pair) {
      const prior = revisions.get(pair);
      const body = row.querySelector(".chat-markdown");
      const actions = row.querySelector(".message-actions");
      actions?.append(button("Preview", event=>show({
        name:"lauren-reply.md",caption:"Reply preview",text,markdown:true,reply:true,
        versions:prior?{current:text,prior}:null
      },event.currentTarget),"Preview reply"));
      for (const [number,pre] of [...(body?.querySelectorAll("pre") ?? [])].entries()) {
        const code = pre.textContent;
        const toolbar = document.createElement("div");
        toolbar.className = "chat-code-actions";
        toolbar.append(button("Preview code",event=>show({
          name:"lauren-code-"+(number+1)+".txt",caption:"Code preview · not executed",text:code
        },event.currentTarget)));
        pre.after(toolbar);
      }
    }
  };
})();
