"use strict";
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawn } = require("node:child_process");
const { once } = require("node:events");
const { createInterface } = require("node:readline");
const { randomBytes, createHmac } = require("node:crypto");
const { chromium } = require("playwright");

const root = fs.mkdtempSync(path.join(os.tmpdir(), "lauren-local-terminal-"));
const state = path.join(root, "state");
const audit = path.join(root, "audit");
fs.mkdirSync(audit, { mode: 0o700 });
const secret = randomBytes(16).toString("hex");
const password = randomBytes(24).toString("base64url");
const binary = path.resolve(process.argv[2]);
let child, browser;
function totp(seed, offset = 0) {
  let bits = 0, value = 0;
  const bytes = [], alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
  for (const c of seed) {
    value = (value << 5) | alphabet.indexOf(c); bits += 5;
    if (bits >= 8) { bits -= 8; bytes.push((value >> bits) & 255); }
  }
  const counter = Buffer.alloc(8);
  counter.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30_000) + offset));
  const hash = createHmac("sha1", Buffer.from(bytes)).update(counter).digest();
  return String((hash.readUInt32BE(hash.at(-1) & 15) & 0x7fffffff) % 1_000_000).padStart(6, "0");
}
async function request(page, route, body = {}, forwarded = false) {
  return page.evaluate(async ({ route, body, forwarded }) => {
    const headers = { "Content-Type": "application/json" };
    if (forwarded) headers["x-forwarded-proto"] = "https";
    const response = await fetch("/api/" + route, { method: "POST", headers, body: JSON.stringify(body) });
    return { status: response.status, body: await response.json() };
  }, { route, body, forwarded });
}
async function run() {
  const env = { ...process.env, HOME: root, LAUREN_HOME: state,
    LAUREN_PRIVATE_TERMINAL_ENABLED: "1", LAUREN_AUDIT_DIR: audit, TERMINAL_FIXTURE_SECRET: secret };
  delete env.LAUREN_TERMINAL_SOCKET;
  delete env.LAUREN_TERMINAL_WORKER_UID;
  child = spawn(binary, ["setup", "--port", "0"], { env, stdio: ["ignore", "pipe", "pipe"] });
  let startupError = "";
  child.stderr.on("data", buffer => { startupError += buffer; });
  const lines = createInterface({ input: child.stdout });
  const [claim] = await Promise.race([
    once(lines, "line", { signal: AbortSignal.timeout(12000) }),
    once(child, "close").then(() => assert.fail("Local console must start without a terminal worker: " + startupError)),
  ]);
  const origin = new URL(claim.trim()).origin;
  browser = await chromium.launch({ executablePath: process.env.LAUREN_TEST_CHROMIUM, args: ["--disable-background-networking"] });
  const ctx = await browser.newContext({ ignoreHTTPSErrors: true,
    viewport: process.env.LAUREN_QA_MOBILE ? { width: 390, height: 844 } : { width: 960, height: 900 } });
  await ctx.route("**/*", r => new URL(r.request().url()).origin === origin ? r.continue() : r.abort());
  const page = await ctx.newPage();
  await page.goto(claim.trim());
  const term = (action, body, forwarded) => request(page, "workspace/terminal/" + action, body, forwarded);
  assert.equal((await term("status")).status, 401);
  assert.equal(await page.getByRole("button", {name: "Terminal", exact: true}).count(), 0);
  const form = page.locator("#owner-form");
  await form.getByLabel("Username").fill("terminal.owner");
  await form.getByLabel("Password", { exact: true }).fill(password);
  await form.getByLabel("Confirm password").fill(password);
  await form.getByRole("button", { name: "Register owner" }).click();
  await page.waitForURL("**/login");
  assert.equal((await request(page, "account/login", { username: "terminal.owner", password })).status, 200);
  await page.goto(origin + "/");
  await page.locator("body[data-account-ready=true]").waitFor();
  assert.equal((await term("status")).status, 200);
  assert.equal((await term("status", {}, true)).status, 404);
  assert.equal((await term("open", { password, code: "000000" })).status, 403);
  const enrolled = await request(page, "account/totp/begin", { current: password });
  assert.equal(enrolled.status, 200);
  const enrollmentCode = totp(enrolled.body.secret, -1);
  assert.equal((await request(page, "account/totp/confirm", { current: password, code: enrollmentCode })).status, 200);
  const dock = page.locator("#sections");
  await dock.getByRole("button", { name: "Files", exact: true }).click();
  await page.getByText("File Explorer is not enabled by the server operator.", {exact:true}).waitFor();
  await page.getByRole("button", {name:"Retry", exact:true}).waitFor();
  assert.equal(await page.locator("#owner-terminal").isVisible(), false);
  await dock.getByRole("button", { name: "Terminal", exact: true }).click();
  const region = page.locator("#owner-terminal");
  await region.getByRole("heading", { name: "Private terminal" }).waitFor();
  await region.getByLabel("Owner password").fill(password);
  const stepCode = totp(enrolled.body.secret);
  await region.getByLabel("Fresh authenticator code").fill(stepCode);
  let polling, releasePoll;
  const started = new Promise(resolve => { polling = resolve; });
  const hold = new Promise(resolve => { releasePoll = resolve; });
  let delayed = false;
  await page.route("**/api/workspace/terminal/io", async route => {
    if (!delayed && route.request().postDataJSON().input === undefined) {
      delayed = true;
      polling();
      await hold;
    }
    await route.continue();
  });
  await region.getByRole("button", { name: "Unlock terminal" }).click();
  await region.getByLabel("Shell input").waitFor();
  await Promise.race([started, new Promise((_, reject) => {
    setTimeout(() => reject(new Error("Initial terminal poll did not start")), 6000).unref();
  })]);
  try {
    const send = region.getByRole("button", { name: "Send input" });
    assert.equal(await send.isEnabled(), true, "Owner must be able to send input while a read is in flight");
    await region.getByLabel("Shell input").fill("test -t 0 && test -t 1 && test -z \"$TERMINAL_FIXTURE_SECRET\" && printf 'LAUREN_%s:%s\\n' LOCAL_PTY \"$$\"");
    await send.click();
  } finally {
    releasePoll();
  }
  assert.equal((await term("open", { password, code: stepCode })).status, 403);
  await region.getByText(/LAUREN_LOCAL_PTY:\d+/).waitFor();
  const pid = Number((await region.locator("pre").textContent()).match(/LAUREN_LOCAL_PTY:(\d+)/)[1]);
  assert.equal(fs.statSync("/proc/" + pid).uid, process.getuid());
  const admin = body => request(page, "team/admin", body);
  assert.equal((await admin({ op: "save_group", name: "terminal-test", profile: "personal", chat: false, knowledge: false })).status, 200);
  const invite = await admin({ op: "invite", username: "terminal.member", group: "terminal-test" });
  assert.equal(invite.status, 200);
  const memberContext = await browser.newContext({ ignoreHTTPSErrors: true });
  await memberContext.route("**/*", r => new URL(r.request().url()).origin === origin ? r.continue() : r.abort());
  const member = await memberContext.newPage();
  await member.goto(origin + "/login");
  assert.equal((await request(member, "account/login", { username: "terminal.member", password: invite.body.temporary_password })).status, 200);
  assert.equal((await request(member, "team/enroll", { op: "change", password: randomBytes(24).toString("base64url") })).status, 200);
  const memberFactor = await request(member, "team/enroll", { op: "begin_mfa" });
  assert.equal(memberFactor.status, 200);
  assert.equal((await request(member, "team/enroll", { op: "confirm_mfa", code: totp(memberFactor.body.secret) })).status, 200);
  assert.equal((await request(member, "workspace/terminal/status")).status, 403);
  assert.equal((await request(member, "workspace/terminal/open", { password, code: stepCode })).status, 403);
  await memberContext.close();
  assert.equal((await request(page, "account/logout")).status, 200);
  const deadline = Date.now() + 7000;
  while (fs.existsSync("/proc/" + pid) && Date.now() < deadline) {
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  if (fs.existsSync("/proc/" + pid)) {
    const state = fs.readFileSync("/proc/" + pid + "/status", "utf8").match(/^(State|PPid):.*$/gm);
    assert.fail("logout must stop and reap the shell: " + state.join(", ") + "; " + startupError);
  }
  const auditText = fs.readFileSync(path.join(audit, "events.jsonl"), "utf8");
  assert.match(auditText, /"action":"terminal.open"/);
  for (const value of [password, secret, "LOCAL_PTY"]) assert.equal(auditText.includes(value), false);
  console.log("PASS: local PTY without a worker, owner MFA, non-root service UID, forwarded request and MFA-enrolled member denied, sanitized child environment, and logout closes the shell.");
}
run().catch(e => { console.error(e); process.exitCode = 1; }).finally(async () => {
  await browser?.close();
  if (child && child.exitCode === null && child.signalCode === null) {
    const done = once(child, "exit"); child.kill(); await done;
  }
  fs.rmSync(root, { recursive: true, force: true });
});
