"use strict";
// OAuth browser-boundary fixture. The issuer, OAuth API replies, and save are
// simulated in process. This does not prove any provider exchange or storage.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawn } = require("node:child_process");
const { once } = require("node:events");
const { createInterface } = require("node:readline");
const { createHash, randomBytes } = require("node:crypto");
const { chromium, firefox } = require("playwright");

const root = fs.mkdtempSync(path.join(os.tmpdir(), "lauren-mcp-oauth-ui-"));
const engine = process.env.LAUREN_TEST_BROWSER === "firefox" ? firefox : chromium;
const issuer = "https://oauth-fixture.example.invalid";
const other = "https://different-fixture.example.invalid";
const authPath = "/authorize";
const endpoint = "https://mcp-fixture.example.invalid/mcp";
const metadata = "https://mcp-fixture.example.invalid/.well-known/oauth-protected-resource/mcp";
const clientID = "lauren-browser-fixture";
const storageKey = "lauren.mcp.oauth.draft.v1";
const callbackPath = "/oauth/mcp/callback";
const fresh = () => randomBytes(32).toString("base64url");
let child, browser;

async function run() {
  const env = {...process.env, LAUREN_HOME: path.join(root, "state")};
  delete env.LAUREN_VAULT_PASSWORD_FILE;
  child = spawn(path.resolve(process.argv[2]), ["setup", "--port", "0"],
    {env, stdio: ["ignore", "pipe", "inherit"]});
  const [claim] = await once(createInterface({input: child.stdout}), "line",
    {signal: AbortSignal.timeout(15_000)});
  assert.match(claim, /#claim=[0-9a-f]{64}$/);
  const origin = new URL(claim).origin;
  const callback = origin + callbackPath;
  browser = await engine.launch(engine === firefox
    ? {executablePath: process.env.LAUREN_TEST_FIREFOX}
    : {executablePath: process.env.LAUREN_TEST_CHROMIUM, args: ["--disable-background-networking"]});
  const ctx = await browser.newContext({ignoreHTTPSErrors: true});
  const pass = fresh();
  const pageErrors = [];
  let scenario, begin, code, state, verifier, challenge;
  const counts = {begin: 0, authorize: 0, finish: 0, saved: 0};
  const interceptedErrors = [];
  await ctx.route("**/*", async route => {
    const req = route.request();
    const url = new URL(req.url());
    if (url.origin === origin && url.pathname === "/api/mcp/oauth/begin") {
      counts.begin++;
      try {
        assert.equal(req.method(), "POST");
        begin = req.postDataJSON();
        assert.match(begin.name, /^[\w.-]+$/);
        assert.equal(typeof begin.revision, "string");
        assert.ok(begin.revision);
        assert.equal(begin.id, "oauth-fixture");
        assert.equal(begin.endpoint, endpoint);
        assert.deepEqual(begin.tools, ["search", "list_items"]);
        assert.equal(begin.client_id, clientID);
        assert.equal(begin.issuer, issuer);
        assert.equal(begin.authorization, issuer + authPath);
        assert.equal(begin.token_endpoint, issuer + "/token");
        assert.equal(begin.resource_metadata, metadata);
        assert.equal(begin.scope, "tools:read");
        for (const f of ["passphrase", "confirm", "verifier", "token", "code"]) {
          assert.equal(begin[f], undefined, "no secrets should travel during OAuth begin");
        }
        state = fresh(); code = fresh(); verifier = fresh() + fresh();
        challenge = createHash("sha256").update(verifier).digest("base64url");
        const authorize = new URL((scenario === "wrong-destination" ? other : issuer) + authPath);
        authorize.search = new URLSearchParams({
          state, response_type: "code", client_id: clientID, redirect_uri: callback,
          code_challenge_method: "S256", code_challenge: challenge, scope: "tools:read", resource: endpoint
        }).toString();
        return await route.fulfill({json: {
          authorize_url: authorize.href, state, callback_url: callback, vault_configured: false
        }});
      } catch (error) { interceptedErrors.push(error.message); return route.abort(); }
    }
    if (url.origin === issuer && url.pathname === authPath) {
      counts.authorize++;
      try {
        assert.ok(req.isNavigationRequest());
        assert.equal(url.searchParams.get("state"), state);
        assert.equal(url.searchParams.get("redirect_uri"), callback);
        assert.equal(url.searchParams.get("client_id"), clientID);
        assert.equal(url.searchParams.get("resource"), endpoint);
        assert.equal(url.searchParams.get("code_challenge_method"), "S256");
        assert.equal(url.searchParams.get("code_challenge"), challenge);
        assert.ok(!url.href.includes(verifier), "PKCE verifier must not reach the browser");
        const redirect = new URL(callback);
        redirect.search = new URLSearchParams({
          code, state: scenario === "wrong-state" ? fresh() : state,
          iss: scenario === "wrong-issuer" ? other : issuer
        }).toString();
        return await route.fulfill({status: 302, headers: {location: redirect.href}, body: ""});
      } catch (error) { interceptedErrors.push(error.message); return route.abort(); }
    }
    if (url.origin === origin && url.pathname === "/api/mcp/oauth/finish") {
      counts.finish++;
      try {
        assert.equal(req.method(), "POST");
        const finish = req.postDataJSON();
        for (const f of ["name", "revision", "id", "endpoint", "tools"]) assert.deepEqual(finish[f], begin[f]);
        assert.equal(finish.state, state);
        assert.equal(finish.code, code);
        assert.equal(finish.passphrase, pass);
        assert.equal(finish.confirm, pass);
        assert.equal(finish.verifier, undefined);
        assert.equal(finish.token, undefined);
        if (scenario === "wrong-issuer") {
          assert.equal(finish.iss, other);
          // Issuer validation is a server concern; mirror its rejection here.
          return await route.fulfill({status: 400, json: {error: "Invalid OAuth issuer."}});
        }
        assert.equal(scenario, "success");
        assert.equal(finish.iss, issuer);
        counts.saved++;
        return await route.fulfill({json: {saved: true}});
      } catch (error) { interceptedErrors.push(error.message); return route.abort(); }
    }
    return url.origin === origin ? route.continue() : route.abort();
  });

  const page = await ctx.newPage();
  page.on("pageerror", e => pageErrors.push(e.message));
  await page.goto(claim);
  const owner = page.locator("#owner-form");
  const ownerPassword = fresh();
  await owner.getByLabel("Username").fill("oauth.fixture");
  await owner.getByLabel("Password", {exact: true}).fill(ownerPassword);
  await owner.getByLabel("Confirm password").fill(ownerPassword);
  await owner.getByRole("button", {name: "Register owner"}).click();
  await page.waitForURL("**/login");
  await owner.getByLabel("Username").fill("oauth.fixture");
  await owner.getByLabel("Password", {exact: true}).fill(ownerPassword);
  await owner.getByRole("button", {name: "Sign in", exact: true}).click();
  await page.locator("body[data-account-ready=true]").waitFor();
  if (await page.locator("#quick-setup").isVisible()) await page.keyboard.press("Escape");

  async function submitDraft(next) {
    scenario = next;
    await page.goto(origin + "/#mcp");
    await page.getByRole("button", {name: "Add MCP server", exact: true}).click();
    const form = page.locator("#mcp-form");
    const field = name => form.locator("[name=" + name + "]");
    await field("id").fill("oauth-fixture");
    await field("endpoint").fill(endpoint);
    await field("tools").fill("search, list_items");
    await field("auth").selectOption("oauth");
    assert.equal(await form.getByLabel("Callback URL").inputValue(), callback);
    for (const [name, value] of Object.entries({
      client_id: clientID, resource_metadata: metadata, issuer, authorization: issuer + authPath,
      token_endpoint: issuer + "/token", scope: "tools:read"
    })) await field(name).fill(value);
    await page.locator("#mcp-save").click();
  }
  const status = page.locator("#mcp-oauth-status");
  const finish = page.locator("#mcp-oauth-finish");
  const cleanCallback = async () => {
    await status.waitFor();
    assert.equal(page.url(), callback, "callback removes one-time arguments from address bar");
    assert.equal(await page.evaluate(key => sessionStorage.getItem(key), storageKey), null,
      "OAuth draft must be consumed once");
  };

  await submitDraft("wrong-destination");
  await page.locator("#mcp-status").getByText("Could not start OAuth.", {exact: false}).waitFor();
  assert.deepEqual(counts, {begin: 1, authorize: 0, finish: 0, saved: 0});
  assert.equal(await page.evaluate(key => sessionStorage.getItem(key), storageKey), null);

  await submitDraft("wrong-state");
  await status.getByText("Authorization was denied or expired.", {exact: false}).waitFor();
  await cleanCallback();
  assert.equal(await finish.isVisible(), false);
  assert.deepEqual(counts, {begin: 2, authorize: 1, finish: 0, saved: 0});

  async function submitCallback(next) {
    await submitDraft(next);
    await status.getByText("Confirm your Vault passphrase", {exact: false}).waitFor();
    await cleanCallback();
    await finish.locator("input[name=passphrase]").fill(pass);
    await finish.locator("input[name=confirm]").fill(pass);
    await finish.locator("button[type=submit]").click();
  }
  await submitCallback("wrong-issuer");
  await status.getByText("Could not finish authorization.", {exact: false}).waitFor();
  assert.equal(await finish.isVisible(), false);
  assert.deepEqual(counts, {begin: 3, authorize: 2, finish: 1, saved: 0});

  await submitCallback("success");
  await status.getByText("MCP authorization saved.", {exact: false}).waitFor();
  assert.equal(await finish.isVisible(), false);
  assert.equal(await finish.locator("input[name=passphrase]").inputValue(), "");
  assert.equal(await finish.locator("input[name=confirm]").inputValue(), "");
  assert.deepEqual(counts, {begin: 4, authorize: 3, finish: 2, saved: 1});
  assert.deepEqual(interceptedErrors, []);
  assert.deepEqual(pageErrors, []);
  console.log("PASS: OAuth UI went through mock S256 authorization and callback, rejected wrong destination/state, handled mocked issuer rejection, scrubbed one-time data, and rendered mocked success. No external issuer or token exchange was tested.");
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
  fs.rmSync(root, {recursive: true, force: true});
});
