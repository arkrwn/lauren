"use strict";
// Disposable acceptance: two users on one profile and one user across devices.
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

const root=fs.mkdtempSync(path.join(os.tmpdir(),"lauren-team-qa-"));
const env={...process.env,LAUREN_HOME:path.join(root,"state")};
const args=["setup","--port","0"];
let child,browser;
const modelRequests=[];
let portalArgs=args;
const fixture=http.createServer((req,res)=>{
  res.setHeader("Content-Type","application/json");
  if(req.url==="/v1/models"&&req.method==="GET") {res.end('{"data":[{"id":"test-model"}]}');return;}
  if(req.url!=="/v1/chat/completions"||req.method!=="POST"){res.writeHead(404);res.end("{}");return;}
  let body="";req.on("data",buf=>body+=buf);req.on("end",()=>{
    const input=JSON.parse(body);
    assert.equal(input.model,"test-model");
    assert.equal(input.messages[0].content,"Be a helpful workspace assistant. Answer only the current user's message.");
    modelRequests.push(input.messages);
    res.end(JSON.stringify({choices:[{message:{content:"Reply to: "+input.messages.at(-1).content}}]}));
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
  child=spawn(path.resolve(process.argv[2]),portalArgs,{env,stdio:["ignore","pipe","inherit"]});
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
async function enroll(owner, origin, username) {
  await owner.locator("#team-admin").waitFor();
  if(!await owner.locator("#team-invite-editor").evaluate(el=>el.open)) await owner.locator("#team-invite-editor summary").click();
  const invite=owner.locator("#team-invite");
  await invite.locator('select[name="group"]').selectOption("chat");
  await invite.getByLabel("Username").fill(username);
  await invite.getByRole("button",{name:"Create user and password"}).click();
  const visible=owner.locator("#team-invite-password");
  await owner.getByText(new RegExp("^"+username+":")).waitFor();
  const temp=(await visible.textContent()).split(": ")[1];
  await owner.locator("#team-invite-clear").click();
  const ctx=await browser.newContext({ignoreHTTPSErrors:true,viewport:{width:390,height:844}});
  const member=await ctx.newPage();
  await member.goto(origin);
  assert.equal(await signIn(member,username,temp),200);
  await member.getByRole("heading",{name:"Choose your password"}).waitFor();
  const password=fresh();
  await member.locator("#team-change").getByLabel("New password",{exact:true}).fill(password);
  await member.locator("#team-change").getByLabel("Confirm new password").fill(password);
  await member.getByRole("button",{name:"Set password"}).click();
  await member.getByRole("heading",{name:"Protect your account"}).waitFor();
  await member.locator("#team-totp-submit").click();
  const seed=member.locator("#team-seed");
  await seed.waitFor();
  const secret=await seed.textContent();
  await member.locator("#team-totp").getByLabel("Authenticator code").fill(otp(secret,await previousStep()));
  await member.locator("#team-totp-submit").click();
  await member.getByRole("heading",{name:"Shared workspace"}).waitFor();
  return {member,password,secret};
}
async function send(page, message, includeRecent=false) {
  const chat=page.locator("#team-chat");
  await chat.getByLabel("Message",{exact:true}).fill(message);
  if(includeRecent) await chat.getByLabel("Include recent messages in this send").check();
  await chat.getByRole("button",{name:"Send",exact:true}).click();
  await page.getByText("Reply to: "+message,{exact:true}).waitFor();
  await chat.getByRole("button",{name:"Send",exact:true}).waitFor({state:"visible"});
}
async function run() {
  fixture.listen(11434,"127.0.0.1");await once(fixture,"listening");
  const claim=await start(), origin=new URL(claim).origin;
  assert.match(claim,/#claim=[0-9a-f]{64}$/);
  portalArgs=["setup","--port",new URL(claim).port];
  browser=await chromium.launch({executablePath:process.env.LAUREN_TEST_CHROMIUM,args:["--disable-background-networking"]});
  const context=await browser.newContext({ignoreHTTPSErrors:true,viewport:{width:1340,height:920}});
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
  await owner.goto(origin+"/#model");
  await owner.locator("#model-setup").click();
  await owner.locator("#setup-next").click();
  await owner.locator('#setup-form select[name="provider"]').selectOption("ollama");
  await owner.locator("#setup-catalog").click();
  await owner.locator("#setup-model-picker").selectOption("test-model");
  await owner.locator("#setup-submit").click();
  await owner.locator("#quick-setup").waitFor({state:"hidden"});
  await owner.goto(origin+"/#users-groups");
  await owner.locator("#team-add-group").click();
  const group=owner.locator("#team-group");
  await group.getByLabel("Group name").fill("chat");
  await group.getByLabel("Shared profile").selectOption("personal");
  await group.getByLabel("Chat with this profile's model").check();
  const [groupSaved]=await Promise.all([
    owner.waitForResponse(r=>r.url().endsWith("/api/team/admin")&&r.request().postDataJSON().op==="save_group"),
    group.getByRole("button",{name:"Save group"}).click()
  ]);
  assert.equal(groupSaved.status(),200);
  await owner.getByRole("button",{name:"Edit chat",exact:true}).waitFor();
  const a=await enroll(owner,origin,"member-a");
  const b=await enroll(owner,origin,"member-b");
  await send(a.member,"Private alpha");
  assert.equal(modelRequests.length,1);
  assert.equal(modelRequests[0].length,2);
  const transcriptA=a.member.locator("#team-chat-reply");
  await transcriptA.getByText("Private alpha",{exact:true}).waitFor();
  const list=a.member.getByLabel("Your conversations");
  const aid=await list.inputValue();
  assert.match(aid,/^[a-f0-9-]{36}$/);
  await a.member.getByLabel("Conversation title").fill("Alpha history");
  const [rename]=await Promise.all([
    a.member.waitForResponse(r=>r.url().endsWith("/api/team/workspace")&&r.request().postDataJSON().op==="chat_rename"),
    a.member.getByRole("button",{name:"Rename",exact:true}).click()
  ]);
  assert.equal(rename.status(),200);
  await list.getByRole("option",{name:"Alpha history",exact:true}).waitFor({state:"attached"});
  await b.member.reload();
  await b.member.getByRole("heading",{name:"Shared workspace"}).waitFor();
  assert.equal(await b.member.getByLabel("Your conversations").getByRole("option",{name:"Alpha history",exact:true}).count(),0);
  await send(b.member,"Private beta");
  assert.equal(modelRequests[1].length,2);
  assert.ok(!JSON.stringify(modelRequests[1]).includes("Private alpha"));
  await a.member.reload();
  await transcriptA.getByText("Private alpha",{exact:true}).waitFor();
  assert.equal(await transcriptA.getByText("Private beta",{exact:true}).count(),0);
  assert.equal(modelRequests.length,2,"opening a saved chat does not invoke a provider");
  await send(a.member,"No context follow-up");
  assert.equal(modelRequests[2].length,2);
  await send(a.member,"With recent context",true);
  assert.deepEqual(modelRequests[3].map(m=>m.content).slice(1),[
    "Private alpha","Reply to: Private alpha","No context follow-up","Reply to: No context follow-up","With recent context"
  ]);
  const desktop=await (await browser.newContext({ignoreHTTPSErrors:true,viewport:{width:1360,height:900}})).newPage();
  await desktop.goto(origin);
  assert.equal(await signIn(desktop,"member-a",a.password,otp(a.secret,step())),200);
  await desktop.getByText("Reply to: With recent context",{exact:true}).waitFor();
  assert.equal(await desktop.getByLabel("Your conversations").inputValue(),aid);
  assert.equal(await desktop.getByText("Private beta",{exact:true}).count(),0);
  await owner.goto(origin+"/#chat");
  assert.equal(await owner.getByText("Private alpha",{exact:true}).count(),0);
  assert.equal(modelRequests.length,4,"second-device load does not invoke a provider");
  await stop();
  const reopened=await start();
  assert.equal(new URL(reopened).origin,origin);
  await desktop.reload();
  await desktop.getByText("Reply to: With recent context",{exact:true}).waitFor();
  assert.equal(modelRequests.length,4,"restart recovery does not invoke a provider");
  desktop.once("dialog",dialog=>dialog.accept());
  await desktop.getByRole("button",{name:"Delete chat",exact:true}).click();
  await desktop.getByLabel("Conversation title").waitFor({state:"hidden"});
  await a.member.reload();
  await a.member.getByRole("heading",{name:"Shared workspace"}).waitFor();
  assert.equal(await a.member.getByLabel("Your conversations").getByRole("option",{name:"Alpha history",exact:true}).count(),0);
  await b.member.reload();
  await b.member.getByText("Reply to: Private beta",{exact:true}).waitFor();
  await b.member.getByRole("button",{name:"Sign out of Lauren"}).click();
  await b.member.getByRole("heading",{name:"Sign in"}).waitFor();
  assert.equal(await b.member.getByText("Reply to: Private beta",{exact:true}).count(),0);
  assert.equal(modelRequests.length,4);
  assert.deepEqual(errors,[]);
  console.log("PASS: two members share model/profile, not transcripts; browser CRUD, mobile + desktop, owner isolation, opt-in context, zero inference on reopen/restart, and logout.");
}
run().catch(e=>{console.error(e);process.exitCode=1;}).finally(async()=>{
  await browser?.close();
  await stop();
  if(fixture.listening) fixture.close();
  fs.rmSync(root,{recursive:true,force:true});
});
