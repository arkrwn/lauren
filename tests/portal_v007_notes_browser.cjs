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
          if(data.op==="search"){
            const match=!data.query||note?.content.title.toLowerCase().includes(data.query.toLowerCase());
            const tags=(note?.content.tags??[]).map(tag=>({tag,count:1}));
            const hit=note&&match&&(!data.tag||note.content.tags?.includes(data.tag))&&(!data.pinned||note.content.pinned);
            return {notes:hit?[{id:note.id,revision:note.revision,title:note.content.title,tags:note.content.tags??[],pinned:Boolean(note.content.pinned)}]:[],total:hit?1:0,tags};
          }
          if(data.op==="get") return structuredClone(note);
          if(data.op==="export") return {notes:note?[structuredClone(note)]:[]};
          window.lastSaved=structuredClone(data);
          note={id:"test",revision:1,content:{title:data.title,markdown:data.markdown,tags:data.tags,pinned:data.pinned}};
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
      const visualMode=page.getByRole("button",{name:"Edit visually",exact:true});
      assert.equal(await visualMode.count(),1,"Notes should allow real visual editing without overwriting source");
      const exact=await field.inputValue();
      await visualMode.click();
      const visual=page.getByRole("textbox",{name:"Visual note editor"});
      await visual.locator("strong").getByText("format this",{exact:true}).waitFor();
      await page.getByRole("button",{name:"Edit Markdown",exact:true}).click();
      assert.equal(await field.inputValue(),exact,"Switching modes without edits preserves all original Markdown");
      await visualMode.click();
      const paragraph=visual.locator("p").last();
      await paragraph.click();
      await page.keyboard.press("End");
      await page.keyboard.insertText(" plain");
      await paragraph.getByText(/plain/).waitFor();
      await visual.evaluate(el=>{
        const text=el.querySelector("p:last-child").lastChild;
        const selection=getSelection(),range=document.createRange();
        range.setStart(text,text.length-5);
        range.setEnd(text,text.length);
        selection.removeAllRanges();
        selection.addRange(range);
      });
      await page.getByRole("button",{name:"Italic",exact:true}).click();
      await visual.locator("em").getByText("plain",{exact:true}).waitFor();
      await visual.press("Control+z");
      assert.equal(await visual.locator("em").count(),0,"Visual formatting can be undone");
      await visual.press("Control+Shift+z");
      assert.equal(await visual.locator("em").textContent(),"plain");
      await visual.evaluate(el=>{
        const anchor=el.querySelector("p:last-child");
        const range=document.createRange();
        range.selectNodeContents(anchor);
        range.collapse(false);
        getSelection().removeAllRanges();
        getSelection().addRange(range);
      });
      await visual.focus();
      assert.equal(await paste(visual,"https://example.test/visual","<img src=bad data-untrusted />"),true);
      await visual.getByRole("link",{name:"example.test",exact:true}).waitFor();
      assert.equal(await visual.locator("[data-untrusted],img").count(),0);
      await visual.press("Control+z");
      assert.equal(await visual.getByRole("link",{name:"example.test",exact:true}).count(),0);
      await page.getByRole("button",{name:"Save note"}).click();
      await page.getByText("Note saved.",{exact:true}).waitFor();
      assert.equal(await field.inputValue(),exact+" *plain*","Visual formatting saves canonical Markdown");
      const tagsField=page.getByLabel("Tags",{exact:true});
      await tagsField.fill("#Work, ideas work");
      await page.getByLabel("Pin to top").check();
      await page.getByRole("button",{name:"Save note"}).click();
      await page.getByText("Note saved.",{exact:true}).waitFor();
      const saved=await page.evaluate(()=>window.lastSaved);
      assert.deepEqual(saved.tags,["ideas","work"]);
      assert.equal(saved.pinned,true);
      assert.equal(await tagsField.inputValue(),"ideas, work");
      const library=page.getByRole("list",{name:"Notes"});
      await library.getByText("Pinned",{exact:true}).waitFor();
      await page.getByRole("group",{name:"Filter by tag"}).getByRole("button",{name:"#work 1"}).click();
      await library.getByText("#ideas #work").waitFor();
      await tagsField.fill("bad tag!");
      await page.getByRole("button",{name:"Save note"}).click();
      await page.getByText("Tags use up to 32 letters, digits, '-', '_', '/' or '.'.",{exact:true}).waitFor();
      await tagsField.fill("ideas, work");
      const download=page.waitForEvent("download");
      await page.getByRole("button",{name:"Download .md"}).click();
      assert.equal((await download).suggestedFilename(),"Fixture formatted note.md");
      await page.getByLabel("Search notes").fill("no such note");
      await library.getByText("No matches.",{exact:true}).waitFor();
      await page.getByLabel("Search notes").fill("");
      const unsupported="Exact\n\n\nblank lines stay as entered.";
      await field.fill(unsupported);
      await visualMode.click();
      await page.getByText("This note has Markdown formatting that must be edited in source mode.",{exact:true}).waitFor();
      assert.equal(await field.inputValue(),unsupported);
      await page.close();
    }
    console.log("PASS: visual Notes and source formatting, undo/redo, safe HTTPS paste, exact Markdown round-trip, tags, pin, search, Markdown download and mobile interaction.");
  } finally {await browser.close();}
}
main().catch(error=>{console.error(error);process.exitCode=1;});
