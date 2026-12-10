"use strict";
const assert = require("node:assert/strict");
const {createServer} = require("node:http");
const {readFileSync} = require("node:fs");
const {once} = require("node:events");
const path = require("node:path");
const {chromium} = require("playwright");
const source=readFileSync(path.join(__dirname,"../src/portal/task_workspace.js"));
const server=createServer((req,res)=>{
  if(req.url==="/task-workspace.js"){
    res.setHeader("Content-Type","application/javascript; charset=utf-8");
    res.end(source);
  } else {
    res.setHeader("Content-Type","text/html; charset=utf-8");
    res.setHeader("Content-Security-Policy","default-src 'none'; script-src 'self'");
    res.end('<main id="task-workspace"></main><script src="/task-workspace.js"></script>');
  }
});
const running={
  id:3,state:"running",source:"personal",target:"dev",mode:"worker",task:"Analyze delivery",durable:false
};
const pending={
  id:2,run_ref:"fixture-run-2",state:"scheduled",source:"personal",target:"personal",mode:"worker",task:"Summarize docs",run_at:1953000000,durable:true,series:"fixture"
};
const historical={
  id:1,state:"complete",source:"other",target:"personal",mode:"consult",task:"old <script>throw 1</script>",
  reply:"Safe fixture reply"
};
async function run() {
  server.listen(0,"127.0.0.1");
  await once(server,"listening");
  const origin="http://127.0.0.1:"+server.address().port;
  const browser=await chromium.launch({executablePath:process.env.LAUREN_TEST_CHROMIUM});
  try {
    for (const width of [1360,390]) {
      const ctx=await browser.newContext({viewport:{width,height:845}});
      try {
        const page=await ctx.newPage(),errors=[];
        page.on("pageerror",e=>errors.push(e.message));
        await page.goto(origin);
        await page.evaluate(({running,pending,historical})=>{
          window.commands=[];
          window.fixture=laurenTaskWorkspace.mount(document.getElementById("task-workspace"),{cancel:body=>{
            window.commands.push(body);
            return new Promise(resolve=>{window.finish=resolve;});
          }});
          window.fixture.update({profile:"personal",jobs:[historical,pending,running]});
        },{running,pending,historical});
        await page.getByRole("table",{name:"Scheduled tasks"}).waitFor();
        assert.equal(await page.getByRole("table",{name:"Completed tasks"}).locator("tbody tr").count(),1);
        const completed=page.getByText("Completed · 1",{exact:true});
        await completed.click();
        await page.getByRole("table",{name:"Completed tasks"}).waitFor({state:"hidden"});
        await page.evaluate(({running,pending,historical})=>{
          const block=[...document.querySelectorAll("details")].find(el=>el.firstElementChild.textContent==="Completed · 1");
          // Refresh the snapshot in the same event loop turn as the disclosure change.
          block.open=true;
          block.open=false;
          window.fixture.update({profile:"personal",jobs:[historical,pending,{...running,task:"Analyze delivery updated"}]});
        },{running,pending,historical});
        assert.equal(await page.getByRole("table",{name:"Completed tasks"}).isVisible(),false);
        await page.getByLabel("Filter tasks").fill("delivery");
        assert.equal(await page.getByRole("table",{name:"Scheduled tasks"}).count(),0);
        await page.getByRole("button",{name:"Task #3"}).click();
        await page.getByRole("complementary",{name:"Task inspector"}).getByText("Analyze delivery updated",{exact:true}).waitFor();
        await page.getByRole("button",{name:"Close inspector"}).click();
        assert.equal(await page.getByRole("complementary",{name:"Task inspector"}).isVisible(),false);
        await page.getByLabel("Filter tasks").fill("");
        assert.equal(await page.getByRole("table",{name:"Completed tasks"}).isVisible(),false);
        await page.getByLabel("Task status").selectOption("complete");
        await page.getByRole("button",{name:"Task #1"}).click();
        await page.getByText("old <script>throw 1</script>",{exact:true}).waitFor();
        assert.deepEqual(errors,[]);
        assert.equal(await page.getByRole("button",{name:"Stop task"}).count(),0);
        await page.getByRole("button",{name:"Output",exact:true}).click();
        await page.getByText("Safe fixture reply",{exact:true}).waitFor();
        await page.getByLabel("Task status").selectOption("scheduled");
        await page.getByRole("button",{name:"Task #2"}).click();
        await page.getByRole("button",{name:"Cancel future repeats"}).click();
        assert.deepEqual(await page.evaluate(()=>window.commands),[{profile:"personal",id:2,run_ref:"fixture-run-2",series:true}]);
        await page.evaluate(running=>{
          window.fixture.update({profile:"new-profile",jobs:[{...running,source:"new-profile",task:"new role"}]});
          window.finish();
        },running);
        await page.getByRole("table",{name:"Running tasks"}).waitFor();
        assert.equal(await page.getByRole("complementary",{name:"Task inspector"}).isVisible(),false);
        assert.equal(await page.getByText("Future repeats cancelled.",{exact:true}).count(),0);
        await page.evaluate(()=>window.fixture.clear());
        await page.getByText("No jobs yet.",{exact:true}).waitFor();
        assert.deepEqual(errors,[]);
      } finally { await ctx.close(); }
    }
    console.log("PASS: task groups, filtering, inspector, text-only results, scoped cancel, stale profile response and clearing at desktop/mobile viewports.");
  } finally { await browser.close(); }
}
run().catch(error=>{console.error(error);process.exitCode=1;}).finally(()=>server.close());
