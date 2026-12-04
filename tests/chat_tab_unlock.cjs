"use strict";
const assert = require("node:assert/strict");
const fs = require("node:fs");
const vm = require("node:vm");
const source = fs.readFileSync(require("node:path").join(__dirname, "../src/portal/app.js"), "utf8");
const form = {elements:{prompt:{value:"first"},passphrase:{value:"synthetic fixture passphrase",focus(){}},context:{checked:false},knowledge:{checked:false}}};
const thread = {turns:[],count:0};
const received = [];
const ctx = vm.createContext({
  AbortController, Map, boundedText:String, window:{}, activeVault:true, selected:"personal", revision:"fixture", dirty:false, fallbackDirty:false,
  $: id => id==="chat-form"?form:{}, currentThread:()=>thread, renderChat(){}, status(){}, saveHistory(){}, recordUsage(){}, refreshChatUnlock(){}, chats:new Map(),
  streamChat: async({passphrase}) => {
    received.push(passphrase);
    if (!passphrase) throw Error("Enter the vault passphrase to chat.");
    return "mock reply";
  }
});
const start=source.indexOf('$("chat-form").onsubmit = ');
const end=source.indexOf("\nfunction chatView", start);
assert(start >= 0 && end > start);
vm.runInContext("const chatUnlocks = new Map();\n"+source.slice(start,end),ctx);
async function submit() { await form.onsubmit({preventDefault(){},currentTarget:form}); }
(async()=>{
  await submit();
  assert.equal(form.elements.passphrase.value,"","do not leave credentials in the input");
  form.elements.prompt.value="second";
  await submit();
  assert.equal(thread.turns.length,2,"follow-up after successful unlock must not fail and silently return to draft");
  assert.equal(form.elements.prompt.value,"");
  assert.deepEqual(received,["synthetic fixture passphrase","synthetic fixture passphrase"]);
  ctx.selected="work";
  form.elements.prompt.value="work draft";
  await submit();
  assert.equal(received.at(-1),"","do not send personal unlock for another profile");
  assert.equal(form.elements.prompt.value,"work draft","preserve draft when vault requires unlock");
  console.log("Chat follow-up reuses the tab-only unlock; profiles stay isolated and failed drafts are retained.");
})().catch(error=>{console.error(error);process.exitCode=1});
