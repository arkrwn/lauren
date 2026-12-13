"use strict";
const assert = require("node:assert/strict");
const {chromium} = require("playwright");
const {spawn} = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const {createInterface} = require("node:readline");

(async () => {
  const root=fs.mkdtempSync(path.join(os.tmpdir(),"lauren-access-web-"));
  const child=spawn(path.resolve(process.argv[2]),["setup","--private-bearer","--port","0"],{
    env:{...process.env,LAUREN_HOME:path.join(root,"home")},stdio:["ignore","pipe","pipe"]
  });
  let browser;
  try {
    const url = new URL(await new Promise((resolve,reject)=>{
      const t=setTimeout(()=>reject(Error("Portal did not start")),5000);
      createInterface({input:child.stdout}).once("line",line=>{clearTimeout(t);resolve(line.trim());});
      child.once("exit",()=>{clearTimeout(t);reject(Error("Portal exited"));});
    }));
    const localBearer = url.hash.slice(1);
    browser=await chromium.launch({executablePath:process.env.LAUREN_TEST_CHROMIUM || undefined});
    const ctx=await browser.newContext({ignoreHTTPSErrors:true});
    // The actual signed assertion and private socket are tested separately.
    // Here only emulate the trusted connector to exercise a tokenless browser.
    const assets=path.join(__dirname,"../src/portal");
    const apiAuth=[];
    await ctx.route("**/*", route=>{
      const target=new URL(route.request().url());
      if(target.origin!==url.origin) return route.abort();
      switch (target.pathname) {
        case "/": return route.fulfill({contentType:"text/html",body:fs.readFileSync(path.join(assets,"index.html"),"utf8").replace('<html lang="en">','<html lang="en" data-access-proxy="true">')});
        case "/app.js": return route.fulfill({contentType:"text/javascript",body:fs.readdirSync(path.join(assets,"app")).filter(name=>name.endsWith(".js")).sort().map(name=>fs.readFileSync(path.join(assets,"app",name),"utf8")).join("")});
        case "/style.css": case "/voice-ui.js": return route.fulfill({path:path.join(assets,target.pathname.slice(1))});
      }
      if (target.pathname.startsWith("/api/")) {
        const headers=route.request().headers();
        apiAuth.push(headers.authorization);
        return route.continue({headers:{...headers,authorization:"Bearer "+localBearer}});
      }
      return route.continue();
    });
    const page=await ctx.newPage();
    await page.goto(url.origin+"/#chat");
    await page.getByRole("heading",{name:"Chat",exact:true,level:1}).waitFor();
    await page.waitForFunction(()=>document.querySelector("#title").textContent==="personal");
    for(const [width,height] of [[390,844],[768,1024],[820,1180],[1024,768],[1440,900]]) {
      await page.setViewportSize({width,height});
      // A fresh navigation runs matchMedia against this viewport before we
      // click. The full Chromium suite separately exercises live resizing.
      await page.reload();
      await page.waitForFunction(()=>document.querySelector("#title").textContent==="personal" &&
        document.body.dataset.workspaceView==="chat");
      const geometry=await page.evaluate(()=>{
        const box=document.querySelector("#chat-send").getBoundingClientRect();
        return [box.width>0,box.bottom<=innerHeight,document.documentElement.scrollWidth<=innerWidth,location.hash];
      });
      assert.deepEqual(geometry.slice(0,3),[true,true,true],`composer stays in view at ${width}×${height}`);
      const nav=page.getByRole("button",{name:"Conversations",exact:true});
      if(width<=1040){
        if ((await nav.getAttribute("aria-expanded")) !== "true") await nav.click();
        await page.locator("#conversation").waitFor();
        await nav.click();
        await page.locator("#conversation").waitFor({state:"hidden"});
      }
    }
    await page.reload();
    await page.waitForFunction(()=>document.querySelector("#title").textContent==="personal");
    assert(apiAuth.length && apiAuth.every(x=>x===undefined),"browser must not send a Lauren bearer");
    assert.equal(await page.evaluate(()=>sessionStorage.getItem("laurenPortal")),null);
    console.log("Tokenless portal shell: phone, portrait/landscape tablet, and desktop layout passed.");
  } finally {
    await browser?.close();
    if (child.exitCode === null && child.signalCode === null) {
      const exited = new Promise(resolve=>child.once("exit",resolve));
      child.kill("SIGTERM");
      await exited;
    }
    fs.rmSync(root,{recursive:true,force:true});
  }
})().catch(error=>{console.error(error.message);process.exitCode=1;});
