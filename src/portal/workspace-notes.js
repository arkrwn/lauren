(() => {
  "use strict";
  function el(tag, text) {
    const node=document.createElement(tag);
    if(text!==undefined)node.textContent=text;
    return node;
  }
  function safeHttps(value) {
    const input=value.trim();
    if(!/^https:\/\//i.test(input) || /[\s()<>\\]/.test(input) || input.length>1500) return null;
    try {
      const url=new URL(input);
      return url.protocol==="https:" && !url.username && !url.password && url.href.length<=1500 ? url:null;
    } catch { return null; }
  }
  function inlineMarkdown(node) {
    if(node.nodeType===Node.TEXT_NODE) return node.data;
    const tag=node.tagName;
    if(tag==="BR") return "\n";
    const value=[...node.childNodes].map(inlineMarkdown).join("");
    if(!value) return "";
    if(["B","STRONG"].includes(tag)) return "**"+value+"**";
    if(["I","EM"].includes(tag)) return "*"+value+"*";
    if(tag==="CODE") return "\x60"+value+"\x60";
    if(tag==="A") {
      const target=safeHttps(node.getAttribute("href")||"");
      if(target && value.length<=180 && !/[\[\]\n\\]/.test(value)) return "["+value+"]("+target.href+")";
      return value;
    }
    if(["P","DIV","SPAN","LI"].includes(tag)) return value;
    throw Error("Unsupported visual formatting.");
  }
  function visualMarkdown(root) {
    return [...root.childNodes].map(node=>{
      if(node.nodeType===Node.TEXT_NODE) return node.data;
      const tag=node.tagName;
      const parts=()=>[...node.childNodes].map(inlineMarkdown).join("");
      if(tag==="PRE") {
        const value=node.textContent;
        const fence="\x60".repeat(Math.max(2,...[...value.matchAll(/\x60+/g)].map(match=>match[0].length))+1);
        return fence+"\n"+value+"\n"+fence;
      }
      if(tag==="BLOCKQUOTE") return parts().split("\n").map(line=>"> "+line).join("\n");
      if(tag==="UL" || tag==="OL") {
        return [...node.children].map((item,index)=>
          (tag==="UL" ? "- " : ((node.start||1)+index)+". ")+inlineMarkdown(item)).join("\n");
      }
      if(/^H[3-6]$/.test(tag)) return "#".repeat(Number(tag[1])-2)+" "+parts();
      if(node.childNodes.length===1 && node.firstChild.tagName==="BR") return "";
      return inlineMarkdown(node);
    }).join("\n\n");
  }
  function visualFormatting(body,onChange) {
    const root=el("div"), toolbar=el("div");
    const button=(label,fn)=>{
      const node=el("button",label);
      node.type="button";
      node.onpointerdown=event=>event.preventDefault();
      node.onclick=fn;
      return node;
    };
    const undo=[], redo=[];
    root.contentEditable="true";
    root.spellcheck=false;
    root.className="notes-visual";
    root.setAttribute("role","textbox");
    root.setAttribute("aria-multiline","true");
    root.setAttribute("aria-label","Visual note editor");
    toolbar.className="notes-formatting button-row";
    toolbar.setAttribute("role","group");
    toolbar.setAttribute("aria-label","Visual note formatting");
    function populate(value) {
      root.replaceChildren();
      window.renderChatMarkdown(root,value);
      if(!root.childNodes.length) {
        const empty=el("p");
        empty.append(el("br"));
        root.append(empty);
      }
      return visualMarkdown(root)===value;
    }
    function clear() {
      root.replaceChildren();
      undo.length=redo.length=0;
    }
    function enter() {
      clear();
      try {
        if(populate(body.value)) return true;
      } catch {}
      clear();
      return false;
    }
    function sync() {
      try {
        const value=visualMarkdown(root);
        if(value.length<=body.maxLength) {
          body.value=value;
          onChange("");
          return true;
        }
      } catch {}
      onChange("This edit is not supported in visual mode. Undo the last change before saving.");
      return false;
    }
    function rangeInside() {
      const selection=getSelection();
      if(!selection?.rangeCount) return null;
      const range=selection.getRangeAt(0);
      return root.contains(range.startContainer) && root.contains(range.endContainer) ? range:null;
    }
    function change(range,node) {
      undo.push(root.cloneNode(true));
      if(undo.length>10) undo.shift();
      redo.length=0;
      range.deleteContents();
      range.insertNode(node);
      range.setStartAfter(node);
      range.collapse(true);
      const selection=getSelection();
      selection.removeAllRanges();
      selection.addRange(range);
      root.focus();
      sync();
    }
    function format(tag) {
      const range=rangeInside();
      if(!range || range.collapsed) return;
      const value=range.toString();
      const parent=range.commonAncestorContainer.nodeType===Node.TEXT_NODE
        ? range.commonAncestorContainer.parentElement : range.commonAncestorContainer;
      if(!value || /[\r\n\x60*]/.test(value) || parent===root
        || parent.closest("a,pre,code,strong,b,em,i") || range.cloneContents().querySelector("*")) {
        onChange("Select plain text within one paragraph to apply formatting.");
        return;
      }
      change(range,el(tag,value));
    }
    function useHistory(from,to) {
      if(!from.length) return false;
      to.push(root.cloneNode(true));
      root.replaceChildren(...from.pop().childNodes);
      root.focus();
      sync();
      return true;
    }
    root.addEventListener("input",()=>{
      undo.length=redo.length=0;
      sync();
    });
    root.addEventListener("keydown",event=>{
      if(event.isComposing || event.altKey || (!event.ctrlKey && !event.metaKey)) return;
      const key=event.key.toLowerCase();
      if(["b","i"].includes(key)) {
        event.preventDefault();
        format(key==="b" ? "strong" : "em");
      } else if(key==="z" || key==="y") {
        const reverse=key==="z" && !event.shiftKey;
        if(useHistory(reverse ? undo : redo,reverse ? redo : undo)) event.preventDefault();
      }
    });
    root.addEventListener("click",event=>{if(event.target.closest("a")) event.preventDefault();});
    root.addEventListener("auxclick",event=>{if(event.target.closest("a")) event.preventDefault();});
    root.addEventListener("drop",event=>event.preventDefault());
    root.addEventListener("paste",event=>{
      event.preventDefault();
      const range=rangeInside();
      if(!range) return;
      const text=event.clipboardData?.getData("text/plain")||"";
      if(!text) return;
      if(text.length>body.maxLength || body.value.length-range.toString().length+text.length>body.maxLength) {
        onChange("This paste would make the note too long.");
        return;
      }
      const url=safeHttps(text);
      const label=range.toString()||url?.hostname;
      if(url && label.length<=180 && !/[\[\]\n\\]/.test(label) && !range.cloneContents().querySelector("*")) {
        const a=el("a",label);
        a.href=url.href;
        a.rel="noopener noreferrer";
        change(range,a);
      } else change(range,document.createTextNode(text));
    });
    toolbar.append(button("Bold",()=>format("strong")),button("Italic",()=>format("em")),
      button("Inline code",()=>format("code")),el("small","Paste an HTTPS URL to link text."));
    return {root,toolbar,clear,enter,sync};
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
      const target=safeHttps(url.value);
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
      const target=safeHttps(event.clipboardData?.getData("text/plain")||"");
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
  const TAG=/^[\p{Ll}\p{Lo}\p{Lm}\p{Nd}\p{Nl}\p{No}_\/.-]{1,32}$/u;
  function parseTags(value) {
    const tags=[...new Set(value.split(/[,\s]+/).map(t=>t.trim().replace(/^#/,"").toLowerCase()).filter(Boolean))].sort();
    if(tags.length>16) throw Error("Use up to 16 tags.");
    const bad=tags.find(t=>!TAG.test(t));
    if(bad) throw Error("Tags use up to 32 letters, digits, '-', '_', '/' or '.'.");
    return tags;
  }
  function fileName(title) {
    const base=title.normalize("NFKC").replace(/[\x00-\x1f\x7f<>:"\/\\|?*]+/g," ").replace(/\s+/g," ").trim().slice(0,80);
    return (base||"note")+".md";
  }
  function noteMarkdown(content) {
    const lines=["---","title: "+JSON.stringify(content.title)];
    if(content.tags?.length) lines.push("tags: ["+content.tags.join(", ")+"]");
    if(content.pinned) lines.push("pinned: true");
    if(content.knowledge_source) lines.push("source: "+JSON.stringify(content.knowledge_source));
    lines.push("---","",content.markdown);
    return lines.join("\n")+(content.markdown.endsWith("\n")?"":"\n");
  }
  function download(name,text) {
    const url=URL.createObjectURL(new Blob([text],{type:"text/markdown;charset=utf-8"}));
    const link=document.createElement("a");
    link.href=url;
    link.download=name;
    link.click();
    setTimeout(()=>URL.revokeObjectURL(url),5000);
  }
  function mount(host,request,options={}) {
    if(!host)return null;
    const bar=el("div"), status=el("p"), list=el("ul"), frame=el("div"), side=el("aside"), main=el("div");
    const form=el("form"), title=el("input"), body=el("textarea"), editor=el("div"), preview=el("div"), links=el("div");
    const provenance=el("p"), empty=el("div"), libraryHeader=el("header"), modes=el("div");
    const emptyTitle=el("h3","Your notes live here"), emptyText=el("p"), caption=el("p","Private to your account.");
    const formattingUI=formatting(body);
    const visualUI=visualFormatting(body,text=>{status.textContent=text;});
    const noteTitle=el("label","Title "), noteBody=el("label","Markdown "), filterLabel=el("label","Search notes ");
    const filter=el("input"), save=el("button","Save note");
    const noteTags=el("label","Tags "), tagsInput=el("input"), pinLabel=el("label"), pinBox=el("input");
    const tagBar=el("div"), pinnedFilter=el("input"), pinnedFilterLabel=el("label"), count=el("p");
    let scope="", generation=0, current=null, notes=[], backlinks=[], editing=false, busy=false, previewing=false, visual=false;
    let tagFilter="", allTags=[], total=0, searchTimer=null, searchMark=0, loaded=null;
    const button=(label,action)=>{
      const b=el("button",label); b.type="button"; b.onclick=action; return b;
    };
    const create=button("New note",()=>edit(null));
    const show=button("Preview",togglePreview);
    const visualToggle=button("Edit visually",toggleVisual);
    const remove=button("Delete note",()=>void mutate("delete"));
    const exportNote=button("Download .md",()=>{
      if(!loaded) return;
      download(fileName(loaded.title),noteMarkdown(loaded));
    });
    const exportAll=button("Export all",()=>void exportEverything());
    const moveNote=button("Move to Private folder",()=>void moveToVault());
    const close=button("Close editor",()=>{visual=false;visualUI.clear();editor.hidden=true;title.value=body.value="";formattingUI.clear();current=null;backlinks=[];editing=false;provenance.textContent="";preview.replaceChildren();links.replaceChildren();draw();});
    status.setAttribute("role","status");
    status.className="notes-status";
    list.className="notes-list"; list.setAttribute("aria-label","Notes");
    frame.className="private-notes-layout";
    side.className="notes-library";
    libraryHeader.append(el("h2","Note library"),caption);
    main.className="notes-desk";
    empty.className="notes-empty";
    empty.append(emptyTitle,emptyText);
    editor.className="notes-editor";
    title.placeholder="Untitled note";
    body.placeholder="Start writing…";
    provenance.className="note notes-provenance";
    filter.type="search";filter.maxLength=256;filter.autocomplete="off";filterLabel.append(filter);
    filter.oninput=()=>{clearTimeout(searchTimer);searchTimer=setTimeout(()=>void refresh(),250);};
    pinnedFilter.type="checkbox";pinnedFilterLabel.append(pinnedFilter," Pinned only");
    pinnedFilter.onchange=()=>void refresh();
    tagBar.className="notes-tags";tagBar.setAttribute("role","group");tagBar.setAttribute("aria-label","Filter by tag");
    count.className="note notes-count";
    tagsInput.type="text";tagsInput.maxLength=600;tagsInput.autocomplete="off";tagsInput.spellcheck=false;
    tagsInput.placeholder="work, ideas";noteTags.append(tagsInput);
    pinBox.type="checkbox";pinLabel.append(pinBox," Pin to top");pinLabel.className="notes-pin";
    title.required=true; title.maxLength=256; title.autocomplete="off"; noteTitle.append(title);
    body.rows=12; body.maxLength=65536; body.autocomplete="off"; body.spellcheck=false; noteBody.append(body);
    save.type="submit";save.className="primary";create.className="quiet notes-create";
    show.className=visualToggle.className=close.className=exportNote.className=exportAll.className=moveNote.className="quiet";
    remove.className="quiet notes-delete";
    const actions=el("footer");actions.className="notes-actions";actions.append(save,close,exportNote,moveNote,remove);
    modes.className="notes-modes";modes.setAttribute("role","group");modes.setAttribute("aria-label","Note editing modes");
    modes.append(visualToggle,show);
    preview.className="notes-preview";links.className="notes-links";
    editor.append(provenance,form,formattingUI.link);editor.hidden=true;
    form.append(noteTitle,noteTags,pinLabel,modes,formattingUI.toolbar,noteBody,visualUI.toolbar,visualUI.root,preview,links,actions);
    bar.className="notes-library-tools";bar.append(create,filterLabel,pinnedFilterLabel,tagBar,exportAll);
    side.append(libraryHeader,bar,count,list);main.append(status,empty,editor);frame.append(side,main);host.replaceChildren(frame);
    function filtering() { return Boolean(filter.value.trim()||tagFilter||pinnedFilter.checked); }
    function draw() {
      list.replaceChildren(...notes.map(n=>{
        const li=el("li"), item=button("",()=>void read(n.id)), name=el("span",n.title);
        name.className="notes-item-title";
        item.append(name);
        if(n.pinned){const mark=el("small","Pinned");mark.className="notes-pinned";item.append(mark);}
        if(n.tags?.length){const tags=el("small",n.tags.map(t=>"#"+t).join(" "));tags.className="notes-item-tags";item.append(tags);}
        if(n.snippet){const text=el("small",n.snippet);text.className="notes-snippet";item.append(text);}
        if(current?.id===n.id)item.setAttribute("aria-current","true");
        li.append(item);return li;
      }));
      if(!list.children.length){
        const message=el("li",filtering()?"No matches.":"No notes yet.");
        message.className="note";list.append(message);
      }
      tagBar.replaceChildren(...allTags.slice(0,40).map(t=>{
        const chip=button("#"+t.tag+" "+t.count,()=>{tagFilter=tagFilter===t.tag?"":t.tag;void refresh();});
        chip.className="quiet notes-tag";
        chip.setAttribute("aria-pressed",String(tagFilter===t.tag));
        return chip;
      }));
      tagBar.hidden=!allTags.length;
      count.textContent=total>notes.length?"Showing "+notes.length+" of "+total+". Search to narrow the list.":"";
      exportAll.disabled=!scope||create.disabled||(!notes.length&&!filtering());
      exportNote.hidden=!current;
      moveNote.hidden=!current||typeof options.moveToVault!=="function";
      empty.hidden=editing || !scope || create.disabled;
      emptyTitle.textContent=notes.length?"Open a note":"Your notes live here";
      emptyText.textContent=notes.length?"Select one from the library, or start a new draft.":"Draft a note and save it here to come back to later.";
    }
    function clear() {
      generation++; scope=""; current=null; notes=[]; backlinks=[]; editing=false; busy=false; previewing=false; visual=false;
      title.value=body.value=filter.value=tagsInput.value=status.textContent=provenance.textContent="";
      pinBox.checked=pinnedFilter.checked=false;tagFilter="";allTags=[];total=0;loaded=null;clearTimeout(searchTimer);
      tagBar.replaceChildren();count.textContent="";
      list.replaceChildren(); preview.replaceChildren(); links.replaceChildren();
      formattingUI.clear();
      visualUI.clear();
      editor.hidden=empty.hidden=true;create.disabled=true;save.disabled=false;remove.disabled=false;
    }
    function edit(note) {
      if(!scope || busy)return;
      current=note ? {id:note.id,revision:note.revision} : null;
      backlinks=note?.backlinks ?? [];
      title.value=note?.content?.title ?? "";
      body.value=note?.content?.markdown ?? "";
      tagsInput.value=(note?.content?.tags ?? []).join(", ");
      pinBox.checked=note?.content?.pinned===true;
      loaded=note?.content ? structuredClone(note.content) : null;
      formattingUI.clear();
      visual=false;visualUI.clear();
      provenance.textContent=note?.content?.knowledge_source ? "Copied from "+note.content.knowledge_source : "";
      editing=true; editor.hidden=false;
      previewing=false;renderPreview();draw();
      title.focus();
    }
    function renderPreview() {
      preview.hidden=!previewing; noteBody.hidden=previewing||visual; links.hidden=!previewing;
      formattingUI.toolbar.hidden=previewing||visual;
      visualUI.root.hidden=visualUI.toolbar.hidden=!visual;
      show.hidden=visual;
      visualToggle.hidden=previewing;
      visualToggle.textContent=visual?"Edit Markdown":"Edit visually";
      visualToggle.setAttribute("aria-pressed",String(visual));
      show.setAttribute("aria-pressed",String(previewing));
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
    function toggleVisual() {
      if(visual) {
        if(!visualUI.sync())return;
        visual=false;visualUI.clear();renderPreview();body.focus();
      } else {
        if(!visualUI.enter()) {
          status.textContent="This note has Markdown formatting that must be edited in source mode.";
          return;
        }
        status.textContent="";
        visual=true;renderPreview();visualUI.root.focus();
      }
    }
    function failed(error){if(error.status===401||error.status===403)clear();status.textContent=error.message;}
    async function load(mark,name) {
      const query={name,op:"search",query:filter.value.trim(),pinned:pinnedFilter.checked};
      if(tagFilter)query.tag=tagFilter;
      const ticket=++searchMark;
      const result=await request(query);
      if(mark!==generation||ticket!==searchMark)return;
      notes=result.notes;total=result.total??notes.length;allTags=result.tags??[];
      if(tagFilter&&!allTags.some(t=>t.tag===tagFilter))tagFilter="";
      create.disabled=false;draw();
    }
    async function refresh() {
      if(!scope)return;
      const mark=generation,name=scope;
      try {await load(mark,name);} catch(error){if(mark===generation)status.textContent=error.message;}
    }
    async function exportEverything() {
      if(!scope||busy)return;
      const mark=generation,name=scope,parts=[];
      busy=exportAll.disabled=true;
      status.textContent="Preparing export…";
      try {
        let offset=0;
        for(let page=0;page<50&&offset!==undefined;page++){
          const result=await request({name,op:"export",offset});
          if(mark!==generation)return;
          for(const note of result.notes){
            const meta=[];
            if(note.content.tags?.length)meta.push("Tags: "+note.content.tags.map(t=>"#"+t).join(" "));
            if(note.content.pinned)meta.push("Pinned");
            parts.push("# "+note.content.title+"\n\n"+(meta.length?meta.join(" · ")+"\n\n":"")+note.content.markdown.trimEnd()+"\n");
          }
          offset=result.next;
        }
        const day=new Date().toISOString().slice(0,10);
        download("lauren-notes-"+name+"-"+day+".md",parts.join("\n\n"));
        status.textContent="Exported "+parts.length+(parts.length===1?" note.":" notes.");
      } catch(error){if(mark===generation)failed(error);}
      finally {if(mark===generation){busy=false;draw();}}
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
      if(op!=="delete" && visual && !visualUI.sync())return;
      const payload={name:scope,op:op==="delete"?"delete":current?"update":"create",...current};
      if(op!=="delete"){
        try {payload.tags=parseTags(tagsInput.value);}
        catch(error){status.textContent=error.message;tagsInput.focus();return;}
        payload.title=title.value;payload.markdown=body.value;payload.pinned=pinBox.checked;
      }
      const mark=++generation,name=scope;
      busy=save.disabled=remove.disabled=true;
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
    // This copies the saved version into the vault's Private folder, where it
    // stays encrypted, and removes the old copy only after that works.
    async function moveToVault() {
      if(!scope||!current||!loaded||busy||typeof options.moveToVault!=="function")return;
      if(title.value!==loaded.title||body.value!==loaded.markdown){status.textContent="Save the note before moving it.";return;}
      if(!confirm("Move this note to the Private folder? It stays encrypted there and opens with your other notes."))return;
      const mark=++generation,name=scope,target={...current};
      busy=save.disabled=remove.disabled=moveNote.disabled=true;
      status.textContent="Moving note…";
      let path=null;
      try {
        path=await options.moveToVault(structuredClone(loaded));
        if(mark!==generation)return;
        await request({name,op:"delete",...target});
        if(mark!==generation)return;
        busy=false;close.click();status.textContent="Moved to "+path.replace(/\.md\.enc$/i,"")+".";
        await load(mark,name);
      } catch(error) {
        if(mark!==generation)return;
        failed(error);
        if(path)status.textContent="Copied to "+path+", but the private note could not be removed: "+error.message;
      } finally {if(mark===generation)busy=save.disabled=remove.disabled=moveNote.disabled=false;}
    }
    form.onsubmit=event=>{event.preventDefault();void mutate("save");};
    clear();
    return {open,clear};
  }
  window.laurenWorkspaceNotes={mount};
  window.laurenNoteEditing={formatting,visualFormatting};
})();
