(() => {
  "use strict";
  function el(tag, text) {
    const node=document.createElement(tag);
    if(text!==undefined)node.textContent=text;
    return node;
  }
  function mount(host,request) {
    if(!host)return null;
    const bar=el("div"), status=el("p"), list=el("ul"), frame=el("div"), side=el("aside"), main=el("div");
    const form=el("form"), title=el("input"), body=el("textarea"), editor=el("div"), preview=el("div"), links=el("div");
    const provenance=el("p");
    const noteTitle=el("label","Title "), noteBody=el("label","Markdown "), filterLabel=el("label","Find notes ");
    const filter=el("input"), save=el("button","Save note");
    let scope="", generation=0, current=null, notes=[], backlinks=[], editing=false, busy=false, previewing=false;
    const button=(label,action)=>{
      const b=el("button",label); b.type="button"; b.onclick=action; return b;
    };
    const create=button("New note",()=>edit(null));
    const show=button("Preview",togglePreview);
    const remove=button("Delete note",()=>void mutate("delete"));
    const close=button("Close editor",()=>{editor.hidden=true;title.value=body.value="";current=null;backlinks=[];editing=false;provenance.textContent="";preview.replaceChildren();links.replaceChildren();});
    status.setAttribute("role","status");
    list.className="record-list"; list.setAttribute("aria-label","Notes");
    frame.className="private-notes-layout";
    filter.type="search";filter.maxLength=128;filter.autocomplete="off";filterLabel.append(filter);
    filter.oninput=draw;
    title.required=true; title.maxLength=256; title.autocomplete="off"; noteTitle.append(title);
    body.rows=12; body.maxLength=65536; body.autocomplete="off"; noteBody.append(body);
    save.type="submit";
    const actions=el("div");actions.className="button-row";actions.append(save,show,remove,close);
    form.append(noteTitle,noteBody,actions); editor.append(provenance,form,preview,links); editor.hidden=true;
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
      editor.hidden=true;create.disabled=true;save.disabled=false;remove.disabled=false;
    }
    function edit(note) {
      if(!scope || busy)return;
      current=note ? {id:note.id,revision:note.revision} : null;
      backlinks=note?.backlinks ?? [];
      title.value=note?.content?.title ?? "";
      body.value=note?.content?.markdown ?? "";
      provenance.textContent=note?.content?.knowledge_source ? "Copied from "+note.content.knowledge_source : "";
      editing=true; editor.hidden=false;
      previewing=false;renderPreview();
      title.focus();
    }
    function renderPreview() {
      preview.hidden=!previewing; noteBody.hidden=previewing; links.hidden=!previewing;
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
