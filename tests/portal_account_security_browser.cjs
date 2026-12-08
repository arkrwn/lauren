"use strict";

// Disposable loopback-only account fixture. Never use a real password manager or owner data.
const assert=require("node:assert/strict");
const fs=require("node:fs");
const os=require("node:os");
const path=require("node:path");
const http=require("node:http");
const {once}=require("node:events");
const {spawn,spawnSync}=require("node:child_process");
const {createInterface}=require("node:readline");
const {randomBytes,createHmac}=require("node:crypto");
const {chromium}=require("playwright");

const root=fs.mkdtempSync(path.join(os.tmpdir(),"lauren-account-fixture-"));
const dir=path.join(root,"owners"), codeFile=path.join(dir,"code"), mfaFile=path.join(dir,"totp");
const cert=path.join(root,"cert.pem"), key=path.join(root,"key.pem");
fs.mkdirSync(dir,{mode:0o700});
const code=randomBytes(32).toString("hex");
fs.writeFileSync(codeFile,code,{mode:0o600});
fs.writeFileSync(mfaFile,randomBytes(32).toString("hex"),{mode:0o600});
const ca=spawnSync("openssl",["req","-x509","-nodes","-newkey","ec","-pkeyopt","ec_paramgen_curve:prime256v1","-days","1",
  "-subj","/CN=localhost","-addext","subjectAltName=DNS:localhost","-out",cert,"-keyout",key],{encoding:"utf8"});
