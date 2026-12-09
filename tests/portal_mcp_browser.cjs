"use strict";
// Fresh browser installation; generated secrets never leave the isolated fixture.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawn } = require("node:child_process");
const { once } = require("node:events");
const { createInterface } = require("node:readline");
const { randomBytes, createHmac } = require("node:crypto");
const { chromium, firefox } = require("playwright");

const home = fs.mkdtempSync(path.join(os.tmpdir(), "lauren-mcp-browser-"));
const engine = process.env.LAUREN_TEST_BROWSER === "firefox" ? firefox : chromium;
const fresh = () => randomBytes(27).toString("base64url");
const routeIs = (r, route) => new URL(r.url()).pathname === "/api/" + route;
const refPattern = /^LAUREN_WEB_MCP_[A-F0-9]{32}$/;
let child, browser;

async function post(page, route, body = {}) {
  return page.evaluate(async ({ route, body }) => {
    const reply = await fetch("/api/" + route, {
      method: "POST",
      headers: {"Content-Type": "application/json"},
      body: JSON.stringify(body)
    });
    return {status: reply.status, body: await reply.text()};
  }, {route, body});
}

async function previousCode(seed) {
  const untilRollover = 30_000 - (Date.now() % 30_000);
  if (untilRollover < 4_000) await new Promise(resolve => setTimeout(resolve, untilRollover + 120));
  let bits = 0, acc = 0;
  const bytes = [], alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
  for (const char of seed) {
    const index = alphabet.indexOf(char);
    assert.ok(index >= 0);
    acc = (acc << 5) | index;
    if ((bits += 5) >= 8) { bits -= 8; bytes.push((acc >> bits) & 255); }
  }
  const counter = Buffer.alloc(8);
  counter.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30_000) - 1));
  const mac = createHmac("sha1", Buffer.from(bytes)).update(counter).digest();
  return String((mac.readUInt32BE(mac.at(-1) & 15) & 0x7fffffff) % 1_000_000).padStart(6, "0");
}

