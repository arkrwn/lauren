"use strict";

(() => {
  const pass = $("archive-pass"), repeat = $("archive-repeat"), status = $("archive-status"), file = $("archive-file");
  const encoder = new TextEncoder(), decoder = new TextDecoder("utf-8",{fatal:true});
  const maxArchive = 768 * 1024;
  const prefix = "laurenArchiveV1:";
  let current = "", working = false;

  function context() {
    if (!historyScope || !selected) return null;
    const state = botChat(selected);
    if (!state.route) return null;
    return {name:selected,state,key:prefix+historyScope+":"+selected,route:state.route};
  }
  function sameContext(start) {
    const now = context();
    return panel === "data-control" && now?.state === start.state && now.key === start.key && now.route === start.route;
  }
  function emptyInputs() { pass.value = repeat.value = file.value = ""; }
  function sync() {
    const ctx = context(), identity = ctx ? ctx.key+"\n"+ctx.route : "";
    if (identity !== current) {
      current = identity;
      emptyInputs();
      status.textContent = "";
    }
    let exists = false, available = Boolean(window.crypto?.subtle && ctx);
    if (available) {
      try { exists = localStorage.getItem(ctx.key) !== null; }
      catch { available = false; }
    }
    const pending = ctx?.state.threads.some(thread=>thread.pending);
    const hasChats = ctx?.state.threads.some(thread=>thread.turns.length);
    $("archive-repeat-row").hidden = exists;
    $("archive-save").disabled = !available || working || pending;
    $("archive-restore").disabled = !available || working || pending || !exists;
    $("archive-delete").disabled = !available || working || !exists;
    $("archive-export").disabled = !available || working || pending || (!exists && !hasChats);
    $("archive-import").disabled = !available || working || !file.files.length;
  }
  function b64(data) {
    let result = "";
    for (let i=0;i<data.length;i+=16384) result += String.fromCharCode(...data.subarray(i,i+16384));
    return btoa(result);
  }
  function bytes(value) {
    if (typeof value !== "string") throw Error("Invalid archive.");
    return Uint8Array.from(atob(value),char=>char.charCodeAt(0));
  }
  async function keyFor(password,salt) {
    const raw = encoder.encode(password);
    try {
      const material = await crypto.subtle.importKey("raw",raw,"PBKDF2",false,["deriveKey"]);
      return await crypto.subtle.deriveKey(
        {name:"PBKDF2",salt,iterations:600000,hash:"SHA-256"},material,
        {name:"AES-GCM",length:256},false,["encrypt","decrypt"]
      );
    } finally { raw.fill(0); }
  }
  function parameters(ctx,iv) {
    return {name:"AES-GCM",iv,additionalData:encoder.encode(ctx.key)};
  }
  async function open(ctx,password,raw) {
    try {
      if (typeof raw !== "string" || raw.length > maxArchive * 2) throw Error();
      const box = JSON.parse(raw), salt = bytes(box.salt), iv = bytes(box.iv), cipher = bytes(box.cipher);
      if (box.version !== 1 || salt.length !== 16 || iv.length !== 12 || cipher.length > maxArchive + 16) throw Error();
      const key = await keyFor(password,salt);
      const plain = new Uint8Array(await crypto.subtle.decrypt(parameters(ctx,iv),key,cipher));
      try { return JSON.parse(decoder.decode(plain)); }
      finally { plain.fill(0); }
    } catch { throw Error("Could not open this archive. Check the archive passphrase."); }
  }
  async function seal(ctx,password,data) {
    const plain = encoder.encode(JSON.stringify(data));
    try {
      if (plain.length > maxArchive) throw Error("This snapshot is too large to save.");
      const salt = crypto.getRandomValues(new Uint8Array(16)), iv = crypto.getRandomValues(new Uint8Array(12));
      const key = await keyFor(password,salt);
      const cipher = new Uint8Array(await crypto.subtle.encrypt(parameters(ctx,iv),key,plain));
      return JSON.stringify({version:1,salt:b64(salt),iv:b64(iv),cipher:b64(cipher)});
    } finally { plain.fill(0); }
  }
  function portable(ctx) {
    return {key:"laurenChatBackupV1:"+ctx.name};
  }
  function snapshot(ctx) {
    const threads = ctx.state.threads.filter(t=>t.turns.length > 0);
    // Backups use the same bounded set of conversations and turns as Chat.
    threads.sort((a,b)=>Number(b.id === ctx.state.current)-Number(a.id === ctx.state.current));
    return {route:ctx.route,current:ctx.state.current,threads:threads.slice(0,12).map(t=>({
      title:t.title,id:t.id,count:t.count,turns:t.turns.slice(-40)
    }))};
  }
  function restoredThreads(value) {
    if (!Array.isArray(value?.threads) || !value.threads.length || value.threads.length > 12) throw Error("Invalid encrypted chat archive.");
    const ids = new Set();
    return value.threads.map(t=>{
      if (typeof t?.id !== "string" || !/^[a-f\d-]{36}$/.test(t.id) || ids.has(t.id) ||
          typeof t.title !== "string" || t.title.length > 128 ||
          !Number.isSafeInteger(t.count) || t.count < 1 ||
          !Array.isArray(t.turns) || !t.turns.length || t.turns.length > 40 ||
          t.turns.some(turn=>!Array.isArray(turn) || turn.length !== 2 || turn.some(m=>typeof m !== "string"))) {
        throw Error("Invalid encrypted chat archive.");
      }
      ids.add(t.id);
      return {...newThread(),id:t.id,title:t.title,count:t.count,turns:t.turns};
    });
  }
  async function save(ctx,password,confirmation) {
    if (password.length < 16) throw Error("Use at least 16 characters for the archive passphrase.");
    const original = localStorage.getItem(ctx.key), data = snapshot(ctx);
    if (!data.threads.length) throw Error("Complete a conversation before saving an archive.");
    if (original === null && password !== confirmation) throw Error("Repeat the same archive passphrase.");
    if (original !== null) {
      await open(ctx,password,original);
      if (!sameContext(ctx) || !confirm("Replace the existing encrypted archive for this profile?")) return "";
    }
    const raw = await seal(ctx,password,data);
    if (!sameContext(ctx)) return "";
    if (localStorage.getItem(ctx.key) !== original) throw Error("Another tab changed this archive. Check it before saving again.");
    localStorage.setItem(ctx.key,raw);
    return "Encrypted archive saved in this browser.";
  }
  async function download(ctx,password,confirmation) {
    if (password.length < 16) throw Error("Use an archive passphrase of at least 16 characters.");
    const original = localStorage.getItem(ctx.key);
    if (original === null && password !== confirmation) throw Error("Repeat the same archive passphrase.");
    if (original !== null) await open(ctx,password,original);
    const live = snapshot(ctx);
    const data = live.threads.length ? live : await open(ctx,password,original);
    if (data?.route !== ctx.route) throw Error("This archive belongs to a different model route for this profile.");
    restoredThreads(data);
    const raw = await seal(portable(ctx),password,data);
    if (!sameContext(ctx)) return "";
    if (localStorage.getItem(ctx.key) !== original) throw Error("Another tab changed this archive. Reopen it before downloading.");
    const url = URL.createObjectURL(new Blob([raw],{type:"application/json"}));
    const link = document.createElement("a");
    link.href = url;
    link.download = "lauren-chat-backup.json";
    try { link.click(); }
    finally { setTimeout(()=>URL.revokeObjectURL(url),30000); }
    return "Encrypted backup downloaded.";
  }
  async function importBackup(ctx,password,_confirmation,selectedFile) {
    if (!selectedFile || selectedFile.size > maxArchive*2) throw Error("Choose a supported encrypted backup file.");
    if (password.length < 16) throw Error("Enter the original archive passphrase.");
    const original = localStorage.getItem(ctx.key);
    const data = await open(portable(ctx),password,await selectedFile.text());
    if (!sameContext(ctx)) return "";
    if (data?.route !== ctx.route) throw Error("This backup belongs to a different model route for this profile.");
    restoredThreads(data);
    if (original !== null) {
      // Only someone who can open the existing archive may replace it here.
      await open(ctx,password,original);
      if (!sameContext(ctx) || !confirm("Replace the existing encrypted archive with this backup? Active chats will remain.")) return "";
    }
    const raw = await seal(ctx,password,data);
    if (!sameContext(ctx)) return "";
    if (localStorage.getItem(ctx.key) !== original) throw Error("Another tab changed this archive. Reopen it before importing.");
    localStorage.setItem(ctx.key,raw);
    return "Encrypted backup imported. Use Restore archive to open the chats.";
  }
  async function restore(ctx,password) {
    const original = localStorage.getItem(ctx.key);
    const data = await open(ctx,password,original);
    if (!sameContext(ctx)) return "";
    if (data?.route !== ctx.route) throw Error("This archive belongs to a different model route for this profile.");
    const threads = restoredThreads(data);
    if (ctx.state.threads.some(t=>t.pending)) throw Error("Wait for the current reply before restoring.");
    if (localStorage.getItem(ctx.key) !== original) throw Error("Another tab changed this archive. Reopen it before restoring.");
    if (ctx.state.threads.some(t=>t.turns.length) && !confirm("Replace the active tab's conversations with the saved archive?")) return "";
    window.laurenVoice?.stop();
    ctx.state.threads = threads;
    ctx.state.current = threads.some(t=>t.id === data.current) ? data.current : threads[0].id;
    // Do not copy decrypted archive data into optional plaintext tab retention.
    setTemporaryHistory(ctx.name);
    $("chat-private-history").checked = true;
    $("chat-form").reset();
    renderChat();
    return "Encrypted archive restored into this tab. Unencrypted retention is off.";
  }
  function remove(ctx) {
    const original = localStorage.getItem(ctx.key);
    if (!confirm("Delete this encrypted archive from this browser? Active chats will remain.")) return "";
    if (localStorage.getItem(ctx.key) !== original) throw Error("Another tab changed this archive. Check it before deleting.");
    localStorage.removeItem(ctx.key);
    return "Encrypted archive deleted from this browser.";
  }
  function bind(id,action) {
    $(id).onclick = async () => {
      const ctx = context();
      if (working || !ctx || $(id).disabled) return;
      working = true;
      const password = pass.value, confirmation = repeat.value, selectedFile = file.files[0];
      emptyInputs();
      status.textContent = "";
      sync();
      try {
        const result = await action(ctx,password,confirmation,selectedFile);
        if (sameContext(ctx) && result) status.textContent = result;
      } catch (error) {
        if (sameContext(ctx)) status.textContent = error.name === "QuotaExceededError"
          ? "Browser archive storage is full. The previous archive was not changed."
          : error.message;
      } finally { working = false; sync(); }
    };
  }
  bind("archive-save",save);
  bind("archive-restore",restore);
  bind("archive-delete",remove);
  bind("archive-export",download);
  bind("archive-import",importBackup);
  file.addEventListener("change",sync);
  window.addEventListener("storage",event=>{ if (!event.key || event.key.startsWith(prefix)) sync(); });
  window.addEventListener("pagehide",emptyInputs);
  $("chat-archive").addEventListener("toggle",event=>{ if (!event.target.open) emptyInputs(); });
  window.laurenArchive = {sync,clear:emptyInputs};
  sync();
})();
