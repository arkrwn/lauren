"use strict";
const assert = require("node:assert/strict");
const path = require("node:path");
const {chromium}=require("playwright");

(async()=>{
  const browser=await chromium.launch({executablePath:process.env.LAUREN_TEST_CHROMIUM,args:["--disable-background-networking"]});
  try{
    for(const width of [1120,390]){
      const page=await browser.newPage({viewport:{width,height:840}});
      await page.route("**/*",route=>route.abort());
      await page.setContent('<main><section id="file-fixture"></section><section id="note-fixture"></section></main>');
      await page.addStyleTag({path:path.join(__dirname,"../src/portal/style.css")});
      for(const name of ["chat-markdown.js","workspace-files.js","workspace-notes.js"]){
        await page.addScriptTag({path:path.join(__dirname,"../src/portal",name)});
      }
      await page.evaluate(async()=>{
        let first=true;
        window.laurenWorkspaceFiles.mount(document.querySelector("#file-fixture"),async({op,path})=>{
          if(first){first=false;throw Error("File Explorer is not enabled by the server operator.");}
          if(op==="preview")return {path,text:"Synthetic test content."};
          const entries=path ? [{name:"readme.txt",kind:"file",size:23,previewable:true}]
            :[{name:"notes",kind:"directory"},{name:"archive.zip",kind:"file",size:1024,previewable:false}];
          return {path,entries,truncated:false};
        }).open("personal");
        await window.laurenWorkspaceNotes.mount(document.querySelector("#note-fixture"),async()=>({notes:[]})).open("personal");
      });
      await page.getByText("File Explorer is not enabled by the server operator.").waitFor({timeout:3000});
      await page.getByRole("button",{name:"Retry",exact:true}).click({timeout:3000});
      await page.getByRole("button",{name:"notes",exact:true}).click();
      await page.getByRole("button",{name:"readme.txt",exact:true}).click();
      await page.getByText("Synthetic test content.").waitFor();
      await page.getByRole("button",{name:"Files",exact:true}).click();
      await page.getByText("archive.zip",{exact:true}).waitFor();
      assert.equal(await page.getByText("Synthetic test content.").count(),0);
      await page.getByRole("heading",{name:"Your notes live here"}).waitFor({timeout:3000});
      await page.getByRole("button",{name:"New note",exact:true}).click();
      await page.getByRole("group",{name:"Note editing modes"}).waitFor({timeout:3000});
      await page.getByLabel("Title",{exact:true}).fill("Fixture");
      assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
      await page.close();
    }
    console.log("PASS: retry, folder navigation and file preview; Notes empty state and editor modes at desktop and mobile widths.");
  }finally{await browser.close();}
})().catch(error=>{console.error(error);process.exitCode=1;});
