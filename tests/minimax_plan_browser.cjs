"use strict";
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const {spawn,spawnSync} = require("node:child_process");
const {once} = require("node:events");
const {createInterface} = require("node:readline");
const {chromium} = require("playwright");

(async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(),"lauren-plan-"));
  const env = Object.fromEntries(Object.entries(process.env).filter(([name])=>!name.startsWith("LAUREN_")));
  env.LAUREN_HOME = root;
  const bin = path.resolve(process.argv[2]);
  const bootstrap = spawnSync(bin,["bootstrap"],{env,encoding:"utf8"});
  assert.equal(bootstrap.status,0,bootstrap.stderr);
  const portal = spawn(bin,["setup","--private-bearer","--port","0"],{env,stdio:["ignore","pipe","pipe"]});
  let browser;
  try {
    const [url] = await once(createInterface({input:portal.stdout}),"line",{signal:AbortSignal.timeout(10000)});
    const origin = new URL(url).origin;
    browser = await chromium.launch({executablePath:process.env.LAUREN_TEST_CHROMIUM || undefined});
    const page = await browser.newPage({ignoreHTTPSErrors:true, viewport:{width:390,height:844}});
    await page.route("**/*",route=>new URL(route.request().url()).origin===origin?route.continue():route.abort());
    await page.goto(url);
    await page.locator("#setup-next").click();
    await page.locator('#setup-form select[name="provider"]').selectOption("minimax-plan");
    assert.equal(await page.locator("#setup-endpoint").innerText(),"https://api.minimax.io/v1");
    assert.match(await page.locator("#setup-key-help").innerText(),/subscription key/);
    const secret = page.locator('#setup-form input[name="secret"]');
    await secret.fill("sk-api-pay-as-you-go-fixture");
    await page.locator("#setup-catalog").click();
    await page.getByText(/not a pay-as-you-go API key/i).waitFor();
    await page.locator('#setup-form input[name="passphrase"]').fill("fixture passphrase only");
    await page.locator('#setup-form input[name="confirm"]').fill("fixture passphrase only");
    const setupResponse = response=>new URL(response.url()).pathname === "/api/setup/model";
    const [rejected] = await Promise.all([page.waitForResponse(setupResponse),page.locator("#setup-submit").click()]);
    assert.equal(rejected.status(),400);
    await page.waitForFunction(()=>document.querySelector('#setup-status').textContent.includes("not a pay-as-you-go")
      && !document.querySelector('#setup-submit').disabled
      && document.querySelector('#setup-form input[name=secret]').value === "");
    await secret.fill("sk-cp-fixture-subscription-not-real");
    await page.locator('#setup-form input[name="passphrase"]').fill("fixture passphrase only");
    await page.locator('#setup-form input[name="confirm"]').fill("fixture passphrase only");
    const [saved] = await Promise.all([page.waitForResponse(setupResponse),page.locator("#setup-submit").click()]);
    assert.equal(saved.status(),200,await saved.text());
    await page.locator("#quick-setup").waitFor({state:"hidden",timeout:8000}).catch(async error=>{throw Error(await page.locator("#setup-status").textContent(),{cause:error});});
    const cfg=fs.readFileSync(path.join(root,"lauren.toml"),"utf8");
    assert.match(cfg,/provider = "minimax-plan"/);
    assert.match(cfg,/model = "MiniMax-M3\.1-Flash"/);
    assert.doesNotMatch(cfg,/sk-(?:cp|api)-/);
    const message=page.getByRole("textbox",{name:"Message",exact:true});
    await message.fill("/model");
    await message.press("Enter");
    await page.locator("#chat-model-list").getByText("MiniMax-M3.1-Flash",{exact:true}).waitFor();
    assert.doesNotMatch(await page.locator("#chat-model-status").innerText(),/passphrase|unlock/i);
    console.log("Chromium mobile: plan preset, wrong-key rejection, encrypted save, locked-Vault /model.");
  } finally {
    if (browser) await browser.close();
    if (portal.exitCode===null) {portal.kill(); await once(portal,"exit");}
    fs.rmSync(root,{recursive:true,force:true});
  }
})().catch(error=>{console.error(error);process.exitCode=1;});
