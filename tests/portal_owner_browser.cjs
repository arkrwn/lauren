"use strict";

const assert=require("node:assert/strict");
const fs=require("node:fs");
const os=require("node:os");
const path=require("node:path");
const {randomBytes}=require("node:crypto");
const {spawn}=require("node:child_process");
const {createInterface}=require("node:readline");
const {chromium}=require("playwright");

const temp=fs.mkdtempSync(path.join(os.tmpdir(),"lauren-owner-browser-"));
const dir=path.join(temp,"owners"), file=path.join(dir,"code"), code=randomBytes(32).toString("hex");
fs.mkdirSync(dir,{mode:0o700});
fs.writeFileSync(file,code,{mode:0o600});
const app=spawn(path.resolve(process.argv[2]),["setup","--port","0","--owner-accounts",dir,"--owner-bootstrap-key",file],{
  env:{...process.env,LAUREN_HOME:path.join(temp,"state")},stdio:["ignore","pipe","inherit"]
});
let browser;
async function run(){
  const origin=await new Promise((resolve,reject)=>{
    const lines=createInterface({input:app.stdout});
    lines.once("line",line=>resolve(new URL(line).origin));
    app.once("exit",()=>reject(Error("Test portal stopped.")));
  });
  browser=await chromium.launch({executablePath:process.env.LAUREN_TEST_CHROMIUM,args:["--disable-background-networking"]});
  const context=await browser.newContext({ignoreHTTPSErrors:true,viewport:{width:390,height:820}});
  await context.route("**/*",r=>new URL(r.request().url()).origin===origin?r.continue():r.abort());
  const page=await context.newPage(), errors=[];
  page.on("pageerror",err=>errors.push(err.message));
  const form=page.locator("#owner-form");
  const user="fixture.owner", password="this is only a fixture password";
  await page.goto(origin+"/");
  await page.getByRole("heading",{name:"Register owner"}).waitFor();
  assert.equal(new URL(page.url()).pathname,"/register");
  assert.equal(await page.locator("#owner-entry-info").isVisible(),true);
  if (process.env.LAUREN_TEST_SCREENSHOTS) await page.screenshot({path:path.join(process.env.LAUREN_TEST_SCREENSHOTS,"owner-register-mobile.png")});
  assert.equal(await page.locator("#sections").isVisible(),false);
  await form.getByLabel("Username").fill(user);
  await form.getByLabel("Password",{exact:true}).fill(password);
  await form.getByLabel("Confirm password").fill("not the fixture password");
  await form.getByLabel("Owner setup code").fill(code);
  await form.getByRole("button",{name:"Register owner"}).click();
  await page.getByText("Passwords do not match.",{exact:false}).waitFor();
  await form.getByLabel("Confirm password").fill(password);
  await form.getByLabel("Owner setup code").fill("0".repeat(64));
  await form.getByRole("button",{name:"Register owner"}).click();
  await page.getByText("Registration did not complete.",{exact:false}).waitFor();
  await form.getByLabel("Password",{exact:true}).fill(password);
  await form.getByLabel("Confirm password").fill(password);
  await form.getByLabel("Owner setup code").fill(code);
  await form.getByRole("button",{name:"Register owner"}).click();
  await page.locator("body[data-account-ready=true]").waitFor();
  await page.locator("#account-owner-next").waitFor();
  assert.equal(await page.locator('[data-view="account"]').getByText(/Cloudflare/i).count(),0);
  assert.equal(await page.locator('[data-view="account"] [data-tip*="Cloudflare" i]').count(),0);
  assert.equal(new URL(page.url()).hash,"#account");
  assert.equal(await page.locator("#quick-setup").isVisible(),false);
  await page.getByRole("button",{name:"Continue to model setup"}).click();
  await page.getByRole("dialog",{name:"Get started with Lauren"}).waitFor();
  await page.getByRole("button",{name:"Sign-in & security"}).click();
  await page.locator("#account-owner-next").waitFor();
  await page.locator("#account-signout").click();
  await page.getByRole("heading",{name:"Sign in"}).waitFor();
  assert.equal(await form.getByLabel("Confirm password").isVisible(),false);
  if (process.env.LAUREN_TEST_SCREENSHOTS) await page.screenshot({path:path.join(process.env.LAUREN_TEST_SCREENSHOTS,"owner-login-mobile.png")});
  assert.equal(await page.getByRole("button",{name:"Register owner"}).isVisible(),false);
  await form.getByLabel("Username").fill(user);
  await form.getByLabel("Password",{exact:true}).fill(password);
  await form.getByRole("button",{name:"Sign in"}).click();
  await page.locator("body[data-account-ready=true]").waitFor();
  assert.deepEqual(errors,[]);
  await localOptInGuidance();
  console.log("Chromium owner form: model-independent first-run enrollment, confirmation, setup-code rejection, Account onboarding, existing private-mode opt-in guidance, sign-out and sign-in.");
}
async function localOptInGuidance(){
  // Existing private-browser mode must remain usable and must not expose a
  // browser signup form or silently modify authentication configuration.
  const legacy=spawn(path.resolve(process.argv[2]),["setup","--private-bearer","--port","0"],{
    env:{...process.env,LAUREN_HOME:path.join(temp,"plain-state")},stdio:["ignore","pipe","inherit"]
  });
  let context;
  try {
    const url=await new Promise((resolve,reject)=>{
      const lines=createInterface({input:legacy.stdout});
      lines.once("line",line=>resolve(line.trim()));
      legacy.once("exit",()=>reject(Error("Private-browser fixture exited.")));
    });
    const origin=new URL(url).origin;
    context=await browser.newContext({ignoreHTTPSErrors:true,viewport:{width:390,height:820}});
    await context.route("**/*",r=>new URL(r.request().url()).origin===origin?r.continue():r.abort());
    const page=await context.newPage();
    await page.goto(url);
    await page.getByRole("dialog",{name:"Get started with Lauren"}).waitFor();
    await page.getByRole("button",{name:"Sign-in & security"}).click();
    await page.getByRole("heading",{name:"Add an owner login"}).waitFor();
    const docs=page.getByRole("link",{name:"Account setup documentation",exact:true});
    assert.equal(await docs.isVisible(),true);
    assert.match(await docs.getAttribute("href"),/docs\/SETUP\.md#optional-owner-sign-in$/);
    assert.equal(await page.locator("#account-owner-guide").getByText(/Cloudflare/i).count(),0);
    assert.equal(await page.locator("#owner-entry").isVisible(),false);
    assert.equal(await page.locator("#account-totp-form").isVisible(),false);
    assert.equal(await page.locator("#account-password-form").isVisible(),false);
    await page.getByRole("button",{name:"Continue to model setup"}).click();
    await page.getByRole("dialog",{name:"Get started with Lauren"}).waitFor();
  } finally {
    await context?.close();
    legacy.kill();
  }
}
run().catch(err=>{console.error(err);process.exitCode=1;}).finally(async()=>{
  await browser?.close();
  app.kill();
  fs.rmSync(temp,{recursive:true,force:true});
});
