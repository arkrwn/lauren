"use strict";
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const {spawn,spawnSync} = require("node:child_process");
const {once} = require("node:events");
const {createInterface} = require("node:readline");
const {chromium} = require("playwright");

const root = fs.mkdtempSync(path.join(os.tmpdir(),"lauren-channel-ready-"));
const bin = path.resolve(process.argv[2]);
const LAUREN_HOME = path.join(root,"state");
const env = {...process.env,LAUREN_HOME};
let portal,browser;
async function test() {
  const setup=spawnSync(bin,["bootstrap"],{env,encoding:"utf8"});
  assert.equal(setup.status,0,setup.stderr);
  const config = path.join(LAUREN_HOME,"lauren.toml");
  fs.appendFileSync(config,'\n[profiles.personal.whatsapp]\naccount = "15550102222"\nallowed_users = ["15550101111"]\n');
  portal = spawn(bin,["setup","--port","0","--private-bearer"],{env,stdio:["ignore","pipe","ignore"]});
  const [url] = await once(createInterface({input:portal.stdout}),"line",{signal:AbortSignal.timeout(10000)});
  const origin = new URL(url).origin;
  browser = await chromium.launch({executablePath:process.env.LAUREN_TEST_CHROMIUM,args:["--disable-background-networking"]});
  for (const size of [{width:390,height:840},{width:1320,height:940}]) {
    const ctx = await browser.newContext({ignoreHTTPSErrors:true,viewport:size});
    const page = await ctx.newPage();
    await ctx.route("**/*", route => new URL(route.request().url()).origin === origin ? route.continue() : route.abort());
    await page.goto(url);
    await page.locator("#active-profile").waitFor();
    if (await page.locator("#quick-setup").isVisible()) await page.keyboard.press("Escape");
    await page.evaluate(()=>{ location.hash = "gateway"; });
    const table = page.getByRole("table",{name:"Channel setup, transport, and recent reply evidence"});
    await table.getByText("Configured · Link unverified · Transport not observed",{exact:true}).waitFor();

    let observation = {transport:"starting",last_reply:null,last_reply_at:null};
    await page.route(origin+"/api/gateway", route => route.fulfill({json:{
      state:"running", message:"Simulator gateway process running.",
      channels:{personal:{whatsapp:observation}},
    }}));
    async function refresh(expect) {
      const response = page.waitForResponse(r=>r.url()===origin+"/api/gateway");
      await page.locator("#gateway-form").getByRole("button",{name:"Refresh status",exact:true}).click();
      assert.equal((await response).status(),200);
      await table.getByText(expect).waitFor();
    }
    await refresh(/Connecting · No reply observed/);
    assert.equal(await table.getByText("Transport ready",{exact:false}).count(),0);
    observation={transport:"ready",last_inbound:1700000000};
    await refresh(/Transport ready · Allowed message observed · No reply sent yet/);
    observation={transport:"reconnecting",last_reply:"accepted",last_reply_at:1700000000};
    await refresh(/Reconnecting · Last reply accepted by platform/);
    await page.getByText("not delivery or reading",{exact:false}).waitFor();
    observation={transport:"ready",last_reply:"unconfirmed"};
    await refresh(/Transport ready · Last reply unconfirmed/);
    assert.equal(await table.getByText("accepted by platform",{exact:false}).count(),0);
    await ctx.close();
  }
  console.log("PASS: desktop and mobile distinguish configuration, gateway running, ready transport, allowed inbound, platform ACK and unconfirmed reply (simulated statuses).");
}
test().catch(error=>{console.error(error);process.exitCode=1}).finally(async()=>{
  await browser?.close();
  if (portal && portal.exitCode===null) { portal.kill(); await once(portal,"exit"); }
  fs.rmSync(root,{recursive:true,force:true});
});
