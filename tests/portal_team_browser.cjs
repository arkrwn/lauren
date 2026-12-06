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

const root=fs.mkdtempSync(path.join(os.tmpdir(),"lauren-team-qa-"));
const env={...process.env,LAUREN_HOME:path.join(root,"state")};
const args=["setup","--port","0"];
let child,browser;
let modelCalls=0;
const fixture=http.createServer((req,res)=>{
  res.setHeader("Content-Type","application/json");
  if(req.url==="/v1/models"&&req.method==="GET") {res.end('{"data":[{"id":"test-model"}]}');return;}
  if(req.url!=="/v1/chat/completions"||req.method!=="POST"){res.writeHead(404);res.end("{}");return;}
  let body="";req.on("data",buf=>body+=buf);req.on("end",()=>{
    const input=JSON.parse(body);
    assert.equal(input.model,"test-model");
    assert.equal(input.messages.at(-1).content,"Member fixture turn");
    assert.equal(input.messages[0].content,"Be a helpful workspace assistant. Answer only the current user's message.");
    assert.equal(input.messages.length,2);
    modelCalls++;res.end('{"choices":[{"message":{"content":"Verified model reply"}}]}');
  });
});
const step=()=>Math.floor(Date.now()/30_000);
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
async function signIn(page,username,password,code="") {
  const form=page.locator("#owner-form");
  await form.getByLabel("Username").fill(username);
  await form.getByLabel("Password",{exact:true}).fill(password);
  if(code) await form.locator("input[name=code]").fill(code);
  const [reply]=await Promise.all([page.waitForResponse(r=>new URL(r.url()).pathname==="/api/account/login"),form.getByRole("button",{name:"Sign in",exact:true}).click()]);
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
  const context=await browser.newContext({ignoreHTTPSErrors:true,viewport:{width:1340,height:920}});
  const owner=await context.newPage(), errors=[];
  owner.on("pageerror",e=>errors.push(e.message));
  await owner.goto(claim);
  const ownerForm=owner.locator("#owner-form");
  const ownerPassword=fresh();
  await ownerForm.getByLabel("Username").fill("owner.fixture");
  await ownerForm.getByLabel("Password",{exact:true}).fill(ownerPassword);
  await ownerForm.getByLabel("Confirm password").fill(ownerPassword);
  await ownerForm.getByRole("button",{name:"Register owner"}).click();
  await owner.getByRole("heading",{name:"Protect your account"}).waitFor();
  assert.equal((await call(owner,"profiles")).status,401);
  assert.equal((await call(owner,"team/admin",{op:"list"})).status,403);
  await owner.locator("#team-totp").getByLabel("Owner password").fill(ownerPassword);
  await owner.locator("#team-totp-submit").click();
  const seedField=owner.locator("#team-seed");
  await seedField.waitFor();
  const ownerSeed=await seedField.textContent();
  assert.match(ownerSeed,/^[A-Z2-7]{32}$/);
  await owner.locator("#team-totp").getByLabel("Authenticator code").fill(otp(ownerSeed,step()-1));
  const [confirmed]=await Promise.all([
    owner.waitForResponse(r=>new URL(r.url()).pathname==="/api/account/totp/confirm"),
    owner.locator("#team-totp-submit").click()
  ]);
  assert.equal(confirmed.status(),200);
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
  await owner.goto(origin+"/#account");
  const group=owner.locator("#team-group");
  await group.getByLabel("Group name").fill("chat");
  await group.getByLabel("Shared profile").selectOption("personal");
  await group.getByLabel("Chat with this profile's model").check();
  await group.getByRole("button",{name:"Save group"}).click();
  const invite=owner.locator("#team-invite");
  await invite.getByLabel("Group",{exact:true}).selectOption("chat");
  await invite.getByLabel("Username").fill("invite.fixture");
  await invite.getByRole("button",{name:"Create user and password"}).click();
  const passwordBox=owner.locator("#team-invite-password");
  await passwordBox.waitFor();
  const temp=(await passwordBox.textContent()).split(": ")[1];
  assert.match(temp,/^[A-Za-z0-9_-]{32}$/);
  await owner.locator("#team-invite-clear").click();
  assert.equal(await passwordBox.textContent(),"");
  const memberCtx=await browser.newContext({ignoreHTTPSErrors:true,viewport:{width:390,height:844}});
  const member=await memberCtx.newPage();
  member.on("pageerror",e=>errors.push(e.message));
  await member.goto(origin+"/");
  assert.equal(await signIn(member,"invite.fixture",temp),200);
  await member.getByRole("heading",{name:"Choose your password"}).waitFor();
  assert.equal((await call(member,"team/workspace",{op:"chat",prompt:"Not enrolled"})).status,403);
  assert.equal(modelCalls,0);
  const memberPassword=fresh();
  await member.locator("#team-change").getByLabel("New password",{exact:true}).fill(memberPassword);
  await member.locator("#team-change").getByLabel("Confirm new password").fill(memberPassword);
  await member.locator("#team-change").getByRole("button",{name:"Set password"}).click();
  await member.getByRole("heading",{name:"Protect your account"}).waitFor();
  assert.equal((await call(member,"team/workspace",{op:"chat",prompt:"Still not enrolled"})).status,403);
  await member.locator("#team-totp-submit").click();
  await member.locator("#team-seed").waitFor();
  const memberSeed=await member.locator("#team-seed").textContent();
  await member.locator("#team-totp").getByLabel("Authenticator code").fill(otp(memberSeed,step()-1));
  await member.locator("#team-totp-submit").click();
  await member.getByRole("heading",{name:"Shared workspace"}).waitFor();
  assert.equal(await member.locator("#team-knowledge").isVisible(),false);
  await member.locator("#team-chat").getByLabel("Message").fill("Member fixture turn");
  await member.locator("#team-chat").getByRole("button",{name:"Send"}).click();
  await member.getByText("Verified model reply",{exact:true}).waitFor();
  assert.equal(modelCalls,1);
  assert.equal((await call(member,"team/admin",{op:"list"})).status,403);
  assert.equal((await call(member,"profiles")).status,401);
  assert.equal((await call(member,"team/workspace",{op:"search",query:"not shared"})).status,403);
  assert.equal((await call(member,"account/totp/disable",{current:memberPassword,code:otp(memberSeed,step())})).status,401);
  await member.locator("#team-signout").click();
  await member.getByRole("heading",{name:"Sign in"}).waitFor();
  assert.equal(await signIn(member,"invite.fixture",temp),401);
  assert.equal(await signIn(member,"invite.fixture",memberPassword),401);
  assert.equal(await signIn(member,"invite.fixture",memberPassword,otp(memberSeed,step())),200);
  await member.getByRole("heading",{name:"Shared workspace"}).waitFor();
  await owner.goto(origin+"/#account");
  await owner.locator("#team-users").getByText(/invite.fixture/).waitFor();
  owner.once("dialog", dialog=>dialog.accept());
  await owner.locator("#team-users").getByRole("button",{name:"Disable user"}).click();
  await owner.locator("#team-users").getByRole("button",{name:"Enable user"}).waitFor();
  assert.equal((await call(member,"team/workspace",{op:"chat",prompt:"Revoked"})).status,403);
  await stop();
  const reopened=await start();
  assert.equal(reopened.includes("#claim="),false);
  const after=await context.newPage();
  await after.goto(reopened);
  assert.equal((await call(after,"account/status")).data.registration_open,false);
  assert.deepEqual(errors,[]);
  console.log("PASS: fresh browser owner claim, mandatory owner TOTP, model setup, groups, temporary user password rotation, MFA, login/logout, scoped model response, privilege separation, revocation and restart.");
}
run().catch(e=>{console.error(e);process.exitCode=1;}).finally(async()=>{
  await browser?.close();
  await stop();
  if(fixture.listening) fixture.close();
  fs.rmSync(root,{recursive:true,force:true});
});
