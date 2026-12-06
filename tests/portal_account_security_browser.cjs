"use strict";

// Disposable loopback-only account fixture. Never use a real password manager or owner data.
const assert=require("node:assert/strict");
const fs=require("node:fs");
const os=require("node:os");
const path=require("node:path");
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
const child=spawn(path.resolve(process.argv[2]),["setup","--port","0","--cert",cert,"--key",key,
  "--owner-accounts",dir,"--owner-bootstrap-key",codeFile,"--owner-totp-key",mfaFile,"--owner-passkeys"],{
  env:{...process.env,LAUREN_HOME:path.join(root,"state")},stdio:["ignore","pipe","inherit"],
});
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
  const origin=await new Promise((resolve,reject)=>{
    const lines=createInterface({input:child.stdout});
    lines.once("line",line=>resolve(new URL(line.trim()).origin));
    child.once("exit",()=>reject(Error("Account fixture did not start.")));
  });
  assert(origin.startsWith("https://localhost:"));
  browser=await chromium.launch({executablePath:process.env.LAUREN_TEST_CHROMIUM,args:["--disable-background-networking"]});
  const context=await browser.newContext({ignoreHTTPSErrors:true,viewport:{width:900,height:960}});
  await context.route("**/*",request=>new URL(request.request().url()).origin===origin?request.continue():request.abort());
  const page=await context.newPage(), errors=[];
  page.on("pageerror",error=>errors.push(error.message));
  const cdp=await context.newCDPSession(page);
  await cdp.send("WebAuthn.enable");
  await cdp.send("WebAuthn.addVirtualAuthenticator",{options:{protocol:"ctap2",transport:"internal",
    hasResidentKey:true,hasUserVerification:true,isUserVerified:true,automaticPresenceSimulation:true}});
  const ready=async()=>{ await page.locator("body[data-account-ready=true]").waitFor({timeout:8000}); };
  await page.goto(origin+"/register");
  const form=page.locator("#owner-form");
  await form.getByLabel("Username").fill("fixture.owner");
  await form.getByLabel("Password",{exact:true}).fill(firstPassword);
  await form.getByLabel("Confirm password").fill(firstPassword);
  await form.getByLabel("Owner setup code").fill(code);
  await form.getByRole("button",{name:"Register owner"}).click();
  await ready();
  if(await page.locator("#quick-setup").isVisible()) await page.keyboard.press("Escape");

  const gotoAccount=async()=>{ await page.goto(origin+"/#account"); await ready(); };
  await gotoAccount();
  const passwordForm=page.locator("#account-password-form");
  await passwordForm.getByLabel("Current password").fill(firstPassword);
  await passwordForm.getByLabel("New password",{exact:true}).fill(password);
  await passwordForm.getByLabel("Confirm new password").fill(password);
  await passwordForm.getByRole("button",{name:"Change password"}).click();
  await page.getByText("Password changed.",{exact:false}).waitFor();

  const mfa=page.locator("#account-totp-form");
  await mfa.getByLabel("Current password").fill(password);
  await mfa.getByRole("button",{name:"Set up authenticator"}).click();
  const setup=page.locator("#account-totp-seed");
  await setup.waitFor();
  const seed=await setup.textContent();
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

  const passkey=page.locator("#account-passkey-form");
  await passkey.getByLabel("Current password").fill(password);
  await passkey.getByLabel("Authenticator code",{exact:true}).fill(otp(seed,step()));
  await passkey.getByRole("button",{name:"Add passkey"}).click();
  await page.getByText("Passkey enrolled.",{exact:false}).waitFor({timeout:15000});
  await passkey.getByRole("button",{name:"Remove passkey"}).waitFor();
  await page.locator("#account-signout").click();
  await form.getByLabel("Username").fill("fixture.owner");
  await form.getByLabel("Password",{exact:true}).fill(password);
  await form.getByRole("button",{name:"Sign in",exact:true}).click();
  await page.getByText("Could not sign in.",{exact:false}).waitFor();
  assert.equal(await form.getByLabel("Password",{exact:true}).inputValue(),"");
  await form.getByLabel("Username").clear();
  await page.getByRole("button",{name:"Sign in with a passkey"}).click();
  await ready();
  if(await page.locator("#quick-setup").isVisible()) await page.keyboard.press("Escape");
  await gotoAccount();
  await passkey.getByRole("button",{name:"Remove passkey"}).waitFor();
  if(process.env.LAUREN_ACCOUNT_SCREENSHOT) await page.screenshot({path:process.env.LAUREN_ACCOUNT_SCREENSHOT,animations:"disabled"});
  assert.deepEqual(errors,[]);
  console.log("Account security Chromium: password change, TOTP enrollment, missing OTP denied, discoverable passkey enrollment and username-free login.");
}
main().catch(error=>{console.error(error);process.exitCode=1;}).finally(async()=>{
  await browser?.close();
  child.kill();
  fs.rmSync(root,{recursive:true,force:true});
});
