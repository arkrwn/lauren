#!/usr/bin/env node
"use strict";
// Run against a disposable binary, browser profile and synthetic provider.
const assert = require("node:assert/strict");
const {spawn} = require("node:child_process");
const {once} = require("node:events");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const readline = require("node:readline");
const {chromium} = require("playwright");

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "lauren-task-browser-"));
const task = "Browser fixture: durable schedule should run only once.";
const modelRequests = [];
let modelHit;
const sawModel = new Promise(resolve => { modelHit = resolve; });
const sockets = new Set();
const provider = http.createServer(async (req, res) => {
  try {
    assert.equal(req.method, "POST");
    assert.equal(req.url, "/v1/chat/completions");
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    modelRequests.push(JSON.parse(Buffer.concat(chunks)));
    modelHit();
    // Intentionally do not respond: simulate the portal stopping mid-run.
    res.on("close", () => {});
  } catch (e) {
    res.writeHead(500).end();
    console.error(e);
  }
});
provider.on("connection", socket => {
  sockets.add(socket);
  socket.once("close", () => sockets.delete(socket));
});
let running, browser;
const binary = path.resolve(process.argv[2] || "target/debug/lauren");
const wait = ms => new Promise(resolve => setTimeout(resolve, ms));
async function stop() {
  if (running && running.exitCode === null && running.signalCode === null) {
    const exit = once(running, "exit");
    running.kill("SIGKILL");
    await exit;
  }
  running = null;
}
async function launch(env) {
  running = spawn(binary, ["portal", "--port", "0"], {env, stdio:["ignore","pipe","pipe"]});
  let errors = "";
  running.stderr.on("data", data => { errors += data; });
  const lines = readline.createInterface({input:running.stdout});
  try {
    const [url] = await Promise.race([
      once(lines, "line"),
      once(running, "exit").then(() => { throw Error("Portal exited: " + errors); }),
      wait(10000).then(() => { throw Error("Portal unavailable: " + errors); }),
    ]);
    assert.match(url, /^https:\/\/127\.0\.0\.1:\d+\/#\w+$/);
    return url;
  } finally {
    lines.close();
  }
}
async function tasks(url) {
  const origin = new URL(url).origin;
  const ctx = await browser.newContext({ignoreHTTPSErrors:true,serviceWorkers:"block",timezoneId:"UTC"});
  await ctx.route("**/*", route => {
    if (new URL(route.request().url()).origin === origin) return route.continue();
    return route.abort();
  });
  const page = await ctx.newPage();
  await page.goto(url);
  await page.locator("#sections").getByRole("button", {name:"Tasks",exact:true}).click();
  return {ctx,page,row:page.locator("#job-list > li").filter({hasText:task})};
}
(async () => {
  await new Promise(resolve => provider.listen(0, "127.0.0.1", resolve));
  const config = path.join(tmp, "lauren.toml");
  const unlock = path.join(tmp, "fixture-unlock");
  fs.writeFileSync(unlock, "disposable fixture passphrase\n", {mode:0o600});
  fs.writeFileSync(config, `[providers.fixture]
protocol = "openai_compatible"
base_url = "http://127.0.0.1:${provider.address().port}/v1"
[profiles.personal]
provider = "fixture"
model = "fixture-only"
soul = "Synthetic private assistant"
`, {mode:0o600});
  const env = {...process.env, LAUREN_HOME:tmp, LAUREN_DURABLE_SCHEDULES:"1",
    LAUREN_VAULT_PASSWORD_FILE:unlock, NO_PROXY:"127.0.0.1,localhost"};
  delete env.LAUREN_VAULT_PASSWORD;
  browser = await chromium.launch({executablePath:process.env.LAUREN_TEST_CHROMIUM || undefined});
  const first = await tasks(await launch(env));
  await first.page.getByText("Schedule once", {exact:true}).click();
  const form = first.page.locator("#schedule-form");
  await form.getByLabel("Scheduled task").fill(task);
  // The normal browser control exposes minutes, not seconds.
  const due = new Date(Math.ceil((Date.now()+24_000)/60_000)*60_000);
  await form.getByLabel("Run at").fill(due.toISOString().slice(0,16));
  await form.getByRole("checkbox", {name:"Let this profile send the task to its model at that time"}).check();
  await form.getByRole("checkbox", {name:"Keep this schedule after portal restart"}).check();
  await form.getByRole("button", {name:"Schedule task",exact:true}).click();
  await first.row.filter({hasText:"Survives portal restart"}).waitFor();
  assert.equal(modelRequests.length, 0);
  await first.ctx.close();
  await stop();

  const second = await tasks(await launch(env));
  await second.row.filter({hasText:"Survives portal restart"}).waitFor();
  assert.equal(modelRequests.length, 0, "opening Tasks does not call the model");
  await Promise.race([sawModel, wait(90_000).then(() => { throw Error("Scheduled task never reached provider"); })]);
  assert.equal(modelRequests.length, 1);
  assert.deepEqual(modelRequests[0].messages.filter(i => i.role === "user").map(i => i.content), [task]);
  assert(Buffer.byteLength(JSON.stringify(modelRequests[0].messages)) < 2048);
  await stop();
  await second.ctx.close();

  const third = await tasks(await launch(env));
  await third.row.filter({hasText:"Not rerun automatically"}).waitFor();
  await third.page.reload();
  await third.row.filter({hasText:"Not rerun automatically"}).waitFor();
  await wait(500);
  assert.equal(modelRequests.length, 1, "no duplicate provider call after restart and reload");
  console.log("Durable Tasks browser: submitted in UI, restored pending, claimed once, stopped mid-provider, Needs review shown after restart/reload; one bounded provider body.");
})().catch(e => {
  process.exitCode = 1;
  console.error(e);
}).finally(async () => {
  if (browser) await browser.close();
  await stop();
  for (const socket of sockets) socket.destroy();
  provider.close();
  fs.rmSync(tmp, {recursive:true, force:true});
  // Expire bounded test timers without keeping a passed fixture alive.
  process.exit(process.exitCode ?? 0);
});
