"use strict";
const assert = require("node:assert/strict");
const fs = require("node:fs");
const vm = require("node:vm");
const source = fs.readFileSync(require("node:path").join(__dirname, "../src/portal/app.js"), "utf8");
const form = {elements:{prompt:{value:"first"},context:{checked:false},knowledge:{checked:false}}};
const thread = {turns:[],count:0};
const received = [];
const chatUnlocks = new Map();
const widgets = {"chat-form":form,"chat-status":{},"chat-options":{}};
const ctx = vm.createContext({
  AbortController, Map, boundedText:String, window:{}, chatUnlocks, providerUnlockMode:"server",
  selected:"personal", revision:"fixture", providerKeyMissing:false, chats:new Map(),
  closeSlashPicker(){}, fitChatComposer(){}, openInlineUnlock(){},
  $: id => widgets[id], currentThread:()=>thread, renderChat(){}, status(){}, saveHistory(){}, recordUsage(){}, refreshChatUnlock(){},
  streamChat: async({passphrase}) => {
    received.push(passphrase);
    return "mock reply";
  }
});
const start=source.indexOf('$("chat-form").onsubmit = ');
const end=source.indexOf("\nfunction chatView", start);
assert(start >= 0 && end > start);
vm.runInContext(source.slice(start,end),ctx);
async function submit() { await form.onsubmit({preventDefault(){},currentTarget:form}); }
(async()=>{
  await submit();
  assert.equal(thread.turns.length,1);
  assert.deepEqual(received,[""],"server-managed access sends no browser passphrase");
  ctx.providerUnlockMode="manual";
  form.elements.prompt.value="manual draft";
  await submit();
  assert.equal(received.length,1,"do not start a provider request when manually locked");
  assert.equal(form.elements.prompt.value,"manual draft");
  chatUnlocks.set("personal","synthetic fixture passphrase");
  await submit();
  assert.equal(thread.turns.length,2);
  assert.equal(received.at(-1),"synthetic fixture passphrase");
  ctx.selected="work";
  form.elements.prompt.value="work draft";
  await submit();
  assert.equal(received.length,2,"do not send the personal unlock in another profile");
  assert.equal(form.elements.prompt.value,"work draft");
  console.log("Server unlock sends no browser passphrase; manual access stays tab/profile scoped and drafts are retained.");
})().catch(error=>{console.error(error);process.exitCode=1});
