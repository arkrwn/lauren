"use strict";
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const http = require("node:http");
const path = require("node:path");
const {spawn,spawnSync} = require("node:child_process");
const {createInterface}=require("node:readline");
const {chromium}=require("playwright");

const root=fs.mkdtempSync(path.join(os.tmpdir(),"lauren-layout-"));
const home=path.join(root,"data");
const binary=path.resolve(process.argv[2]);
const whatsappFixture=process.env.LAUREN_TEST_WHATSAPP_ACTIVITY==="1";
const env=Object.fromEntries(Object.entries(process.env).filter(([k])=>!k.startsWith("LAUREN_")&&!k.includes("PROXY")));
env.LAUREN_HOME=home;
env.LAUREN_VISUAL_TEST_KEY="fixture-only";
env.NO_PROXY="127.0.0.1";
const server=http.createServer((req,res)=>{
  assert.match(req.url,/chat\/completions$/);
  req.resume();
  res.writeHead(200,{"Content-Type":"application/json"});
  res.end(JSON.stringify({choices:[{message:{content:"Bisa. Mulai dari pilih model yang cocok, lalu sambungkan kanal yang kamu perlukan."}}]}));
});
let portal,browser;
const run=async()=>{
  await new Promise(resolve=>server.listen(0,"127.0.0.1",resolve));
  const make=spawnSync(binary,["bootstrap"],{env,encoding:"utf8"});
  assert.equal(make.status,0,make.stderr);
  const config=path.join(home,"lauren.toml");
  fs.writeFileSync(config,fs.readFileSync(config,"utf8").replace("https://openrouter.ai/api/v1","http://127.0.0.1:"+server.address().port+"/v1").replace('api_key_env = "LAUREN_PERSONAL_API_KEY"','api_key_env = "LAUREN_VISUAL_TEST_KEY"'));
  if (whatsappFixture) {
    fs.appendFileSync(config,'\n[profiles.personal.whatsapp]\naccount = "628000000000"\nallowed_users = ["628000001111"]\n');
    const fixture=spawnSync("python3",["-c",
      "import os, sqlite3, sys, time\n"+
      "d=os.path.join(sys.argv[1],'.lauren-whatsapp-personal-628000000000'); os.mkdir(d,0o700)\n"+
      "p=os.path.join(d,'turns.sqlite'); os.close(os.open(p,os.O_CREAT|os.O_EXCL|os.O_WRONLY,0o600)); now=int(time.time())\n"+
      "with sqlite3.connect(p) as db:\n"+
      " db.execute('CREATE TABLE chat(phone TEXT PRIMARY KEY,prompt TEXT,due INTEGER,active INTEGER)')\n"+
      " db.execute('CREATE TABLE receipt(phone TEXT,id TEXT,direction INTEGER,at INTEGER)')\n"+
      " db.executemany('INSERT INTO chat VALUES(?,?,?,?)',[('628000001111','private WhatsApp body',now+200,0),('628000002222','denied WhatsApp body',now+200,0)])\n",
      home],{encoding:"utf8"});
    assert.equal(fixture.status,0,fixture.stderr);
  }
  portal=spawn(binary,["setup","--private-bearer","--port","0"],{env,stdio:["ignore","pipe","pipe"]});
  const start=createInterface({input:portal.stdout});
  const url=await new Promise((resolve,reject)=>{
    const timer=setTimeout(()=>reject(Error("Portal startup timed out")),10000);
    start.once("line",line=>{clearTimeout(timer);resolve(line.trim())});
    portal.once("exit",()=>{clearTimeout(timer);reject(Error("Portal exited during startup"))});
  });
  const origin=new URL(url).origin;
  browser=await chromium.launch({executablePath:process.env.LAUREN_TEST_CHROMIUM || undefined,args:["--disable-background-networking","--disable-sync"]});
  const ctx=await browser.newContext({ignoreHTTPSErrors:true,viewport:{width:1440,height:950},reducedMotion:"reduce"});
  await ctx.route("**/*", r=>new URL(r.request().url()).origin===origin?r.continue():r.abort());
  // Allow a real resize to change matches but hold event delivery until
  // after a user explicitly opens Bot details on the new viewport.
  await ctx.addInitScript(()=>{
    const original=window.matchMedia.bind(window);
    window.matchMedia=query=>{
      const list=original(query);
      if(query!=="(min-width: 1180px)") return list;
      const listen=list.addEventListener.bind(list);
      list.addEventListener=(type,listener,options)=>listen(type,event=>{
        if(type==="change" && window.fixtureHoldInspectorBreakpoint) {
          window.fixtureApplyInspectorBreakpoint=()=>listener.call(list,event);
        } else listener.call(list,event);
      },options);
      return list;
    };
  });
  const page=await ctx.newPage(), errors=[];
  page.on("pageerror",e=>errors.push(e.message));
  await page.goto(url);
  await page.locator("#active-profile").waitFor();
  if (await page.locator("#quick-setup").isVisible()) await page.keyboard.press("Escape");
  const nav=page.getByRole("navigation",{name:"Workspace pages"});
  await nav.getByRole("button",{name:"Chat",exact:true}).click();
  const prompt=page.getByRole("textbox",{name:"Message",exact:true});
  const inner=page.locator("#chat-composer");
  const inspector=page.locator("#chat-inspector");
  const toggle=page.locator("#chat-inspector-toggle");
  const size=async()=> (await prompt.boundingBox()).height;
  const normal=await size();
  const draft="Mulai dari mana kalau gue mau pakai Lauren buat kerja harian?\n\nTolong bantu prioritasin yang penting dulu.";
  await prompt.fill(draft);
  assert((await size())>=normal+22,"composer grows with line breaks");
  await prompt.fill(Array(80).fill("Baris panjang").join("\n"));
  assert((await size())<=195,"long draft caps composer height");
  assert(await prompt.evaluate(e=>e.scrollHeight>e.clientHeight),"long draft scrolls internally");
  await prompt.fill("/");
  await page.getByRole("listbox",{name:"Slash commands"}).waitFor();
  await page.keyboard.press("Escape");
  await prompt.fill("Mulai dari mana kalau gue mau pakai Lauren buat kerja harian?");
  await page.getByRole("button",{name:"Send message",exact:true}).click();
  await page.locator("#chat-lines").getByText("Bisa. Mulai", {exact:false}).waitFor();
  assert((await size())<=normal+2,"composer shrinks after send");
  const centering=await inner.evaluate(el=>{
    const box=el.getBoundingClientRect(), column=el.closest(".chat-stack").getBoundingClientRect();
    return [Math.abs(box.left+box.width/2-column.left-column.width/2),box.width];
  });
  assert(centering[0]<2 && centering[1]<810,"composer is bounded and centered in the chat column");
  if (!(await inspector.isVisible())) await toggle.click();
  await inspector.getByText("personal",{exact:true}).waitFor();
  await inspector.getByText(/recent activity|activity/i).first().waitFor();
  await inspector.getByText(/1 assistant reply in this tab/).waitFor();
  if (whatsappFixture) {
    const sessions=inspector.locator("#bot-inspector-whatsapp");
    await sessions.getByText("WhatsApp sessions",{exact:true}).waitFor();
    await sessions.getByText("•••• 1111",{exact:true}).waitFor();
    assert.match(await sessions.innerText(),/Waiting for reply window/);
    assert.doesNotMatch(await sessions.innerText(),/62800000|2222|private WhatsApp body|denied WhatsApp body/);
    assert.doesNotMatch(await page.locator("#chat-lines").innerText(),/private WhatsApp body|1111/);
  }
  await inspector.getByRole("button",{name:"Set up Telegram"}).click();
  await page.locator("#settings-page-title").filter({hasText:/^Channels$/}).waitFor();
  await page.keyboard.press("Escape");
  await nav.getByRole("button",{name:"Tasks",exact:true}).click();
  await page.getByText("Run a worker or consult another bot",{exact:true}).click();
  await page.getByLabel("Task to share").fill("Rangkum catatan onboarding");
  await page.getByRole("button",{name:"Run task",exact:true}).click();
  const tasks=page.locator("#task-workspace");
  await tasks.getByLabel("Filter tasks").fill("Rangkum catatan onboarding");
  await tasks.getByRole("table",{name:"Completed tasks",exact:true}).getByRole("button",{name:/^Task #/}).click();
  const taskInspector=tasks.getByRole("complementary",{name:"Task inspector"});
  await taskInspector.getByRole("button",{name:"Output",exact:true}).click();
  await taskInspector.getByText(/Bisa/).waitFor();
  await nav.getByRole("button",{name:"Chat",exact:true}).click();
  const recent=inspector.locator("#bot-inspector-tasks");
  await recent.getByText("Rangkum catatan onboarding",{exact:true}).waitFor();
  await recent.getByText("Complete",{exact:false}).waitFor();
  const photo=inspector.locator("#bot-inspector-photo"), avatar=inspector.locator("#bot-inspector-file");
  const png=await inspector.locator(".bot-inspector-avatar").screenshot();
  await avatar.setInputFiles({name:"fixture.png",mimeType:"image/png",buffer:png});
  await photo.waitFor();
  await page.waitForFunction(()=>document.querySelector("#bot-inspector-photo").naturalWidth===128);
  await page.reload();
  await photo.waitFor();
  await page.waitForFunction(()=>document.querySelector("#bot-inspector-photo").naturalWidth===128);
  await inspector.locator("#bot-inspector-photo-remove").click();
  assert(!(await photo.isVisible()),"photo can be removed");
  const screenshot=filename => process.env.LAUREN_TEST_SCREENSHOTS?
    page.screenshot({path:path.join(process.env.LAUREN_TEST_SCREENSHOTS,filename),animations:"disabled"}):Promise.resolve();
  await prompt.fill(draft);
  await screenshot("lauren-chat-desktop.png");
  const settings=nav.getByRole("button",{name:"Settings",exact:true});
  const modal=page.locator("#settings-modal");
  await settings.click();
  assert(await modal.evaluate(d=>d.matches(":modal")));
  await modal.getByRole("navigation",{name:"Settings categories"}).getByText("Appearance",{exact:true}).click();
  await modal.locator("#appearance-form").waitFor();
  await screenshot("lauren-settings-desktop.png");
  await page.keyboard.press("Escape");
  await modal.waitFor({state:"hidden"});
  assert.equal(await prompt.inputValue(),draft,"settings keeps the chat draft");
  assert(await settings.evaluate(el=>document.activeElement===el),"settings restores keyboard focus");
  await page.evaluate(()=>{window.fixtureHoldInspectorBreakpoint=true;});
  await page.setViewportSize({width:390,height:844});
  await page.waitForFunction(()=>typeof window.fixtureApplyInspectorBreakpoint==="function");
  if(await inspector.isVisible()) {
    await inspector.getByRole("button",{name:/close/i}).first().click();
  }
  await toggle.click();
  await inspector.waitFor();
  await page.evaluate(()=>{
    window.fixtureHoldInspectorBreakpoint=false;
    window.fixtureApplyInspectorBreakpoint();
  });
  assert.equal(await inspector.isVisible(),true,"A delayed breakpoint notification must not undo a mobile user action");
  const rect=await inspector.boundingBox();
  assert(rect.x>=0 && rect.x+rect.width<=391,"mobile inspector stays inside viewport");
  const close=inspector.getByRole("button",{name:/close/i}).first();
  if (await close.isVisible()) await close.click(); else await toggle.click();
  await settings.click();
  await modal.waitFor();
  assert(await modal.evaluate(el=>el.getBoundingClientRect().right<=innerWidth+1));
  await screenshot("lauren-settings-mobile.png");
  await page.keyboard.press("Escape");
  await modal.waitFor({state:"hidden"});
  await screenshot("lauren-chat-mobile.png");
  assert.deepEqual(errors,[]);
  console.log("Responsive Chat, composer, bot inspector, Settings modal, and keyboard focus passed.");
};
run().catch(e=>{console.error(e);process.exitCode=1}).finally(async()=>{
  if (browser) await browser.close();
  if (portal) portal.kill();
  server.closeAllConnections();
  server.close();
  fs.rmSync(root,{recursive:true,force:true});
});