assert.equal(ca.status,0);
fs.chmodSync(key,0o600);
const binary=path.resolve(process.argv[2]), state=path.join(root,"state"), unlock=path.join(root,"runtime");
fs.mkdirSync(unlock,{mode:0o700});
const env={...Object.fromEntries(Object.entries(process.env).filter(([key])=>!key.startsWith("LAUREN_"))),LAUREN_HOME:state,LAUREN_PORTAL_UNLOCK_DIR:unlock,NO_PROXY:"127.0.0.1,localhost"};
if(process.env.LAUREN_TEST_AUDIT_FAILURE==="1"){
  const dir=process.env.LAUREN_AUDIT_DIR;
  assert.match(dir,/^.*lauren-audit-browser-[^/]+$/);
  env.LAUREN_AUDIT_DIR=dir;
}
const fixtureKey=randomBytes(20).toString("hex"), vaultPass=randomBytes(18).toString("hex");
let child, calls=0;
const modelServer=http.createServer((req,res)=>{
  res.setHeader("Content-Type","application/json");
  if(req.method!=="POST" || req.url!=="/v1/chat/completions" || req.headers.authorization!=="Bearer "+fixtureKey) {res.writeHead(403);res.end("{}");return;}
  req.resume(); calls++;
  res.end(JSON.stringify({choices:[{message:{content:"Verified provider reply "+calls+"."}}]}));
});
async function start(port="0") {
  child=spawn(binary,["setup","--port",String(port),"--cert",cert,"--key",key,
    "--team-accounts","--owner-accounts",dir,"--owner-bootstrap-key",codeFile,"--owner-totp-key",mfaFile,"--owner-passkeys"],{env,stdio:["ignore","pipe","inherit"]});
  const [line]=await once(createInterface({input:child.stdout}),"line",{signal:AbortSignal.timeout(12000)});
  return new URL(line.trim()).origin;
}
async function stop() {
  if (child && child.exitCode===null && child.signalCode===null) {const exited=once(child,"exit");child.kill();await exited;}
}
const firstPassword="a privately generated initial fixture passphrase", password="a different locally generated test passphrase";
let browser;
function otp(seed, step){
  let bits=0,acc=0;
  const bytes=[],alphabet="ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
  for(const char of seed){
    const offset=alphabet.indexOf(char);
    assert(offset>=0);
    acc=(acc<<5)|offset;
    bits+=5;
    if(bits>=8){bits-=8;bytes.push((acc>>bits)&255);}
  }
  const counter=Buffer.alloc(8);
  counter.writeBigUInt64BE(BigInt(step));
  const mac=createHmac("sha1",Buffer.from(bytes)).update(counter).digest();
  return String((mac.readUInt32BE(mac.at(-1)&15)&0x7fffffff)%1_000_000).padStart(6,"0");
}
async function main(){
  modelServer.listen(0,"127.0.0.1");
  await once(modelServer,"listening");
  const boot=spawnSync(binary,["bootstrap"],{env,encoding:"utf8"});
  assert.equal(boot.status,0,boot.stderr);
  const cfg=path.join(state,"lauren.toml");
  fs.writeFileSync(cfg,fs.readFileSync(cfg,"utf8").replace("https://openrouter.ai/api/v1","http://127.0.0.1:"+modelServer.address().port+"/v1"));
  const origin=await start();
  assert(origin.startsWith("https://localhost:"));
  browser=await chromium.launch({executablePath:process.env.LAUREN_TEST_CHROMIUM,args:["--disable-background-networking"]});
  const context=await browser.newContext({ignoreHTTPSErrors:true,viewport:process.env.LAUREN_QA_MOBILE ? {width:390,height:844} : {width:1340,height:960}});
  await context.route("**/*",request=>new URL(request.request().url()).origin===origin?request.continue():request.abort());
  const page=await context.newPage(), errors=[];
  page.on("pageerror",error=>errors.push(error.message));
  const cdp=await context.newCDPSession(page);
  await cdp.send("WebAuthn.enable");
  const addAuthenticator=async()=> (await cdp.send("WebAuthn.addVirtualAuthenticator",{options:{protocol:"ctap2",transport:"internal",
    hasResidentKey:true,hasUserVerification:true,isUserVerified:true,automaticPresenceSimulation:true}})).authenticatorId;
  const auth1=await addAuthenticator();
  const ready=async()=>{ await page.locator("body[data-account-ready=true]").waitFor({timeout:8000}); };
  await page.goto(origin+"/register");
  const form=page.locator("#owner-form");
  await form.getByLabel("Username").fill("fixture.owner");
  await form.getByLabel("Password",{exact:true}).fill(firstPassword);
  await form.getByLabel("Confirm password").fill(firstPassword);
  await form.getByLabel("Owner setup code").fill(code);
  const [reg]=await Promise.all([page.waitForResponse(r=>new URL(r.url()).pathname==="/api/account/register"),form.getByRole("button",{name:"Register owner"}).click()]);
  assert.equal(reg.status(),200); assert.equal(await reg.headerValue("set-cookie"),null);
  await page.waitForURL("**/login");
  const primary=async value=>{
    await form.getByLabel("Username").fill("fixture.owner");
    await form.getByLabel("Password",{exact:true}).fill(value);
    await form.getByRole("button",{name:"Sign in",exact:true}).click();
  };
  assert.equal(await form.locator("input[name=code]").isVisible(),false);
  await primary(firstPassword);await ready();
  assert.equal(await page.locator("#quick-setup").isVisible(),false);

  const gotoAccount=async()=>{ await page.goto(origin+"/#account"); await ready(); };
  await gotoAccount();
  const passwordForm=page.locator("#account-password-form");
  await page.locator("#account-password-open").waitFor();
  assert.equal(await passwordForm.isVisible(),false);
  assert.equal(await page.locator("#account-totp-form").isVisible(),false);
  assert.equal(await page.locator("#account-passkey-form").isVisible(),false);
  assert.match(await page.locator("#account-password-state").textContent(),/^Last password change: (?!Not recorded).+/);
  assert.equal(await page.getByText("Continue to model setup").count(),0);
  const dock=await page.locator(".dock-utilities").boundingBox();
  const logout=await page.locator("#owner-logout").boundingBox();
  const theme=await page.locator("#theme-toggle").boundingBox();
  assert(dock && logout && theme && theme.y < logout.y && theme.x === logout.x);
  await page.locator("#account-password-open").click();
  await passwordForm.getByLabel("Current password").fill(firstPassword);
  await passwordForm.getByLabel("New password",{exact:true}).fill(password);
  await passwordForm.getByLabel("Confirm new password").fill(password);
  await passwordForm.getByRole("button",{name:"Change password"}).click();
  await page.getByText("Password changed.",{exact:false}).waitFor();

  const passkey=page.locator("#account-passkey-form"), keys=page.locator("#account-passkeys-list li");
  async function enroll(expected){
    await page.locator("#account-passkey-open").click();
    await passkey.getByLabel("Current password").fill(password);
    await passkey.getByRole("button",{name:"Add passkey"}).click();
    await keys.nth(expected-1).waitFor({timeout:20000});
    assert.equal(await passkey.isVisible(),false);
  }
  await enroll(1);
  const prior=(await cdp.send("WebAuthn.getCredentials",{authenticatorId:auth1})).credentials[0];
  await cdp.send("WebAuthn.removeVirtualAuthenticator",{authenticatorId:auth1});
  const auth2=await addAuthenticator();
  await enroll(2);
  const second=(await cdp.send("WebAuthn.getCredentials",{authenticatorId:auth2})).credentials[0];
  assert.notEqual(prior.credentialId,second.credentialId);
  async function logoutUi() {
    if(await page.locator("#settings-modal").isVisible()) await page.locator("#settings-close").click();
    await page.locator("#owner-logout").click();
    await page.waitForURL("**/login");
  }
  await logoutUi();
  assert.equal(await page.getByRole("button",{name:"Sign in with a passkey"}).isVisible(),false);
  await primary("wrong but sufficiently long password");
  await page.getByText("Could not sign in.",{exact:false}).waitFor();
  assert.equal(await page.getByRole("button",{name:"Sign in with a passkey"}).isVisible(),false);
  await primary(password);
  await page.getByRole("heading",{name:"Verify your sign-in"}).waitFor();
  assert.equal(await form.locator("input[name=code]").isVisible(),false);
  assert.equal(await page.evaluate(async()=>(await fetch("/api/profiles",{method:"POST",headers:{"Content-Type":"application/json"},body:"{}"})).status),401);
  await page.getByRole("button",{name:"Sign in with a passkey"}).click();
  await ready();
  if(await page.locator("#quick-setup").isVisible()) await page.keyboard.press("Escape");
  await gotoAccount();
  await keys.nth(1).waitFor();
  assert.equal(await keys.count(),2);
  await page.locator("#users-groups-link").click();
  await page.getByRole("table",{name:"Groups"}).waitFor();
  if(process.env.LAUREN_TEST_AUDIT_FAILURE==="1"){
    const events=path.join(env.LAUREN_AUDIT_DIR,"events.jsonl"), saved=events+".passkey-fixture";
    fs.renameSync(events,saved);
    fs.mkdirSync(events,{mode:0o700});
    try {
      const status=await page.evaluate(async()=>(await fetch("/api/team/admin",{
        method:"POST",headers:{"Content-Type":"application/json"},
        body:JSON.stringify({op:"save_group",name:"blocked-passkey-fixture",profile:"personal",chat:false,knowledge:false})
      })).status);
      assert.equal(status,503,"passkey-only owner cannot bypass the required audit spool");
    } finally {
      fs.rmdirSync(events);
      fs.renameSync(saved,events);
    }
    assert.equal(await page.getByRole("row",{name:/blocked-passkey-fixture/}).count(),0);
  }

  await page.locator("#team-add-group").click();
  await page.locator("#team-group").getByLabel("Group name").fill("fixture-club");
  await page.locator("#team-group").getByRole("button",{name:"Save group"}).click();
  await page.getByRole("row",{name:/fixture-club/}).waitFor();
  await page.getByRole("button",{name:"Edit fixture-club"}).click();
  await page.locator("#team-group").getByLabel("Chat with this profile's model").check();
  await page.locator("#team-group").getByRole("button",{name:"Save group"}).click();
  await page.getByRole("row",{name:/fixture-club.*Chat/}).waitFor();
  await page.locator('#settings-nav [data-settings-group="account"]').click();
  await page.getByRole("button",{name:"Revoke passkey 1"}).waitFor();
  await page.getByRole("button",{name:"Revoke passkey 1"}).click();
  await passkey.getByLabel("Current password").fill(password);
  page.once("dialog",dialog=>dialog.accept());
  await passkey.getByRole("button",{name:"Remove passkey"}).click();
  await page.getByText("1 passkey on",{exact:true}).waitFor();
  const mfa=page.locator("#account-totp-form");
  await page.locator("#account-totp-open").click();
  await mfa.getByLabel("Current password").fill(password);
  await mfa.getByRole("button",{name:"Set up authenticator"}).click();
  const setup=page.locator("#account-totp-seed");
  await setup.waitFor();
  const seed=await setup.textContent();
  const qr=page.locator("#account-totp-qr");
  await qr.waitFor();
  assert.ok(await qr.evaluate(c=>c.width>120 && c.getContext("2d").getImageData(16,16,1,1).data[0]===0));
  assert.match(seed,/^[A-Z2-7]{32}$/);
  const step=()=>Math.floor(Date.now()/30_000);
  // Use the previous slot for enrollment so the next sign-in can use a fresh
  // code without waiting a whole slot. Do not enter that code across a rollover.
  async function previousStep() {
    const untilRollover=30_000-(Date.now()%30_000);
    if(untilRollover<6000) await new Promise(resolve=>setTimeout(resolve,untilRollover+120));
    return step()-1;
  }
  await mfa.getByLabel("Current password").fill(password);
  await mfa.getByLabel("Authenticator code",{exact:true}).fill(otp(seed,await previousStep()));
  await mfa.getByRole("button",{name:"Verify and enable"}).click();
  await page.getByText("Authenticator enabled.",{exact:false}).waitFor();
  assert.equal(await setup.textContent(),"");

  await logoutUi();
  assert.equal(await form.locator("input[name=code]").isVisible(),false);
  await primary(password);
  await page.getByRole("heading",{name:"Verify your sign-in"}).waitFor();
  await form.getByLabel("Authenticator code",{exact:false}).fill(otp(seed,step()));
  await form.getByRole("button",{name:"Verify code"}).click();
  await ready();
  await page.goto(origin+"/#model");
  await ready();
  if(await page.locator("#settings-modal").isVisible()) await page.locator("#settings-close").click();
  await page.locator("#get-started").click();
  await page.locator("#setup-next").click();
  const setupForm=page.locator("#setup-form");
  await setupForm.getByLabel("Model ID").fill("fixture-model");
  await setupForm.getByLabel("API key",{exact:true}).fill(fixtureKey);
  await setupForm.getByLabel("Vault passphrase",{exact:true}).fill(vaultPass);
  await setupForm.getByLabel("Confirm passphrase",{exact:true}).fill(vaultPass);
  await page.locator("#setup-submit").click();
  await page.locator("#quick-setup").waitFor({state:"hidden"});
  async function sendChat(number) {
    assert.equal(await page.locator("#chat-provider-access").isVisible(),false);
    await page.getByRole("textbox",{name:"Message",exact:true}).fill("Verify the provider connection.");
    await page.getByRole("button",{name:"Send message",exact:true}).click();
    await page.getByText("Verified provider reply "+number+".",{exact:true}).waitFor();
  }
  await sendChat(1);
  assert.equal(calls,1);
  assert.equal(fs.statSync(path.join(unlock,"chat-vault.unlock")).mode & 0o777, 0o600);
  await stop();
  assert.equal(await start(new URL(origin).port),origin);
  await page.goto(origin+"/#chat");
  await ready();
  await sendChat(2);
  assert.equal(calls,2);
  fs.unlinkSync(path.join(unlock,"chat-vault.unlock"));
  await page.reload();
  await ready();
  await page.locator("#chat-provider-access").getByRole("button",{name:"Model settings"}).click();
  await page.locator("#model-reconnect").click();
  const reconnect=page.locator("#model-reconnect-dialog");
  await reconnect.getByLabel("Vault passphrase").fill(vaultPass);
  await reconnect.getByRole("button",{name:"Reconnect",exact:true}).click();
  await reconnect.waitFor({state:"hidden"});
  await page.locator("#settings-close").click();
  await sendChat(3);
  assert.equal(calls,3);

  await gotoAccount();
  await page.locator("#account-totp-open").waitFor();
  if(process.env.LAUREN_ACCOUNT_SCREENSHOT) await page.screenshot({path:process.env.LAUREN_ACCOUNT_SCREENSHOT,animations:"disabled"});
  assert.deepEqual(errors,[]);
  console.log("PASS: account disclosure, password audit, two software-style virtual passkeys and revoke one, separate group editing, TOTP, persistent provider chat across restart.");
}
main().catch(error=>{console.error(error);process.exitCode=1;}).finally(async()=>{
  await browser?.close();
  await stop();
  modelServer.close();
  fs.rmSync(root,{recursive:true,force:true});
});
