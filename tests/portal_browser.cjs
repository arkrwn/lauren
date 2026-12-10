"use strict";

// Optional browser acceptance: NODE_PATH must resolve Playwright. Use a fresh
// Chromium binary/profile and a synthetic, loopback-only model server.
const assert = require("node:assert/strict");
const {spawn, spawnSync} = require("node:child_process");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const {createInterface} = require("node:readline");
const {chromium} = require("playwright");
const binary = path.resolve(process.argv[2]);
const scratch = fs.mkdtempSync(path.join(os.tmpdir(), "lauren-browser-"));
const env = {...process.env, LAUREN_HOME:path.join(scratch, "home"), NO_PROXY:"127.0.0.1"};
for (const name of Object.keys(env)) {
  if (/^LAUREN_/.test(name) && name !== "LAUREN_HOME") delete env[name];
}
const fakeKey = "fixture-browser-key";
const fakePassphrase = "fixture-browser-passphrase";
const passwordFile = path.join(scratch, "unattended-provider-unlock");
fs.writeFileSync(passwordFile, fakePassphrase, {mode:0o600});
env.LAUREN_VAULT_PASSWORD_FILE = passwordFile;
env.LAUREN_DURABLE_SCHEDULES = "1";

let models = 0, unboundRequests = 0, chatCalls = 0, finishedStreaming = false;
const workspacePayloads = [];
function testWav(samples=1600) {
  const audio=Buffer.alloc(44+2*samples);
  audio.write("RIFF"); audio.writeUInt32LE(audio.length-8,4); audio.write("WAVEfmt ",8);
  audio.writeUInt32LE(16,16); audio.writeUInt16LE(1,20); audio.writeUInt16LE(1,22);
  audio.writeUInt32LE(16000,24); audio.writeUInt32LE(32000,28);
  audio.writeUInt16LE(2,32); audio.writeUInt16LE(16,34); audio.write("data",36);
  audio.writeUInt32LE(2*samples,40);
  return audio;
}
const server = http.createServer((req, res) => {
  if (req.method === "POST" && req.url === "/decide") {
    req.resume();
    req.on("end",()=>setTimeout(()=>{
      res.writeHead(200,{"Content-Type":"application/json"}).end(JSON.stringify({
        decision:"deny",metadata:"fixture-private-decision-metadata"
      }));
    },1200));
    return;
  }
  if (req.method === "POST" && req.url === "/v1/audio/transcriptions") {
    let bytes=[];
    req.on("data", chunk=>bytes.push(chunk));
    req.on("end",()=>{
      const body=Buffer.concat(bytes);
      if (!body.includes(Buffer.from("RIFF")) || !body.includes(Buffer.from("fixture-stt"))) return res.writeHead(400).end();
      res.writeHead(200,{"Content-Type":"application/json"}).end('{"text":"Test microphone"}');
    });
    return;
  }
  if (req.method === "POST" && req.url === "/v1/audio/speech") {
    req.resume();
    req.on("end",()=>res.writeHead(200,{"Content-Type":"audio/wav"}).end(testWav(24000)));
    return;
  }
  if (req.method === "POST" && req.url === "/v1/chat/completions" && req.headers.authorization === "Bearer " + fakeKey) {
    chatCalls++;
    let body = "";
    req.on("data", chunk=>body+=chunk);
    req.on("end", () => {
      const input = JSON.parse(body);
      const lastContent = input.messages.at(-1).content;
      const ownerText = typeof lastContent === "string" ? lastContent : (lastContent[0]?.text || "");
      if (ownerText.includes("Workspace file fixture") || ownerText.includes("Workspace stop fixture") || ownerText.includes("Revise the attached reply: make the fixture shorter")) {
        workspacePayloads.push(input);
        if (ownerText.includes("Workspace stop fixture")) {
          setTimeout(()=>res.end(JSON.stringify({choices:[{message:{content:"Stopped test reply"}}]})),3000);
          return;
        }
        res.writeHead(200,{"Content-Type":"text/event-stream"});
        const delta = content => "data: "+JSON.stringify({choices:[{delta:{content}}]})+"\n\n";
        const first = ownerText.includes("Revise the attached reply: make the fixture shorter") ? "## Revised preview\n\nShortened fixture." : "## Fixture preview\n\nA verified file reply.";
        setTimeout(()=>res.write(delta(first)),350);
        setTimeout(()=>res.end(delta("\n\n```text\nexample output\n```")+"data: [DONE]\n\n"),1250);
        return;
      }
      if (ownerText.endsWith("I prefer cobalt blue for fixture diagrams.") ||
          ownerText.endsWith("Which color should I use for fixture diagrams?")) {
        res.writeHead(200, {"Content-Type":"application/json"}).end(JSON.stringify({
          choices:[{message:{content:"Memory fixture replied uniquely"}}]
        }));
        return;
      }
      if (input.messages.at(-1).content === "Browser stop running worker") {
        setTimeout(()=>res.end(JSON.stringify({choices:[{message:{content:"Late browser worker answer"}}]})),3500);
        return;
      }
      if (input.stream && input.messages.at(-1).content === "Browser streaming proof") {
        res.writeHead(200, {"Content-Type":"text/event-stream"});
        const delta = content => "data: "+JSON.stringify({choices:[{delta:{content}}]})+"\n\n";
        res.write(delta("First fragment"));
        setTimeout(() => {
          finishedStreaming = true;
          const formatted = [" and the rest","","## Fixture heading","",
            "- **Typed detail**","- An inline "+String.fromCharCode(96)+"example"+String.fromCharCode(96),"",
            String.fromCharCode(96).repeat(4)+"text","multi-line example","```","  still code",
            String.fromCharCode(96).repeat(4),"","<b data-fixture>literal HTML</b>",
            "> Quoted fixture","","[Reference](https://example.test/reference) [Unsafe](javascript:example)"].join("\n");
          const usage = "data: "+JSON.stringify({choices:[],usage:{prompt_tokens:51,completion_tokens:12}})+"\n\n";
          res.end(delta(formatted)+usage+"data: [DONE]\n\n");
        }, 1800);
        return;
      }
      res.writeHead(200, {"Content-Type":"application/json"}).end(JSON.stringify({
        choices:[{message:{content:"Browser fixture chat reply"}}]
      }));
    });
    return;
  }
  if (req.url === "/unbound/v1/models") unboundRequests++;
  if (req.method !== "GET" || req.url !== "/v1/models" || req.headers.authorization !== "Bearer " + fakeKey) {
    res.writeHead(401).end();
    return;
  }
  models += 1;
  res.writeHead(200, {"Content-Type":"application/json"}).end(JSON.stringify({
    data:[{id:"fixture-first"},{id:"fixture-second"}]
  }));
});
let proc, browser;
async function waitText(locator, value) {
  await locator.filter({hasText:value}).waitFor({timeout:10000});
}
const settingsRoutes = {
  Model:"configurations", Persona:"configurations", Vault:"configurations", "Memory & knowledge":"configurations",
  Channels:"operations", Gateway:"operations", Webhook:"operations", Voice:"operations",
  "Tools & handoff":"operations", "MCP servers":"operations", Appearance:"appearance", "Data Control":"data", Account:"account"
};
const settingsModal = page => page.getByRole("dialog",{name:"Settings",exact:true});
async function dismissSettings(page) {
  const modal = settingsModal(page);
  if (await modal.isVisible()) await modal.getByRole("button",{name:"Close settings"}).click();
  await modal.waitFor({state:"hidden"});
}
async function workspacePage(page,name,options) {
  await dismissSettings(page);
  await page.locator("#sections").getByRole("button",{name,exact:true}).click(options);
}
async function settingsPage(page,name) {
  await page.locator("#sections").waitFor();
  const group = settingsRoutes[name];
  const nav = page.locator("#settings-nav");
  if (!await nav.isVisible()) await page.locator("#sections").getByRole("button",{name:"Settings",exact:true}).click();
  const tab = nav.locator('[data-settings-group="' + group + '"]');
  if (await tab.getAttribute("aria-pressed") !== "true") await tab.click();
  if (!["appearance","data","account"].includes(group)) {
    const child = nav.locator('[data-settings-pages="' + group + '"]').getByRole("button",{name,exact:true});
    if (await child.getAttribute("aria-current") !== "page") await child.click();
  }
  await settingsModal(page).locator("#settings-page-title").filter({hasText:new RegExp("^"+name+"$")}).waitFor();
  assert.equal(await nav.locator('[data-settings-group][aria-pressed="true"]').count(),1);
  assert.equal(await tab.getAttribute("aria-pressed"),"true",name+" keeps its parent category selected");
  assert.equal(await nav.locator("[data-settings-pages]:visible").count(),["appearance","data","account"].includes(group)?0:1);
}
async function pickProfile(page,name) {
  const previousSetting = await settingsModal(page).isVisible() ? await page.locator("#settings-page-title").textContent() : null;
  await dismissSettings(page);
  if (!await page.locator("#profiles").isVisible()) await page.locator("#active-profile").click();
  await page.locator("#profiles").getByRole("button",{name,exact:true}).click();
  await waitText(page.locator("#title"),name);
  await page.locator("#profiles").waitFor({state:"hidden"});
  if (previousSetting) await settingsPage(page,previousSetting);
}
async function main() {
  await new Promise(resolve => server.listen(0,"127.0.0.1",resolve));
  // A release install seeds the starter before the user runs setup.
  const installStarter = spawnSync(binary, ["bootstrap"], {env, encoding:"utf8"});
  assert.equal(installStarter.status,0,installStarter.stderr);
  proc = spawn(binary, ["setup","--private-bearer","--port","0"], {env, stdio:["ignore","pipe","ignore"]});
  const output = createInterface({input:proc.stdout});
  const tokenUrl = await new Promise((resolve,reject) => {
    const timer = setTimeout(() => reject(Error("Portal did not start.")),10000);
    output.once("line", line => {clearTimeout(timer); resolve(line.trim());});
    proc.once("exit", () => {clearTimeout(timer); reject(Error("Portal stopped."));});
  });
  const origin = new URL(tokenUrl).origin;
  assert.match(origin, /^https:\/\/127\.0\.0\.1:\d+$/);
  browser = await chromium.launch({
    executablePath:process.env.LAUREN_TEST_CHROMIUM || undefined,
    args:["--disable-background-networking","--disable-sync"]
  });
  const ctx = await browser.newContext({ignoreHTTPSErrors:true, serviceWorkers:"block", viewport:{width:1440,height:980}});
  await ctx.route("**/*", req => new URL(req.request().url()).origin === origin ? req.continue() : req.abort());
  await ctx.addInitScript(()=>{
    if (!navigator.mediaDevices) return;
    Object.defineProperty(navigator.mediaDevices,"getUserMedia",{value:async ()=>{
      const sourceContext=new AudioContext({sampleRate:16000});
      await sourceContext.resume();
      const wave=sourceContext.createOscillator(), level=sourceContext.createGain();
      const destination=sourceContext.createMediaStreamDestination();
      const now=sourceContext.currentTime;
      level.gain.setValueAtTime(0,now);
      level.gain.setValueAtTime(.25,now+.3);
      level.gain.setValueAtTime(0,now+1.1);
      wave.connect(level);level.connect(destination);wave.start();
      window.fixtureMicrophone=destination.stream.getAudioTracks()[0];
      window.fixtureMicContext=sourceContext;
      return destination.stream;
    }});
  });
  const page = await ctx.newPage();
  const unexpected = [];
  page.on("pageerror", error => unexpected.push(error.message));
  await page.goto(tokenUrl);
  await waitText(page.locator("#title"), "personal");
  assert.equal(new URL(page.url()).hash, "");
  const startSetup = page.getByRole("button",{name:"Get started",exact:true});
  const wizard = page.getByRole("dialog",{name:"Get started with Lauren"});
  await wizard.getByRole("heading",{name:"Get started with Lauren"}).waitFor({timeout:5000});
  assert.equal(await wizard.evaluate(el=>Math.round(el.getBoundingClientRect().width)),1440,"first-run welcome fills the window");
  await wizard.getByRole("button",{name:"Choose a model"}).click();
  const initialKey = page.getByRole("dialog",{name:"What should power Lauren?"}).getByLabel("API key",{exact:true});
  assert(await initialKey.evaluate(el=>el.required),"fresh OpenRouter setup requires a key before chat");
  await page.getByRole("button",{name:"Back",exact:true}).click();
  if (process.env.LAUREN_TEST_SCREENSHOTS)
    await page.screenshot({path:path.join(process.env.LAUREN_TEST_SCREENSHOTS,"onboarding-desktop.png"),animations:"disabled"});
  await page.keyboard.press("Escape");
  assert.equal(await wizard.isVisible(),false);
  assert(await startSetup.evaluate(element => element === document.activeElement));
  await page.getByRole("heading",{level:1,name:"Overview"}).waitFor();
  assert.equal(await page.locator('#sections [aria-current="page"]').getAttribute("aria-label"),"Overview");
  const shell = await page.evaluate(() => {
    const brand = document.querySelector(".topbar .brand").getBoundingClientRect();
    const top = document.querySelector(".topbar").getBoundingClientRect();
    const dock = document.querySelector("#sections").getBoundingClientRect();
    const profile = document.querySelector("#active-profile").getBoundingClientRect();
    return {centered:Math.abs(brand.left+brand.width/2-top.width/2)<1,
      dockCentered:Math.abs(dock.top+dock.height/2-innerHeight/2)<1,
      profileRight:profile.right>innerWidth-45};
  });
  assert(shell.centered && shell.dockCentered && shell.profileRight,"desktop centers the brand and vertical dock independently");
  assert.equal(await page.locator("#workspace-sidebar #profiles").count(),0);
  const lightToggle = page.getByRole("button",{name:"Switch to light mode",exact:true});
  await lightToggle.click();
  assert.equal(await page.locator("html").getAttribute("data-theme"),"light");
  assert.equal(await page.locator("html").evaluate(el=>getComputedStyle(el).colorScheme),"light");
  await page.reload();
  await page.getByRole("heading",{level:1,name:"Overview"}).waitFor();
  assert.equal(await page.locator("html").getAttribute("data-theme"),"light","theme preference survives reload");
  const modeButton = page.getByRole("button",{name:"Switch to dark mode",exact:true});
  const modeBox = await modeButton.boundingBox();
  const logoutBox = await page.locator("#owner-logout").boundingBox();
  const utilityDock=page.locator(".dock-utilities");
  const utilityBox=await utilityDock.boundingBox();
  assert(utilityBox&&modeBox&&logoutBox);
  assert(modeBox.x<48 && Math.abs(modeBox.x-logoutBox.x)<1 && modeBox.y+modeBox.height<=logoutBox.y,
    "theme and sign-out stack vertically in the left utility dock");
  assert(utilityBox.y>page.viewportSize().height*0.75 &&
    await utilityDock.locator("#theme-toggle, #owner-logout").count()===2,
    "the two actions live in the separate bottom utility dock");
  if (process.env.LAUREN_TEST_SCREENSHOTS)
    await page.screenshot({path:path.join(process.env.LAUREN_TEST_SCREENSHOTS,"overview-light.png"),animations:"disabled"});
  await modeButton.click();
  assert.equal(await page.locator("html").getAttribute("data-theme"),"dark");
  assert.notEqual(await page.locator('[data-view="overview"]').evaluate(el=>getComputedStyle(el).animationName),"none");
  await page.emulateMedia({reducedMotion:"reduce"});
  assert.equal(await page.locator('[data-view="overview"]').evaluate(el=>getComputedStyle(el).animationName),"none");
  await page.emulateMedia({reducedMotion:"no-preference"});
  if (process.env.LAUREN_TEST_SCREENSHOTS)
    await page.screenshot({path:path.join(process.env.LAUREN_TEST_SCREENSHOTS,"overview-desktop.png"),fullPage:true,animations:"disabled"});
  const profileTrigger = page.locator("#active-profile");
  await profileTrigger.click();
  await page.locator("#profiles button").first().focus();
  await page.keyboard.press("Escape");
  assert.equal(await page.locator("#profiles").isVisible(),false);
  assert(await profileTrigger.evaluate(el=>el===document.activeElement));
  await profileTrigger.click();
  await page.getByText("Create new profile",{exact:true}).click();
  await page.getByLabel("New profile").fill("work");
  await page.getByRole("button",{name:"Add profile"}).click();
  await waitText(page.locator("#title"), "work");
  await pickProfile(page,"personal");
  await waitText(page.locator("#title"), "personal");
  await settingsPage(page,"Model");
  assert.equal(new URL(page.url()).hash,"#model");
  const settingsTrigger = page.locator('#sections [data-panel="settings"]');
  const modal = settingsModal(page);
  assert.equal(await modal.locator("#settings-title").evaluate(el=>el === document.activeElement),true);
  await page.locator('#sections [data-panel="overview"]').evaluate(el=>el.focus());
  assert.equal(await modal.locator("#settings-title").evaluate(el=>el === document.activeElement),true,"workspace is inert while Settings is modal");
  const draftModel = modal.getByLabel("Model ID",{exact:true});
  const originalModel = await draftModel.inputValue();
  await draftModel.fill("fixture-unsaved-modal-draft");
  await page.keyboard.press("Escape");
  await modal.waitFor({state:"hidden"});
  await page.getByRole("heading",{level:1,name:"Overview"}).waitFor();
  assert.equal(await settingsTrigger.evaluate(el=>el === document.activeElement),true,"Escape restores focus to the opener");
  await page.goForward();
  await modal.locator("#settings-page-title").filter({hasText:"Model"}).waitFor();
  assert.equal(await draftModel.inputValue(),"fixture-unsaved-modal-draft","closing Settings does not discard edits");
  await draftModel.fill(originalModel);
  page.once("dialog", dialog => dialog.accept());
  await page.locator("#discard").click();
  await waitText(page.locator("#change-state"),"No unsaved changes");
  await page.goBack();
  await modal.waitFor({state:"hidden"});
  await page.goForward();
  await modal.locator("#settings-page-title").filter({hasText:"Model"}).waitFor();
  const tokenDock = page.locator("#sections");
  assert.deepEqual(await tokenDock.locator("button:visible").evaluateAll(els=>els.map(el=>el.getAttribute("aria-label"))),["Overview","Chat","Tasks","Settings"]);
  for (const panel of ["notes","files"]) {
    const entry=tokenDock.locator(`button[data-panel="${panel}"]`);
    assert.equal(await entry.count(),1,`${panel} has a dedicated workspace control`);
    assert.equal(await entry.isVisible(),false,`${panel} requires an authenticated workspace account`);
  }
  const categories = page.getByRole("navigation",{name:"Settings categories"});
  assert.deepEqual(await categories.getByRole("button").allTextContents(),["Configurations","Operations","Appearance","Data Control","Account"]);
  assert.equal(await categories.getByRole("button",{name:"Configurations"}).getAttribute("aria-pressed"),"true");
  const operations = categories.getByRole("button",{name:"Operations"});
  await operations.press("Enter");
  await modal.locator("#settings-page-title").filter({hasText:"Channels"}).waitFor();
  assert.equal(await operations.evaluate(el=>el===document.activeElement),true,"keyboard focus stays on the chosen category");
  const operationPages = page.getByRole("navigation",{name:"Operations pages"});
  assert.deepEqual(await operationPages.getByRole("button").allTextContents(),["Channels","Gateway","Webhook","Voice","Tools & handoff","MCP servers"]);
  await modal.getByLabel("Find a setting").fill("passkey");
  const hits = modal.getByRole("list",{name:"Matching settings"});
  await hits.getByRole("button",{name:"Account",exact:true}).click();
  await modal.locator("#settings-page-title").filter({hasText:"Account"}).waitFor();
  await modal.getByLabel("Find a setting").fill("not a setting");
  await modal.getByText("No matching settings.",{exact:true}).waitFor();
  await modal.getByLabel("Find a setting").clear();
  await settingsPage(page,"Webhook");
  assert.equal(new URL(page.url()).hash,"#webhook");
  await page.reload();
  await settingsPage(page,"Webhook");
  for (const width of [320,820,1024]) {
    await page.setViewportSize({width,height:860});
    assert(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),"Webhook overflows at "+width);
    for (const name of ["Configurations","Operations","Appearance","Data Control","Account"]) {
      const category=categories.getByRole("button",{name});
      assert(await category.evaluate(el=>el.scrollWidth<=el.clientWidth),name+" clips at "+width);
    }
  }
  await page.setViewportSize({width:1440,height:980});
  await dismissSettings(page);
  await profileTrigger.click();
  await page.getByRole("button",{name:"Account settings",exact:true}).click();
  await modal.locator("#settings-page-title").filter({hasText:"Account"}).waitFor();
  assert.equal(await modal.getByRole("button",{name:"Sign out",exact:true}).count(),0);
  await dismissSettings(page);
  await page.locator(".dock-utilities #owner-logout").waitFor();
  assert.equal(await profileTrigger.evaluate(el=>el === document.activeElement),true,"Account close restores focus to the profile picker");
  await settingsPage(page,"Model");
  if (process.env.LAUREN_TEST_SCREENSHOTS) {
    await settingsPage(page,"Webhook");
    await page.screenshot({path:path.join(process.env.LAUREN_TEST_SCREENSHOTS,"settings-operations-desktop.png"),fullPage:true,animations:"disabled"});
    await settingsPage(page,"Appearance");
    await page.screenshot({path:path.join(process.env.LAUREN_TEST_SCREENSHOTS,"settings-appearance-desktop.png"),fullPage:true,animations:"disabled"});
    await settingsPage(page,"Model");
  }
  await page.getByText("Add a custom provider").click();
  const add = page.locator("#provider");
  await add.getByLabel("Provider name").fill("fixture");
  await add.getByLabel("Base URL").fill("http://127.0.0.1:" + server.address().port + "/v1");
  await add.getByRole("button",{name:"Add provider"}).click();
  await waitText(page.locator("#status"), "Provider added");
  await add.getByLabel("Provider name").fill("unbound-fixture");
  await add.getByLabel("Base URL").fill("http://127.0.0.1:" + server.address().port + "/unbound/v1");
  await add.getByRole("button",{name:"Add provider"}).click();
  await page.locator('#model-provider option[value="unbound-fixture"]').waitFor({state:"attached"});
  await page.locator("#profile").getByLabel("Provider",{exact:true}).selectOption("fixture");
  await page.getByLabel("API key reference",{exact:true}).fill("LAUREN_FIXTURE_KEY");
  await page.locator("#profile").getByLabel("Model ID",{exact:true}).fill("fixture-first");
  await waitText(page.locator("#change-state"),"Unsaved profile changes");
  await page.getByRole("button",{name:"Save profile"}).click();
  await waitText(page.locator("#status"),"Profile saved");
  await waitText(page.locator("#change-state"),"No unsaved changes");
  await settingsPage(page,"Vault");
  await page.locator("#secret").getByLabel("Value",{exact:true}).fill(fakeKey);
  await page.locator("#secret").getByLabel("Vault passphrase",{exact:true}).fill(fakePassphrase);
  await page.getByLabel("Confirm new passphrase",{exact:true}).fill(fakePassphrase);
  await page.getByRole("button",{name:"Save secret",exact:true}).click();
  await waitText(page.locator("#status"),"Secret saved");
  const storedKeyRow = page.locator("#credential-rows tr").filter({hasText:"LAUREN_FIXTURE_KEY"});
  await waitText(storedKeyRow,"Locked");
  assert(!(await storedKeyRow.innerText()).includes(fakeKey));
  await page.locator("#credential-check").getByLabel("Verify with vault passphrase").fill(fakePassphrase);
  await page.getByRole("button",{name:"Check credential status"}).click();
  await waitText(storedKeyRow,"Saved in vault");
  await storedKeyRow.getByRole("button",{name:"Edit LAUREN_FIXTURE_KEY"}).click();
  assert.equal(await page.locator('#secret select[name="kind"]').inputValue(),"provider");
  assert.equal(await page.locator("#secret").getByLabel("Value",{exact:true}).inputValue(),"");
  await settingsPage(page,"Model");
  await page.getByText("Find models on this provider").click();
  assert.equal(await page.locator("#catalog-pass").count(),0);
  await page.getByRole("button",{name:"Load models",exact:true}).click();
  await waitText(page.locator("#catalog-status"),"2 models available");
  await page.getByLabel("Available models").selectOption("fixture-second");
  await page.getByRole("button",{name:"Save profile"}).click();
  await waitText(page.locator("#status"),"Profile saved");
  await page.reload();
  await waitText(page.locator("#title"),"personal");
  assert.equal(await page.locator("#profile").getByLabel("Model ID",{exact:true}).inputValue(),"fixture-second");
  await settingsPage(page,"Memory & knowledge");
  await page.goto(origin+"/#apps");
  await modal.locator("#settings-page-title").filter({hasText:"Channels"}).waitFor();
  assert.equal(await page.locator("#app-inventory").count(),0);
  await workspacePage(page,"Overview");
  assert.equal(await startSetup.isVisible(),false,"configured profiles no longer show setup in Overview");
  await waitText(page.locator("#overview-task-count"),"0 complete");
  await settingsPage(page,"Memory & knowledge");
  const memoryToggle = page.getByRole("checkbox",{name:"Recall and learn from local chat"});
  assert.equal(await memoryToggle.isChecked(),false);
  await memoryToggle.check();
  await waitText(page.locator("#automatic-memory-status"),"No retained statements.");
  assert.equal(await memoryToggle.isChecked(),true);
  await memoryToggle.uncheck();
  await waitText(page.locator("#automatic-memory-status"),"No retained statements.");
  await page.getByRole("button",{name:"Knowledge",exact:true}).click();
  await waitText(page.locator("#knowledge-status"),"No index yet.");
  await page.getByRole("button",{name:"References",exact:true}).click();
  await page.getByText("Add a reference",{exact:true}).click();
  await page.getByLabel("Reference text").fill("A local browser fixture reference");
  await page.getByRole("button",{name:"Save reference",exact:true}).click();
  await waitText(page.locator("#reference-list"),"A local browser fixture reference");
  const fixtureRef = await page.evaluate(async () => {
    const headers = {"Authorization":"Bearer "+sessionStorage.getItem("laurenPortal"),"Content-Type":"application/json"};
    const profile = await fetch("/api/profile",{method:"POST",headers,body:'{"name":"personal"}'}).then(r=>r.json());
    for (let i=0;i<11;i++) {
      const res = await fetch("/api/references/save",{method:"POST",headers,body:JSON.stringify({
        name:"personal",revision:profile.revision,kind:"work",text:"Fixture pager "+i
      })});
      if (!res.ok) return false;
    }
    return true;
  });
  assert.equal(fixtureRef,true);
  await page.getByLabel("Search references").fill("Fixture pager");
  await page.getByLabel("Filter by type").selectOption("work");
  await page.getByRole("button",{name:"Search",exact:true}).click();
  await waitText(page.locator("#reference-page"),"Page 1 of 2");
  assert.equal(await page.locator("#reference-list li").count(),10);
  await page.getByRole("button",{name:"Next",exact:true}).click();
  await waitText(page.locator("#reference-page"),"Page 2 of 2");
  assert.equal(await page.locator("#reference-list li").count(),1);
  await waitText(page.locator("#reference-list"),"Fixture pager 0");
  await workspacePage(page,"Chat");
  assert.equal(await page.locator("#conversation").evaluate(el=>el.tagName),"UL","sessions are a vertical list, not a dropdown");
  const chatOptions = page.locator("#chat-options");
  const contextOption = page.getByLabel("Include matching manual local references in this turn");
  assert.equal(await contextOption.isVisible(),false);
  await chatOptions.locator("summary").first().click();
  assert(await contextOption.isVisible());
  assert(await page.getByLabel("Search indexed knowledge for this turn").isVisible());
  await chatOptions.getByRole("button",{name:"Commands",exact:true}).click();
  assert(await chatOptions.getByText("Local commands",{exact:true}).isVisible());
  await chatOptions.locator("summary").first().click();
  const currentChat = () => page.locator("#conversation").getAttribute("data-thread");
  const showSidebar = async () => {
    const toggle = page.locator("#chat-sidebar-toggle");
    if (await toggle.isVisible() && await toggle.getAttribute("aria-expanded") !== "true") await toggle.click();
  };
  const assertStickyComposer = async () => {
    const geometry = await page.evaluate(() => {
      const list=document.querySelector("#chat-lines"), transcript=document.querySelector("#chat-transcript");
      const reply=document.createElement("li"); reply.style.height="2000px"; reply.textContent="Long fixture transcript";
      list.append(reply);
      const initial = document.querySelector("#chat-send").getBoundingClientRect();
      transcript.scrollTop=transcript.scrollHeight;
      const final = document.querySelector("#chat-send").getBoundingClientRect();
      const result={bottom:final.bottom,viewport:innerHeight,same:Math.abs(initial.top-final.top)<1,scrolled:transcript.scrollTop>0};
      reply.remove(); transcript.scrollTop=0;
      return result;
    });
    assert(geometry.scrolled && geometry.same && geometry.bottom <= geometry.viewport,"long replies must scroll independently with composer in view");
    assert(geometry.viewport - geometry.bottom <= 112,"composer stays near the bottom, not halfway up a tall mobile viewport");
  };
  await assertStickyComposer();
  assert.equal(await page.locator("#chat-bots").count(),0,"profiles are not duplicated in Chat");
  const chatWidth = () => page.locator("#conversation-panel").evaluate(el=>el.getBoundingClientRect().width);
  const openWidth = await chatWidth();
  await page.locator("#chat-sidebar-toggle").click();
  assert(await chatWidth() > openWidth+170,"closing conversations gives the chat more width");
  const inspectorToggle = page.locator("#chat-inspector-toggle");
  const inspectorWasOpen = await inspectorToggle.getAttribute("aria-expanded") === "true";
  if (inspectorWasOpen) await inspectorToggle.click();
  assert(await chatWidth() > 1300,"composer follows the available width when both side panels are closed");
  if (inspectorWasOpen) await inspectorToggle.click();
  await page.locator("#chat-sidebar-toggle").click();
  if (process.env.LAUREN_TEST_SCREENSHOTS) {
    await page.screenshot({path:path.join(process.env.LAUREN_TEST_SCREENSHOTS,"chat-dock-desktop.png"),animations:"disabled"});
    await profileTrigger.click();
    await page.screenshot({path:path.join(process.env.LAUREN_TEST_SCREENSHOTS,"profile-dock-desktop.png"),animations:"disabled"});
    await page.keyboard.press("Escape");
  }
  const promptInput = page.locator("#chat-form").getByLabel("Message", {exact:true});
  assert.equal(await page.locator('#chat-form input[type="password"]').count(),0,"the composer never carries credentials");
  assert.equal(await page.locator("#chat-provider-access").isVisible(),false,"a server-managed Vault needs no button in chat");
  await page.evaluate(()=>{ dirty=true; updateDirty(); });
  await promptInput.fill("/");
  await page.getByRole("listbox",{name:"Slash commands"}).waitFor();
  assert.equal(await page.getByRole("option").count(),5);
  await promptInput.press("ArrowDown");
  await promptInput.press("Tab");
  assert.equal(await promptInput.inputValue(),"/model");
  await promptInput.press("Enter");
  const modelDialog = page.getByRole("dialog",{name:"Choose a model",exact:true});
  await modelDialog.getByRole("option",{name:"fixture-second",exact:true}).waitFor();
  const modelProvider = modelDialog.locator("#chat-model-provider");
  const modelResults = modelDialog.locator("#chat-model-list");
  const priorCatalogs = models;
  await modelProvider.selectOption("unbound-fixture");
  await waitText(page.locator("#chat-model-status"),"Connect this provider");
  assert.equal(await modelResults.getByRole("option").count(),0);
  assert.equal(models,priorCatalogs,"loading an unbound provider must not refetch the active catalog");
  assert.equal(unboundRequests,0,"never contact an unbound private provider or send the active key");
  await modelProvider.selectOption("fixture");
  await modelDialog.getByRole("option",{name:"fixture-second",exact:true}).waitFor();
  await modelDialog.getByRole("combobox",{name:"Search models"}).fill("second");
  assert.equal(await modelResults.getByRole("option").count(),1);
  await modelDialog.getByRole("button",{name:"Close models"}).click();
  assert.equal(chatCalls,0,"model catalog is a GET, not inference");
  fs.writeFileSync(passwordFile,"wrong-server-vault-secret");
  await page.locator("#chat-route").click();
  await modelDialog.locator("#chat-model-refresh").click();
  await waitText(page.locator("#chat-model-status"),"Showing saved models only");
  assert.equal(await modelDialog.getByRole("option",{name:"fixture-second",exact:true}).count(),1);
  assert.equal(await modelDialog.getByRole("option",{name:"fixture-first",exact:true}).count(),0);
  assert.equal(await modelDialog.locator('input[type="password"]').count(),0);
  await modelDialog.getByRole("button",{name:"Close models"}).click();
  await promptInput.fill("browser test message");
  await page.getByRole("button",{name:"Send message",exact:true}).click();
  await waitText(page.locator("#chat-status"),"Draft kept");
  assert.equal(await promptInput.inputValue(),"browser test message");
  assert.equal(chatCalls,0,"invalid automatic unlock fails before contacting the provider");
  assert.equal(await page.locator('[data-view="chat"] input[type="password"]').count(),0);
  await page.getByRole("button",{name:"Model settings",exact:true}).click();
  await modal.locator("#settings-page-title").filter({hasText:/^Model$/}).waitFor();
  assert.equal(await page.locator('[data-view="chat"] input[type="password"]').count(),0);
  // This fixture explicitly starts with a host-supplied unlock file, so
  // exercise the separate owner-managed temporary Vault policy as well.
  await settingsPage(page,"Vault");
  const unlock = page.locator("#chat-access-form");
  await unlock.getByLabel("Vault passphrase").fill("incorrect-fixture");
  await unlock.getByRole("button",{name:"Allow Chat access"}).click();
  await waitText(page.locator("#chat-access-status"),"Cannot unlock");
  assert.equal(await unlock.getByLabel("Vault passphrase").inputValue(),"");
  await unlock.getByLabel("Vault passphrase").fill(fakePassphrase);
  await unlock.getByRole("button",{name:"Allow Chat access"}).click();
  await modal.waitFor({state:"hidden"});
  await promptInput.waitFor();
  assert.equal(await promptInput.inputValue(),"browser test message","Vault recovery keeps the exact draft in Chat");
  assert.equal(chatCalls,0,"granting access must not auto-send the draft");
  assert.equal(await page.locator("#chat-provider-access").isVisible(),false);
  await page.getByRole("button",{name:"Send message",exact:true}).click();
  await waitText(page.locator("#chat-lines"),"Browser fixture chat reply");
  assert.equal(chatCalls,1,"temporary server access works even with a stale host unlock");
  fs.writeFileSync(passwordFile,fakePassphrase);
  await page.evaluate(()=>{ dirty=false; updateDirty(); });
  await settingsPage(page,"Vault");
  await page.getByRole("button",{name:"End temporary access",exact:true}).click();
  await waitText(page.locator("#chat-access-status"),"Temporary access ended.");
  await workspacePage(page,"Chat");
  await ctx.grantPermissions(["clipboard-read","clipboard-write"],{origin});
  const firstReply = page.locator('#chat-lines li[data-role="Lauren"]').last();
  await firstReply.getByRole("button",{name:"Copy reply",exact:true}).click({timeout:3000});
  assert.equal(await page.evaluate(()=>navigator.clipboard.readText()),"Browser fixture chat reply");
  await waitText(firstReply.getByRole("status"),"Copied");
  await promptInput.fill("This draft stays in my profile");
  await pickProfile(page,"work");
  assert.equal(await page.locator("#chat-lines li").count(),0);
  assert.equal(await promptInput.inputValue(),"");
  await pickProfile(page,"personal");
  assert.equal(await promptInput.inputValue(),"This draft stays in my profile");
  await waitText(page.locator("#chat-lines"),"Browser fixture chat reply");
  await page.locator("#chat-form").getByLabel("Message",{exact:true}).fill("/usage");
  await page.getByRole("button",{name:"Send message",exact:true}).click();
  await waitText(page.locator("#chat-status"),"1 replied turns");
  await workspacePage(page,"Tasks",{timeout:4000});
  await waitText(page.locator("#page-title"),"Tasks");
  const tasks = page.locator("#task-workspace");
  const taskFilter = tasks.getByLabel("Filter tasks");
  const taskInspector = tasks.getByRole("complementary",{name:"Task inspector"});
  const taskButtons = status => tasks.getByRole("table",{name:status+" tasks",exact:true}).getByRole("button",{name:/^Task #/});
  const inspectTask = async (prompt,status) => {
    await taskFilter.fill(prompt);
    await taskButtons(status).first().click({timeout:5000});
    await taskInspector.getByText(prompt,{exact:true}).waitFor();
    return taskInspector;
  };
  await tasks.getByText("No jobs yet.",{exact:true}).waitFor();
  await page.getByText("Run a worker or consult another bot").click();
  await page.getByLabel("Job type").selectOption("consult");
  await page.getByLabel("Target bot").selectOption("work");
  await page.getByLabel("Task to share").fill("Consultation not approved");
  await page.getByRole("button",{name:"Run task",exact:true}).click();
  await waitText(page.locator("#job-feedback"),"Both profiles must allow each other");
  assert.equal(await page.getByLabel("Task to share").inputValue(),"Consultation not approved");
  assert.equal(chatCalls,1);
  await page.getByLabel("Job type").selectOption("worker");
  await page.getByLabel("Task to share").fill("Browser synthetic worker");
  assert.equal(await page.locator('#job-form input[type="password"]').count(),0);
  await page.getByRole("button",{name:"Run task",exact:true}).click();
  await inspectTask("Browser synthetic worker","Completed");
  await taskInspector.getByRole("button",{name:"Output",exact:true}).click();
  await taskInspector.getByText("Browser fixture chat reply",{exact:true}).waitFor();
  assert.equal(chatCalls,2);
  await page.getByRole("button",{name:"Drafts",exact:true}).click({timeout:4000});
  const draft = page.getByRole("article").filter({hasText:"Browser synthetic worker"});
  await waitText(draft,"Browser fixture chat reply");
  await draft.getByRole("button",{name:"Copy draft",exact:true}).click();
  assert.equal(await page.evaluate(()=>navigator.clipboard.readText()),"Browser fixture chat reply");
  await pickProfile(page,"work");
  await waitText(page.locator("#prepared-status"),"No prepared drafts");
  assert.equal(await draft.count(),0);
  await pickProfile(page,"personal");
  await waitText(draft,"Browser fixture chat reply");

  await draft.getByRole("button",{name:"Mark reviewed",exact:true}).click();
  await waitText(draft,"Reviewed locally");
  await draft.getByRole("button",{name:"Dismiss draft",exact:true}).click();
  await waitText(draft,"Dismissed");
  await draft.getByRole("button",{name:"Return to review",exact:true}).click();
  await waitText(draft,"Needs review");
  await workspacePage(page,"Tasks");

  await page.getByLabel("Task to share").fill("Browser stop running worker");
  assert.equal(await page.locator('#job-form input[type="password"]').count(),0);
  await page.getByRole("button",{name:"Run task",exact:true}).click();
  await inspectTask("Browser stop running worker","Running");
  await taskInspector.getByRole("button",{name:"Stop task",exact:true}).click();
  await taskInspector.getByText("Cancelled",{exact:true}).waitFor();
  await taskInspector.getByRole("button",{name:"Output",exact:true}).click();
  assert(!(await taskInspector.innerText()).includes("Late browser worker answer"));
  await page.getByText("Schedule once",{exact:true}).click({timeout:4000});
  const scheduleForm = page.locator("#schedule-form");
  await scheduleForm.getByLabel("Scheduled task").fill("Browser cancelled schedule");
  const soon = new Date(Date.now() + 180_000);
  const localDate = new Date(soon.getTime() - soon.getTimezoneOffset()*60_000).toISOString().slice(0,16);
  await scheduleForm.getByLabel("Run at").fill(localDate);
  await scheduleForm.getByRole("checkbox",{name:/Let this profile/}).check();
  await scheduleForm.getByRole("checkbox",{name:"Keep this schedule after portal restart",exact:true}).check({timeout:4000});
  await scheduleForm.getByRole("button",{name:"Schedule task",exact:true}).click();
  await inspectTask("Browser cancelled schedule","Scheduled");
  await taskInspector.getByRole("button",{name:"Details",exact:true}).click();
  await taskInspector.getByText(/Durable run/).waitFor();
  await taskInspector.getByRole("button",{name:"Cancel schedule",exact:true}).click();
  await taskInspector.getByText("Cancelled",{exact:true}).waitFor();
  await page.getByText("Schedule recurring plan",{exact:true}).click({timeout:4000});
  const planForm = page.locator("#recurring-form");
  await planForm.getByLabel("Recurring task").fill("Browser synthetic recurring plan");
  await planForm.getByLabel("First run").fill(localDate);
  await planForm.getByLabel("Repeat every").selectOption("daily");
  await planForm.getByRole("checkbox").check();
  await planForm.getByRole("button",{name:"Schedule plan",exact:true}).click();
  await waitText(page.locator("#recurring-status"),"2 runs scheduled");
  await inspectTask("Browser synthetic recurring plan","Scheduled");
  await taskButtons("Scheduled").nth(1).waitFor();
  assert.equal(await taskButtons("Scheduled").count(),2);
  await taskInspector.getByRole("button",{name:"Cancel future repeats",exact:true}).click();
  await waitText(tasks.getByRole("status"),"Future repeats cancelled.");
  await taskButtons("Cancelled").nth(1).waitFor();
  assert.equal(await taskButtons("Cancelled").count(),2);


  await pickProfile(page,"work");
  await tasks.getByText("No jobs yet.",{exact:true}).waitFor();
  assert(!(await tasks.innerText()).includes("Browser stop running worker"));
  await pickProfile(page,"personal");
  await inspectTask("Browser stop running worker","Cancelled");
  await workspacePage(page,"Chat");
  await page.locator("#chat-form").getByLabel("Message",{exact:true}).fill("/activity");
  await page.getByRole("button",{name:"Send message",exact:true}).click();
  await waitText(page.locator("#page-title"),"Tasks");
  await workspacePage(page,"Chat");
  await page.getByRole("button",{name:"New chat",exact:true}).click();
  assert.equal(await page.locator("#chat-lines li").count(),0);
  await settingsPage(page,"Gateway");
  await waitText(page.locator("#gateway-status"),"No gateway managed");
  const gatewayModal = page.locator("#gateway-unlock");
  const gatewayCalls = [];
  await page.route(origin+"/api/gateway", async route => {
    const {action,passphrase}=route.request().postDataJSON();
    gatewayCalls.push([action,passphrase || ""]);
    if (["start","restart"].includes(action) && !passphrase)
      return route.fulfill({status:400,json:{code:"gateway_vault_required",error:"Vault access required"}});
    if (passphrase==="bad-fixture")
      return route.fulfill({status:400,json:{error:"Cannot unlock the vault."}});
    return route.fulfill({json:{state:action==="start"?"running":"stopped",message:"Fixture gateway handled "+action}});
  });
  assert(!(await gatewayModal.isVisible()));
  const startGateway=page.getByRole("button",{name:"Start gateway",exact:true});
  await startGateway.click();
  await gatewayModal.waitFor();
  assert.deepEqual(gatewayCalls,[["start",""]]);
  await gatewayModal.getByLabel("Vault passphrase").fill("bad-fixture");
  await gatewayModal.getByRole("button",{name:"Unlock and start",exact:true}).click();
  await waitText(gatewayModal.getByRole("status"),"Cannot unlock the vault.");
  assert.equal(await gatewayModal.getByLabel("Vault passphrase").inputValue(),"");
  await gatewayModal.getByLabel("Vault passphrase").fill("synthetic-passphrase");
  await gatewayModal.getByRole("button",{name:"Unlock and start",exact:true}).click();
  await gatewayModal.waitFor({state:"hidden"});
  await waitText(page.locator("#gateway-status"),"Fixture gateway handled start");
  assert(await startGateway.evaluate(el=>el===document.activeElement));
  const restartGateway=page.getByRole("button",{name:"Restart gateway",exact:true});
  await restartGateway.click();
  await gatewayModal.waitFor();
  await page.keyboard.press("Escape");
  await gatewayModal.waitFor({state:"hidden"});
  assert(await restartGateway.evaluate(el=>el===document.activeElement));
  await page.getByRole("button",{name:"Stop gateway",exact:true}).click();
  await waitText(page.locator("#gateway-status"),"Fixture gateway handled stop");
  assert.deepEqual(gatewayCalls,[
    ["start",""],["start","bad-fixture"],["start","synthetic-passphrase"],["restart",""],["stop",""]
  ]);
  await page.unroute(origin+"/api/gateway");
  await settingsPage(page,"Model");
  await page.getByText("Fallback models",{exact:true}).click();
  await page.getByRole("button",{name:"Add fallback model",exact:true}).click();
  await page.getByLabel("Fallback model ID",{exact:true}).fill("fixture-first");
  await page.getByLabel("Fallback key reference").fill("LAUREN_FIXTURE_BACKUP");
  await page.getByRole("button",{name:"Save fallback",exact:true}).click();
  await waitText(page.locator("#fallback-status"),"Fallback saved");
  await settingsPage(page,"Vault");
  await page.locator("#secret").getByLabel("Credential").selectOption("fallback-1");
  await page.locator("#secret").getByLabel("Value",{exact:true}).fill("fixture-backup-secret");
  await page.locator("#secret").getByLabel("Vault passphrase",{exact:true}).fill(fakePassphrase);
  await page.getByRole("button",{name:"Save secret",exact:true}).click();
  await waitText(page.locator("#status"),"Secret saved");
  await page.locator("#credential-check").getByLabel("Verify with vault passphrase").fill(fakePassphrase);
  await page.getByRole("button",{name:"Check credential status",exact:true}).click();
  await waitText(page.locator("#credential-rows tr").filter({hasText:"LAUREN_FIXTURE_BACKUP"}),"Saved in vault");
  assert(!(await page.locator("#credential-rows").innerText()).includes("fixture-backup-secret"));
  await settingsPage(page,"Model");
  await page.reload();
  await waitText(page.locator("#title"),"personal");
  await page.getByText("Fallback models",{exact:true}).click();
  assert.equal(await page.getByLabel("Fallback model ID",{exact:true}).inputValue(),"fixture-first");
  await settingsPage(page,"Webhook");
  await waitText(page.locator("#webhook-state"),"Stopped");
  await page.getByRole("button",{name:"Create signing key",exact:true}).click();
  await waitText(page.locator("#webhook-key-state"),"Ready");
  await page.getByLabel("Local port",{exact:true}).fill("0");
  await page.getByRole("button",{name:"Start webhook",exact:true}).click();
  await waitText(page.locator("#webhook-state"),"Running locally");
  assert.match(await page.locator("#webhook-url").textContent(),/^http:\/\/127\.0\.0\.1:\d+\/v1\/agent\/message$/);
  await page.getByRole("button",{name:"Stop webhook",exact:true}).click();
  await waitText(page.locator("#webhook-state"),"Stopped");
  await settingsPage(page,"Channels");
  await page.locator("#telegram-access summary").click();
  await page.getByLabel("Enable Telegram",{exact:true}).check();
  await page.getByLabel("Bot token reference",{exact:true}).first().fill("LAUREN_FIXTURE_BOT");
  await page.getByLabel("Allowed user IDs",{exact:true}).first().fill("1717");
  await page.getByRole("button",{name:"Save profile"}).click();
  await waitText(page.locator("#status"),"Profile saved");
  await pickProfile(page,"work");
  await waitText(page.locator("#title"), "work");
  assert.equal(await page.getByLabel("Enable Telegram",{exact:true}).isChecked(),false);
  let telegramStage = 0, managed = false;
  await page.route(origin + "/api/profile", async route => {
    const reply = await route.fetch();
    const value = await reply.json();
    if (route.request().postDataJSON().name === "work") {
      value.telegram_manager = true;
      if (managed) value.telegram_link = {username:"lauren_fixturebot",owner_user:42};
    }
    return route.fulfill({response:reply,json:value});
  });
  await page.route(origin + "/api/telegram/connect", route => {
    const body = route.request().postDataJSON();
    assert.equal(body.name,"work");
    if (body.action === "begin") return route.fulfill({json:{stage:"start",url:"https://t.me/manager_bot?start=fixture"}});
    if (body.action === "poll" && telegramStage++ === 0) return route.fulfill({json:{stage:"create",url:"https://t.me/newbot/manager_bot/lauren_12345678901234567890bot?name=Lauren"}});
    if (body.action === "poll") return route.fulfill({json:{stage:"ready",username:"lauren_fixturebot"}});
    assert.equal(body.action,"save");
    managed = true;
    return route.fulfill({json:{stage:"linked",username:"lauren_fixturebot"}});
  });
  await pickProfile(page,"personal");
  await waitText(page.locator("#title"),"personal");
  await pickProfile(page,"work");
  await waitText(page.locator("#title"),"work");
  await page.getByRole("button",{name:"Connect Telegram",exact:true}).click();
  await page.getByRole("link",{name:"Open Telegram and tap Start"}).waitFor();
  await page.getByRole("link",{name:"Create bot in Telegram"}).waitFor();
  await waitText(page.locator("#telegram-connect-info"),"Telegram connected.");
  assert(await page.getByRole("button",{name:"Allow only my Telegram account"}).isVisible());
  assert.equal(await page.getByLabel("Enable Telegram",{exact:true}).isChecked(),false);
  assert.equal(await page.locator('[name=telegram_users]').first().inputValue(),"");
  await page.unroute(origin + "/api/telegram/connect");
  await page.unroute(origin + "/api/profile");
  await page.getByRole("button",{name:"WhatsApp",exact:true}).click();
  assert.equal(await page.getByLabel("Enable Telegram",{exact:true}).isVisible(),false);
  assert.equal(await page.getByLabel("Enable WhatsApp replies",{exact:true}).isVisible(),false);
  await page.getByLabel("Linked handset, including country code").fill("+15555550101");
  // Exercise the real portal JS without contacting WhatsApp or using a real QR.
  let reads = 0, cancels = 0, linked = false, failPoll = false;
  await page.route(origin + "/api/pair", route => {
    const {name,account} = route.request().postDataJSON();
    assert.equal(name,"work");
    assert(["+15555550101","+15555550103"].includes(account));
    if (linked && account === "+15555550101") return route.fulfill({json:{done:true,linked:true,message:"No QR scan is needed."}});
    return route.fulfill({json: {message: "Waiting for WhatsApp to provide a QR code."}});
  });
  await page.route(origin + "/api/qr", async route => {
    reads++;
    if (failPoll) { failPoll = false; return route.abort("connectionreset"); }
    if (cancels) return route.fulfill({json: {done:true, message:"WhatsApp QR pairing cancelled"}});
    if (linked) return route.fulfill({json: {done:true, linked:true, message:"WhatsApp linked."}});
    await route.fulfill({
      contentType:"image/svg+xml", headers:{"x-qr-seconds":"30"},
      body:'<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16"/></svg>'
    });
  });
  await page.route(origin + "/api/cancel", route => {
    cancels++;
    return route.fulfill({json: {message:"Stopping the pairing attempt."}});
  });
  await page.getByRole("button",{name:"Show linking QR"}).click();
  await page.locator("#qr:visible").waitFor();
  await settingsPage(page,"Model");
  assert.equal(await page.locator("#qr").getAttribute("src"),null);
  await pickProfile(page,"personal");
  await waitText(page.locator("#title"),"personal");
  await settingsPage(page,"Channels");
  assert.equal(await page.locator("#qr").getAttribute("src"),null);
  await pickProfile(page,"work");
  await waitText(page.locator("#title"),"work");
  await page.getByRole("button",{name:"WhatsApp",exact:true}).click();
  await page.locator("#qr:visible").waitFor({timeout:3000});
  assert(reads >= 2 && cancels === 0);
  failPoll = true;
  await waitText(page.locator("#pair-info"),"Reconnecting to the local portal");
  assert.equal(await page.locator("#qr").getAttribute("src"),null);
  await page.locator("#qr:visible").waitFor({timeout:3000});
  linked = true;
  await waitText(page.locator("#pair-info"),"WhatsApp linked.");
  assert.equal(await page.locator("#qr").getAttribute("src"),null);
  assert.equal(await page.locator("#cancel").isVisible(),false);
  assert.equal(await page.getByLabel("Enable WhatsApp replies",{exact:true}).isVisible(),true);
  const enableReplies = page.getByLabel("Enable WhatsApp replies",{exact:true});
  const whatsappContacts = page.getByLabel("Allowed contacts, separated by commas");
  assert.equal(await enableReplies.isChecked(),false);
  assert.equal(await enableReplies.isDisabled(),true);
  assert.equal(await whatsappContacts.inputValue(),"");
  await whatsappContacts.fill("+15555550101");
  assert.equal(await enableReplies.isDisabled(),true,"the linked handset is not an allowed contact");
  await whatsappContacts.fill("+15555550102");
  assert.equal(await enableReplies.isEnabled(),true);
  await whatsappContacts.fill("");
  await page.getByRole("button",{name:"Check existing link"}).click();
  await waitText(page.locator("#pair-info"),"No QR scan is needed.");
  assert.equal(await page.locator("#qr").isVisible(),false);
  await page.getByLabel("Linked handset, including country code").fill("+15555550103");
  linked = false;
  await page.getByRole("button",{name:"Show linking QR"}).click();
  await page.locator("#qr:visible").waitFor({timeout:3000});
  await page.getByRole("button",{name:"Cancel pairing"}).click();
  await waitText(page.locator("#pair-info"),"WhatsApp QR pairing cancelled");
  assert.equal(cancels,1);
  assert.equal(await page.locator("#qr").getAttribute("src"),null);
  await page.setViewportSize({width:360,height:800});
  const mobileNav = async name => {
    if (settingsRoutes[name]) await settingsPage(page,name);
    else {
      await workspacePage(page,name);
      await page.getByRole("heading",{level:1,name,exact:true}).waitFor();
    }
  };
  assert.deepEqual(await tokenDock.locator("button:visible").evaluateAll(els=>els.map(el=>el.getAttribute("aria-label"))),
    ["Overview","Chat","Tasks","Settings"],"mobile token dock keeps account-only workspace controls hidden");
  await mobileNav("Appearance");
  const appearanceForm = page.locator("#appearance-form");
  await appearanceForm.waitFor();
  for (const [preset, px] of [["small","13px"],["normal","15px"],["medium","17px"],["large","19px"],["x-large","22px"]]) {
    await appearanceForm.locator("#appearance-size").selectOption(preset);
    await appearanceForm.getByRole("button",{name:"Save appearance"}).click();
    assert.equal(await page.locator("html").evaluate(el=>getComputedStyle(el).fontSize),px);
  }
  await appearanceForm.locator("#appearance-font").selectOption("custom");
  await appearanceForm.getByLabel("Installed font name").fill("Georgia");
  await appearanceForm.locator("#appearance-size").selectOption("x-large");
  await appearanceForm.locator("#appearance-theme").selectOption("light");
  await appearanceForm.getByRole("button",{name:"Save appearance"}).click();
  const rootText = () => page.locator("html").evaluate(el=>[getComputedStyle(el).fontFamily,getComputedStyle(el).fontSize]);
  assert.match((await rootText())[0],/Georgia/);
  assert.equal((await rootText())[1],"22px");
  const tabs=page.locator(".settings-tabs button:visible");
  assert.equal(await tabs.count(),5,"standalone profile does not show the team administration tab");
  const categoryBoxes=await tabs.evaluateAll(xs=>xs.map(x=>({
    width:Math.round(x.getBoundingClientRect().width),fits:x.scrollWidth<=x.clientWidth
  })));
  assert(categoryBoxes.every(({width,fits})=>width>30&&width<360&&fits),"Visible Settings tabs fit at 360px");
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth),"X-Large appearance overflows");
  await page.reload();
  await appearanceForm.getByRole("button",{name:"Save appearance"}).waitFor();
  assert.equal((await rootText())[1],"22px");
  assert.equal(await page.locator("html").getAttribute("data-theme"),"light");
  assert.equal(await appearanceForm.getByLabel("Installed font name").inputValue(),"Georgia");
  if (process.env.LAUREN_TEST_SCREENSHOTS) {
    await page.screenshot({path:path.join(process.env.LAUREN_TEST_SCREENSHOTS,"settings-appearance-mobile.png"),fullPage:true});
  }
  await appearanceForm.getByRole("button",{name:"Reset appearance"}).click();
  assert.equal((await rootText())[1],"15px");
  for (const name of ["Overview","Chat","Tasks","Memory & knowledge","Model","Persona","Vault","Channels","Gateway","Webhook","Voice","Tools & handoff","MCP servers","Appearance"]) {
    await mobileNav(name);
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth),name+" overflows at 360px");
    assert(await page.locator("#theme-toggle").isVisible());
    const overflowControls = await page.evaluate(() => [...document.querySelectorAll("main button:not([hidden]), #settings-content button:not([hidden])")].filter(el=>{
      const r=el.getBoundingClientRect();
      return r.width && r.height && (r.left < -1 || r.right > innerWidth+1);
    }).map(el=>el.textContent));
    assert.deepEqual(overflowControls,[],name+" has clipped buttons");
    if (name === "Chat") {
      await assertStickyComposer();
      await showSidebar();
      assert(await page.locator("#conversation").isVisible());
      await page.locator("#chat-sidebar-toggle").click();
      assert.equal(await page.locator("#conversation").isVisible(),false);
    }
  }
  await mobileNav("Chat");
  for (const width of [320,390,760,820,960,961,1024,2048]) {
    await page.setViewportSize({width,height:830});
    const geometry = await page.evaluate(() => {
      const area = selector => document.querySelector(selector).getBoundingClientRect();
      const brand=area(".topbar .brand"), dock=area("#sections"), send=area("#chat-send"), theme=area("#theme-toggle");
      return {overflow:document.documentElement.scrollWidth>innerWidth,
        center:Math.abs(brand.left+brand.width/2-innerWidth/2)<1,
        themeOverlap:Math.min(theme.right,dock.right)>Math.max(theme.left,dock.left) &&
          Math.min(theme.bottom,dock.bottom)>Math.max(theme.top,dock.top),
        sendAboveDock:innerWidth>760 || send.bottom<=dock.top};
    });
    assert.deepEqual(geometry,{overflow:false,center:true,themeOverlap:false,sendAboveDock:true},width+"px dock geometry");
  }
  await page.setViewportSize({width:360,height:800});
  await profileTrigger.click();
  const picker = page.locator(".profile-popover");
  const pickerBox = await picker.boundingBox();
  assert(pickerBox.x>=0 && pickerBox.x+pickerBox.width<=360);
  await page.keyboard.press("Escape");
  assert.equal(await picker.isVisible(),false);
  if (process.env.LAUREN_TEST_SCREENSHOTS) {
    await page.screenshot({path:path.join(process.env.LAUREN_TEST_SCREENSHOTS,"chat-dock-mobile.png"),animations:"disabled"});
    await mobileNav("Overview");
    await page.screenshot({path:path.join(process.env.LAUREN_TEST_SCREENSHOTS,"overview-mobile.png"),fullPage:true});
    await mobileNav("Memory & knowledge");
    await page.screenshot({path:path.join(process.env.LAUREN_TEST_SCREENSHOTS,"memory-mobile.png"),fullPage:true});
  }
  await mobileNav("Model");
  await page.emulateMedia({reducedMotion:"reduce"});
  await page.getByRole("button",{name:"Open model setup wizard"}).click();
  assert.equal(await wizard.locator(".setup-values li").first().evaluate(el=>getComputedStyle(el).animationName),"none");
  await wizard.getByRole("button",{name:"Choose a model"}).click();
  const connect = page.getByRole("dialog",{name:"What should power Lauren?"});
  if (process.env.LAUREN_TEST_SCREENSHOTS)
    await page.screenshot({path:path.join(process.env.LAUREN_TEST_SCREENSHOTS,"onboarding-mobile.png"),animations:"disabled"});
  await connect.getByRole("combobox",{name:"Provider",exact:true}).selectOption("fixture");
  await connect.getByLabel("API key",{exact:true}).fill(fakeKey);
  await connect.getByRole("button",{name:"Find models"}).click();
  await waitText(page.locator("#setup-status"),"2 models available");
  await connect.getByRole("combobox",{name:"Discovered models"}).selectOption("fixture-first");
  await connect.getByLabel("Vault passphrase",{exact:true}).fill("wrong-but-long-passphrase");
  await connect.getByRole("button",{name:"Save and open chat"}).click();
  await waitText(page.locator("#setup-status"),"vault");
  await connect.getByLabel("API key",{exact:true}).fill(fakeKey);
  await connect.getByLabel("Vault passphrase",{exact:true}).fill(fakePassphrase);
  await connect.getByRole("button",{name:"Save and open chat"}).click();
  await connect.waitFor({state:"hidden"});
  await modal.waitFor({state:"hidden"});
  await page.getByRole("heading",{level:1,name:"Chat",exact:true}).waitFor();
  assert(await page.locator("#chat-form").getByLabel("Message",{exact:true}).evaluate(el=>el === document.activeElement));
  await page.locator("#chat-form").getByLabel("Message",{exact:true}).fill("Browser streaming proof");
  await page.getByRole("button",{name:"Send message",exact:true}).click();
  await waitText(page.locator("#chat-lines"),"First fragment");
  assert.equal(finishedStreaming,false,"first delta must be visible before end of response");
  await waitText(page.locator("#chat-lines"),"First fragment and the rest");
  assert(finishedStreaming);
  const formatted = page.locator('#chat-lines li[data-role="Lauren"]').last();
  await formatted.getByRole("heading",{name:"Fixture heading",exact:true}).waitFor({timeout:4000});
  assert.equal(await formatted.locator("ul li").count(),2);
  const copiedCode=["multi-line example","```","  still code"].join("\n");
  assert.equal(await formatted.locator("pre code").textContent(),copiedCode);
  const copyCode=formatted.getByRole("button",{name:"Copy code",exact:true});
  await copyCode.click();
  assert.equal(await page.evaluate(()=>navigator.clipboard.readText()),copiedCode);
  assert.equal(await formatted.locator("blockquote").textContent(),"Quoted fixture");
  assert.equal(await formatted.getByRole("link",{name:"Unsafe"}).count(),0);
  assert.equal(await formatted.locator("p [data-fixture]").count(),0);
  await waitText(formatted,"<b data-fixture>literal HTML</b>");
  const reference = formatted.getByRole("link",{name:"Reference"});
  assert.equal(await reference.getAttribute("href"),"https://example.test/reference");
  assert.equal(await reference.getAttribute("rel"),"noopener noreferrer");
  assert.equal(await reference.getAttribute("title"),"example.test");
  await page.locator("#chat-form").getByLabel("Message",{exact:true}).fill("/usage");
  await page.getByRole("button",{name:"Send message",exact:true}).click();
  await waitText(page.locator("#chat-status"),"51 input · 12 output");
  await waitText(page.locator("#chat-status"),"Not a billing total.");
  await waitText(page.locator("#chat-usage-profile"),"51 input · 12 output");
  await waitText(page.locator("#chat-usage-provider"),"no supported balance or spend endpoint");
  await workspacePage(page,"Overview");
  await waitText(page.locator("#overview-tokens"),"63");
  assert.equal(await page.locator("#overview-trend meter").count(),7);
  if (process.env.LAUREN_TEST_SCREENSHOTS)
    await page.screenshot({path:path.join(process.env.LAUREN_TEST_SCREENSHOTS,"overview-usage-mobile.png"),animations:"disabled"});
  await workspacePage(page,"Chat");

  const beforeEdit = chatCalls, originalThread = await currentChat();
  const latestPrompt = page.locator('#chat-lines li[data-role="You"]').last();
  await latestPrompt.getByRole("button",{name:"Edit in new chat",exact:true}).click({timeout:4000});
  assert.notEqual(await currentChat(),originalThread);
  assert.equal(await page.locator("#chat-form").getByLabel("Message",{exact:true}).inputValue(),"Browser streaming proof");
  assert.equal(chatCalls,beforeEdit,"Opening an edit must not send a model request");
  await page.locator("#chat-form").getByLabel("Message",{exact:true}).fill("Fixture edited prompt");
  // The successful first turn unlocked the provider for this tab. Nobody
  // should have to re-enter a vault password to send the next message.
  await page.getByRole("button",{name:"Send message",exact:true}).click();
  await waitText(page.locator("#chat-lines"),"Browser fixture chat reply");
  assert.equal(chatCalls,beforeEdit+1);
  assert(!(await page.locator("#chat-lines").innerText()).includes("Browser streaming proof"));
  assert(!(await page.locator("#chat-status").innerText()).includes("Format check:"));
  await chatOptions.locator("summary").first().click();
  const formatReview = chatOptions.getByLabel("Check next reply format");
  assert.equal(await formatReview.isChecked(),false);
  await formatReview.check();
  await page.locator("#chat-form").getByLabel("Message",{exact:true}).fill("JSON only\nBrowser review fixture");
  await page.getByRole("button",{name:"Send message",exact:true}).click();
  await waitText(page.locator("#chat-status"),"Format check: Expected plain JSON");
  assert.equal(await formatReview.isChecked(),false);
  assert.equal(chatCalls,beforeEdit+2,"format review uses only the original model request");
  await waitText(page.locator('#chat-lines li[data-role="Lauren"]').last(),"Browser fixture chat reply");
  fs.writeFileSync(passwordFile,"temporarily-invalid-fixture-unlock");
  await page.locator("#chat-form").getByLabel("Message",{exact:true}).fill("Keep this draft on locked provider");
  await page.getByRole("button",{name:"Send message",exact:true}).click();
  await waitText(page.locator("#chat-status"),"Draft kept. Check the provider connection in Settings → Model.");
  fs.writeFileSync(passwordFile,fakePassphrase);
  assert(await page.getByRole("button",{name:"Model settings",exact:true}).isVisible(),"recovery is in Model settings, not a Chat passphrase");
  assert.equal(await page.locator("#chat-form").getByLabel("Message",{exact:true}).inputValue(),"Keep this draft on locked provider");
  assert.equal(chatCalls,beforeEdit+2,"a vault rejection must not contact the provider");
  assert.equal(await page.evaluate(() => [sessionStorage,localStorage].some(storage=>JSON.stringify(storage).includes("fixture-browser-passphrase"))),false);
  page.once("dialog", dialog=>dialog.accept());
  await showSidebar();
  await page.getByRole("button",{name:"Delete chat",exact:true}).click();
  assert.equal(await currentChat(),originalThread);
  await waitText(page.locator("#chat-lines"),"First fragment and the rest");


  const openChatStorage = async () => settingsPage(page,"Data Control");
  await page.locator("#chat-form").getByLabel("Message",{exact:true}).fill("Unsent draft that survives refreshing");
  await page.reload();
  await waitText(page.locator("#chat-lines"),"First fragment and the rest");
  assert.equal(await page.locator("#chat-form").getByLabel("Message",{exact:true}).inputValue(),"Unsent draft that survives refreshing");
  await openChatStorage();
  assert.equal(await page.getByRole("checkbox",{name:"Temporary mode for this profile"}).isChecked(),false);
  const archivePassword = "fixture separate archive password";
  const archive = page.locator("#chat-archive");
  const [exported] = await Promise.all([
    page.waitForEvent("download"),
    page.getByRole("button",{name:"Export profile configuration"}).click()
  ]);
  const configFile=path.join(scratch,"profile.json");
  await exported.saveAs(configFile);
  const profileBackup=JSON.parse(fs.readFileSync(configFile,"utf8"));
  assert.equal(profileBackup.format,"lauren-profile-config-v1");
  assert(!JSON.stringify(profileBackup).includes(fakeKey));
  profileBackup.settings.stream_replies=!profileBackup.settings.stream_replies;
  fs.writeFileSync(configFile,JSON.stringify(profileBackup));
  await page.locator("#profile-import-file").setInputFiles(configFile);
  await page.getByRole("button",{name:"Preview import"}).click();
  await waitText(page.locator("#profile-import-diff"),"stream replies");
  assert(await page.getByRole("button",{name:"Apply to this profile"}).isVisible());
  await archive.getByText("Encrypted chat backup",{exact:true}).click({timeout:3000});
  await archive.getByLabel("Archive passphrase").fill(archivePassword);
  await archive.getByLabel("Repeat passphrase").fill(archivePassword);
  await archive.getByRole("button",{name:"Save archive",exact:true}).click();
  await waitText(archive.getByRole("status"),"Encrypted archive saved");
  assert.equal(await archive.getByLabel("Archive passphrase").inputValue(),"");
  const stored = await page.evaluate(()=>Object.entries(localStorage).filter(([key])=>key.startsWith("laurenArchiveV1:")));
  assert.equal(stored.length,1);
  assert(!stored[0][1].includes("Browser streaming proof") && !stored[0][1].includes(archivePassword));
  await archive.getByLabel("Archive passphrase").fill(archivePassword);
  const [downloaded] = await Promise.all([
    page.waitForEvent("download",{timeout:9000}),
    archive.getByRole("button",{name:"Export encrypted backup",exact:true}).click({timeout:4000}),
  ]);
  const downloadedPath = path.join(scratch, "transferred-chat-backup.json");
  await downloaded.saveAs(downloadedPath);
  assert.equal(downloaded.suggestedFilename(),"lauren-chat-backup.json");
  const transfer = fs.readFileSync(downloadedPath,"utf8");
  assert(JSON.parse(transfer).cipher);
  assert(!transfer.includes("Browser streaming proof") && !transfer.includes(archivePassword));
  assert.notEqual(transfer,stored[0][1],"portable backup must use a fresh encrypted envelope");
  const archiveProfile = await page.locator("#title").innerText();
  const otherArchiveProfile = archiveProfile === "work" ? "personal" : "work";
  await archive.getByLabel("Archive passphrase").fill("profile switch clears this");
  await pickProfile(page,otherArchiveProfile);
  await waitText(page.locator("#title"),otherArchiveProfile);
  await openChatStorage();
  assert.equal(await archive.getByLabel("Archive passphrase").inputValue(),"");
  assert(await archive.getByRole("button",{name:"Restore archive",exact:true}).isDisabled());
  await archive.getByLabel("Encrypted backup file").setInputFiles(downloadedPath);
  await archive.getByLabel("Archive passphrase").fill(archivePassword);
  await archive.getByRole("button",{name:"Import encrypted backup",exact:true}).click();
  await waitText(archive.getByRole("status"),"Could not open");
  assert(await archive.getByRole("button",{name:"Restore archive",exact:true}).isDisabled());

  await pickProfile(page,archiveProfile);
  await waitText(page.locator("#title"),archiveProfile);
  await openChatStorage();
  assert(await archive.getByRole("button",{name:"Restore archive",exact:true}).isEnabled());
  await page.getByRole("checkbox",{name:"Temporary mode for this profile"}).check();
  await page.reload();
  await page.locator("#conversation button").first().waitFor({state:"attached"});
  await openChatStorage();
  assert.equal(await page.locator("#chat-lines li").count(),0);
  await archive.getByText("Encrypted chat backup",{exact:true}).click();
  await archive.getByLabel("Archive passphrase").fill("fixture incorrect passphrase");
  await archive.getByRole("button",{name:"Restore archive",exact:true}).click();
  await waitText(archive.getByRole("status"),"Could not open");
  assert.equal(await page.locator("#chat-lines li").count(),0);
  await page.evaluate(([key,raw])=>{
    const box=JSON.parse(raw);
    box.cipher=(box.cipher[0]==="A"?"B":"A")+box.cipher.slice(1);
    localStorage.setItem(key,JSON.stringify(box));
  },stored[0]);
  await archive.getByLabel("Archive passphrase").fill(archivePassword);
  await archive.getByRole("button",{name:"Restore archive",exact:true}).click();
  await waitText(archive.getByRole("status"),"Could not open");
  assert.equal(await page.locator("#chat-lines li").count(),0);
  await page.evaluate(([key,raw])=>localStorage.setItem(key,raw),stored[0]);
  const temporaryHistory = page.getByRole("checkbox",{name:"Temporary mode for this profile"});
  await temporaryHistory.uncheck();
  await archive.getByLabel("Archive passphrase").fill(archivePassword);
  await archive.getByRole("button",{name:"Restore archive",exact:true}).click();
  await waitText(archive.getByRole("status"),"Encrypted archive restored");
  assert(await temporaryHistory.isChecked(),"archive restore must not write plaintext to tab history");
  assert.match(await page.locator("#chat-lines").textContent(),/First fragment and the rest/);
  assert(!(await page.evaluate(()=>Object.values(sessionStorage).some(value=>value.includes("Browser streaming proof")))));
  page.once("dialog", dialog=>dialog.accept());
  await archive.getByRole("button",{name:"Delete archive",exact:true}).click();
  await waitText(archive.getByRole("status"),"Encrypted archive deleted");
  // Change only the installation namespace while keeping the actual profile and
  // route. The original encrypted envelope cannot open in the new namespace.
  const originScope = await page.evaluate(()=>{
    const previous = historyScope;
    historyScope = previous.replace(/./g,"f");
    window.laurenArchive.sync();
    return previous;
  });
  await archive.getByLabel("Encrypted backup file").setInputFiles(downloadedPath);
  await archive.getByLabel("Archive passphrase").fill("incorrect import password");
  await archive.getByRole("button",{name:"Import encrypted backup",exact:true}).click();
  await waitText(archive.getByRole("status"),"Could not open");
  assert(await archive.getByRole("button",{name:"Restore archive",exact:true}).isDisabled());
  await archive.getByLabel("Encrypted backup file").setInputFiles(downloadedPath);
  await archive.getByLabel("Archive passphrase").fill(archivePassword);
  await archive.getByRole("button",{name:"Import encrypted backup",exact:true}).click();
  await waitText(archive.getByRole("status"),"Encrypted backup imported");
  assert(await archive.getByRole("button",{name:"Restore archive",exact:true}).isEnabled());
  const imported = await page.evaluate(()=>localStorage.getItem("laurenArchiveV1:"+historyScope+":"+selected));
  assert(imported && imported !== transfer && !imported.includes("Browser streaming proof"));
  assert.equal(await page.evaluate(key=>localStorage.getItem(key),stored[0][0]),null);
  page.once("dialog", dialog => dialog.accept());
  await archive.getByRole("button",{name:"Delete archive",exact:true}).click();
  await waitText(archive.getByRole("status"),"Encrypted archive deleted");
  await page.evaluate(scope=>{ historyScope=scope; window.laurenArchive.sync(); },originScope);

  assert.equal(await page.evaluate(()=>Object.keys(localStorage).filter(key=>key.startsWith("laurenArchiveV1:")).length),0);
  await temporaryHistory.uncheck();
  await workspacePage(page,"Chat");
  await showSidebar();
  const conversations = page.locator("#conversation");
  const originalConversation = await currentChat();
  await page.getByRole("button",{name:"New chat",exact:true}).click();
  const newConversation = await currentChat();
  await showSidebar();
  await conversations.locator("button[data-thread-id=\""+originalConversation+"\"]").click();
  await showSidebar();
  await waitText(page.locator("#chat-lines"),"First fragment and the rest");
  const deleteConversation = page.getByRole("button",{name:"Delete chat",exact:true});
  page.once("dialog", dialog => dialog.dismiss());
  await deleteConversation.click({timeout:3000});
  assert.equal(await currentChat(),originalConversation);
  page.once("dialog", dialog => dialog.accept());
  await deleteConversation.click();
  assert.equal(await currentChat(),newConversation);
  await page.reload();
  await conversations.locator("button").first().waitFor({state:"attached"});
  await showSidebar();
  assert.deepEqual(await conversations.locator("button").evaluateAll(buttons=>buttons.map(button=>button.dataset.threadId)),[newConversation]);
  assert.equal(await page.locator("#chat-lines li").count(),0);
  await openChatStorage();
  await temporaryHistory.check();
  await page.reload();
  await temporaryHistory.waitFor();
  assert(await temporaryHistory.isChecked());
  await mobileNav("Tasks");
  await tasks.getByText("No jobs yet.",{exact:true}).waitFor();
  await page.reload();
  await waitText(page.locator("#page-title"),"Tasks");
  await tasks.getByText("No jobs yet.",{exact:true}).waitFor();
  await mobileNav("Tools & handoff");
  await page.getByRole("textbox",{name:"Skill name"}).fill("fixture-skill");
  await page.getByRole("textbox",{name:"Instructions",exact:true}).fill("Use the fixture convention.");
  await page.getByRole("button",{name:"Save skill",exact:true}).click();
  const skillRow=page.getByRole("row",{name:/fixture-skill/});
  await waitText(skillRow,"Disabled");
  page.once("dialog", dialog=>dialog.accept());
  await skillRow.getByRole("button",{name:"Enable",exact:true}).click();
  await waitText(skillRow,"Enabled");
  await skillRow.getByRole("button",{name:"Disable"}).click();
  await waitText(skillRow,"Disabled");
  await pickProfile(page,"personal");
  await waitText(page.locator("#title"),"personal");
  assert.equal(await skillRow.count(),0);

  await mobileNav("Voice");
  const voice=page.locator("#speech-config");
  await voice.getByLabel("Enable Live Mode").check({timeout:3000});
  await voice.getByLabel("Speech API base URL").fill("http://127.0.0.1:"+server.address().port+"/v1");
  await voice.getByLabel("Transcription model").fill("fixture-stt");
  await voice.getByLabel("Speech model").fill("fixture-tts");
  await voice.getByLabel("Voice name").fill("fixture-voice");
  await voice.getByRole("button",{name:"Save voice settings"}).click();
  await waitText(page.locator("#status"),"Voice settings saved");
  const speech = await page.evaluate(async wav=>{
    const headers={"Authorization":"Bearer "+sessionStorage.getItem("laurenPortal"),"Content-Type":"application/json"};
    const post=(route,body)=>fetch("/api/"+route,{method:"POST",headers,body:JSON.stringify(body)});
    const {revision}=await post("profile",{name:"personal"}).then(r=>r.json());
    const state={name:"personal",revision};
    const transcript=await post("voice/transcribe",{...state,wav}).then(r=>r.json());
    const audio=await post("voice/speak",{...state,text:transcript.text});
    const denied=await post("voice/transcribe",{...state,name:"work",wav});
    return {transcript:transcript.text,audio:audio.headers.get("content-type"),denied:denied.status};
  }, testWav().toString("base64"));
  assert.deepEqual(speech,{transcript:"Test microphone",audio:"audio/wav",denied:400});
  await mobileNav("Chat");
  await page.getByRole("button",{name:"Start Live Mode"}).waitFor();
  assert.equal(await page.locator("#live-mode input[type=password]").count(),0);
  await page.getByRole("button",{name:"Start Live Mode"}).click();
  await waitText(page.locator("#chat-lines"),"Test microphone");
  await waitText(page.locator("#live-status"),"Speaking.");
  await page.getByRole("button",{name:"Interrupt",exact:true}).click();
  await waitText(page.locator("#live-status"),"Listening for you");
  await page.getByRole("button",{name:"Stop Live Mode"}).click();
  assert.equal(await page.evaluate(()=>window.fixtureMicrophone.readyState),"ended");
  await page.evaluate(()=>window.fixtureMicContext.close());

  await mobileNav("Memory & knowledge");
  await page.getByRole("button",{name:"Current memory",exact:true}).click();
  const ownerMemory = page.getByLabel("Recall and learn from local chat");
  if (!await ownerMemory.isChecked()) await ownerMemory.check();
  await waitText(page.locator("#automatic-memory-status"),"retained statements.");
  await page.waitForFunction(()=>!document.querySelector("#automatic-memory-toggle").disabled
    && document.querySelector("#automatic-memory-toggle").checked);
  await mobileNav("Chat");
  await page.locator("#chat-form").getByLabel("Message",{exact:true}).fill("I prefer cobalt blue for fixture diagrams.");
  await page.getByRole("button",{name:"Send message",exact:true}).click();
  await waitText(page.locator('#chat-lines li[data-role="Lauren"]').last(),"Memory fixture replied uniquely");
  await page.waitForFunction(async ()=>{
    const result = await api("memory/automatic",{name:"personal"}).catch(()=>null);
    return result?.records.some(row=>row.text==="I prefer cobalt blue for fixture diagrams.");
  },null,{timeout:6000});
  await page.locator("#chat-form").getByLabel("Message",{exact:true}).fill("Which color should I use for fixture diagrams?");
  await page.getByRole("button",{name:"Send message",exact:true}).click();
  await page.getByText("Memory included in this reply",{exact:true}).click();
  await waitText(page.locator('#chat-lines li[data-role="Lauren"]').last(),"Owner-stated fact · Owner statement in chat");
  await page.getByRole("button",{name:"Review or correct memory",exact:true}).click();
  await page.getByRole("button",{name:"Current memory",exact:true}).click();
  const remembered = page.locator("#automatic-memory-list li").filter({hasText:"cobalt blue for fixture diagrams"});
  await remembered.waitFor();
  await remembered.getByText("Why remembered?",{exact:true}).click();
  await waitText(remembered,"not independently verified");
  await waitText(remembered,"expires");
  const memoryCalls = chatCalls;
  await remembered.getByRole("button",{name:"Correct",exact:true}).click();
  await remembered.getByLabel("Corrected owner statement").fill("I prefer amber yellow for fixture diagrams.");
  await remembered.getByRole("button",{name:"Save correction",exact:true}).click();
  await waitText(page.locator("#automatic-memory-list"),"amber yellow for fixture diagrams");
  assert.equal(await remembered.count(),0);
  await page.getByRole("button",{name:"Undo last correction",exact:true}).click();
  await waitText(page.locator("#automatic-memory-list"),"cobalt blue for fixture diagrams");
  assert.equal(chatCalls,memoryCalls,"editing memory must not call the model");

  const knowledge = path.join(env.LAUREN_HOME,"profiles","personal","knowledge");
  fs.mkdirSync(knowledge,{recursive:true,mode:0o700});
  for(let i=0;i<1024;i++) {
    fs.writeFileSync(path.join(knowledge,`fixture-${i}.md`),`# Source ${i}\nFixture atlas reference${i} is in the local corpus.\n`);
  }
  await page.getByRole("button",{name:"Knowledge",exact:true}).click();
  await page.getByRole("button",{name:"Rebuild index",exact:true}).click();
  await waitText(page.locator("#knowledge-status"),"1024 documents");
  const searchLatency = [];
  for(const n of [37,101,202,303,404,505,606,707,808,909]) {
    const query = page.getByLabel("Search indexed documents");
    await query.fill("reference"+n);
    const response = page.waitForResponse(r=>r.url().endsWith("/api/knowledge") && r.request().method()==="POST");
    const start = Date.now();
    await page.getByRole("button",{name:"Search index",exact:true}).click();
    assert((await response).ok());
    await waitText(page.locator("#knowledge-results"),`fixture-${n}.md:`);
    searchLatency.push(Date.now()-start);
  }
  const sortedSearch = [...searchLatency].sort((a,b)=>a-b);
  console.log("Knowledge browser 1024 docs, 10 click-to-visible searches: median="+((sortedSearch[4]+sortedSearch[5])/2)+"ms, max="+sortedSearch[9]+"ms.");
  assert.equal(chatCalls,memoryCalls,"local lexical search must not call the model");
  await page.getByRole("button",{name:"Current memory",exact:true}).click();
  await page.getByText("Add memory",{exact:true}).click();
  await page.getByLabel("Owner statement",{exact:true}).fill("Gue rasa kereta malam Orion lebih nyaman");
  await page.getByRole("button",{name:"Save memory",exact:true}).click();
  await waitText(page.locator("#automatic-memory-list"),"kereta malam");
  await page.getByLabel("Search memory").fill("kereta");
  assert.equal(await page.locator("#automatic-memory-list li").count(),1);
  await page.locator("#studio-memory-kind").selectOption("fact");
  await waitText(page.locator("#automatic-memory-status"),"0 matches");
  await page.getByRole("button",{name:"Knowledge",exact:true}).click();
  await page.getByRole("button",{name:"New document",exact:true}).click();
  await page.getByLabel("Import Markdown or text").setInputFiles({
    name:"studio-guide.md",mimeType:"text/markdown",buffer:Buffer.from("# Train guide\nExample of fictional Orion station.")
  });
  await waitText(page.locator("#studio-doc-status"),"File loaded");
  await page.getByRole("button",{name:"Save and index",exact:true}).click();
  await waitText(page.locator("#studio-doc-status"),"Document saved and indexed");
  await page.getByLabel("Search indexed documents").fill("Orion station");
  await page.getByRole("button",{name:"Search index",exact:true}).click();
  await waitText(page.locator("#knowledge-results"),"/portal/studio-guide.md");
  await page.getByRole("button",{name:"Brain Map",exact:true}).click();
  const sky = page.locator("#universe-sky");
  await sky.getByRole("button",{name:/kereta malam/}).waitFor();
  assert.equal(await sky.locator(".universe-edge-link").count(),1);
  await sky.getByRole("button",{name:/kereta malam/}).click();
  await waitText(page.locator("#universe-details"),"Shared words: orion");
  await page.getByRole("button",{name:"Zoom in",exact:true}).click();
  assert.match(await sky.locator("#universe-layer").getAttribute("transform"),/scale\(1.25\)/);
  await sky.scrollIntoViewIfNeeded();
  const skyBox = await sky.boundingBox();
  await page.mouse.move(skyBox.x+12,skyBox.y+18);
  await page.mouse.down();
  await page.mouse.move(skyBox.x+30,skyBox.y+38);
  await page.mouse.up();
  assert.notEqual(await sky.locator("#universe-layer").getAttribute("transform"),"translate(-95 -76.25) scale(1.25)");
  await page.getByRole("button",{name:"Reset view",exact:true}).click();
  assert.equal(await sky.locator("#universe-layer").getAttribute("transform"),"translate(0 0) scale(1)");
  await page.getByRole("button",{name:"Next graph page",exact:true}).click();
  await waitText(page.locator("#studio-brain-status"),"page 2");
  await page.getByRole("button",{name:"Previous graph page",exact:true}).click();
  await waitText(page.locator("#studio-brain-status"),"page 1");
  await page.getByLabel("Search Brain Map").fill("reference37");
  await page.getByRole("button",{name:"Find nodes",exact:true}).click();
  await sky.getByRole("button",{name:"fixture-37.md",exact:true}).click();
  await waitText(page.locator("#universe-details"),"fixture-37.md:1");
  assert.equal(await sky.getByRole("button",{name:"studio-guide.md",exact:true}).count(),0);
  await page.getByLabel("Search Brain Map").fill("");
  await page.getByRole("button",{name:"Find nodes",exact:true}).click();
  await sky.getByRole("button",{name:"studio-guide.md",exact:true}).click();
  await waitText(page.locator("#universe-details"),"Orion station");
  if (process.env.LAUREN_TEST_SCREENSHOTS) {
    await page.locator("#studio-map").screenshot({path:path.join(process.env.LAUREN_TEST_SCREENSHOTS,"brain-universe-mobile.png")});
    await page.setViewportSize({width:1280,height:900});
    await page.locator("#studio-map").screenshot({path:path.join(process.env.LAUREN_TEST_SCREENSHOTS,"brain-universe-desktop.png")});
    await page.setViewportSize({width:360,height:780});
  }
  await page.getByRole("button",{name:"Open managed document",exact:true}).click();
  await page.getByLabel("Document text").fill("# Train guide\nExample of fictional Juniper terminal.");
  await page.getByRole("button",{name:"Save and index",exact:true}).click();
  await waitText(page.locator("#studio-doc-status"),"Document saved and indexed");
  await page.getByLabel("Search indexed documents").fill("Orion station");
  await page.getByRole("button",{name:"Search index",exact:true}).click();
  await waitText(page.locator("#knowledge-status"),"No matching excerpts");
  await page.getByLabel("Search indexed documents").fill("Juniper terminal");
  await page.getByRole("button",{name:"Search index",exact:true}).click();
  await waitText(page.locator("#knowledge-results"),"Juniper terminal");
  await page.locator("#knowledge-results").getByRole("button",{name:"Open document"}).click();
  page.once("dialog",dialog => dialog.accept());
  await page.getByRole("button",{name:"Delete document",exact:true}).click();
  await waitText(page.locator("#studio-doc-status"),"Document deleted");
  await waitText(page.locator("#knowledge-status"),"No matching excerpts");
  await page.getByRole("button",{name:"Brain Map",exact:true}).click();
  await sky.getByRole("button",{name:/kereta malam/}).click();
  await page.getByRole("button",{name:"Manage this memory",exact:true}).click();
  await waitText(page.locator("#automatic-memory-list"),"kereta malam");
  page.once("dialog",dialog => dialog.accept());
  await page.locator("#automatic-memory-list").getByRole("button",{name:"Forget",exact:true}).click();
  await waitText(page.locator("#automatic-memory-status"),"0 matches");
  assert.equal(chatCalls,memoryCalls,"studio imports, map, search and memory changes need no chat inference");


  await mobileNav("Tools & handoff");
  const learn = page.locator("#skill-learning");
  await learn.getByText("Learn a repeatable workflow",{exact:true}).click();
  await learn.getByLabel("Workflow ID").fill("weekly-fixture-report");
  const observations = [
    "Read the report\nCount pending items\nCheck cover text",
    "Open the approved folder\nRead the report\nCount pending items",
    "Read the report\nCount pending items",
  ];
  for (let i=0;i<observations.length;i++) {
    const run = "fixture-" + (i+1);
    await learn.getByLabel("Run ID").fill(run);
    await learn.getByLabel("Run steps, one per line").fill(observations[i]);
    await learn.getByRole("button",{name:"Record run"}).click();
    await waitText(learn.locator("#skill-learning-evidence"),run);
  }
  await waitText(learn.locator("#skill-learning-status"),"Check this proposal with offline fixtures.");
  await learn.getByLabel("Positive fixture, one step per line").fill("Read the report\nCount pending items\nCheck title");
  await learn.getByLabel("Negative fixture, one step per line").fill("Count pending items\nRead the report");
  await learn.getByRole("button",{name:"Evaluate fixtures"}).click();
  await waitText(learn.locator("#skill-learning-status"),"Proposal ready to review.");
  assert.deepEqual(await learn.locator("#skill-learning-proposal li").allTextContents(),["Read the report","Count pending items"]);
  await learn.getByRole("button",{name:"Mark proposal reviewed"}).click();
  await waitText(learn.locator("#skill-learning-status"),"Proposal reviewed; not enabled.");
  page.once("dialog",dialog=>dialog.accept());
  await learn.getByRole("button",{name:"Reopen for review"}).click();
  await waitText(learn.locator("#skill-learning-history"),"Reference draft");
  assert.equal(await page.locator("#skill-rows").getByText("weekly-fixture-report").count(),0);
  assert.equal(chatCalls,memoryCalls,"skill proposal and review do not call the model");

  await mobileNav("Chat");
  const attach = page.locator("#chat-file-input");
  const message = page.locator("#chat-form").getByLabel("Message",{exact:true});
  const paperclip = page.getByRole("button",{name:"Attach files",exact:true});
  const send = page.getByRole("button",{name:"Send message",exact:true});
  const modelProgress = page.locator("#chat-progress");
  const preview = page.getByRole("dialog",{name:"fixture-notes.md",exact:true});
  const noTraffic = chatCalls;
  const chooserRequest = page.waitForEvent("filechooser");
  await paperclip.click();
  const chooser = await chooserRequest;
  await chooser.setFiles({name:"fixture-notes.md",mimeType:"text/markdown",buffer:Buffer.from("# Synthetic notes\nunique-private-attachment-text")});
  await page.getByRole("button",{name:"Preview fixture-notes.md",exact:true}).click();
  await waitText(preview,"unique-private-attachment-text");
  assert.equal(chatCalls,noTraffic,"preview must not contact the provider");
  await preview.getByRole("button",{name:"Close preview",exact:true}).click();
  await attach.setInputFiles({name:"rejected.svg",mimeType:"image/svg+xml",buffer:Buffer.from("<svg/>")});
  await waitText(page.locator("#chat-file-note"),"supported UTF-8 text");
  assert.equal(chatCalls,noTraffic);
  const image64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLbtAAAAABJRU5ErkJggg==";
  await attach.setInputFiles({name:"fixture.png",mimeType:"image/png",buffer:Buffer.from(image64,"base64")});
  await page.getByRole("button",{name:"Preview fixture.png",exact:true}).click();
  await page.locator("#chat-artifact-body img").waitFor();
  await page.getByRole("button",{name:"Close preview",exact:true}).click();
  await message.fill("Workspace file fixture");
  await send.click();
  await waitText(modelProgress,"Waiting for model");
  await waitText(modelProgress,"Receiving reply");
  await page.waitForFunction(()=>document.querySelector("#chat-progress").hidden);
  assert.equal(workspacePayloads.length,1);
  assert.equal(chatCalls,noTraffic+1,"attachment send makes one request");
  const parts = workspacePayloads[0].messages.at(-1).content;
  assert.match(parts[0].text,/unique-private-attachment-text/);
  assert.deepEqual(parts[1],{type:"image_url",image_url:{url:"data:image/png;base64,"+image64}});
  assert.equal(await page.locator("#chat-file-chips li").count(),0);
  const last = page.locator('#chat-lines > li[data-role="Lauren"]').last();
  await last.getByRole("button",{name:"Preview code",exact:true}).click();
  await waitText(page.locator("#chat-artifact"),"example output");
  const downloading = page.waitForEvent("download");
  await page.locator("#chat-artifact").getByRole("button",{name:"Download",exact:true}).click();
  assert.equal((await downloading).suggestedFilename(),"lauren-code-1.txt");
  await page.getByRole("button",{name:"Close preview",exact:true}).click();
  await page.setViewportSize({width:1280,height:900});
  await last.getByRole("button",{name:"Preview reply",exact:true}).click();
  await waitText(page.locator("#chat-artifact"),"verified file reply");
  assert.equal(await page.locator("#chat-artifact").evaluate(el=>el.matches(":modal")),false);
  await page.getByLabel("Width",{exact:true}).fill("42");
  assert.equal(await page.locator(".chat-layout").evaluate(el=>el.style.getPropertyValue("--chat-artifact-width")),"42%");
  if (process.env.LAUREN_TEST_SCREENSHOTS)
    await page.screenshot({path:path.join(process.env.LAUREN_TEST_SCREENSHOTS,"astryx-chat-desktop.png")});
  await page.getByRole("button",{name:"Revise in chat",exact:true}).click();
  await page.getByRole("button",{name:"Preview previous-reply.md",exact:true}).waitFor();
  await message.fill("Revise the attached reply: make the fixture shorter");
  await send.click();
  await waitText(page.locator('#chat-lines > li[data-role="Lauren"]').last(),"Shortened fixture");
  await page.waitForFunction(()=>document.querySelector("#chat-progress").hidden);
  await last.getByRole("button",{name:"Preview reply",exact:true}).click();
  await page.locator("#chat-artifact-version").selectOption("prior");
  await waitText(page.locator("#chat-artifact-body"),"A verified file reply");
  await page.locator("#chat-artifact-version").selectOption("current");
  await waitText(page.locator("#chat-artifact-body"),"Shortened fixture");
  await page.getByRole("button",{name:"Close preview",exact:true}).click();
  await attach.setInputFiles({name:"fixture-retry.txt",mimeType:"text/plain",buffer:Buffer.from("retry-only fixture data")});
  await page.getByRole("button",{name:"Preview fixture-retry.txt",exact:true}).waitFor();
  await message.fill("Workspace stop fixture");
  await send.click();
  await waitText(modelProgress,"Waiting for model");
  await page.waitForFunction(()=>document.querySelector("#chat-stop").hidden===false);
  await page.getByRole("button",{name:"Stop reply",exact:true}).click();
  await waitText(page.locator("#chat-status"),"Reply stopped");
  assert.equal(await message.inputValue(),"Workspace stop fixture");
  assert.equal(await page.getByRole("button",{name:"Preview fixture-retry.txt",exact:true}).count(),1);
  assert.equal(await page.evaluate(()=>Object.values(sessionStorage).some(v=>v.includes("unique-private-attachment-text")||v.includes("fixture-retry.txt"))),false);
  await page.getByRole("button",{name:"Remove fixture-retry.txt",exact:true}).click();
  assert.equal(await page.locator("#chat-file-chips li").count(),0);

  const saved = fs.readFileSync(path.join(env.LAUREN_HOME,"lauren.toml"), "utf8");
  assert(!saved.includes(fakeKey) && !saved.includes(fakePassphrase) && !saved.includes("fixture-backup-secret"));
  const callsBeforeChoose = chatCalls;
  const completedBeforeChoose = await page.locator('#chat-lines > li[data-role="Lauren"]').count();
  await message.fill("/model first");
  await message.press("Enter");
  await modelDialog.getByRole("option",{name:"fixture-first",exact:true}).waitFor();
  if (process.env.LAUREN_TEST_SCREENSHOTS)
    await modelDialog.screenshot({path:path.join(process.env.LAUREN_TEST_SCREENSHOTS,"chat-model-search.png")});
  await modelDialog.getByRole("combobox",{name:"Search models"}).press("Enter");
  await waitText(modelDialog.locator("#chat-model-status"),"already a fallback");
  await modelDialog.getByRole("button",{name:"Swap with fallback",exact:true}).click();
  try { await waitText(page.locator("#chat-route"),"fixture-first"); }
  catch (error) { throw Error((await modelDialog.locator("#chat-model-status").textContent())+"; "+error.message); }
  await waitText(page.locator("#chat-status"),"Model selected:");
  assert.equal(await page.locator('#chat-lines > li[data-role="Lauren"]').count(),completedBeforeChoose);
  await message.fill("/u");
  await page.getByRole("listbox",{name:"Slash commands"}).getByRole("option",{name:/usage/}).click();
  await waitText(page.locator("#chat-usage-profile"),"This profile");
  assert.equal(chatCalls,callsBeforeChoose);
  assert(models>=3);
  await page.evaluate(async({endpoint,passphrase})=>{
    const name=selected;
    await api("system-one",{name,revision,settings:{enabled:true,endpoint,token_env:"LAUREN_PORTAL_DECISION_TEST",model:"fixture-policy",timeout_ms:3000}});
    const config=await api("profile",{name});
    await api("secret",{name,revision:config.revision,kind:"system-one",secret:"fixture-local-policy-secret",passphrase,confirm:passphrase});
  },{endpoint:"http://127.0.0.1:"+server.address().port+"/decide",passphrase:fakePassphrase});
  await page.reload();
  await workspacePage(page,"Chat");
  assert.equal(await page.locator(".chat-tool-activity").count(),0);
  await message.fill("Verify configured decision activity");
  await page.getByRole("button",{name:"Send message",exact:true}).click();
  await page.locator('.chat-tool-activity[data-state="running"]').waitFor({timeout:8000});
  await page.locator('.chat-tool-activity[data-state="failed"]').waitFor({timeout:8000});
  await waitText(page.locator("#chat-status"),"No complete reply.");
  assert.equal(chatCalls,callsBeforeChoose,"A decision denial must not dispatch a model turn");
  assert.equal(await page.locator("#chat-lines").getByText(/fixture-private-decision-metadata|fixture-local-policy-secret/).count(),0);
  assert.deepEqual(unexpected,[]);
  const check = spawnSync(binary, ["check"], {env,encoding:"utf8"});
  assert.equal(check.status,0,check.stderr);
  console.log("Chromium: fresh onboarding, desktop/mobile, vault, model catalog, streaming, reload, skills, simulated Telegram and WhatsApp, Webhook Settings, encrypted local archive, virtual-mic Live Mode, and chat attachments/preview passed.");
}
main().catch(error => {console.error(error.stack || error.message); process.exitCode=1;}).finally(async () => {
  if (browser) await browser.close();
  if (proc && proc.exitCode === null) {
    await new Promise(resolve => {
      proc.once("exit",resolve);
      proc.kill("SIGINT");
      setTimeout(() => proc.kill("SIGKILL"),3000).unref();
    });
  }
  server.close();
  fs.rmSync(scratch,{recursive:true,force:true});
});
