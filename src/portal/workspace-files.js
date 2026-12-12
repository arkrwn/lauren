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
  // The server keeps the same limits; these only save a wasted round trip.
  const MAX_UPLOAD=4*1024*1024;
  const extension=path=>{const name=base(path), dot=name.lastIndexOf(".");return dot>0?name.slice(dot+1).toLowerCase():"";};
  const imageType=path=>["png","jpg","jpeg","gif","webp"].includes(extension(path));
  const KINDS={png:"PNG image",jpg:"JPEG image",jpeg:"JPEG image",gif:"GIF image",webp:"WebP image",pdf:"PDF document",zip:"ZIP archive",gz:"Compressed file",tgz:"Compressed archive",tar:"Archive",docx:"Word document",xlsx:"Excel workbook",pptx:"PowerPoint deck",mp3:"Audio",wav:"Audio",mp4:"Video",mov:"Video"};
  const kindOf=path=>KINDS[extension(path)]||(extension(path)?extension(path).toUpperCase()+" file":"File");
  function withNumber(name,n){
    const dot=name.toLowerCase().endsWith(".md.enc")?name.length-7:name.lastIndexOf(".");
    return dot>0?`${name.slice(0,dot)} (${n})${name.slice(dot)}`:`${name} (${n})`;
  }
  function asBase64(file){
    return new Promise((resolve,reject)=>{
      const reader=new FileReader();
      reader.onload=()=>{const text=String(reader.result);resolve(text.slice(text.indexOf(",")+1));};
      reader.onerror=()=>reject(Error(`Could not read ${file.name}.`));
      reader.readAsDataURL(file);
    });
  }
  function bytesOf(data){
    const raw=atob(data), out=new Uint8Array(raw.length);
    for(let i=0;i<raw.length;i++)out[i]=raw.charCodeAt(i);
    return out;
  }
  function saveBlob(name,blob){
    const href=URL.createObjectURL(blob), link=el("a");
    link.href=href;link.download=name;link.hidden=true;document.body.append(link);link.click();link.remove();
    setTimeout(()=>URL.revokeObjectURL(href),1000);
  }
  function fileIcon(path){
    const badge=el("span",extension(path).slice(0,4)||"file","workspace-file-badge");
    badge.dataset.kind=imageType(path)?"image":extension(path)==="pdf"?"pdf":"file";badge.setAttribute("aria-hidden","true");
    return badge;
  }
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
    const finder=el("input");finder.type="search";finder.placeholder="Search in files";finder.maxLength=200;finder.enterKeyHint="search";
    finder.setAttribute("aria-label","Search inside the files of the open folder, press Enter");
    finder.onkeydown=event=>{if(event.key==="Enter"){event.preventDefault();void runFind();}};
    const zipNow=button("Download folder",()=>void downloadZip(folder));zipNow.title="Download the open folder as a zip file, up to 4 MB";
    const newFile=button("New file",()=>createForm("file")), newFolder=button("New folder",()=>createForm("folder"));
    const picker=el("input");picker.type="file";picker.multiple=true;picker.hidden=true;picker.tabIndex=-1;
    const upload=button("Upload",()=>{if(leave())picker.click();});upload.title="Upload files into the open folder, up to 4 MB each";
    picker.onchange=()=>{const chosen=[...picker.files];picker.value="";void uploadFiles(chosen,folder);};
    const trashView=button("Trash",()=>void showTrash()), retry=button("Retry",()=>{});
    const status=el("p",null,"workspace-files-status");status.setAttribute("role","status");
    const layout=el("div",null,"workspace-files-layout"), directory=el("section",null,"workspace-pane workspace-tree-pane");
    const tree=el("ul",null,"workspace-tree"), empty=el("p",null,"note");
    const detail=el("section",null,"workspace-pane workspace-viewer");
    const dropHint=el("div",null,"workspace-drop-hint");dropHint.setAttribute("aria-hidden","true");dropHint.hidden=true;
    bar.setAttribute("aria-label","File breadcrumbs");tree.setAttribute("aria-label","Folder contents");
    actions.append(filter,finder,zipNow,upload,newFile,newFolder,trashView,retry,picker);tools.append(bar,actions);
    directory.append(el("h3","Folder contents"),empty,tree);layout.append(directory,detail,dropHint);
    host.replaceChildren(tools,status,layout);

    let scope="",epoch=0,viewSeq=0,writable=false,folder="",nodes=new Map(),view=null,shownUrl=null,uploading=false;
    // Every view change goes through paint, which frees the last picture.
    function paint(...children){
      if(shownUrl){URL.revokeObjectURL(shownUrl);shownUrl=null;}
      detail.replaceChildren(...children);
      detail.classList.remove("is-entering");void detail.offsetWidth;detail.classList.add("is-entering");
    }
    const dirty=()=>view?.editing&&view.editor.value!==view.text;
    const say=message=>{status.textContent=message||"";};

    function blank(){
      view=null;
      paint(el("h3","Preview"),el("p","Select a file to open it.","note"));
      for(const row of tree.querySelectorAll("[aria-current]"))row.removeAttribute("aria-current");
    }
    function syncWritable(){for(const control of [upload,newFile,newFolder,trashView])control.hidden=!writable;}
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
        control.setAttribute("aria-label",entry.name);control.setAttribute("aria-expanded","false");control.dataset.path=path;control.dataset.kind="folder";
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
        const control=button("",()=>{if(leave())showBinary(path,entry);},"workspace-tree-file workspace-tree-binary");
        control.setAttribute("aria-label",`${entry.name}, ${kindOf(path)}`);control.dataset.path=path;
        const name=el("span",null,"workspace-binary-name");name.append(fileIcon(path),label);
        control.append(name,caption);li.append(control);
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
      const controls=[button("Download as zip",()=>void downloadZip(path)),button("Copy path",()=>copyPath(path))];
      if(writable)controls.push(button("New file here",()=>createForm("file")),button("Rename or move",()=>renameForm(path,"folder")),button("Move to trash",()=>void trash(path)));
      paint(header(base(path),path,...controls),el("p",writable?"New files and folders go in this folder.":"Folder selected.","note"));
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
      paint(header(base(path).replace(/\.md\.enc$/i,""),path,...controls),card);
    }
    async function fetchFile(path){
      const reply=await call({op:"download",path});
      return {...reply,bytes:bytesOf(reply.data)};
    }
    async function download(path,cached){
      const token=epoch;
      try{
        if(!cached)say("Preparing download…");
        const file=cached||await fetchFile(path);
        if(token!==epoch)return;
        saveBlob(base(path),new Blob([file.bytes],{type:"application/octet-stream"}));
        if(!cached)say("");
      }catch(error){failed(error,token);}
    }
    // Files that are not text: details, a picture when it is one, and a download.
    function showBinary(path,entry){
      const mine=++viewSeq, token=epoch;
      view={kind:"binary",path};mark(path);folder=parent(path);crumbs();say("");
      let cached=null;
      const controls=[];
      if(entry.downloadable)controls.push(button("Download",()=>void download(path,cached),"primary"));
      controls.push(button("Copy path",()=>copyPath(path)));
      if(writable)controls.push(button("Rename or move",()=>renameForm(path,"file")),button("Move to trash",()=>void trash(path)));
      const card=el("div",null,"workspace-binary"), facts=el("dl",null,"workspace-binary-facts");
      for(const [term,value] of [["Type",kindOf(path)],["Size",size(entry.size)]]){facts.append(el("dt",term),el("dd",value));}
      const art=el("div",null,"workspace-binary-art");art.append(fileIcon(path));
      card.append(art,facts);
      const note=el("p",null,"note");
      if(!entry.downloadable)note.textContent="Files over 4 MB can't be opened or downloaded here. Copy them on the host instead.";
      else if(entry.size>1024*1024&&!imageType(path))note.textContent="This file has no preview here. Download it to open it on your device.";
      else if(!imageType(path))note.textContent="This file type has no preview here. Download it to open it on your device.";
      card.append(note);
      paint(header(base(path),path,...controls),card);
      if(!entry.downloadable||!imageType(path))return;
      const frame=el("figure",null,"workspace-image is-loading");frame.setAttribute("aria-busy","true");
      frame.append(el("span","Loading preview…","note"));art.replaceWith(frame);note.remove();
      fetchFile(path).then(file=>{
        if(token!==epoch||mine!==viewSeq)return;
        cached=file;frame.removeAttribute("aria-busy");
        if(!file.image){frame.replaceChildren(el("span","This file is not a picture it can show. Download it to check it.","note"));frame.classList.remove("is-loading");return;}
        shownUrl=URL.createObjectURL(new Blob([file.bytes],{type:file.mime}));
        const img=el("img");img.alt=base(path);img.decoding="async";
        img.onload=()=>{frame.classList.remove("is-loading");caption.textContent=`${img.naturalWidth} × ${img.naturalHeight} px`;};
        img.onerror=()=>{frame.classList.remove("is-loading");frame.replaceChildren(el("span","The picture could not be shown. Download it to open it.","note"));};
        const caption=el("figcaption");img.src=shownUrl;frame.replaceChildren(img,caption);
      },error=>{
        if(token!==epoch||mine!==viewSeq)return;
        frame.classList.remove("is-loading");frame.removeAttribute("aria-busy");frame.replaceChildren(el("span",error.message,"note"));
      });
    }
    async function uploadOne(file,where){
      const data=await asBase64(file);
      for(let n=1;n<=50;n++){
        const name=n===1?file.name:withNumber(file.name,n);
        try{return {...await call({op:"upload",path:join(where,name),data}),renamed:n>1};}
        catch(error){if(error.status!==409)throw error;}
      }
      throw Error(`${file.name} already exists many times over. Rename it first.`);
    }
    async function uploadFiles(list,where){
      if(!writable||uploading||!list.length)return;
      const token=epoch, big=list.filter(file=>file.size>MAX_UPLOAD), ready=list.filter(file=>file.size<=MAX_UPLOAD);
      uploading=true;upload.disabled=true;
      const meter=el("progress");meter.max=ready.length||1;meter.value=0;meter.className="workspace-upload-meter";
      const done=[];let renamed=0,sealedCount=0,failure=null;
      try{
        for(const [i,file] of ready.entries()){
          if(token!==epoch)return;
          status.replaceChildren(`Uploading ${i+1} of ${ready.length}: ${file.name}`,meter);
          try{
            const reply=await uploadOne(file,where);
            done.push(reply.path);renamed+=reply.renamed?1:0;sealedCount+=reply.sealed?1:0;
          }catch(error){if(error.status===401||error.status===403)throw error;failure??=error.message;}
          meter.value=i+1;
        }
        if(token!==epoch)return;
        if(done.length){
          if(where)await openFolder(where);
          await refresh();
          folder=where;crumbs();
          for(const path of done)tree.querySelector(`[data-path="${CSS.escape(path)}"]`)?.classList.add("is-new");
          mark(done.at(-1));
        }
        const parts=[];
        if(done.length)parts.push(done.length===1?`Uploaded ${base(done[0])}.`:`Uploaded ${done.length} files.`);
        if(sealedCount)parts.push(sealedCount===1?"The note was encrypted in Private.":`${sealedCount} notes were encrypted in Private.`);
        if(renamed)parts.push(renamed===1?"One got a number added because the name was taken.":`${renamed} got a number added because the names were taken.`);
        if(big.length)parts.push(big.length===1?`${big[0].name} is over 4 MB and was skipped.`:`${big.length} files over 4 MB were skipped.`);
        if(failure)parts.push(failure);
        say(parts.join(" "));
      }catch(error){failed(error,token);}
      finally{uploading=false;upload.disabled=false;}
    }
    // Drop files on the explorer to upload them into the folder under the pointer.
    let dragDepth=0;
    const carriesFiles=event=>writable&&!uploading&&[...(event.dataTransfer?.types||[])].includes("Files");
    const dropFolder=event=>{
      const target=event.target.closest?.("[data-kind=folder]");
      return target&&tree.contains(target)?target.dataset.path:folder;
    };
    function markDrop(path){
      for(const node of tree.querySelectorAll(".is-drop-target"))node.classList.remove("is-drop-target");
      if(path)tree.querySelector(`[data-kind=folder][data-path="${CSS.escape(path)}"]`)?.classList.add("is-drop-target");
      dropHint.textContent=`Drop to upload into ${path||"Files"}`+(isPrivate(path)?". Notes are encrypted.":"");
    }
    function endDrag(){dragDepth=0;layout.classList.remove("is-dropping");dropHint.hidden=true;markDrop(null);}
    layout.addEventListener("dragenter",event=>{if(!carriesFiles(event))return;event.preventDefault();dragDepth++;layout.classList.add("is-dropping");dropHint.hidden=false;markDrop(dropFolder(event));});
    layout.addEventListener("dragover",event=>{if(!carriesFiles(event))return;event.preventDefault();event.dataTransfer.dropEffect="copy";markDrop(dropFolder(event));});
    layout.addEventListener("dragleave",event=>{if(!carriesFiles(event))return;if(--dragDepth<=0)endDrag();});
    layout.addEventListener("drop",event=>{
      if(!carriesFiles(event))return;
      event.preventDefault();const where=dropFolder(event);endDrag();
      if(leave())void uploadFiles([...event.dataTransfer.files],where);
    });
    async function openFile(path,edit=false,line=0){
      if(sealed(path)){if(leave())showSealed(path);return;}
      if(!leave())return;
      const token=epoch, mine=++viewSeq;say("Loading file…");retry.hidden=true;
      try{
        const reply=await call({op:"preview",path});
        if(token!==epoch||mine!==viewSeq)return;
        folder=parent(reply.path);crumbs();say("");
        view={kind:"file",path:reply.path,text:reply.text,revision:reply.revision,editing:false,source:line>0};
        mark(reply.path);
        if(edit&&writable)startEdit();else renderFile();
        if(line>0&&!view.editing){
          const target=detail.querySelectorAll(".workspace-code-line")[line-1];
          if(target){target.classList.add("is-hit");target.scrollIntoView({block:"center"});}
        }
      }catch(error){failed(error,token,()=>void openFile(path,edit));}
    }
    function renderFile(){
      const {path,text}=view, rich=markdown(path)&&typeof window.renderChatMarkdown==="function";
      const controls=[button("Copy path",()=>copyPath(path)),button("Download",()=>saveBlob(base(path),new Blob([text],{type:"text/plain"}))),button("History",()=>void showHistory(path))];
      if(rich)controls.push(button(view.source?"Show rendered":"Show source",()=>{view.source=!view.source;renderFile();}));
      if(writable)controls.push(button("Edit",startEdit),button("Rename or move",()=>renameForm(path,"file")),button("Move to trash",()=>void trash(path)));
      const body=el("div",null,"workspace-viewer-body");
      if(rich&&!view.source){
        const [front,rest]=splitFrontMatter(text), rendered=el("div",null,"workspace-markdown");
        rendered.setAttribute("aria-label","File preview");
        if(front){const props=el("pre",front,"workspace-front-matter");props.setAttribute("aria-label","Note properties");body.append(props);}
        window.renderChatMarkdown(rendered,rest);body.append(rendered);
      }else body.append(codeView(text));
      paint(header(base(path),path,...controls),body);
    }
    function startEdit(){
      const editor=el("textarea",null,"workspace-editor");editor.value=view.text;editor.spellcheck=markdown(view.path);
      editor.setAttribute("aria-label","Edit "+base(view.path));
      const save=button("Save",()=>void saveEdit(),"primary");
      const cancel=button("Cancel",()=>{if(leave()){view.editing=false;renderFile();}});
      const notice=el("div",null,"workspace-conflict");notice.hidden=true;notice.setAttribute("role","alert");
      editor.onkeydown=event=>{if((event.ctrlKey||event.metaKey)&&event.key.toLowerCase()==="s"){event.preventDefault();void saveEdit();}};
      Object.assign(view,{editing:true,editor,notice});
      paint(header(base(view.path),view.path,save,cancel),notice,editor);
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
    // A folder, or the whole workspace, as one zip download.
    async function downloadZip(path){
      const token=epoch;say(`Packing ${path?base(path):"the workspace"}…`);
      try{
        const reply=await call({op:"zip",path});
        if(token!==epoch)return;
        saveBlob(reply.name,new Blob([bytesOf(reply.data)],{type:"application/zip"}));
        const parts=[`Downloaded ${reply.name} with ${reply.files===1?"1 file":reply.files+" files"}.`];
        if(reply.sealed)parts.push(reply.sealed===1?"1 encrypted note was left out; it opens in Notes.":`${reply.sealed} encrypted notes were left out; they open in Notes.`);
        if(reply.skipped)parts.push(reply.skipped===1?"1 file was left out because one download holds up to 4 MB.":`${reply.skipped} files were left out because one download holds up to 4 MB.`);
        say(parts.join(" "));
      }catch(error){failed(error,token);}
    }
    function highlight(text,query){
      const out=document.createDocumentFragment(), lower=text.toLowerCase(), want=query.toLowerCase();
      if(lower.length!==text.length){out.append(text);return out;}
      let at=0;
      for(let hit=lower.indexOf(want);hit>=0;hit=lower.indexOf(want,at)){
        out.append(text.slice(at,hit),el("mark",text.slice(hit,hit+want.length)));at=hit+want.length;
      }
      out.append(text.slice(at));return out;
    }
    // Lines that contain the words, in text files and readable Private notes.
    async function runFind(){
      const query=finder.value.trim();
      if(!query)return;
      if([...query].length<2){say("Type at least 2 characters to search inside files.");return;}
      if(!leave())return;
      const token=epoch, mine=++viewSeq, where=folder;say("Searching…");
      try{
        const reply=await call({op:"find",path:where,query});
        if(token!==epoch||mine!==viewSeq)return;
        say("");view={kind:"find",path:null};mark("");
        const groups=new Map();
        for(const hit of reply.hits){if(!groups.has(hit.path))groups.set(hit.path,[]);groups.get(hit.path).push(hit);}
        const list=el("ul",null,"workspace-find-list");
        for(const [path,hits] of groups){
          const li=el("li"), openIt=line=>{
            if(sealed(path)){if(typeof options.openNote==="function")options.openNote(path);else showSealed(path);}
            else void openFile(path,false,line);
          };
          const name=button("",()=>openIt(0),"workspace-find-file");
          if(sealed(path))name.append(lockIcon());
          name.append(el("span",path.replace(/\.enc$/i,"")));
          const lines=el("ol",null,"workspace-find-lines");
          for(const hit of hits){
            const item=el("li"), go=button("",()=>openIt(hit.line));
            go.append(el("span",String(hit.line),"workspace-find-number"),el("span",null,"workspace-find-text"));
            go.lastChild.append(highlight(hit.text,query));
            go.setAttribute("aria-label",`Line ${hit.line}: ${hit.text}`);
            item.append(go);lines.append(item);
          }
          li.append(name,lines);list.append(li);
        }
        const count=reply.hits.length, notes=[];
        notes.push(count?`${count===1?"1 match":count+" matches"} in ${groups.size===1?"1 file":groups.size+" files"}, out of ${reply.files} searched.`:`No matches in ${reply.files===1?"1 file":reply.files+" files"}.`);
        if(reply.truncated)notes.push("The search stopped early; open a smaller folder to search all of it.");
        if(reply.locked)notes.push(reply.locked===1?"1 encrypted note could not be opened with this server's key.":`${reply.locked} encrypted notes could not be opened with this server's key.`);
        paint(header(`Search: ${query}`,where||"All files",button("Close",blank)),el("p",notes.join(" "),"note"),...(count?[list]:[]));
      }catch(error){failed(error,token,()=>void runFind());}
    }
    // Earlier versions of a text file, kept when it is saved.
    async function showHistory(path){
      if(!leave())return;
      const token=epoch, mine=++viewSeq;say("Loading versions…");
      try{
        const reply=await call({op:"history",path});
        if(token!==epoch||mine!==viewSeq)return;
        say("");view={kind:"history",path};
        const when=new Intl.DateTimeFormat(undefined,{dateStyle:"medium",timeStyle:"short"});
        const list=el("ul",null,"workspace-history-list"), shown=el("div",null,"workspace-history-view");
        const back=button("Back to file",()=>void openFile(path));
        for(const version of reply.versions){
          const li=el("li"), pick=button("",async()=>{
            for(const b of list.querySelectorAll("button"))b.setAttribute("aria-pressed",String(b===pick));
            shown.replaceChildren(el("p","Loading…","note"));
            try{
              const old=await call({op:"version",path,id:version.id});
              if(token!==epoch||view?.kind!=="history"||pick.getAttribute("aria-pressed")!=="true")return;
              const row=el("div",null,"workspace-viewer-actions");
              if(writable)row.append(button("Restore this version",()=>void restoreVersion(path,old),"primary"));
              row.append(button("Download",()=>saveBlob(base(path),new Blob([old.text],{type:"text/plain"}))));
              shown.replaceChildren(row,codeView(old.text));
            }catch(error){shown.replaceChildren(el("p",error.message,"note"));}
          },"workspace-history-item");
          pick.setAttribute("aria-pressed","false");
          pick.append(el("span",when.format(new Date(version.saved_at))),el("small",size(version.size)));
          li.append(pick);list.append(li);
        }
        paint(header("History of "+base(path),path,back),
          el("p",reply.versions.length?"Pick a version to see it. Restoring keeps the current text as a version too.":"No earlier versions yet. Lauren keeps the text a save replaces, at most once every five minutes.","note"),
          ...(reply.versions.length?[list,shown]:[]));
        list.querySelector("button")?.click();
      }catch(error){failed(error,token,()=>void showHistory(path));}
    }
    async function restoreVersion(path,old){
      const token=epoch;say("Restoring…");
      try{
        const current=await call({op:"preview",path});
        await call({op:"write",path,text:old.text,revision:current.revision,keep:true});
        if(token!==epoch)return;
        await openFile(path);
        say("Restored the earlier version. The text it replaced is kept in history.");
      }catch(error){failed(error,token);}
    }
    function inlineForm(title,label,value,submitLabel,onsubmit){
      if(!leave())return;
      view={kind:"form"};
      const form=el("form",null,"workspace-form"), input=el("input"), caption=el("label",label);
      input.value=value;input.required=true;input.maxLength=1024;caption.append(input);
      const submit=el("button",submitLabel,"primary");submit.type="submit";
      form.append(caption,submit,button("Cancel",blank));
      form.onsubmit=event=>{event.preventDefault();void onsubmit(input.value.trim());};
      paint(header(title,""),form);input.focus();input.select();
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
        paint(header("Trash","",button("Close",blank)),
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
