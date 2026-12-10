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
const completeTask = "Browser fixture: save and review a completed result.";
const completedReply = "The complete result is encrypted and recoverable.";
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
    const body = JSON.parse(Buffer.concat(chunks));
    modelRequests.push(body);
    const prompt = body.messages.at(-1)?.content;
    if (prompt === completeTask) {
      res.writeHead(200, {"Content-Type":"application/json"}).end(JSON.stringify({
        choices:[{message:{content:completedReply}}],
      }));
    } else {
      assert.equal(prompt, task);
      modelHit();
      // Intentionally do not respond: simulate the portal stopping mid-run.
      res.on("close", () => {});
    }
  } catch (e) {
    res.writeHead(500).end();
    console.error(e);
  }
});
provider.on("connection", socket => {
  sockets.add(socket);
  socket.once("close", () => sockets.delete(socket));
});
let running, browser, portalPort = "0";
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
  running = spawn(binary, ["portal", "--port", portalPort], {env, stdio:["ignore","pipe","pipe"]});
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
    portalPort = new URL(url).port;
    return url;
  } finally {
    lines.close();
  }
}
async function tasks(url, mobile = false) {
  const origin = new URL(url).origin;
  const ctx = await browser.newContext({ignoreHTTPSErrors:true,serviceWorkers:"block",timezoneId:"UTC",
    viewport:mobile ? {width:390,height:844} : {width:1340,height:920}});
  await ctx.route("**/*", route => {
    if (new URL(route.request().url()).origin === origin) return route.continue();
    return route.abort();
  });
  const page = await ctx.newPage();
  await page.goto(url);
  await page.locator("#sections").getByRole("button", {name:"Tasks",exact:true}).click();
  return {ctx,page};
}
async function inspectRun(page, prompt, group, checkpoint, output) {
  const workspace = page.locator("#task-workspace");
  await workspace.getByLabel("Filter tasks").fill(prompt);
  await workspace.getByRole("table",{name:group+" tasks",exact:true})
    .getByRole("button",{name:/^Task #/}).click();
  const run = workspace.getByRole("complementary",{name:"Task inspector"});
  await run.getByText(prompt,{exact:true}).waitFor();
  await run.getByRole("button",{name:"Details",exact:true}).click();
  await run.getByText(new RegExp("Checkpoint: "+checkpoint+"(?:\\s|$)")).waitFor();
  const info = await run.locator("pre").textContent();
  const ref = info.match(/^Run reference: ([0-9a-f]{64})$/m);
  assert.ok(ref,"durable task shows its stable reference");
  if (output) {
    await run.getByRole("button",{name:"Output",exact:true}).click();
    await run.getByText(output).waitFor();
  }
  return ref[1];
}
async function schedule(page, prompt, due) {
  const form = page.locator("#schedule-form");
  if (!(await form.isVisible())) await page.getByText("Schedule once", {exact:true}).click();
  await form.getByLabel("Scheduled task").fill(prompt);
  await form.getByLabel("Run at").fill(due.toISOString().slice(0,16));
  await form.getByRole("checkbox", {name:"Let this profile send the task to its model at that time"}).check();
  await form.getByRole("checkbox", {name:"Keep this schedule after portal restart"}).check();
  await form.getByRole("button", {name:"Schedule task",exact:true}).click();
  return inspectRun(page,prompt,"Scheduled","pending");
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
  const firstUrl = await launch(env);
  const first = await tasks(firstUrl);
  // The normal browser control exposes minutes, not seconds.
  const due = new Date(Math.ceil((Date.now()+24_000)/60_000)*60_000);
  const refs = [await schedule(first.page,task,due),await schedule(first.page,completeTask,due)];
  assert.equal(modelRequests.length, 0);
  assert.match(refs[0], /^[0-9a-f]{64}$/);
  assert.match(refs[1], /^[0-9a-f]{64}$/);
  assert.notEqual(refs[0],refs[1]);

  const mobile = await tasks(firstUrl,true);
  assert.equal(await inspectRun(mobile.page,task,"Scheduled","pending"),refs[0]);
  assert.equal(await inspectRun(mobile.page,completeTask,"Scheduled","pending"),refs[1]);
  assert.equal(modelRequests.length,0,"opening Tasks on another device does not dispatch");
  await mobile.ctx.close();
  await first.ctx.close();
  await stop();

  const second = await tasks(await launch(env),true);
  assert.equal(await inspectRun(second.page,task,"Scheduled","pending"),refs[0]);
  assert.equal(modelRequests.length, 0, "opening Tasks does not call the model");
  await Promise.race([sawModel, wait(90_000).then(() => { throw Error("Scheduled task never reached provider"); })]);
  assert.equal(await inspectRun(second.page,task,"Running","claimed"),refs[0]);
  assert.equal(await inspectRun(second.page,completeTask,"Completed","completed",completedReply),refs[1]);
  assert.equal(modelRequests.length, 2);
  assert.deepEqual(modelRequests.map(r=>r.messages.filter(i => i.role === "user").map(i => i.content)).sort(),
    [[task],[completeTask]].sort());
  assert(modelRequests.every(r=>Buffer.byteLength(JSON.stringify(r.messages)) < 2048));
  // Draft review should also persist without a model call.
  await second.page.getByRole("button",{name:"Drafts",exact:true}).click();
  const draft = second.page.getByRole("article").filter({hasText:completeTask});
  await draft.getByRole("button",{name:"Mark reviewed",exact:true}).click();
  await draft.getByText("Reviewed locally",{exact:true}).waitFor();
  assert.equal(modelRequests.length, 2, "review does not dispatch");
  await stop();
  await second.ctx.close();

  const third = await tasks(await launch(env));
  assert.equal(await inspectRun(third.page,task,"Needs review","interrupted",/Not rerun automatically/),refs[0]);
  assert.equal(await inspectRun(third.page,completeTask,"Completed","completed",completedReply),refs[1]);
  await third.page.getByRole("button",{name:"Drafts",exact:true}).click();
  await third.page.getByRole("article").filter({hasText:completeTask}).getByText("Reviewed locally",{exact:true}).waitFor();
  await third.page.getByRole("button",{name:"Runs",exact:true}).click();
  await third.page.reload();
  assert.equal(await inspectRun(third.page,task,"Needs review","interrupted",/Not rerun automatically/),refs[0]);
  await wait(500);
  assert.equal(modelRequests.length, 2, "no duplicate provider call after restart and reload");
  console.log("Durable Tasks browser: desktop/mobile, stable refs, restored pending, claimed once, saved and reviewed completion, interruption shown, no replay or history.");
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
