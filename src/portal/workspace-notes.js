(() => {
  "use strict";
  function el(tag, text) {
    const node=document.createElement(tag);
    if(text!==undefined)node.textContent=text;
    return node;
  }
  function formatting(body) {
    const toolbar=el("div"), link=el("dialog"), heading=el("h4","Add note link");
    const form=el("form"), url=el("input"), urlLabel=el("label","HTTPS URL ");
    const status=el("p"), actions=el("div"), undo=[], redo=[];
    let linkSelection=null;
    const button=(label,fn)=>{
      const node=el("button",label);
      node.type="button";
      node.onclick=fn;
      return node;
    };
    const labelText=value=>value && value.length<=180 && !/[\[\]\r\n\\]/.test(value);
    function https(value) {
      const input=value.trim();
      if(!/^https:\/\//i.test(input) || /[\s()<>\\]/.test(input) || input.length>1500) return null;
      try {
        const valid=new URL(input);
        return valid.protocol==="https:" && !valid.username && !valid.password && valid.href.length<=1500 ? valid:null;
      } catch { return null; }
    }
    function snapshot() { return {value:body.value,start:body.selectionStart,end:body.selectionEnd}; }
    function restore(item) {
      body.value=item.value;
      body.focus();
      body.setSelectionRange(item.start,item.end);
    }
    function replace(before,value,{start=before.start,end=before.end,selected=false}={}) {
      if(body.value!==before.value || body.value.length-end+start+value.length>body.maxLength) return false;
      undo.push(before);
      if(undo.length>10) undo.shift();
      redo.length=0;
      restore({
        value:before.value.slice(0,start)+value+before.value.slice(end),
        start:selected ? start : start+value.length,end:start+value.length
      });
      return true;
    }
    function wrap(before,marker) {
      const selection=before.value.slice(before.start,before.end);
      if(!selection || selection.includes("\n") || selection.includes(marker)) return;
      replace(before,marker+selection+marker,{selected:true});
    }
    function quote() {
      const before=snapshot(), start=before.start===0 ? 0 : before.value.lastIndexOf("\n",before.start-1)+1;
      const next=before.value.indexOf("\n",before.end);
      const end=next<0 ? before.value.length : next;
      replace(before,before.value.slice(start,end).split("\n").map(line=>"> "+line).join("\n"),{start,end,selected:true});
    }
    function close() {
      linkSelection=null;
      url.value=status.textContent="";
      if(link.open) link.close();
    }
    function open() {
      const selection=snapshot();
      if (link.open || body.disabled || body.closest("[hidden]")) return;
      linkSelection=selection;
      link.showModal();
      url.focus();
    }
    function insertLink(before,destination) {
      const selection=before.value.slice(before.start,before.end);
      if(selection && !labelText(selection)) return false;
      return replace(before,"["+(selection||destination.hostname)+"]("+destination.href+")");
    }
    toolbar.className="button-row notes-formatting";
    toolbar.setAttribute("role","group");
    toolbar.setAttribute("aria-label","Note formatting");
    toolbar.append(button("Bold",()=>wrap(snapshot(),"**")),button("Italic",()=>wrap(snapshot(),"*")),
      button("Inline code",()=>wrap(snapshot(),"`")),button("Quote",quote),button("Add link",open));
    link.className="action-dialog notes-link";
    link.setAttribute("aria-label","Add note link");
    url.type="text";
    url.inputMode="url";
    url.autocomplete="off";
    url.maxLength=1500;
    urlLabel.append(url);
    status.setAttribute("role","status");
    actions.className="button-row";
    const insert=el("button","Insert link");
    insert.type="submit";
    actions.append(button("Cancel",()=>{close();body.focus();}),insert);
    form.append(urlLabel,status,actions);
    link.append(heading,form);
    form.onsubmit=event=>{
      event.preventDefault();
      const target=https(url.value);
      if(!target) {status.textContent="Enter an HTTPS link.";return;}
      if(!linkSelection || !insertLink(linkSelection,target)) {
        status.textContent="Select plain text on one line, or place the cursor to insert a link.";
        return;
      }
      close();
      body.focus();
    };
    link.addEventListener("cancel",event=>{event.preventDefault();close();body.focus();});
    body.addEventListener("input",()=>{undo.length=redo.length=0;});
    body.addEventListener("paste",event=>{
      const target=https(event.clipboardData?.getData("text/plain")||"");
      if(target && insertLink(snapshot(),target)) event.preventDefault();
    });
    body.addEventListener("keydown",event=>{
      if(event.isComposing || event.altKey || (!event.ctrlKey && !event.metaKey)) return;
      const key=event.key.toLowerCase();
      if(key==="k" && !event.shiftKey) {event.preventDefault();open();return;}
      if(!["z","y"].includes(key)) return;
      const reversing=key==="z" && !event.shiftKey;
      const history=reversing ? undo : redo;
      if(!history.length) return;
      event.preventDefault();
      (reversing ? redo : undo).push(snapshot());
      restore(history.pop());
    });
    return {toolbar,link,clear(){close();undo.length=redo.length=0;}};
  }
  function mount(host,request) {
    if(!host)return null;
    const bar=el("div"), status=el("p"), list=el("ul"), frame=el("div"), side=el("aside"), main=el("div");
    const form=el("form"), title=el("input"), body=el("textarea"), editor=el("div"), preview=el("div"), links=el("div");
    const provenance=el("p");
    const formattingUI=formatting(body);
    const noteTitle=el("label","Title "), noteBody=el("label","Markdown "), filterLabel=el("label","Find notes ");
    const filter=el("input"), save=el("button","Save note");
    let scope="", generation=0, current=null, notes=[], backlinks=[], editing=false, busy=false, previewing=false;
    const button=(label,action)=>{
      const b=el("button",label); b.type="button"; b.onclick=action; return b;
    };
    const create=button("New note",()=>edit(null));
    const show=button("Preview",togglePreview);
    const remove=button("Delete note",()=>void mutate("delete"));
    const close=button("Close editor",()=>{editor.hidden=true;title.value=body.value="";formattingUI.clear();current=null;backlinks=[];editing=false;provenance.textContent="";preview.replaceChildren();links.replaceChildren();});
    status.setAttribute("role","status");
    list.className="record-list"; list.setAttribute("aria-label","Notes");
    frame.className="private-notes-layout";
    filter.type="search";filter.maxLength=128;filter.autocomplete="off";filterLabel.append(filter);
    filter.oninput=draw;
    title.required=true; title.maxLength=256; title.autocomplete="off"; noteTitle.append(title);
    body.rows=12; body.maxLength=65536; body.autocomplete="off"; noteBody.append(body);
    save.type="submit";
    const actions=el("div");actions.className="button-row";actions.append(save,show,remove,close);
    form.append(noteTitle,formattingUI.toolbar,noteBody,actions); editor.append(provenance,form,formattingUI.link,preview,links); editor.hidden=true;
    bar.className="button-row";bar.append(create,filterLabel);
    side.append(bar,list);main.append(status,editor); frame.append(side,main);host.replaceChildren(frame);
    function draw() {
      const search=filter.value.trim().toLowerCase();
      list.replaceChildren(...notes.filter(n=>!search||n.title.toLowerCase().includes(search)).map(n=>{
        const li=el("li");li.append(button(n.title,()=>void read(n.id)));return li;
      }));
      if(!list.children.length)list.append(el("li",search?"No matches.":"No notes yet."));
    }
    function clear() {
      generation++; scope=""; current=null; notes=[]; backlinks=[]; editing=false; busy=false; previewing=false;
      title.value=body.value=filter.value=status.textContent=provenance.textContent="";
      list.replaceChildren(); preview.replaceChildren(); links.replaceChildren();
      formattingUI.clear();
      editor.hidden=true;create.disabled=true;save.disabled=false;remove.disabled=false;
    }
    function edit(note) {
      if(!scope || busy)return;
      current=note ? {id:note.id,revision:note.revision} : null;
      backlinks=note?.backlinks ?? [];
      title.value=note?.content?.title ?? "";
      body.value=note?.content?.markdown ?? "";
      formattingUI.clear();
      provenance.textContent=note?.content?.knowledge_source ? "Copied from "+note.content.knowledge_source : "";
      editing=true; editor.hidden=false;
      previewing=false;renderPreview();
      title.focus();
    }
    function renderPreview() {
      preview.hidden=!previewing; noteBody.hidden=previewing; links.hidden=!previewing;
      formattingUI.toolbar.hidden=previewing;
      show.textContent=previewing?"Edit Markdown":"Preview";
      preview.replaceChildren();links.replaceChildren();
      remove.hidden=!current;
      if(!previewing)return;
      if(typeof window.renderChatMarkdown==="function")window.renderChatMarkdown(preview,body.value);
      else preview.textContent=body.value;
      const targets=new Set([...body.value.matchAll(/\[\[([^\[\]\n]{1,256})\]\]/g)].slice(0,50).map(m=>m[1]));
      for(const label of targets) {
        const matches=notes.filter(n=>n.title===label);
        if(matches.length===1)links.append(button("Open "+label,()=>void read(matches[0].id)));
      }
      if(backlinks.length){
        links.append(el("h4","Linked from"));
        for(const note of backlinks)links.append(button(note.title,()=>void read(note.id)));
      }
    }
    function togglePreview(){previewing=!previewing;renderPreview();}
    function failed(error){if(error.status===401||error.status===403)clear();status.textContent=error.message;}
    async function load(mark,name) {
      const result=await request({name,op:"list"});
      if(mark!==generation)return;
      notes=result.notes;create.disabled=false;draw();
    }
    async function open(name) {
      clear();scope=name;
      const mark=generation;
      try {await load(mark,name);} catch(error){if(mark===generation)failed(error);}
    }
    async function read(id) {
      if(!scope||busy)return;
      const mark=++generation,name=scope;
      try {
        const note=await request({name,op:"get",id});
        if(mark===generation)edit(note);
      } catch(error){if(mark===generation)failed(error);}
    }
    async function mutate(op) {
      if(!scope||!editing||busy||!form.reportValidity() && op!=="delete")return;
      if(op==="delete" && (!current || !confirm("Delete this note?")))return;
      const mark=++generation,name=scope;
      busy=save.disabled=remove.disabled=true;
      const payload={name,op:op==="delete"?"delete":current?"update":"create",...current};
      if(op!=="delete"){payload.title=title.value;payload.markdown=body.value;}
      try {
        const result=await request(payload);
        if(mark!==generation)return;
        busy=false;
        if(op==="delete"){close.click();status.textContent="Note deleted.";}
        else {edit(result);status.textContent="Note saved.";}
        await load(mark,name);
      }catch(error){if(mark===generation)failed(error);}
      finally {if(mark===generation)busy=save.disabled=remove.disabled=false;}
    }
    form.onsubmit=event=>{event.preventDefault();void mutate("save");};
    clear();
    return {open,clear};
  }
  window.laurenWorkspaceNotes={mount};
})();
