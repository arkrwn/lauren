"use strict";
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const cp = require("node:child_process");

const dir = fs.mkdtempSync(path.join(os.tmpdir(), "lauren-audit-browser-"));
function run(name) {
  const test = path.join(__dirname,name);
  const result = cp.spawnSync(process.execPath,[test,process.argv[2]], {
    stdio:"inherit",env:{...process.env,LAUREN_AUDIT_DIR:dir,LAUREN_TEST_AUDIT_FAILURE:"1"},timeout:150000
  });
  assert.equal(result.status,0, name+" did not complete");
}
try {
  run("portal_team_browser.cjs");
  run("portal_account_security_browser.cjs");
  const spool=path.join(dir,"events.jsonl"), key=path.join(dir,"identity.key");
  assert.equal(fs.statSync(key).size,32);
  assert.equal(fs.statSync(key).mode&0o077,0);
  assert.equal(fs.statSync(spool).mode&0o037,0);
  const text=fs.readFileSync(spool,"utf8");
  const rows=text.trimEnd().split("\n").map(l=>{
    assert.ok(Buffer.byteLength(l)<2048);
    return JSON.parse(l);
  });
  assert.ok(rows.length>30);
  assert.equal(new Set(rows.map(r=>r.event_id)).size,rows.length);
  assert.equal(new Set(rows.map(r=>r.instance)).size,1,"installation identity survives restart");
  for(const r of rows){
    assert.equal(r.schema,"lauren.audit.v1");
    assert.equal(r.service,"lauren");
    assert.match(r.ts,/Z$/);
    for(const name of ["event_id","instance","request_id"])assert.match(r[name],/^[0-9a-f]{32}$/);
    for(const name of ["actor_id","target_id","claimed_actor_id"])if(r[name]!==null)assert.match(r[name],/^[0-9a-f]{32}$/);
  }
  for(const action of ["owner.claim","rbac.group.save","rbac.member.invite","rbac.member.tools.restrict","rbac.member.disable","auth.password.change"]){
    const start=rows.find(r=>r.action===action&&r.stage==="attempt");
    assert.ok(start,action+" did not write an attempt");
    assert.ok(rows.some(r=>r.action===action&&r.request_id===start.request_id&&r.stage==="result"&&r.outcome==="success"),action+" could not correlate a successful result");
  }
  const unauthorized=rows.find(r=>r.action==="rbac.group.save"&&r.outcome==="denied"&&r.actor_kind==="member");
  assert.ok(unauthorized,"denied member mutation must have a security event");
  assert.ok(!rows.some(r=>r.request_id===unauthorized.request_id&&r.stage==="attempt"),
    "unauthorized mutation must not consume the reserved audit lane");
  const ownerClaim=rows.find(r=>r.action==="owner.claim"&&r.stage==="attempt");
  assert.ok(ownerClaim.claimed_actor_id);
  assert.ok(rows.some(r=>r.action==="rbac.member.invite"&&r.actor_id===ownerClaim.claimed_actor_id&&r.actor_kind==="owner_account"));
  assert.ok(rows.some(r=>r.action==="member.knowledge.search"&&r.outcome==="success"&&r.actor_kind==="member"));
  assert.ok(rows.some(r=>r.action==="member.tool.text_stats"&&r.outcome==="success"&&r.actor_kind==="member"));
  assert.ok(rows.some(r=>r.action==="member.tool.format_json"&&r.outcome==="denied"&&r.actor_kind==="member"));
  for(const secret of ["owner.fixture","invite.fixture","Member fixture turn","Orion private draft","two words","__Host-LaurenSession","reading-demo"]) assert.ok(!text.includes(secret), "audit contains illustrative sensitive material");
  if(process.env.LAUREN_TEST_AUDIT_EVENT){
    const sample=rows.find(r=>r.action==="rbac.group.save"&&r.stage==="result"&&r.outcome==="success");
    fs.writeFileSync(process.env.LAUREN_TEST_AUDIT_EVENT,JSON.stringify(sample)+"\n",{mode:0o600,flag:"wx"});
  }
  console.log("PASS: portal audit owner/MFA/RBAC/knowledge and tool decisions, attempt/result correlation, stable pseudonyms, privacy and exclusive permissions.");
} finally {
  fs.rmSync(dir,{recursive:true,force:true});
}
