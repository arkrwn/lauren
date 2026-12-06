"use strict";
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const http = require("node:http");
const {once} = require("node:events");
const {randomBytes} = require("node:crypto");
const {spawn} = require("node:child_process");
const {createInterface} = require("node:readline");
const {chromium} = require("playwright");

const dir = fs.mkdtempSync(path.join(os.tmpdir(),"lauren-chat-sync-"));
const state = path.join(dir,"state"), owner = path.join(dir,"owner"), key = path.join(owner,"setup");
const binary = path.resolve(process.argv[2]), code = randomBytes(32).toString("hex");
const username = "sync.fixture", password = "a synthetic browser fixture password";
const calls = [];
let browser, child;
const model = http.createServer((req,res)=>{
  let body="";
  req.setEncoding("utf8");
  req.on("data",chunk=>body+=chunk);
  req.on("end",()=>{
    if (req.url!=="/v1/chat/completions") { res.writeHead(404).end(); return; }
    const request=JSON.parse(body);
    calls.push(request);
    const prompt=request.messages.at(-1).content;
    const reply="Fixture answer to: "+prompt;
    if (request.stream) {
      res.writeHead(200,{"Content-Type":"text/event-stream"});
      res.end("data: "+JSON.stringify({choices:[{delta:{content:reply}}]})+"\n\ndata: [DONE]\n\n");
    } else {
      res.writeHead(200,{"Content-Type":"application/json"});
      res.end(JSON.stringify({choices:[{message:{content:reply}}]}));
    }
  });
});
async function start(first, port=0) {
  child=spawn(binary,["portal","--port",String(port),"--owner-accounts",owner,
    ...(first?["--owner-bootstrap-key",key]:[])],{
    env:{...process.env,LAUREN_HOME:state,LAUREN_FIXTURE_KEY:"not-a-real-key",NO_PROXY:"127.0.0.1"},
    stdio:["ignore","pipe","inherit"]
  });
  return new Promise((resolve,reject)=>{
    child.once("exit",(status)=>reject(Error("Fixture portal exited: "+status)));
    createInterface({input:child.stdout}).once("line",line=>resolve(new URL(line.trim()).origin));
  });
}
async function stop() {
  if (!child || child.exitCode!==null || child.signalCode!==null) return;
  const done=once(child,"exit");
  child.kill();
  await done;
}
async function login(origin,{register=false,mobile=false}={}) {
  const context=await browser.newContext({ignoreHTTPSErrors:true,
    viewport:mobile?{width:390,height:820}:{width:1440,height:980}});
  await context.route("**/*",route=>new URL(route.request().url()).origin===origin?route.continue():route.abort());
  const p=await context.newPage();
  p.setDefaultTimeout(12000);
  await p.goto(origin+"/#chat");
  const form=p.locator("#owner-form");
  await form.getByLabel("Username").fill(username);
  await form.getByLabel("Password",{exact:true}).fill(password);
  if (register) {
    await form.getByLabel("Confirm password").fill(password);
    await form.getByLabel("Owner setup code").fill(code);
  }
  await form.getByRole("button",{name:register?"Register owner":"Sign in",exact:true}).click();
  await p.locator("body[data-account-ready=true]").waitFor();
  await p.goto(origin+"/#chat");
  await p.getByLabel("Message",{exact:true}).waitFor();
  return p;
}
async function options(page) {
  const options=page.locator("#chat-options");
  if (!await options.evaluate(node=>node.open)) await options.locator(":scope > summary").click();
  return options;
}
async function send(page,prompt) {
  await page.getByLabel("Message",{exact:true}).fill(prompt);
  await page.getByRole("button",{name:"Send message",exact:true}).click();
  await page.locator('#chat-lines li[data-role="Lauren"]').last().filter({hasText:"Fixture answer to: "+prompt}).waitFor();
}
async function openChat(page,title) {
  await (await options(page)).getByRole("button",{name:"Open synced chat",exact:true}).click();
  await page.locator("#server-chat-picker").getByRole("button",{name:title,exact:true}).click();
  await page.locator("#server-chat-feedback").filter({hasText:"Opened from the server."}).waitFor();
}
async function run() {
  model.listen(0,"127.0.0.1");
  await once(model,"listening");
  fs.mkdirSync(state,{mode:0o700});
  fs.mkdirSync(owner,{mode:0o700});
  fs.writeFileSync(key,code,{mode:0o600});
  fs.writeFileSync(path.join(state,"lauren.toml"),[
    "[providers.fixture]",'protocol="openai_compatible"',
    'base_url="http://127.0.0.1:'+model.address().port+'/v1"',
    "[profiles.personal]",'provider="fixture"','model="chat-sync-fixture"',
    'api_key_env="LAUREN_FIXTURE_KEY"','soul="Fixture assistant."',
  ].join("\n"),{mode:0o600});
  let origin=await start(true);
  const port=new URL(origin).port;
  browser=await chromium.launch({executablePath:process.env.LAUREN_TEST_CHROMIUM || undefined,
    args:["--disable-background-networking","--disable-sync"]});
  const desktop=await login(origin,{register:true});
  for(let i=1;i<=8;i++) await send(desktop,"Turn "+i+" fixture"+(i>=5 ? " "+("measurement ".repeat(90)).trim() : ""));
  const opts=await options(desktop);
  desktop.once("dialog",d=>d.accept());
  await opts.getByRole("button",{name:"Sync this chat",exact:true}).click();
  await desktop.locator("#server-chat-feedback").filter({hasText:"Saved on the server."}).waitFor();
  await desktop.getByLabel("Message",{exact:true}).fill("Unsent draft stays desktop-only");
  assert.equal(calls.length,8);
  const mobile=await login(origin,{mobile:true});
  await openChat(mobile,"Turn 1 fixture");
  assert.equal(await mobile.locator('#chat-lines li[data-role="Lauren"]').count(),8);
  assert.equal(await mobile.getByLabel("Message",{exact:true}).inputValue(),"");
  assert.equal(calls.length,8,"reading on a second device must not rebuild model context");
  await send(mobile,"Turn 9 fixture");
  await mobile.locator("#server-chat-feedback").filter({hasText:"Saved on the server."}).waitFor();
  assert.equal(calls.length,9);
  const userMessages=calls[8].messages.filter(m=>m.role==="user").map(m=>m.content);
  const historicalBytes=call=>call.messages.filter(m=>m.role!=="system").slice(0,-1)
    .reduce((total,message)=>total+Buffer.byteLength(message.content,"utf8")+16,0);
  assert(userMessages.length<=7,"includes at most six historical prompts, plus the new prompt");
  assert(!userMessages.includes("Turn 1 fixture"));
  assert(historicalBytes(calls[8])<=4096,"second device was subject to history budget");
  await send(desktop,"Desktop stale fixture");
  await desktop.locator("#server-chat-feedback").filter({hasText:"Another device changed"}).waitFor();
  assert.equal(calls.length,10,"an optimistic conflict must not re-run the model");
  await stop();
  origin=await start(false,port);
  const after=await login(origin,{mobile:true});
  await openChat(after,"Turn 1 fixture");
  assert.equal(await after.locator('#chat-lines li[data-role="Lauren"]').count(),9);
  assert((await after.locator("#chat-lines").innerText()).includes("Turn 9 fixture"));
  assert(!(await after.locator("#chat-lines").innerText()).includes("Desktop stale fixture"));
  assert.equal(calls.length,10,"restart and re-open must not make another provider request");
  await send(after,"Turn 10 fixture after restart");
  assert.equal(calls.length,11,"new turn explicitly sends once");
  assert(historicalBytes(calls[10])<=4096,"first turn after restart was subject to history budget");
  console.log("Owner chat sync: desktop/mobile browser contexts, private draft, restart, CAS conflict, and zero replay passed. Historical bytes including fixed allowances: before restart="+historicalBytes(calls[8])+", after restart="+historicalBytes(calls[10])+".");
}
run().catch(e=>{console.error(e.stack||e);process.exitCode=1;}).finally(async()=>{
  await browser?.close();
  await stop();
  model.close();
  fs.rmSync(dir,{recursive:true,force:true});
});
