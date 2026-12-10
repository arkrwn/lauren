"use strict";
const assert=require("node:assert/strict");
const fs=require("node:fs");
const os=require("node:os");
const path=require("node:path");
const {spawn}=require("node:child_process");
const {once}=require("node:events");
const {createInterface}=require("node:readline");
const {randomBytes,createHmac}=require("node:crypto");
const {chromium}=require("playwright");
const root=fs.mkdtempSync(path.join(os.tmpdir(),"lauren-v006-"));
const place=(...parts)=>path.join(root,...parts);
for(const directory of ["files","files/personal","home"])fs.mkdirSync(place(directory),{mode:0o700});
fs.writeFileSync(place("files/personal/readme.txt"),"Fixture document from the allowed workspace.",{mode:0o600});
fs.writeFileSync(place("files/personal/.env"),"should not load",{mode:0o600});
fs.symlinkSync(place("home"),place("files/personal/private-link"));
const env={...process.env,LAUREN_HOME:place("state"),HOME:place("home"),LAUREN_FILES_ROOT:place("files")};
const password=randomBytes(24).toString("base64url"), title="Fixture private note", markdown="Private fixture body never stored in plaintext.";
let child,browser;
const binary=path.resolve(process.argv[2]);
async function request(page,route,body) {
  return page.evaluate(async({route,body})=>{
    const r=await fetch("/api/"+route,{method:"POST",headers:{"Content-Type":"application/json"},body:JSON.stringify(body)});
    return {status:r.status,value:await r.json(),cache:r.headers.get("Cache-Control")};
  },{route,body});
}
function totp(seed) {
  let bits=0,value=0;
  const bytes=[],alphabet="ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
  for(const c of seed){
    value=(value<<5)|alphabet.indexOf(c);bits+=5;
    if(bits>=8){bits-=8;bytes.push((value>>bits)&255);}
  }
  const counter=Buffer.alloc(8);counter.writeBigUInt64BE(BigInt(Math.floor(Date.now()/30_000)));
  const hash=createHmac("sha1",Buffer.from(bytes)).update(counter).digest();
  return String((hash.readUInt32BE(hash.at(-1)&15)&0x7fffffff)%1_000_000).padStart(6,"0");
}
async function run() {
  child=spawn(binary,["setup","--port","0"],{env,stdio:["ignore","pipe","inherit"]});
  const [claim]=await once(createInterface({input:child.stdout}),"line",{signal:AbortSignal.timeout(12000)});
  const origin=new URL(claim.trim()).origin;
  const base={name:"personal"};
  browser=await chromium.launch({executablePath:process.env.LAUREN_TEST_CHROMIUM,args:["--disable-background-networking"]});
  const ctx=await browser.newContext({ignoreHTTPSErrors:true,viewport:process.env.LAUREN_QA_MOBILE ? {width:390,height:844} : {width:920,height:900}});
  await ctx.route("**/*",r=>new URL(r.request().url()).origin===origin?r.continue():r.abort());
  const page=await ctx.newPage(),errors=[];
  page.on("pageerror",e=>errors.push(e.message));
  await page.goto(claim.trim());
  assert.equal((await request(page,"workspace/notes",{...base,op:"list"})).status,401);
  assert.equal((await request(page,"workspace/files",{...base,op:"list"})).status,401);
  assert.notEqual((await request(page,"workspace/terminal/status",{})).status,200);
  const form=page.locator("#owner-form");
  await form.getByLabel("Username").fill("workspace.owner");
  await form.getByLabel("Password",{exact:true}).fill(password);
  await form.getByLabel("Confirm password").fill(password);
  await form.getByRole("button",{name:"Register owner"}).click();
  await page.waitForURL("**/login");
  const signIn=async()=>{
    await form.getByLabel("Username").fill("workspace.owner");
    await form.getByLabel("Password",{exact:true}).fill(password);
    await form.getByRole("button",{name:"Sign in",exact:true}).click();
    await page.locator("body[data-account-ready=true]").waitFor();
  };
  await signIn();
  const dock=page.locator("#sections");
  await dock.getByRole("button",{name:"Tasks",exact:true}).click();
  await page.getByRole("region",{name:"Task summary"}).waitFor();
  await page.locator("#task-workspace").getByText("No jobs yet.",{exact:true}).waitFor();
  assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
  await dock.getByRole("button",{name:"Notes",exact:true}).click();
  let notes=page.locator("#owner-notes");
  await notes.getByRole("button",{name:"New note"}).click();
  await notes.getByLabel("Title").fill(title);
  await notes.getByLabel("Markdown").fill(markdown);
  await notes.getByRole("button",{name:"Save note"}).click();
  await notes.getByText("Note saved.",{exact:true}).waitFor();
  const listed=await request(page,"workspace/notes",{...base,op:"list"});
  assert.equal(listed.status,200);
  assert.equal(listed.cache,"no-store");
  const [note]=listed.value.notes;
  assert.equal(note.title,title);
  const backlink=await request(page,"workspace/notes",{...base,op:"create",
    title:"Fixture note with backlink",markdown:"See [["+title+"]]."});
  assert.equal(backlink.status,200);
  const linking=await request(page,"workspace/notes",{...base,op:"get",id:note.id});
  assert.deepEqual(linking.value.backlinks.map(n=>n.id),[backlink.value.id]);
  const db=fs.readFileSync(place("state/private-notes/notes.sqlite3"));
  assert.ok(!db.includes(title));assert.ok(!db.includes(markdown));
  const stale=await request(page,"workspace/notes",{...base,op:"update",id:note.id,revision:0,title,markdown:"stale"});
  assert.notEqual(stale.status,200);
  await page.reload();
  await notes.getByRole("button",{name:title,exact:true}).click();
  await notes.getByLabel("Markdown").waitFor();
  assert.equal(await notes.getByLabel("Markdown").inputValue(),markdown);
  await notes.getByRole("button",{name:"Preview",exact:true}).click();
  await notes.getByText(markdown,{exact:true}).waitFor();
  await dock.getByRole("button",{name:"Files",exact:true}).click();
  const files=page.locator("#owner-files");
  await files.getByRole("button",{name:"readme.txt",exact:true}).click();
  await files.getByText("Fixture document from the allowed workspace.").waitFor();
  assert.equal(await files.getByText(".env",{exact:true}).count(),0);
  assert.equal(await files.getByText("private-link",{exact:true}).count(),0);
  assert.notEqual((await request(page,"workspace/files",{...base,op:"preview",path:"../readme.txt"})).status,200);
  await page.goto(origin+"/#memory");
  await page.getByRole("button",{name:"Knowledge",exact:true}).click();
  const knowledgeName="fixture-kb.md", knowledgeText="Knowledge copy is optional.";
  await page.getByRole("button",{name:"New document",exact:true}).click();
  await page.getByLabel("Import Markdown or text").setInputFiles({name:knowledgeName,mimeType:"text/markdown",buffer:Buffer.from(knowledgeText)});
  await page.getByRole("button",{name:"Save and index",exact:true}).click();
  await page.getByText("Document saved and indexed.",{exact:true}).waitFor();
  const row=page.locator("#studio-doc-list li").filter({hasText:knowledgeName});
  await row.getByRole("button",{name:"Open",exact:true}).click();
  page.once("dialog",d=>d.accept());
  await page.getByRole("button",{name:"Copy into Notes",exact:true}).click();
  await notes.getByRole("button",{name:knowledgeName,exact:true}).click();
  await notes.getByLabel("Markdown").waitFor();
  assert.equal(await notes.getByLabel("Markdown").inputValue(),knowledgeText);
  await notes.getByText("Copied from /portal/"+knowledgeName,{exact:true}).waitFor();
  await page.locator("#owner-logout").click();
  await page.waitForURL("**/login");
  assert.equal((await request(page,"workspace/notes",{...base,op:"get",id:note.id})).status,401);
  assert.equal(await page.getByText(markdown,{exact:true}).count(),0);
  await signIn();
  await dock.getByRole("button",{name:"Notes",exact:true}).click();
  await notes.getByRole("button",{name:title,exact:true}).click();
  await notes.getByLabel("Markdown").waitFor();
  assert.equal(await notes.getByLabel("Markdown").inputValue(),markdown);
  const admin=body=>request(page,"team/admin",body);
  const factor=await request(page,"account/totp/begin",{current:password});
  assert.equal(factor.status,200);
  assert.equal((await request(page,"account/totp/confirm",{current:password,code:totp(factor.value.secret)})).status,200);
  assert.equal((await admin({op:"save_group",name:"fixture",profile:"personal",chat:false,knowledge:false})).status,200);
  assert.equal((await admin({op:"save_workspace",group:"fixture",allowed:["notes","files","tasks"]})).status,200);
  const invite=await admin({op:"invite",username:"fixture.member",group:"fixture"});
  assert.equal(invite.status,200);
  const memberCtx=await browser.newContext({ignoreHTTPSErrors:true,viewport:{width:390,height:840}});
  const member=await memberCtx.newPage();
  await member.goto(origin+"/login");
  const action=(route,body)=>request(member,route,body);
  const list=()=>action("workspace/notes",{...base,op:"list"});
  assert.equal((await action("account/login",{username:"fixture.member",password:invite.value.temporary_password})).status,200);
  assert.equal((await list()).status,403);
  assert.equal((await action("team/enroll",{op:"change",password:randomBytes(24).toString("base64url")})).status,200);
  assert.equal((await list()).status,403);
  const memberFactor=await action("team/enroll",{op:"begin_mfa"});
  assert.equal(memberFactor.status,200);
  assert.equal((await action("team/enroll",{op:"confirm_mfa",code:totp(memberFactor.value.secret)})).status,200);
  assert.deepEqual((await list()).value.notes,[]);
  assert.equal((await action("workspace/notes",{...base,op:"get",id:note.id})).status,404);
  assert.equal((await action("workspace/notes",{name:"elsewhere",op:"list"})).status,403);
  assert.equal((await action("workspace/notes",{...base,op:"copy_knowledge",title:knowledgeName,revision:"fixture"})).status,403);
  assert.equal((await action("workspace/files",{...base,op:"list"})).status,200);
  assert.notEqual((await action("workspace/terminal/status",{})).status,200);
  const memberTask=await action("workspace/tasks",{...base,op:"create",
    title:"Member private task",instructions:"Synthetic work item."});
  assert.equal(memberTask.status,200);
  assert.equal(memberTask.value.task.phase,"pending");
  assert.equal((await request(page,"workspace/tasks",{...base,op:"open",id:memberTask.value.id})).status,404);
  assert.equal((await action("workspace/tasks",{name:"elsewhere",op:"list"})).status,403);
  const refused=await action("workspace/tasks",{...base,op:"run",id:memberTask.value.id,
    revision:memberTask.value.revision});
  assert.equal(refused.status,403);
  assert.equal((await action("workspace/tasks",{...base,op:"open",id:memberTask.value.id})).value.task.phase,"pending");
  assert.equal((await action("workspace/tasks",{...base,op:"edit",id:memberTask.value.id,
    title:"Stale edit",instructions:"Must not replace the original.",
    revision:memberTask.value.revision+1})).status,409);
  const taskBytes=fs.readFileSync(place("state/private-member-tasks/notes.sqlite3"));
  assert.ok(!taskBytes.includes("Member private task"));
  const memberNote=await action("workspace/notes",{...base,op:"create",title:"Member private note",markdown:"Private."});
  assert.equal(memberNote.status,200);
  assert.equal((await request(page,"workspace/notes",{...base,op:"get",id:memberNote.value.id})).status,404);
  assert.equal((await admin({op:"restrict_workspace",username:"fixture.member",denied:["notes","tasks"]})).status,200);
  assert.equal((await list()).status,403);
  assert.equal((await action("workspace/tasks",{...base,op:"list"})).status,403);
  await memberCtx.close();
  assert.deepEqual(errors,[]);
  console.log("PASS: invited member MFA and RBAC, account/profile isolation, immediate revocation, and no member access to Knowledge import.");
  console.log("PASS: protected Notes, encrypted SQLite, stale update denied, private File Explorer, explicit Knowledge copy, logout and reopening without a passphrase.");
}
run().catch(e=>{console.error(e);process.exitCode=1;}).finally(async()=>{
  await browser?.close();
  if(child && child.exitCode===null){const done=once(child,"exit");child.kill();await done;}
  fs.rmSync(root,{recursive:true,force:true});
});
