"use strict";
// Disposable enrolled owner, native browser UI, no real provider or credentials.
const assert=require("node:assert/strict");
const fs=require("node:fs");
const os=require("node:os");
const path=require("node:path");
const http=require("node:http");
const {spawn,spawnSync}=require("node:child_process");
const {once}=require("node:events");
const {createInterface}=require("node:readline");
const {createHmac,randomBytes}=require("node:crypto");
const {chromium}=require("playwright");

const bin=path.resolve(process.argv[2]);
const root=fs.mkdtempSync(path.join(os.tmpdir(),"lauren-memory-review-"));
const env={...process.env,LAUREN_HOME:path.join(root,"state")};
const requests=[];
const provider=http.createServer((req,res)=>{
  if(req.url!=="/v1/chat/completions" || req.method!=="POST"){res.writeHead(404).end();return;}
  let text=""; req.on("data",data=>{text+=data;});
  req.on("end",()=>{
    requests.push(JSON.parse(text));
    res.writeHead(200,{"Content-Type":"application/json"}).end('{"choices":[{"message":{"content":"Fixture reply"}}]}');
  });
});
let child,browser;
function otp(secret) {
  const values=[], alphabet="ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
  let acc=0,bits=0;
  for(const c of secret) {
    const n=alphabet.indexOf(c);assert(n>=0);acc=(acc<<5)|n;bits+=5;
    if(bits>=8){bits-=8;values.push((acc>>bits)&255);}
  }
  const msg=Buffer.alloc(8);msg.writeBigUInt64BE(BigInt(Math.floor(Date.now()/30000)));
  const mac=createHmac("sha1",Buffer.from(values)).update(msg).digest();
  return String((mac.readUInt32BE(mac.at(-1)&15)&0x7fffffff)%1_000_000).padStart(6,"0");
}
async function run() {
  provider.listen(0,"127.0.0.1");await once(provider,"listening");
  assert.equal(spawnSync(bin,["bootstrap"],{env}).status,0);
  const cfg=path.join(env.LAUREN_HOME,"lauren.toml");
  fs.writeFileSync(cfg,fs.readFileSync(cfg,"utf8")
    .replace("https://openrouter.ai/api/v1","http://127.0.0.1:"+provider.address().port+"/v1")
    .replace(/^api_key_env.*\n/m,""));
  child=spawn(bin,["setup","--port","0"],{env,stdio:["ignore","pipe","ignore"]});
  const [claim]=await once(createInterface({input:child.stdout}),"line",{signal:AbortSignal.timeout(10000)});
  const origin=new URL(claim).origin;
  browser=await chromium.launch({executablePath:process.env.LAUREN_TEST_CHROMIUM,args:["--disable-background-networking"]});
  const context=await browser.newContext({ignoreHTTPSErrors:true,viewport:{width:1360,height:860}});
  await context.route("**/*",r=>new URL(r.request().url()).origin===origin?r.continue():r.abort());
  const page=await context.newPage(),errors=[];
  page.on("pageerror",e=>errors.push(e.message));
  await page.goto(claim);
  const password=randomBytes(20).toString("base64url"), login=page.locator("#owner-form");
  await login.getByLabel("Username").fill("memory-fixture");
  await login.getByLabel("Password",{exact:true}).fill(password);
  await login.getByLabel("Confirm password").fill(password);
  await login.getByRole("button",{name:"Register owner"}).click();
  await page.locator("#team-totp").getByLabel("Owner password").fill(password);
  await page.locator("#team-totp-submit").click();
  const seed=page.locator("#team-seed");await seed.waitFor();
  await page.locator("#team-totp").getByLabel("Authenticator code").fill(otp(await seed.textContent()));
  await page.locator("#team-totp-submit").click();
  await page.locator("body[data-account-ready=true]").waitFor();
  if(await page.locator("#quick-setup").isVisible()) await page.keyboard.press("Escape");
  // Navigate to the owner studio and then use only browser controls.
  await page.goto(origin+"/#memory");
  await page.getByRole("button",{name:"Current memory",exact:true}).click();
  await page.getByLabel("Recall and learn from local chat").check();
  await page.getByText("Add memory",{exact:true}).click();
  await page.getByLabel("Owner statement",{exact:true}).fill("I prefer warm green for fixture figures.");
  await page.getByRole("button",{name:"Save memory",exact:true}).click();
  await page.locator("#automatic-memory-list").getByText("I prefer warm green for fixture figures.",{exact:true}).waitFor();
  await page.goto(origin+"/#chat");
  await page.locator("#chat-form").getByLabel("Message",{exact:true}).fill("What color works for fixture figures?");
  await page.getByRole("button",{name:"Send message",exact:true}).click();
  await page.getByText("Memory included in this reply",{exact:true}).click();
  await page.getByText(/Owner-stated fact · Owner added in Memory settings.*warm green/).waitFor();
  assert.equal(requests.length,1);
  assert.ok(JSON.stringify(requests[0]).includes("warm green"));
  await page.getByRole("button",{name:"Review or correct memory",exact:true}).click();
  const memory=page.locator("#automatic-memory-list");
  await memory.getByRole("button",{name:"Correct",exact:true}).click();
  await memory.getByLabel("Corrected owner statement").fill("I prefer amber yellow for fixture figures.");
  await memory.getByRole("button",{name:"Save correction",exact:true}).click();
  await memory.getByText("I prefer amber yellow for fixture figures.",{exact:true}).waitFor();
  await page.getByRole("button",{name:"Undo last correction"}).click();
  await memory.getByText("I prefer warm green for fixture figures.",{exact:true}).waitFor();
  await page.goto(origin+"/#advanced");
  const workspace=page.locator("#skill-learning");
  await workspace.getByText("Learn a repeatable workflow",{exact:true}).click();
  await workspace.getByLabel("Workflow ID").fill("fixture-report");
  for (const id of ["first","second","third"]) {
    await workspace.getByLabel("Run ID").fill(id);
    await workspace.getByLabel("Run steps, one per line").fill("Read the report\nCount pending items");
    await workspace.getByRole("button",{name:"Record run"}).click();
    await workspace.locator("#skill-learning-evidence").getByText(new RegExp("^"+id)).waitFor();
  }
  await workspace.getByLabel("Positive fixture, one step per line").fill("Read the report\nCount pending items\nCheck the title");
  const negative=workspace.getByLabel("Negative fixture, one step per line");
  await negative.fill("Scan cover\nRead the report\nCount pending items");
  await workspace.getByRole("button",{name:"Evaluate fixtures"}).click();
  await workspace.getByText("Positive fixture: pass · Negative fixture: fail",{exact:true}).waitFor();
  assert.equal(await workspace.getByRole("button",{name:"Mark proposal reviewed"}).isVisible(),false);
  await negative.fill("Count pending items\nRead the report");
  await workspace.getByRole("button",{name:"Evaluate fixtures"}).click();
  await workspace.getByRole("button",{name:"Mark proposal reviewed"}).click();
  await workspace.getByText("Proposal reviewed; not enabled.",{exact:true}).waitFor();
  page.once("dialog",dial=>dial.accept());
  await workspace.getByRole("button",{name:"Reopen for review"}).click();
  await workspace.getByText(/^Reference draft/).waitFor();
  assert.equal(requests.length,1,"correct, undo, evaluate, review and rollback use zero additional inference");
  assert.deepEqual(errors,[]);
  console.log("PASS: enrolled owner sees recall provenance; correction undo, negative fixture gating and draft rollback work without inference.");
}
run().catch(e=>{console.error(e);process.exitCode=1;}).finally(async()=>{
  await browser?.close();
  if(child?.exitCode===null){child.kill();await once(child,"exit");}
  if(provider.listening) provider.close();
  fs.rmSync(root,{recursive:true,force:true});
});
