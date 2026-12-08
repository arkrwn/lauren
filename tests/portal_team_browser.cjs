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
const {chromium,firefox}=require("playwright");
const engine=process.env.LAUREN_TEST_BROWSER==="firefox" ? firefox : chromium;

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
const legacyBase=process.env.LAUREN_TEST_MAINTENANCE_VERSION==="0.0.4";
const loginResponse=r=>new URL(r.url()).pathname==="/api/account/login";
const loginForm=page=>page.locator("#owner-form");
async function signIn(page,username,password,code="",legacy=false) {
  const form=loginForm(page);
  await form.getByLabel("Username").fill(username);
  await form.getByLabel("Password",{exact:true}).fill(password);
  if(code && legacy) await form.locator("input[name=code]").fill(code);
  const [reply]=await Promise.all([page.waitForResponse(loginResponse),form.getByRole("button",{name:"Sign in",exact:true}).click()]);
  if(legacy || !code || reply.status()!==200) return reply.status();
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
  browser=await engine.launch(engine===firefox
    ? {executablePath:process.env.LAUREN_TEST_FIREFOX}
    : {executablePath:process.env.LAUREN_TEST_CHROMIUM,args:["--disable-background-networking"]});
  const context=await browser.newContext({ignoreHTTPSErrors:true,viewport:{width:1340,height:920}});
  await context.route("**/*",route=>new URL(route.request().url()).origin===origin?route.continue():route.abort());
  const owner=await context.newPage(), errors=[];
  owner.on("pageerror",e=>errors.push(e.message));
  await owner.goto(claim);
  const ownerForm=owner.locator("#owner-form");
  const ownerPassword=fresh();
  await ownerForm.getByLabel("Username").fill("owner.fixture");
  await ownerForm.getByLabel("Password",{exact:true}).fill(ownerPassword);
  await ownerForm.getByLabel("Confirm password").fill(ownerPassword);
  let ownerSeed,claimedCounter;
  if(legacyBase) {
    await ownerForm.getByRole("button",{name:"Register owner"}).click();
    await owner.getByRole("heading",{name:"Protect your account"}).waitFor();
    assert.equal((await call(owner,"profiles")).status,401);
    assert.equal((await call(owner,"team/admin",{op:"list"})).status,403);
    await owner.locator("#team-totp").getByLabel("Owner password").fill(ownerPassword);
    await owner.locator("#team-totp-submit").click();
    const seedField=owner.locator("#team-seed");
    await seedField.waitFor();
    ownerSeed=await seedField.textContent();
    assert.match(ownerSeed,/^[A-Z2-7]{32}$/);
    claimedCounter=step();
    await owner.locator("#team-totp").getByLabel("Authenticator code").fill(otp(ownerSeed,claimedCounter));
    const [confirmed]=await Promise.all([
      owner.waitForResponse(r=>new URL(r.url()).pathname==="/api/account/totp/confirm"),
      owner.locator("#team-totp-submit").click()
    ]);
    assert.equal(confirmed.status(),200);
  } else {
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
    ownerSeed=await seedField.textContent();
    assert.match(ownerSeed,/^[A-Z2-7]{32}$/);
    await owner.locator("#account-totp-qr").waitFor();
    claimedCounter=await previousStep();
    await mfa.getByLabel("Current password").fill(ownerPassword);
    await mfa.getByLabel("Authenticator code",{exact:true}).fill(otp(ownerSeed,claimedCounter));
    await mfa.getByRole("button",{name:"Verify and enable"}).click();
    await owner.getByText("Authenticator enabled.",{exact:false}).waitFor();
  }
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
  await owner.goto(origin+"/#memory");
  await owner.getByRole("button",{name:"Knowledge",exact:true}).click();
  for (const [name,body] of [["team-handbook.md","Orion team handbook: shared onboarding."],["team-private.md","Orion private draft: personal notes."]]) {
    await owner.getByRole("button",{name:"New document",exact:true}).click();
    await owner.getByLabel("Import Markdown or text").setInputFiles({name,mimeType:"text/markdown",buffer:Buffer.from(body)});
    await owner.locator("#studio-doc-status").getByText("File loaded",{exact:false}).waitFor();
    await owner.getByRole("button",{name:"Save and index",exact:true}).click();
    await owner.locator("#studio-doc-status").getByText("Document saved and indexed",{exact:false}).waitFor();
  }
  await owner.goto(origin+(legacyBase?"/#account":"/#users-groups"));
  if(process.env.LAUREN_TEST_AUDIT_FAILURE==="1"){
    const dir=process.env.LAUREN_AUDIT_DIR;
    assert.match(dir,/^.*lauren-audit-browser-[^/]+$/);
    const events=path.join(dir,"events.jsonl"), saved=path.join(dir,"events.previous");
    fs.renameSync(events,saved);
    fs.mkdirSync(events,{mode:0o700});
    try {
      const blocked=await call(owner,"team/admin",{op:"save_group",name:"blocked-fixture",profile:"personal",chat:true,knowledge:false});
      assert.equal(blocked.status,503,"protected mutation must fail when the spool is unavailable");
    } finally {
      fs.rmdirSync(events);
      fs.renameSync(saved,events);
    }
    const current=await call(owner,"team/admin",{op:"list"});
    assert.equal(current.status,200);
    assert.ok(!current.data.groups.some(g=>g.name==="blocked-fixture"));
  }
  if(!legacyBase) await owner.locator("#team-add-group").click();
  const group=owner.locator("#team-group");
  await group.getByLabel("Group name").fill("chat");
  await group.getByLabel("Shared profile").selectOption("personal");
  await group.getByLabel("Chat with this profile's model").check();
  await group.getByLabel("Search only selected knowledge sources").check();
  await group.getByLabel("Shared source paths").fill("/portal/team-handbook.md");
  await group.getByLabel("Text statistics",{exact:true}).check();
  await group.getByLabel("Format JSON",{exact:true}).check();
  await group.getByRole("button",{name:"Save group"}).click();
  if(!legacyBase) await owner.locator("#team-invite-editor summary").click();
  const invite=owner.locator("#team-invite");
  await invite.locator('select[name="group"]').selectOption("chat");
  await invite.getByLabel("Username").fill("invite.fixture");
  await invite.getByRole("button",{name:"Create user and password"}).click();
  const passwordBox=owner.locator("#team-invite-password");
  await passwordBox.waitFor();
  const temp=(await passwordBox.textContent()).split(": ")[1];
  assert.match(temp,/^[A-Za-z0-9_-]{32}$/);
  await owner.locator("#team-invite-clear").click();
  assert.equal(await passwordBox.textContent(),"");
  const row=owner.locator(legacyBase?"#team-users li":"#team-users tr").filter({hasText:"invite.fixture"});
  if(!legacyBase) await row.locator("summary").click();
  await row.getByLabel("Block Format JSON",{exact:true}).check();
  owner.once("dialog",dialog=>dialog.accept());
  const [restricted]=await Promise.all([
    owner.waitForResponse(r=>new URL(r.url()).pathname==="/api/team/admin" && r.request().postDataJSON().op==="restrict_tools"),
    row.getByRole("button",{name:"Save tool restrictions"}).click(),
  ]);
  assert.equal(restricted.status(),200);
  const memberCtx=await browser.newContext({ignoreHTTPSErrors:true,viewport:{width:390,height:844}});
  await memberCtx.route("**/*",route=>new URL(route.request().url()).origin===origin?route.continue():route.abort());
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
  await member.locator("#team-totp").getByLabel("Authenticator code").fill(otp(memberSeed,await previousStep()));
  await member.locator("#team-totp-submit").click();
  await member.getByRole("heading",{name:"Shared workspace"}).waitFor();
  const shared=member.locator("#team-knowledge");
  await shared.getByLabel("Search shared knowledge").fill("Orion");
  await shared.getByRole("button",{name:"Search"}).click();
  await shared.getByText("Orion team handbook: shared onboarding.",{exact:true}).waitFor();
  assert.equal(await shared.getByText("Orion private draft: personal notes.",{exact:true}).count(),0);
  assert.equal(await shared.locator("li").count(),1);
  const tool=member.locator("#team-tools");
  assert.deepEqual(await tool.locator("option").allTextContents(),["Text statistics"]);
  await tool.getByLabel("Tool input").fill("two words");
  await tool.getByRole("button",{name:"Run tool"}).click();
  await tool.getByText(/"words": 2/).waitFor();
  assert.equal(modelCalls,0,"search and local tools do not call the provider");
  assert.equal((await call(member,"team/workspace",{op:"tool",tool:"format_json",input:"{}"})).status,403);
  await member.locator("#team-chat").getByLabel("Message",{exact:true}).fill("Member fixture turn");
  await member.locator("#team-chat").getByRole("button",{name:"Send"}).click();
  await member.getByText("Verified model reply",{exact:true}).waitFor();
  assert.equal(modelCalls,1);
  assert.equal((await call(member,"team/admin",{op:"list"})).status,403);
  if(process.env.LAUREN_TEST_AUDIT_FAILURE==="1"){
    assert.equal((await call(member,"team/admin",{
      op:"save_group",name:"blocked-member",profile:"personal",chat:true,knowledge:false
    })).status,403);
  }
  assert.equal((await call(member,"profiles")).status,401);
  const hidden=await call(member,"team/workspace",{op:"search",query:"private draft"});
  assert.equal(hidden.status,200);
  assert.deepEqual(hidden.data.results,[]);
  assert.equal((await call(member,"account/totp/disable",{current:memberPassword,code:otp(memberSeed,step())})).status,401);
  await member.locator("#team-signout").click();
  await member.getByRole("heading",{name:"Sign in"}).waitFor();
  assert.equal(await signIn(member,"invite.fixture",temp),401);
  if(legacyBase){
    assert.equal(await signIn(member,"invite.fixture",memberPassword),401);
    assert.equal(await signIn(member,"invite.fixture",memberPassword,otp(memberSeed,step()),true),200);
  }else{
    assert.equal(await signIn(member,"invite.fixture",memberPassword),200);
    await member.getByRole("heading",{name:"Verify your sign-in"}).waitFor();
    assert.equal((await call(member,"account/status")).data.authenticated,false);
    assert.equal((await call(member,"team/workspace",{op:"chat",prompt:"Not yet verified"})).status,401);
    assert.equal(modelCalls,1,"an incomplete sign-in must not invoke the model");
    assert.equal(await verifyCode(member,otp(memberSeed,step())),200);
  }
  await member.getByRole("heading",{name:"Shared workspace"}).waitFor();
  await owner.goto(origin+(legacyBase?"/#account":"/#users-groups"));
  await row.waitFor();
  if(!legacyBase && !await row.locator("details").evaluate(el=>el.open)) await row.locator("summary").click();
  owner.once("dialog", dialog=>dialog.accept());
  await owner.locator("#team-users").getByRole("button",{name:"Disable user"}).click();
  await owner.locator("#team-users").getByRole("button",{name:"Enable user",includeHidden:true}).waitFor({state:"attached"});
  assert.equal((await call(member,"team/workspace",{op:"chat",prompt:"Revoked"})).status,403);
  assert.equal((await call(member,"team/workspace",{op:"tool",tool:"text_stats",input:"just words"})).status,403);
  await stop();
  const maintenance=process.env.LAUREN_TEST_MAINTENANCE_TOOL;
  if (maintenance) {
    const instance=process.env.LAUREN_TEST_MAINTENANCE_ROOT;
    assert.equal(path.basename(instance),"site");
    assert.match(path.basename(path.dirname(instance)),/^lauren-maintenance-browser\.[A-Za-z0-9]+$/);
    assert.equal(fs.realpathSync(instance),instance);
    const {execFileSync}=require("node:child_process");
    const run=args=>execFileSync(maintenance,["--root",instance,...args],{encoding:"utf8"});
    const next=process.env.LAUREN_TEST_MAINTENANCE_NEXT_ARCHIVE;
    let snapshot;
    if(next){
      const nextVersion=process.env.LAUREN_TEST_MAINTENANCE_NEXT_VERSION;
      const exact=process.env.LAUREN_TEST_MAINTENANCE_NEXT_SHA;
      const upgrade=["upgrade","--archive",next,"--version",nextVersion,"--sha256",exact];
      run(upgrade);
      snapshot=run([...upgrade,"--apply"]).match(/snapshot-[0-9a-f]{32}/)[0];
      assert.ok(run(["inspect"]).includes("Installed: Lauren "+nextVersion));
      const upgraded=await start();
      assert.ok(!upgraded.includes("#claim="));
      const cleanUpgrade=await browser.newContext({ignoreHTTPSErrors:true,viewport:{width:390,height:844}});
      const upgradeOwner=await cleanUpgrade.newPage();
      await upgradeOwner.goto(upgraded);
      const now=Math.max(claimedCounter+1,step());
      assert.equal(await signIn(upgradeOwner,"owner.fixture",ownerPassword,otp(ownerSeed,now)),200);
      await upgradeOwner.locator("body[data-account-ready=true]").waitFor();
      const groups=await call(upgradeOwner,"team/admin",{op:"list"});
      assert.equal(groups.status,200);
      assert.ok(groups.data.groups.some(g=>g.name==="chat"));
      assert.ok(groups.data.members.some(m=>m.username==="invite.fixture"&&!m.enabled));
      await cleanUpgrade.close();
      await stop();
      console.log("PASS: verified upgrade to the exact candidate, original owner MFA, group and member state preserved.");
    }else{
      snapshot=run(["backup","--apply"]).match(/snapshot-[0-9a-f]{32}/)[0];
    }
    assert.match(run(["verify",snapshot]),/[1-9][0-9]* SQLite databases/);
    const db=path.join(instance,"state.accounts","owners.sqlite3");
    const original=next?null:fs.readFileSync(db);
    // This is the newly created, disposable owner fixture started by the guard.
    fs.writeFileSync(db,Buffer.from("simulated failed post-upgrade account database"));
    assert.ok(run(["rollback",snapshot,"--apply"]).includes("Restored: Lauren "+process.env.LAUREN_TEST_MAINTENANCE_VERSION+"."));
    if(original) assert.deepEqual(fs.readFileSync(db),original);
  }
  const reopened=await start();
  assert.equal(reopened.includes("#claim="),false);
  // --port 0 chooses a new origin on restart; keep browser traffic restricted
  // to the HTTPS loopback endpoint printed by this freshly spawned process.
  const reopenedUrl=new URL(reopened);
  assert.equal(reopenedUrl.protocol,"https:");
  assert.equal(reopenedUrl.hostname,"127.0.0.1");
  assert.ok(reopenedUrl.port && !reopenedUrl.username && !reopenedUrl.password);
  const reopenedOrigin=reopenedUrl.origin;
  const restartedContext=await browser.newContext({ignoreHTTPSErrors:true,viewport:{width:1340,height:920}});
  await restartedContext.route("**/*",route=>new URL(route.request().url()).origin===reopenedOrigin?route.continue():route.abort());
  const after=await restartedContext.newPage();
  after.on("pageerror",e=>errors.push(e.message));
  await after.goto(reopened);
  assert.equal((await call(after,"account/status")).data.registration_open,false);
  if (maintenance) {
    const freshContext=await browser.newContext({ignoreHTTPSErrors:true,viewport:{width:390,height:844}});
    const freshOwner=await freshContext.newPage();
    await freshOwner.goto(reopened);
    await freshOwner.getByRole("heading",{name:"Sign in"}).waitFor();
    const freshCounter=Math.max(claimedCounter+1,step());
    assert.equal(await signIn(freshOwner,"owner.fixture",ownerPassword,otp(ownerSeed,freshCounter),legacyBase),200);
    await freshOwner.locator("body[data-account-ready=true]").waitFor();
    console.log("PASS: guarded release package, verified backup, atomic rollback, and fresh owner MFA sign-in.");
    await freshContext.close();
  }
  assert.deepEqual(errors,[]);
  console.log("PASS: fresh browser owner claim, owner TOTP and mandatory invited-user MFA, model setup, groups, temporary user password rotation, MFA, login/logout, scoped model response, privilege separation, revocation and restart.");
}
run().catch(e=>{console.error(e);process.exitCode=1;}).finally(async()=>{
  await browser?.close();
  await stop();
  if(fixture.listening) fixture.close();
  fs.rmSync(root,{recursive:true,force:true});
});
