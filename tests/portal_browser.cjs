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
let models = 0;
const server = http.createServer((req, res) => {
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
async function main() {
  await new Promise(resolve => server.listen(0,"127.0.0.1",resolve));
  proc = spawn(binary, ["setup","--port","0"], {env, stdio:["ignore","pipe","ignore"]});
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
  const ctx = await browser.newContext({ignoreHTTPSErrors:true, serviceWorkers:"block"});
  await ctx.route("**/*", req => new URL(req.request().url()).origin === origin ? req.continue() : req.abort());
  const page = await ctx.newPage();
  const unexpected = [];
  page.on("pageerror", error => unexpected.push(error.message));
  await page.goto(tokenUrl);
  await waitText(page.locator("#title"), "personal");
  assert.equal(new URL(page.url()).hash, "");
  await page.getByLabel("New profile").fill("work");
  await page.getByRole("button",{name:"Add profile"}).click();
  await waitText(page.locator("#title"), "work");
  await page.locator("#profiles").getByRole("button",{name:"personal",exact:true}).click();
  await waitText(page.locator("#title"), "personal");
  await page.getByText("Add a custom provider").click();
  const add = page.locator("#provider");
  await add.getByLabel("Provider name").fill("fixture");
  await add.getByLabel("Base URL").fill("http://127.0.0.1:" + server.address().port + "/v1");
  await add.getByRole("button",{name:"Add provider"}).click();
  await waitText(page.locator("#status"), "Provider added");
  await page.locator("#profile").getByLabel("Provider",{exact:true}).selectOption("fixture");
  await page.getByLabel("API key reference",{exact:true}).fill("LAUREN_FIXTURE_KEY");
  await page.getByLabel("Model ID",{exact:true}).fill("fixture-first");
  await page.getByRole("button",{name:"Save profile"}).click();
  await waitText(page.locator("#status"),"Profile saved");
  await page.getByRole("button",{name:"Vault",exact:true}).click();
  await page.locator("#secret").getByLabel("Value",{exact:true}).fill(fakeKey);
  await page.locator("#secret").getByLabel("Vault passphrase",{exact:true}).fill(fakePassphrase);
  await page.getByLabel("Confirm new passphrase",{exact:true}).fill(fakePassphrase);
  await page.getByRole("button",{name:"Save secret",exact:true}).click();
  await waitText(page.locator("#status"),"Secret saved");
  await page.getByRole("button",{name:"Model",exact:true}).click();
  await page.getByText("Find models on this provider").click();
  await page.locator("#catalog-pass").fill(fakePassphrase);
  await page.getByRole("button",{name:"Load models",exact:true}).click();
  await waitText(page.locator("#catalog-status"),"2 models available");
  await page.getByLabel("Available models").selectOption("fixture-second");
  await page.getByRole("button",{name:"Save profile"}).click();
  await waitText(page.locator("#status"),"Profile saved");
  await page.reload();
  await waitText(page.locator("#title"),"personal");
  assert.equal(await page.getByLabel("Model ID",{exact:true}).inputValue(),"fixture-second");
  await page.getByText("Fallback models",{exact:true}).click();
  await page.getByRole("button",{name:"Add fallback model",exact:true}).click();
  await page.getByLabel("Fallback model ID",{exact:true}).fill("fixture-first");
  await page.getByRole("button",{name:"Save fallback",exact:true}).click();
  await waitText(page.locator("#fallback-status"),"Fallback saved");
  await page.reload();
  await waitText(page.locator("#title"),"personal");
  await page.getByText("Fallback models",{exact:true}).click();
  assert.equal(await page.getByLabel("Fallback model ID",{exact:true}).inputValue(),"fixture-first");
  await page.getByRole("button",{name:"Channels",exact:true}).click();
  await page.getByLabel("Enable Telegram",{exact:true}).check();
  await page.getByLabel("Bot token reference",{exact:true}).first().fill("LAUREN_FIXTURE_BOT");
  await page.getByLabel("Allowed user IDs",{exact:true}).first().fill("1717");
  await page.getByRole("button",{name:"Save profile"}).click();
  await waitText(page.locator("#status"),"Profile saved");
  await page.locator("#profiles").getByRole("button",{name:"work",exact:true}).click();
  await waitText(page.locator("#title"), "work");
  assert.equal(await page.getByLabel("Enable Telegram",{exact:true}).isChecked(),false);
  const saved = fs.readFileSync(path.join(env.LAUREN_HOME,"lauren.toml"), "utf8");
  assert(!saved.includes(fakeKey) && !saved.includes(fakePassphrase));
  assert.equal(models,1);
  assert.deepEqual(unexpected,[]);
  const check = spawnSync(binary, ["check"], {env,encoding:"utf8"});
  assert.equal(check.status,0,check.stderr);
  console.log("Chromium: fresh portal, two profiles, masked vault, model selection, saved Telegram settings and isolation passed.");
}
main().catch(error => {console.error(error.message); process.exitCode=1;}).finally(async () => {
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
