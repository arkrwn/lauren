(() => {
  "use strict";
  const el=(tag,text,cls)=>{const node=document.createElement(tag);if(text!==undefined&&text!==null)node.textContent=text;if(cls)node.className=cls;return node;};
  const button=(label,click,cls)=>{const b=el("button",label,cls);b.type="button";b.onclick=click;return b;};
  const join=(...parts)=>parts.filter(Boolean).join("/");
  const parent=path=>path.includes("/")?path.slice(0,path.lastIndexOf("/")):"";
  const base=path=>path.split("/").at(-1)||"Files";
  const markdown=path=>/\.(md|markdown)$/i.test(path);
  const sealed=path=>/\.md\.enc$/i.test(path);
  const isPrivate=path=>path==="Private"||path.startsWith("Private/");
  function lockIcon(){
    const ns="http://www.w3.org/2000/svg", svg=document.createElementNS(ns,"svg");
    svg.setAttribute("viewBox","0 0 16 16");svg.setAttribute("aria-hidden","true");svg.setAttribute("focusable","false");svg.setAttribute("class","vault-lock");
    const body=document.createElementNS(ns,"rect");
    for(const [k,v] of Object.entries({x:"3",y:"7",width:"10",height:"7.5",rx:"2"}))body.setAttribute(k,v);
    const shackle=document.createElementNS(ns,"path");shackle.setAttribute("d","M5.25 7V5a2.75 2.75 0 0 1 5.5 0v2");
    svg.append(body,shackle);return svg;
  }
  function size(bytes){
    if(!Number.isFinite(bytes))return "";
    if(bytes<1024)return bytes+" B";
    return new Intl.NumberFormat(undefined,{maximumFractionDigits:1}).format(bytes/(bytes>=1048576?1048576:1024))+(bytes>=1048576?" MB":" KB");
  }
  // Front matter is shown as a quiet block above the rendered note, not as prose.
  function splitFrontMatter(text){
    if(!text.startsWith("---\n"))return ["",text];
    const end=text.indexOf("\n---",4);
    if(end<0)return ["",text];
    const after=text.indexOf("\n",end+4);
    return [text.slice(4,end),after<0?"":text.slice(after+1)];
  }
  function codeView(text){
    const pre=el("pre",null,"workspace-code"), code=el("code");
    pre.setAttribute("aria-label","File preview");pre.tabIndex=0;
    const lines=text.split("\n");
    if(lines.length>1&&lines.at(-1)==="")lines.pop();
    for(const line of lines)code.append(el("span",line,"workspace-code-line"));
    pre.append(code);
    return pre;
  }

  function mount(host,request,options={}){
    if(!host)return null;
    const tools=el("div",null,"workspace-files-tools"), bar=el("nav",null,"workspace-breadcrumbs");
    const actions=el("div",null,"workspace-files-actions");
    const filter=el("input");filter.type="search";filter.placeholder="Filter names";filter.setAttribute("aria-label","Filter file names");
    const newFile=button("New file",()=>createForm("file")), newFolder=button("New folder",()=>createForm("folder"));
    const trashView=button("Trash",()=>void showTrash()), retry=button("Retry",()=>{});
    const status=el("p",null,"workspace-files-status");status.setAttribute("role","status");
    const layout=el("div",null,"workspace-files-layout"), directory=el("section",null,"workspace-pane workspace-tree-pane");
    const tree=el("ul",null,"workspace-tree"), empty=el("p",null,"note");
    const detail=el("section",null,"workspace-pane workspace-viewer");
    bar.setAttribute("aria-label","File breadcrumbs");tree.setAttribute("aria-label","Folder contents");
    actions.append(filter,newFile,newFolder,trashView,retry);tools.append(bar,actions);
    directory.append(el("h3","Folder contents"),empty,tree);layout.append(directory,detail);
    host.replaceChildren(tools,status,layout);

    let scope="",epoch=0,viewSeq=0,writable=false,folder="",nodes=new Map(),view=null;
    const dirty=()=>view?.editing&&view.editor.value!==view.text;
    const say=message=>{status.textContent=message||"";};

    function blank(){
      view=null;
      detail.replaceChildren(el("h3","Preview"),el("p","Select a file to open it.","note"));
      for(const row of tree.querySelectorAll("[aria-current]"))row.removeAttribute("aria-current");
    }
    function syncWritable(){for(const control of [newFile,newFolder,trashView])control.hidden=!writable;}
    function clear(){
      epoch++;scope=folder="";writable=false;nodes=new Map([["",{ul:tree,open:true,loaded:false}]]);
      bar.replaceChildren();tree.replaceChildren();empty.textContent="";filter.value="";
      retry.hidden=true;say("");syncWritable();blank();
    }
    function failed(error,token,again){
      if(token!==epoch)return;
      if(error.status===401||error.status===403){clear();say(error.message);return;}
      if(again){retry.hidden=false;retry.onclick=()=>{retry.hidden=true;again();};}
      say(error.message);
    }
    const call=body=>request({name:scope,...body});
    function crumbs(){
      const parts=folder.split("/").filter(Boolean);
      const go=path=>{if(!leave())return;selectFolder(path);if(path)showFolder(path);else blank();};
      bar.replaceChildren(button("Files",()=>go("")));
      parts.forEach((part,i)=>bar.append(button(part,()=>go(parts.slice(0,i+1).join("/")))));
      bar.lastElementChild.setAttribute("aria-current","location");
    }
    function selectFolder(path){
      folder=path;crumbs();
      const node=nodes.get(path);
      if(path&&node&&!node.open)void toggle(path);
    }
    function mark(path){
      for(const row of tree.querySelectorAll("[aria-current]"))row.removeAttribute("aria-current");
      tree.querySelector(`[data-path="${CSS.escape(path)}"]`)?.setAttribute("aria-current","true");
    }

    // Folders load lazily; open folders stay open across a refresh after a change.
    async function load(path,keepOpen=new Set()){
      const token=epoch, node=nodes.get(path);
      if(!node)return;
      const reply=await call({op:"list",path});
      if(token!==epoch)return;
      if(path===""){writable=reply.writable===true;syncWritable();}
      for(const key of [...nodes.keys()])if(path===""?key!=="":key.startsWith(path+"/"))nodes.delete(key);
      node.loaded=true;
      node.ul.replaceChildren(...reply.entries.map(entry=>row(join(path,entry.name),entry)));
      if(reply.truncated)node.ul.append(el("li","Showing the first files.","note"));
      if(path==="")empty.textContent=reply.entries.length?"":"This folder is empty.";
      await Promise.all(reply.entries.filter(entry=>entry.kind==="directory"&&keepOpen.has(join(path,entry.name)))
        .map(entry=>openFolder(join(path,entry.name),keepOpen)));
      applyFilter();
      if(view?.path)mark(view.path);
    }
    function row(path,entry){
      const li=el("li"), label=el("span",entry.name);
      const caption=el("small",entry.kind==="directory"?"Folder":size(entry.size));
      if(entry.kind==="directory"){
        const control=button("",()=>{if(!leave())return;selectFolder(path);if(nodes.get(path)?.open&&folder===path&&view?.path===path)void toggle(path);showFolder(path);},"workspace-tree-folder");
        control.setAttribute("aria-label",entry.name);control.setAttribute("aria-expanded","false");control.dataset.path=path;
        control.append(label,caption);
        const ul=el("ul");ul.hidden=true;li.append(control,ul);
        nodes.set(path,{ul,open:false,loaded:false,control});
      }else if(entry.sealed){
        const control=button("",()=>{if(leave())showSealed(path);},"workspace-tree-file workspace-tree-sealed");
        control.setAttribute("aria-label",entry.name+", encrypted note");control.dataset.path=path;
        const name=el("span",null,"workspace-sealed-name");name.append(lockIcon(),label);
        control.append(name,caption);li.append(control);
      }else if(entry.previewable){
        const control=button("",()=>void openFile(path),"workspace-tree-file");
        control.setAttribute("aria-label",entry.name);control.dataset.path=path;control.append(label,caption);li.append(control);
      }else{
        const quiet=el("div",null,"workspace-tree-file");quiet.title="This file cannot be previewed.";quiet.append(label,caption);li.append(quiet);
      }
      li.dataset.name=entry.name.toLowerCase();
      return li;
    }
    async function openFolder(path,keepOpen){
      const node=nodes.get(path);if(!node)return;
      node.open=true;node.ul.hidden=false;node.control?.setAttribute("aria-expanded","true");
      if(!node.loaded)await load(path,keepOpen);
    }
    async function toggle(path){
      const node=nodes.get(path);if(!node)return;
      if(node.open){node.open=false;node.ul.hidden=true;node.control.setAttribute("aria-expanded","false");return;}
      const token=epoch;
      try{await openFolder(path);}catch(error){failed(error,token,()=>void toggle(path));}
    }
    async function refresh(){
      const keep=new Set([...nodes].filter(([key,node])=>key&&node.open).map(([key])=>key)), token=epoch;
      try{await load("",keep);}catch(error){failed(error,token,()=>void refresh());}
    }
    function applyFilter(){
      const needle=filter.value.trim().toLowerCase();
      const walk=ul=>{
        let any=false;
        for(const li of ul.children){
          if(!li.dataset.name){li.hidden=!!needle;continue;}
          const child=li.querySelector(":scope>ul");
          const inside=child?walk(child):false;
          const show=!needle||li.dataset.name.includes(needle)||inside;
          li.hidden=!show;any||=show;
        }
        return any;
      };
      walk(tree);
    }
    filter.oninput=applyFilter;
    tree.onkeydown=event=>{
      const rows=[...tree.querySelectorAll("button[data-path]")].filter(b=>b.offsetParent!==null);
      const at=rows.indexOf(document.activeElement);
      if(at<0)return;
      const path=rows[at].dataset.path, node=nodes.get(path);
      let next=null;
      if(event.key==="ArrowDown")next=rows[at+1];
      else if(event.key==="ArrowUp")next=rows[at-1];
      else if(event.key==="Home")next=rows[0];
      else if(event.key==="End")next=rows.at(-1);
      else if(event.key==="ArrowRight"&&node){if(!node.open)void toggle(path);}
      else if(event.key==="ArrowLeft"){
        if(node?.open)void toggle(path);
        else next=tree.querySelector(`button[data-path="${CSS.escape(parent(path))}"]`);
      }else return;
      event.preventDefault();next?.focus();
    };

    function header(title,path,...controls){
      const head=el("header",null,"workspace-viewer-head"), names=el("div");
      names.append(el("h3",title));if(path)names.append(el("small",path,"workspace-path"));
      const row=el("div",null,"workspace-viewer-actions");row.append(...controls);
      head.append(names,row);return head;
    }
    function leave(){return !dirty()||window.confirm("Discard unsaved changes?");}
    function copyPath(path){
      if(!navigator.clipboard){say("Copy is not available in this browser.");return;}
      navigator.clipboard.writeText(path).then(()=>say("Path copied."),()=>say("Copy is not available in this browser."));
    }
    function showFolder(path){
      view={kind:"folder",path};mark(path);
      const controls=[button("Copy path",()=>copyPath(path))];
      if(writable)controls.push(button("New file here",()=>createForm("file")),button("Rename or move",()=>renameForm(path,"folder")),button("Move to trash",()=>void trash(path)));
      detail.replaceChildren(header(base(path),path,...controls),el("p",writable?"New files and folders go in this folder.":"Folder selected.","note"));
    }
    // Encrypted notes open in Notes; the explorer never shows their text.
    function showSealed(path){
      view={kind:"sealed",path};mark(path);folder=parent(path);crumbs();say("");
      const controls=[button("Copy path",()=>copyPath(path))];
      if(typeof options.openNote==="function")controls.unshift(button("Open in Notes",()=>options.openNote(path),"primary"));
      if(writable)controls.push(button("Rename or move",()=>renameForm(path,"file")),button("Move to trash",()=>void trash(path)));
      const card=el("div",null,"workspace-sealed");
      const badge=el("span",null,"vault-seal");badge.append(lockIcon(),el("span","Encrypted on disk"));
      card.append(badge,el("p","This note is stored encrypted. Agents, terminals and other apps on the host only see ciphertext. Open it in Notes to read or edit it."));
      detail.replaceChildren(header(base(path).replace(/\.md\.enc$/i,""),path,...controls),card);
    }
    async function openFile(path,edit=false){
      if(sealed(path)){if(leave())showSealed(path);return;}
      if(!leave())return;
      const token=epoch, mine=++viewSeq;say("Loading file…");retry.hidden=true;
      try{
        const reply=await call({op:"preview",path});
        if(token!==epoch||mine!==viewSeq)return;
        folder=parent(reply.path);crumbs();say("");
        view={kind:"file",path:reply.path,text:reply.text,revision:reply.revision,editing:false,source:false};
        mark(reply.path);
        if(edit&&writable)startEdit();else renderFile();
      }catch(error){failed(error,token,()=>void openFile(path,edit));}
    }
    function renderFile(){
      const {path,text}=view, rich=markdown(path)&&typeof window.renderChatMarkdown==="function";
      const controls=[button("Copy path",()=>copyPath(path))];
      if(rich)controls.push(button(view.source?"Show rendered":"Show source",()=>{view.source=!view.source;renderFile();}));
      if(writable)controls.push(button("Edit",startEdit),button("Rename or move",()=>renameForm(path,"file")),button("Move to trash",()=>void trash(path)));
      const body=el("div",null,"workspace-viewer-body");
      if(rich&&!view.source){
        const [front,rest]=splitFrontMatter(text), rendered=el("div",null,"workspace-markdown");
        rendered.setAttribute("aria-label","File preview");
        if(front){const props=el("pre",front,"workspace-front-matter");props.setAttribute("aria-label","Note properties");body.append(props);}
        window.renderChatMarkdown(rendered,rest);body.append(rendered);
      }else body.append(codeView(text));
      detail.replaceChildren(header(base(path),path,...controls),body);
    }
    function startEdit(){
      const editor=el("textarea",null,"workspace-editor");editor.value=view.text;editor.spellcheck=markdown(view.path);
      editor.setAttribute("aria-label","Edit "+base(view.path));
      const save=button("Save",()=>void saveEdit(),"primary");
      const cancel=button("Cancel",()=>{if(leave()){view.editing=false;renderFile();}});
      const notice=el("div",null,"workspace-conflict");notice.hidden=true;notice.setAttribute("role","alert");
      editor.onkeydown=event=>{if((event.ctrlKey||event.metaKey)&&event.key.toLowerCase()==="s"){event.preventDefault();void saveEdit();}};
      Object.assign(view,{editing:true,editor,notice});
      detail.replaceChildren(header(base(view.path),view.path,save,cancel),notice,editor);
      editor.focus();
    }
    async function saveEdit(){
      if(!view?.editing)return;
      const {path,editor,notice,revision}=view, token=epoch;say("Saving…");
      try{
        const reply=await call({op:"write",path,text:editor.value,revision});
        if(token!==epoch)return;
        Object.assign(view,{text:editor.value,revision:reply.revision,editing:false});
        renderFile();say("Saved.");
      }catch(error){
        if(token!==epoch)return;
        if(error.status===409){
          notice.hidden=false;say("");
          notice.replaceChildren(el("p","This file changed since you opened it. Copy your text if you need it, then reload the newer version."),
            button("Reload file",()=>{view.editing=false;void openFile(path,true);}));
        }else failed(error,token);
      }
    }
    function inlineForm(title,label,value,submitLabel,onsubmit){
      if(!leave())return;
      view={kind:"form"};
      const form=el("form",null,"workspace-form"), input=el("input"), caption=el("label",label);
      input.value=value;input.required=true;input.maxLength=1024;caption.append(input);
      const submit=el("button",submitLabel,"primary");submit.type="submit";
      form.append(caption,submit,button("Cancel",blank));
      form.onsubmit=event=>{event.preventDefault();void onsubmit(input.value.trim());};
      detail.replaceChildren(header(title,""),form);input.focus();input.select();
    }
    function createForm(kind){
      const where=folder||"Files", file=kind==="file";
      inlineForm(file?"New file":"New folder",file?`Name, in ${where}`:`Folder name, in ${where}`,
        file?"Untitled.md":"New folder",file?"Create file":"Create folder",async name=>{
          if(!name)return;
          let leaf=file&&!name.includes(".")?name+".md":name;
          if(file&&isPrivate(folder)&&markdown(leaf))leaf+=".enc";
          const path=join(folder,leaf), token=epoch;
          try{
            if(file)await call({op:"write",path,text:""});else await call({op:"mkdir",path});
            if(token!==epoch)return;
            await refresh();
            if(file){await openFile(path,true);say(sealed(path)?"Encrypted note created.":"File created.");}
            else{selectFolder(path);showFolder(path);say("Folder created.");}
          }catch(error){failed(error,token);}
        });
    }
    function renameForm(path,kind){
      inlineForm(`Rename or move ${kind}`,"New path from the workspace root",path,"Save",async to=>{
        if(!to||to===path){blank();return;}
        const token=epoch;
        try{
          const reply=await call({op:"rename",path,to});
          if(token!==epoch)return;
          const moved=reply.path??to;
          if(folder===path||folder.startsWith(path+"/")){folder=parent(moved);crumbs();}
          await refresh();
          if(kind==="file")await openFile(moved);else{selectFolder(moved);showFolder(moved);}
          say(sealed(moved)&&!sealed(path)?"Encrypted and moved to "+moved+".":sealed(path)&&!sealed(moved)?"Decrypted and moved to "+moved+".":"Moved to "+moved+".");
        }catch(error){failed(error,token);}
      });
    }
    async function trash(path){
      const token=epoch;
      try{
        const reply=await call({op:"trash",path});
        if(token!==epoch)return;
        if(view?.path===path||view?.path?.startsWith(path+"/"))blank();
        if(folder===path||folder.startsWith(path+"/")){folder=parent(path);crumbs();}
        await refresh();
        say(base(path)+" moved to trash.");
        const undo=button("Undo",()=>{undo.remove();void restore(reply.id);});
        status.append(" ",undo);
      }catch(error){failed(error,token);}
    }
    async function restore(id){
      const token=epoch;
      try{
        const reply=await call({op:"restore",id});
        if(token!==epoch)return;
        await refresh();
        if(view?.kind==="trash")await showTrash();
        say("Restored "+reply.path+".");
      }catch(error){failed(error,token);}
    }
    async function showTrash(){
      if(!leave())return;
      const token=epoch;say("Loading trash…");
      try{
        const reply=await call({op:"trash_list"});
        if(token!==epoch)return;
        view={kind:"trash"};say("");
        const list=el("ul",null,"workspace-trash-list");
        const when=new Intl.DateTimeFormat(undefined,{dateStyle:"medium",timeStyle:"short"});
        for(const entry of reply.entries){
          const li=el("li"), names=el("div");
          names.append(el("span",entry.original),el("small",`${entry.kind==="directory"?"Folder":"File"}, ${when.format(new Date(entry.trashed_at))}`));
          li.append(names,button("Restore",()=>void restore(entry.id)));list.append(li);
        }
        detail.replaceChildren(header("Trash","",button("Close",blank)),
          reply.entries.length?list:el("p","Trash is empty.","note"),
          el("p","Trashed items stay in the hidden .trash folder of this workspace until someone removes them on the host.","note"));
      }catch(error){failed(error,token,()=>void showTrash());}
    }
    function open(name){
      clear();scope=name;crumbs();
      const token=epoch;say("Loading files…");
      load("").then(()=>{if(token===epoch)say("");},error=>failed(error,token,()=>open(name)));
    }
    clear();
    return {open,clear};
  }
  window.laurenWorkspaceFiles={mount};
})();
