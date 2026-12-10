"use strict";
const assert=require("node:assert/strict");
const path=require("node:path");
const {chromium}=require("playwright");

async function main() {
  const browser=await chromium.launch({executablePath:process.env.LAUREN_TEST_CHROMIUM,args:["--disable-background-networking"]});
  try {
    for(const width of [960,390]) {
      const page=await browser.newPage({viewport:{width,height:840}});
      await page.route("**/*",route=>route.abort());
      await page.setContent('<main id="notes"></main>');
      for(const asset of ["chat-markdown.js","workspace-notes.js"]) {
        await page.addScriptTag({path:path.resolve(__dirname,"../src/portal",asset)});
      }
      await page.evaluate(async ()=>{
        let note;
        const request=async data=>{
          if(data.op==="list")return {notes:note?[{id:note.id,title:note.content.title}]:[]};
          if(data.op==="get") return structuredClone(note);
          note={id:"test",revision:1,content:{title:data.title,markdown:data.markdown}};
          return structuredClone(note);
        };
        await window.laurenWorkspaceNotes.mount(document.getElementById("notes"),request).open("personal");
      });
      await page.getByRole("button",{name:"New note"}).click();
      await page.getByLabel("Title",{exact:true}).fill("Fixture formatted note");
      const field=page.getByLabel("Markdown",{exact:true});
      const preview=page.getByRole("button",{name:"Preview",exact:true});
      const bold=page.getByRole("button",{name:"Bold",exact:true});
      assert.equal(await bold.count(),1,"Notes should offer a visible text-formatting toolbar");
      await field.fill("Title\n\nPreserve [[Existing note]] and format this.");
      await field.evaluate(el=>{const i=el.value.indexOf("format this");el.setSelectionRange(i,i+11);});
      await bold.click();
      assert.equal(await field.inputValue(),"Title\n\nPreserve [[Existing note]] and **format this**.");
      await field.press("Control+z");
      assert.equal(await field.inputValue(),"Title\n\nPreserve [[Existing note]] and format this.");
      await field.press("Control+Shift+z");
      assert.equal(await field.inputValue(),"Title\n\nPreserve [[Existing note]] and **format this**.");
      await field.evaluate(el=>el.setSelectionRange(0,5));
      await field.press("Control+k");
      const link=page.getByRole("dialog",{name:"Add note link"});
      const url=link.getByLabel("HTTPS URL");
      await url.fill("javascript:example");
      await link.getByRole("button",{name:"Insert link",exact:true}).click();
      await link.getByRole("status").getByText("Enter an HTTPS link.",{exact:true}).waitFor();
      await url.fill("https://example.test/notes");
      await link.getByRole("button",{name:"Insert link",exact:true}).click();
      await link.waitFor({state:"hidden"});
      assert.equal(await field.inputValue(),"[Title](https://example.test/notes)\n\nPreserve [[Existing note]] and **format this**.");
      const paste=async (field,plain,html)=>field.evaluate((el,{plain,html})=>{
        const content=new DataTransfer();
        content.setData("text/plain",plain);
        content.setData("text/html",html);
        return !el.dispatchEvent(new ClipboardEvent("paste",{clipboardData:content,cancelable:true,bubbles:true}));
      },{plain,html});
      await field.evaluate(el=>el.setSelectionRange(el.value.length,el.value.length));
      assert.equal(await paste(field,"https://example.test/paste","<b data-foreign>not used</b>"),true);
      assert.match(await field.inputValue(),/\[example\.test\]\(https:\/\/example\.test\/paste\)$/);
      assert.equal((await field.inputValue()).includes("data-foreign"),false);
      await field.press("Control+z");
      await preview.click();
      await page.getByRole("link",{name:"Title",exact:true}).waitFor();
      assert.equal(await page.locator("strong").innerText(),"format this");
      await page.getByRole("button",{name:"Save note"}).click();
      await page.getByText("Note saved.",{exact:true}).waitFor();
      await page.getByRole("button",{name:"Fixture formatted note"}).click();
      assert.equal(await field.inputValue(),"[Title](https://example.test/notes)\n\nPreserve [[Existing note]] and **format this**.");
      await page.close();
    }
    console.log("PASS: Notes formatting, undo/redo, HTTPS link validation, Markdown preservation and mobile interaction.");
  } finally {await browser.close();}
}
main().catch(error=>{console.error(error);process.exitCode=1;});