async function run() {
  const env = {...process.env, LAUREN_HOME: path.join(home, "state")};
  delete env.LAUREN_VAULT_PASSWORD_FILE;
  child = spawn(path.resolve(process.argv[2]), ["setup", "--port", "0"],
    {env, stdio: ["ignore", "pipe", "inherit"]});
  const [claim] = await once(createInterface({input: child.stdout}), "line",
    {signal: AbortSignal.timeout(15_000)});
  assert.match(claim, /#claim=[0-9a-f]{64}$/);
  const origin = new URL(claim).origin;
  browser = await engine.launch(engine === firefox
    ? {executablePath: process.env.LAUREN_TEST_FIREFOX}
    : {executablePath: process.env.LAUREN_TEST_CHROMIUM, args: ["--disable-background-networking"]});
  const context = await browser.newContext({ignoreHTTPSErrors: true});
  await context.route("**/*", route => new URL(route.request().url()).origin === origin
    ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", error => errors.push(error.message));
  await page.goto(claim);
  const owner = page.locator("#owner-form");
  const password = fresh();
  await owner.getByLabel("Username").fill("mcp.fixture");
  await owner.getByLabel("Password", {exact: true}).fill(password);
  await owner.getByLabel("Confirm password").fill(password);
  await owner.getByRole("button", {name: "Register owner"}).click();
  await page.waitForURL("**/login");
  await owner.getByLabel("Username").fill("mcp.fixture");
  await owner.getByLabel("Password", {exact: true}).fill(password);
  await owner.getByRole("button", {name: "Sign in", exact: true}).click();
  await page.locator("body[data-account-ready=true]").waitFor();
  if (await page.locator("#quick-setup").isVisible()) await page.keyboard.press("Escape");
  await page.goto(origin + "/#mcp");
  const add = page.getByRole("button", {name: "Add MCP server", exact: true});
  const form = page.locator("#mcp-form");
  const list = page.locator("#mcp-list");
  const status = page.locator("#mcp-status");
  const pass = fresh();
  const headerKey = fresh();
  const headerTenant = fresh();
  const bearer = fresh();
  const wrongKey = fresh();
  const wrongPass = fresh();
  const canaries = [pass, headerKey, headerTenant, bearer, wrongKey, wrongPass];
  const checkRedacted = text => {
    assert.ok(canaries.every(secret => !text.includes(secret)), "response or UI contained a fixture secret");
  };
  const field = name => form.locator("[name=" + name + "]");
  const row = i => form.locator(".mcp-header-row").nth(i);
  const save = async () => {
    const [reply] = await Promise.all([
      page.waitForResponse(r => routeIs(r, "mcp/settings")),
      form.getByRole("button", {name: "Save MCP server"}).click()
    ]);
    checkRedacted(await reply.text());
    return reply;
  };
  const fill = async (id, auth) => {
    await add.click();
    await field("id").fill(id);
    await field("endpoint").fill("https://catalog.example.invalid/mcp");
    await field("tools").fill("search, list_items");
    await field("auth").selectOption(auth);
  };

  // OAuth form preflight is UI coverage only; no issuer receives a request.
  await fill("oauth-draft", "oauth");
  const oauth = page.locator("#mcp-oauth");
  await oauth.waitFor();
  assert.equal(await oauth.getByLabel("Callback URL").inputValue(), origin + "/oauth/mcp/callback");
  assert.equal(await oauth.getByLabel("Public client ID").isEnabled(), true);
  assert.equal(await field("token").isVisible(), false);
  await form.getByRole("button", {name: "Cancel", exact: true}).click();
  await form.waitFor({state: "hidden"});
  assert.equal(await list.getByText("oauth-draft", {exact: true}).count(), 0);

  await fill("named-header", "header");
  await row(0).getByLabel("Header name").fill("X-API-Key");
  await row(0).getByLabel("Header value").fill(headerKey);
  await form.getByRole("button", {name: "Add header"}).click();
  await row(1).getByLabel("Header name").fill("X-Workspace");
  await row(1).getByLabel("Header value").fill(headerTenant);
  await field("passphrase").fill(pass);
  await field("confirm").fill(pass);
  assert.equal((await save()).status(), 200);
  await list.getByText("named-header", {exact: true}).waitFor();
  await status.getByText("Settings saved.", {exact: false}).waitFor();

  const profile = (await page.locator("#mcp-profile").textContent()).replace(/^Profile: /, "");
  const beforeFailure = await post(page, "mcp/list", {name: profile});
  assert.equal(beforeFailure.status, 200);
  checkRedacted(beforeFailure.body);
  await fill("wrong-passphrase", "bearer");
  assert.equal(await field("confirm").isVisible(), false, "existing Vault requires no new confirmation");
  await field("token").fill(wrongKey);
  await field("passphrase").fill(wrongPass);
  const rejected = await save();
  assert.ok(rejected.status() >= 400 && rejected.status() < 500, "incorrect passphrase must reject the save");
  await status.getByText("Could not save.", {exact: false}).waitFor();
  assert.equal(await field("token").inputValue(), "");
  assert.equal(await field("passphrase").inputValue(), "");
  assert.equal(await list.getByText("wrong-passphrase", {exact: true}).count(), 0);
  const afterFailure = await post(page, "mcp/list", {name: profile});
  assert.equal(afterFailure.status, 200);
  checkRedacted(afterFailure.body);
  assert.deepEqual(JSON.parse(afterFailure.body), JSON.parse(beforeFailure.body),
    "wrong passphrase must not alter existing server refs or revision");
  await form.getByRole("button", {name: "Cancel", exact: true}).click();

  await fill("bearer", "bearer");
  await field("token").fill(bearer);
  await field("passphrase").fill(pass);
  assert.equal((await save()).status(), 200);
  await list.getByText("bearer", {exact: true}).waitFor();

  // A new page load, not just the live save response, confirms persisted refs.
  await page.reload();
  await list.getByText("named-header", {exact: true}).waitFor();
  await list.getByText("bearer", {exact: true}).waitFor();
  const read = await post(page, "mcp/list", {name: profile});
  assert.equal(read.status, 200);
  checkRedacted(read.body);
  checkRedacted(await list.textContent());
  const data = JSON.parse(read.body);
  assert.equal(data.vault_configured, true);
  const names = data.servers.map(s => s.id);
  assert.ok(!names.includes("wrong-passphrase"), "rejected server must not exist after reload");
  const custom = data.servers.find(s => s.id === "named-header");
  const token = data.servers.find(s => s.id === "bearer");
  assert.equal(custom.endpoint, "https://catalog.example.invalid/mcp");
  assert.deepEqual(custom.tools, ["search", "list_items"]);
  assert.deepEqual(Object.keys(custom.header_env).sort(), ["x-api-key", "x-workspace"]);
  assert.equal(custom.token_env, null);
  const refs = [...Object.values(custom.header_env), token.token_env];
  refs.forEach(ref => assert.match(ref, refPattern));
  assert.equal(new Set(refs).size, refs.length, "each credential has its own Vault reference");
  for (const ref of refs) await list.getByText(ref, {exact: false}).first().waitFor();

  await list.getByRole("button", {name: "Test connection: named-header"}).click();
  const verify = page.locator("#mcp-test-form");
  await verify.getByLabel("Vault passphrase").fill(wrongPass);
  const [notConnected] = await Promise.all([
    page.waitForResponse(r => routeIs(r, "mcp/test")),
    verify.getByRole("button", {name: "Test connection", exact: true}).click()
  ]);
  assert.ok(notConnected.status() >= 400 && notConnected.status() < 500);
  checkRedacted(await notConnected.text());
  await status.getByText("MCP handshake failed.", {exact: false}).waitFor();

  const anonymous = await browser.newContext({ignoreHTTPSErrors: true});
  const unauthenticatedPage = await anonymous.newPage();
  await unauthenticatedPage.goto(origin + "/login");
  for (const route of ["mcp/list", "mcp/settings", "mcp/test", "mcp/oauth/begin", "mcp/oauth/finish"]) {
    const denied = await post(unauthenticatedPage, route, {name: profile});
    assert.ok([401, 403].includes(denied.status), "unauthenticated MCP settings must be denied");
    checkRedacted(denied.body);
    assert.ok(refs.every(ref => !denied.body.includes(ref)), "unauthenticated response exposed refs");
  }
  await anonymous.close();

  // An enrolled member with an assigned profile is still not an owner.
  await page.goto(origin + "/#account");
  await page.locator("#account-totp-open").click();
  const mfa = page.locator("#account-totp-form");
  await mfa.getByLabel("Current password").fill(password);
  await mfa.getByRole("button", {name: "Set up authenticator"}).click();
  const ownerSeed = page.locator("#account-totp-seed");
  await ownerSeed.waitFor();
  await mfa.getByLabel("Current password").fill(password);
  await mfa.getByLabel("Authenticator code", {exact: true}).fill(await previousCode(await ownerSeed.textContent()));
  await mfa.getByRole("button", {name: "Verify and enable"}).click();
  await page.getByText("Authenticator enabled.", {exact: false}).waitFor();
  await page.goto(origin + "/#users-groups");
  await page.locator("#team-add-group").click();
  const group = page.locator("#team-group");
  await group.getByLabel("Group name").fill("browse-fixture");
  await group.getByLabel("Shared profile").selectOption(profile);
  await group.getByLabel("Chat with this profile's model").check();
  await group.getByRole("button", {name: "Save group"}).click();
  await page.locator("#team-invite-editor summary").click();
  const invite = page.locator("#team-invite");
  await invite.locator("select[name=group]").selectOption("browse-fixture");
  await invite.getByLabel("Username").fill("mcp.member");
  await invite.getByRole("button", {name: "Create user and password"}).click();
  const generated = page.locator("#team-invite-password");
  await generated.waitFor();
  const temporary = (await generated.textContent()).split(": ")[1];
  assert.match(temporary, /^[A-Za-z0-9_-]{32}$/);

  const memberContext = await browser.newContext({ignoreHTTPSErrors: true});
  await memberContext.route("**/*", route => new URL(route.request().url()).origin === origin
    ? route.continue() : route.abort());
  const member = await memberContext.newPage();
  member.on("pageerror", error => errors.push(error.message));
  await member.goto(origin + "/login");
  await member.locator("#owner-form").getByLabel("Username").fill("mcp.member");
  await member.locator("#owner-form").getByLabel("Password", {exact: true}).fill(temporary);
  await member.locator("#owner-form").getByRole("button", {name: "Sign in", exact: true}).click();
  await member.getByRole("heading", {name: "Choose your password"}).waitFor();
  const change = member.locator("#team-change");
  const memberPassword = fresh();
  await change.getByLabel("New password", {exact: true}).fill(memberPassword);
  await change.getByLabel("Confirm new password").fill(memberPassword);
  await change.getByRole("button", {name: "Set password"}).click();
  await member.getByRole("heading", {name: "Protect your account"}).waitFor();
  await member.locator("#team-totp-submit").click();
  const memberSeed = member.locator("#team-seed");
  await memberSeed.waitFor();
  await member.locator("#team-totp").getByLabel("Authenticator code").fill(await previousCode(await memberSeed.textContent()));
  await member.locator("#team-totp-submit").click();
  await member.getByRole("heading", {name: "Shared workspace"}).waitFor();
  for (const route of ["mcp/list", "mcp/settings", "mcp/test", "mcp/oauth/begin", "mcp/oauth/finish"]) {
    const denied = await post(member, route, {name: profile});
    assert.ok([401, 403].includes(denied.status), "enrolled member must be denied owner MCP settings");
    checkRedacted(denied.body);
    assert.ok(refs.every(ref => !denied.body.includes(ref)), "member response exposed refs");
  }
  await memberContext.close();
  assert.deepEqual(errors, []);
  console.log("PASS: browser MCP setup created independent Vault refs for named headers and bearer authentication; wrong passphrase rejected; reload returned references only; owner-only settings denied to anonymous and enrolled member accounts.");
}
run().catch(error => {
  console.error(error);
  process.exitCode = 1;
}).finally(async () => {
  await browser?.close();
  if (child?.exitCode === null && child.signalCode === null) {
    child.kill();
    await once(child, "exit");
  }
  fs.rmSync(home, {recursive: true, force: true});
});

