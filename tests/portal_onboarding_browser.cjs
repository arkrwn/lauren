"use strict";
// Fresh disposable installation; all credentials are generated in the test.
const assert=require("node:assert/strict");
const fs=require("node:fs");
const os=require("node:os");
const path=require("node:path");
const http=require("node:http");
const {spawn}=require("node:child_process");
const {once}=require("node:events");
const {createInterface}=require("node:readline");
const {randomBytes,createHmac}=require("node:crypto");
const {chromium}=require("playwright");

const root=fs.mkdtempSync(path.join(os.tmpdir(),"lauren-onboarding-qa-"));
const env={...process.env,LAUREN_HOME:path.join(root,"state")};
const args=["setup","--port","0"];
let child,browser;
let modelCalls=0;
const fixture=http.createServer((req,res)=>{
  res.setHeader("Content-Type","application/json");
  if(req.url==="/v1/models"&&req.method==="GET") {
    res.writeHead(503);res.end("{}");return;
  }
  if(req.url!=="/v1/chat/completions"||req.method!=="POST"){res.writeHead(404);res.end("{}");return;}
  let body="";req.on("data",buf=>body+=buf);req.on("end",()=>{
    const input=JSON.parse(body);
    assert.equal(input.model,"test-model");
    assert.equal(input.messages.at(-1).content,"Reply with one short sentence to confirm this chat works.");
    modelCalls++;
    res.end('{"choices":[{"message":{"content":"Your chat is working."}}]}');
  });
});
const step=()=>Math.floor(Date.now()/30_000);
// Use the previous slot for enrollment so the next sign-in can use a fresh
// code without waiting a whole slot. Do not enter that code across a rollover.
async function previousStep() {
  const untilRollover=30_000-(Date.now()%30_000);
  if(untilRollover<6000) await new Promise(resolve=>setTimeout(resolve,untilRollover+120));
  return step()-1;
}
function otp(seed,time) {
  let bits=0,acc=0;
  const bytes=[],alphabet="ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
  for(const c of seed){const n=alphabet.indexOf(c);assert(n>=0);acc=(acc<<5)|n;bits+=5;if(bits>=8){bits-=8;bytes.push((acc>>bits)&255);}}
  const counter=Buffer.alloc(8);counter.writeBigUInt64BE(BigInt(time));
  const mac=createHmac("sha1",Buffer.from(bytes)).update(counter).digest();
  return String((mac.readUInt32BE(mac.at(-1)&15)&0x7fffffff)%1_000_000).padStart(6,"0");
}
async function start() {
  child=spawn(path.resolve(process.argv[2]),args,{env,stdio:["ignore","pipe","inherit"]});
  const [line]=await once(createInterface({input:child.stdout}),"line",{signal:AbortSignal.timeout(10000)});
  return line.trim();
}
async function stop() { if(child?.exitCode===null) {child.kill();await once(child,"exit");} }
const fresh=()=>randomBytes(22).toString("base64url");
const loginResponse=r=>new URL(r.url()).pathname==="/api/account/login";
const loginForm=page=>page.locator("#owner-form");
async function signIn(page,username,password,code="") {
  const form=loginForm(page);
  await form.getByLabel("Username").fill(username);
  await form.getByLabel("Password",{exact:true}).fill(password);
  const [reply]=await Promise.all([page.waitForResponse(loginResponse),form.getByRole("button",{name:"Sign in",exact:true}).click()]);
  if(!code || reply.status()!==200) return reply.status();
  assert.equal((await reply.json()).mfa_required,true);
  assert.equal(await reply.headerValue("set-cookie"),null);
  return verifyCode(page,code);
}
async function verifyCode(page,code) {
  const form=loginForm(page);
  await page.getByRole("heading",{name:"Verify your sign-in"}).waitFor();
  await form.locator("input[name=code]").fill(code);
  const [reply]=await Promise.all([page.waitForResponse(loginResponse),form.getByRole("button",{name:"Verify code",exact:true}).click()]);
  return reply.status();
}
async function call(page,route,body={}) {
  return page.evaluate(async ({route,body})=>{
    const r=await fetch("/api/"+route,{method:"POST",headers:{"Content-Type":"application/json"},body:JSON.stringify(body)});
    return {status:r.status,data:await r.json()};
  },{route,body});
}
async function run() {
  fixture.listen(11434,"127.0.0.1");await once(fixture,"listening");
  const claim=await start(), origin=new URL(claim).origin;
  assert.match(claim,/#claim=[0-9a-f]{64}$/);
  browser=await chromium.launch({executablePath:process.env.LAUREN_TEST_CHROMIUM,args:["--disable-background-networking"]});
  const ownerViewport=process.env.LAUREN_ONBOARDING_MOBILE_OWNER==="1" ? {width:390,height:844} : {width:1340,height:920};
  const context=await browser.newContext({ignoreHTTPSErrors:true,viewport:ownerViewport});
  const owner=await context.newPage(), errors=[];
  owner.on("pageerror",e=>errors.push(e.message));
  await owner.goto(claim);
  const ownerForm=owner.locator("#owner-form");
  const ownerPassword=fresh();
  await ownerForm.getByLabel("Username").fill("owner.fixture");
  await ownerForm.getByLabel("Password",{exact:true}).fill(ownerPassword);
  await ownerForm.getByLabel("Confirm password").fill(ownerPassword);
  const [registered]=await Promise.all([
    owner.waitForResponse(r=>new URL(r.url()).pathname==="/api/account/register"),
    ownerForm.getByRole("button",{name:"Register owner"}).click()
  ]);
  assert.equal(registered.status(),200);
  assert.equal(await registered.headerValue("set-cookie"),null);
  await owner.waitForURL("**/login");
  assert.equal((await call(owner,"profiles")).status,401);
  assert.equal(await signIn(owner,"owner.fixture",ownerPassword),200);
  await owner.locator("body[data-account-ready=true]").waitFor();
  assert.equal((await call(owner,"profiles")).status,200);
  assert.equal((await call(owner,"team/admin",{op:"list"})).status,403);
  await owner.goto(origin+"/#account");
  const mfa=owner.locator("#account-totp-form");
  await owner.locator("#account-totp-open").click();
  await mfa.getByLabel("Current password").fill(ownerPassword);
  await mfa.getByRole("button",{name:"Set up authenticator"}).click();
  const seedField=owner.locator("#account-totp-seed");
  await seedField.waitFor();
  const ownerSeed=await seedField.textContent();
  assert.match(ownerSeed,/^[A-Z2-7]{32}$/);
  await owner.locator("#account-totp-qr").waitFor();
  const claimedCounter=await previousStep();
  await mfa.getByLabel("Current password").fill(ownerPassword);
  await mfa.getByLabel("Authenticator code",{exact:true}).fill(otp(ownerSeed,claimedCounter));
  await mfa.getByRole("button",{name:"Verify and enable"}).click();
  await owner.getByText("Authenticator enabled.",{exact:false}).waitFor();
  await owner.locator("body[data-account-ready=true]").waitFor({timeout:7000}).catch(async e=>{
    throw Error(JSON.stringify({entry:await owner.locator("#owner-status").textContent(),team:await owner.locator("#team-entry-status").textContent(),errors}),{cause:e});
  });
  if(await owner.locator("#quick-setup").isVisible()) await owner.keyboard.press("Escape");
  await owner.goto(origin+"/");
  const checklist=owner.locator("#overview-setup");
  await checklist.getByText("Owner signed in.",{exact:true}).waitFor();
  await checklist.getByText("Authenticator enrolled.",{exact:true}).waitFor();
  if(await owner.locator("#quick-setup").isVisible()) await owner.keyboard.press("Escape");
  await checklist.getByRole("button",{name:"Choose or change model"}).click();
  await owner.locator("#setup-next").click();
  await owner.locator('#setup-form select[name="provider"]').selectOption("ollama");
  await owner.locator("#setup-catalog").click();
  await owner.getByText("Could not list local models.",{exact:false}).waitFor();
  await owner.getByRole("button",{name:"Enter model ID manually"}).click();
  const model=owner.locator("#setup-form").getByLabel("Model ID");
  assert(await model.evaluate(el=>el===document.activeElement));
  await model.fill("test-model");
  await owner.locator("#setup-submit").click();
  await owner.locator("#quick-setup").waitFor({state:"hidden"});
  await owner.goto(origin+"/");
  await checklist.getByRole("button",{name:"Open test chat"}).click();
  const chat=owner.locator("#chat-form"), prompt=chat.getByLabel("Message",{exact:true});
  assert.equal(await prompt.inputValue(),"Reply with one short sentence to confirm this chat works.");
  assert.equal(modelCalls,0,"prefilling the draft never sends a model request");
  await chat.getByRole("button",{name:"Send message",exact:true}).click();
  await owner.getByText("Your chat is working.",{exact:true}).waitFor();
  assert.equal(modelCalls,1);
  await owner.reload();
  await owner.goto(origin+"/");
  const checklistStatus=checklist.locator("#onboarding-reply-status");
  await checklistStatus.filter({hasText:"A reply completed in this tab with these settings."}).waitFor({state:"attached"});
  assert.equal(modelCalls,1,"reload and overview do not send model requests");
  await owner.goto(origin+"/#users-groups");
  await owner.locator("#team-add-group").click();
  const group=owner.locator("#team-group");
  await group.getByLabel("Group name").fill("chat");
  await group.getByLabel("Shared profile").selectOption("personal");
  await group.getByLabel("Chat with this profile's model").check();
  await group.getByLabel("Search only selected knowledge sources").check();
  await group.getByLabel("Shared source paths").fill("/portal/team-handbook.md");
  await group.getByLabel("Text statistics",{exact:true}).check();
  const [saved]=await Promise.all([
    owner.waitForResponse(r=>r.url().endsWith("/api/team/admin")&&r.request().postDataJSON().op==="save_group"),
    group.getByRole("button",{name:"Save group"}).click(),
  ]);
  assert.equal(saved.status(),200);
  if(!await owner.locator("#team-invite-editor").evaluate(el=>el.open)) await owner.locator("#team-invite-editor summary").click();
  const invite=owner.locator("#team-invite");
  await invite.locator('select[name="group"]').selectOption("chat");
  const preview=owner.locator("#team-access-preview");
  await invite.getByRole("button",{name:"Preview group access"}).click();
  await preview.getByText("Available after password and MFA setup",{exact:true}).waitFor();
  await preview.getByText("/portal/team-handbook.md",{exact:false}).waitFor();
  await preview.getByText("Format JSON: Blocked by group",{exact:true}).waitFor();
  await invite.getByLabel("Username").fill("invite.fixture");
  await invite.getByRole("button",{name:"Create user and password"}).click();
  const passwordBox=owner.locator("#team-invite-password");
  await passwordBox.waitFor();
  const temp=(await passwordBox.textContent()).split(": ")[1];
  assert.match(temp,/^[A-Za-z0-9_-]{32}$/);
  await owner.locator("#team-invite-clear").click();
  assert.equal(await passwordBox.textContent(),"");
  const row=owner.locator("#team-users tr").filter({hasText:"invite.fixture"});
  await row.locator("summary").click();
  await row.getByRole("button",{name:"Preview access for invite.fixture"}).click();
  await preview.getByText("Blocked until temporary password is changed and enrollment is complete",{exact:false}).waitFor();
  await preview.getByText("Format JSON: Blocked by group",{exact:true}).waitFor();
  await preview.getByRole("button",{name:"Close preview"}).click();
  const memberCtx=await browser.newContext({ignoreHTTPSErrors:true,viewport:{width:390,height:844}});
  const member=await memberCtx.newPage();
  member.on("pageerror",e=>errors.push(e.message));
  await member.goto(origin+"/");
  assert.equal(await signIn(member,"invite.fixture",temp),200);
  await member.getByRole("heading",{name:"Choose your password"}).waitFor();
  assert.equal((await call(member,"team/admin",{op:"preview",group:"chat"})).status,403);
  const memberPassword=fresh();
  await member.locator("#team-change").getByLabel("New password",{exact:true}).fill(memberPassword);
  await member.locator("#team-change").getByLabel("Confirm new password").fill(memberPassword);
  await member.locator("#team-change").getByRole("button",{name:"Set password"}).click();
  await member.getByRole("heading",{name:"Protect your account"}).waitFor();
  await member.locator("#team-totp-submit").click();
  await member.locator("#team-seed").waitFor();
  const memberSeed=await member.locator("#team-seed").textContent();
  await member.locator("#team-totp").getByLabel("Authenticator code").fill(otp(memberSeed,step()));
  await member.locator("#team-totp-submit").click();
  await member.getByRole("heading",{name:"Shared workspace"}).waitFor();
  assert.equal((await call(member,"team/admin",{op:"preview",group:"chat"})).status,403);
  await row.getByRole("button",{name:"Preview access for invite.fixture"}).click();
  await preview.getByText("Active member policy",{exact:false}).waitFor();
  await preview.getByText("Chat: Allowed by group",{exact:true}).waitFor();
  await preview.getByRole("button",{name:"Close preview"}).click();
  await row.getByLabel("Block Text statistics",{exact:true}).check();
  owner.once("dialog",dialog=>dialog.accept());
  await row.getByRole("button",{name:"Save tool restrictions"}).click();
  await owner.locator("#team-admin-status").getByText("Saved.",{exact:true}).waitFor();
  if(!await row.locator("details").evaluate(el=>el.open)) await row.locator("summary").click();
  await row.getByRole("button",{name:"Preview access for invite.fixture"}).click();
  await preview.getByText("Text statistics: Blocked for this user",{exact:true}).waitFor();
  assert.equal((await call(member,"team/workspace",{op:"tool",tool:"text_stats",input:"test"})).status,403);
  assert.equal(modelCalls,1,"invites, MFA, and access previews do not call the model");
  await stop();
  const reopened=await start();
  assert.equal(reopened.includes("#claim="),false);
  const after=await context.newPage();
  await after.goto(reopened);
  assert.equal((await call(after,"account/status")).data.registration_open,false);
  assert.deepEqual(errors,[]);
  console.log("PASS: first-run checklist, local model discovery recovery, explicit first send, group preview, mobile member enrollment, owner-only effective access, individual denial and session revocation.");
}
run().catch(e=>{console.error(e);process.exitCode=1;}).finally(async()=>{
  await browser?.close();
  await stop();
  if(fixture.listening) fixture.close();
  fs.rmSync(root,{recursive:true,force:true});
});
