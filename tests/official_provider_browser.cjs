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
  const root = fs.mkdtempSync(path.join(os.tmpdir(),"lauren-catalog-"));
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
    const provider = page.locator('#setup-form select[name="provider"]');
    await provider.locator('optgroup[label="Subscription"]').waitFor({state:"attached"});
    const choices = await provider.locator("option").evaluateAll(options=>options.map(o=>o.value));
    assert(choices.length >= 28);
    for (const id of ["opencode-go","kimi-code","synthetic","gemini","mistral","xai","together","huggingface","nebius","minimax-plan"]) assert(choices.includes(id),id);
    await provider.selectOption("kimi-code");
    assert.equal(await page.locator("#setup-endpoint").innerText(),"https://api.kimi.ai/coding/v1");
    await page.locator("#setup-catalog").click();
    await page.locator("#setup-model-picker option[value=k3-256k]").waitFor({state:"attached"});
    assert.match(await page.locator("#setup-key-help").innerText(),/interactive coding.*not Tasks/);
    await provider.selectOption("opencode-go");
    assert.equal(await page.locator("#setup-endpoint").innerText(),"https://opencode.ai/inference/go/openai/v1");
    assert.match(await page.locator("#setup-key-help").innerText(),/Turn off Extra Usage/);
    assert.match(await page.locator("#setup-provider-docs").getAttribute("href"),/^https:\/\/opencode\.ai\//);
    await page.route("**/api/setup/models", async route=>{
      const body = route.request().postDataJSON();
      assert.equal(body.provider,"opencode-go");
      assert.equal(body.secret,"");
      await route.fulfill({json:{models:["glm-5.3-flash","fixture-second-chat"]}});
    });
    await page.locator("#setup-catalog").click();
    await page.locator("#setup-model-picker").selectOption("fixture-second-chat");
    assert.equal(await page.locator('#setup-form input[name="model"]').inputValue(),"fixture-second-chat");
    await page.locator('#setup-form input[name="secret"]').fill("oc_sk_fixture_not_real");
    await page.locator('#setup-form input[name="passphrase"]').fill("fixture passphrase only");
    await page.locator('#setup-form input[name="confirm"]').fill("fixture passphrase only");
    const [saved] = await Promise.all([
      page.waitForResponse(response=>new URL(response.url()).pathname === "/api/setup/model"),
      page.locator("#setup-submit").click(),
    ]);
    assert.equal(saved.status(),200,await saved.text());
    await page.locator("#quick-setup").waitFor({state:"hidden"});
    const cfg=fs.readFileSync(path.join(root,"lauren.toml"),"utf8");
    assert.match(cfg,/provider = "opencode-go"/);
    assert.match(cfg,/model = "fixture-second-chat"/);
    assert.doesNotMatch(cfg,/oc_sk_fixture/);
    console.log("Chromium mobile: 28+ grouped presets, Kimi documented models, Go keyless catalog fixture, official billing notice, saved model and encrypted key.");
  } finally {
    if (browser) await browser.close();
    if (portal.exitCode===null) {portal.kill(); await once(portal,"exit");}
    fs.rmSync(root,{recursive:true,force:true});
  }
})().catch(error=>{console.error(error);process.exitCode=1;});
