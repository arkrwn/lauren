(() => {
  "use strict";
  // Notes vault: Markdown files in the profile workspace, laid out like a
  // desktop notes app. Files stay plain .md so other editors can open them,
  // except notes in the Private folder, which the server keeps encrypted as
  // .md.enc files.
  const el=(tag,text,cls)=>{const node=document.createElement(tag);if(text!==undefined&&text!==null)node.textContent=text;if(cls)node.className=cls;return node;};
  const button=(label,click,cls)=>{const b=el("button",label,cls);b.type="button";b.onclick=click;return b;};
  const join=(...parts)=>parts.filter(Boolean).join("/");
  const parent=path=>path.includes("/")?path.slice(0,path.lastIndexOf("/")):"";
  const NOTE_EXT=/\.(md|markdown)(\.enc)?$/i;
  const stem=path=>path.split("/").at(-1).replace(NOTE_EXT,"");
  const PRIVATE="Private";
  const isPrivate=path=>path===PRIVATE||path.startsWith(PRIVATE+"/");
  const isSealed=path=>/\.md\.enc$/i.test(path);
  const noteExt=folder=>isPrivate(folder)?".md.enc":".md";
  const shown=path=>path.replace(/\.enc$/i,"");
  const SVG="http://www.w3.org/2000/svg";
  function lockIcon(cls="vault-lock"){
    const svg=document.createElementNS(SVG,"svg");
    svg.setAttribute("viewBox","0 0 16 16");svg.setAttribute("aria-hidden","true");svg.setAttribute("focusable","false");svg.setAttribute("class",cls);
    const body=document.createElementNS(SVG,"rect");
    for(const [k,v] of Object.entries({x:"3",y:"7",width:"10",height:"7.5",rx:"2"}))body.setAttribute(k,v);
    const shackle=document.createElementNS(SVG,"path");shackle.setAttribute("d","M5.25 7V5a2.75 2.75 0 0 1 5.5 0v2");
    svg.append(body,shackle);return svg;
  }
  const MAX_TABS=8, SAVE_DELAY=1000, INDEX_DELAY=2500, MAX_CHARS=200000;
  // Templates are plain notes in this folder; Today opens Daily/<date>.md.
  const TEMPLATES="Templates", DAILY="Daily";
  const isTemplate=path=>path.startsWith(TEMPLATES+"/")&&/\.(md|markdown)$/i.test(path);
  const pad=n=>String(n).padStart(2,"0");
  const dayName=(now=new Date())=>`${now.getFullYear()}-${pad(now.getMonth()+1)}-${pad(now.getDate())}`;
  // Fills {{date}}, {{time}}, {{weekday}} and {{title}} in a template.
  function fillTemplate(text,title){
    const now=new Date();
    const values={date:dayName(now),time:`${pad(now.getHours())}:${pad(now.getMinutes())}`,
      weekday:new Intl.DateTimeFormat(undefined,{weekday:"long"}).format(now),title};
    return text.replace(/\{\{\s*(date|time|weekday|title)\s*\}\}/gi,(_,key)=>values[key.toLowerCase()]);
  }
  const SAMPLE_TEMPLATE="---\ntags: [meeting]\n---\n# {{title}}\n\n{{weekday}} {{date}}, {{time}}\n\n## Notes\n\n## Next steps\n- [ ] \n";
  const when=new Intl.DateTimeFormat(undefined,{dateStyle:"medium",timeStyle:"short"});
  function ago(millis){
    const minutes=Math.round((Date.now()-millis)/60000);
    if(minutes<1)return "just now";
    const words=new Intl.RelativeTimeFormat(undefined,{numeric:"auto"});
    if(minutes<60)return words.format(-minutes,"minute");
    if(minutes<1440)return words.format(-Math.round(minutes/60),"hour");
    return words.format(-Math.round(minutes/1440),"day");
  }
  const TAG=/^[\p{L}\p{N}_\/-]{1,64}$/u;
  // Pictures pasted or dropped into a note go to this folder and are embedded
  // as ![[Attachments/name.png]], the way Obsidian does it.
  const ATTACHMENTS="Attachments", MAX_PICTURE=4*1024*1024;
  const PICTURE=/\.(png|jpe?g|gif|webp)$/i;
  const PICTURE_TYPES={"image/png":"png","image/jpeg":"jpg","image/gif":"gif","image/webp":"webp"};
  const EMBED=/!\[\[([^\[\]\n|#]{1,256}\.(?:png|jpe?g|gif|webp))(?:\|(\d{1,4}))?\]\]/gi;
  function asBase64(file){
    return new Promise((resolve,reject)=>{
      const reader=new FileReader();
      reader.onload=()=>{const text=String(reader.result);resolve(text.slice(text.indexOf(",")+1));};
      reader.onerror=()=>reject(Error("Could not read the picture."));
      reader.readAsDataURL(file);
    });
  }
  function bytesOf(data){
    const raw=atob(data), out=new Uint8Array(raw.length);
    for(let i=0;i<raw.length;i++)out[i]=raw.charCodeAt(i);
    return out;
  }

  function safeName(value){
    return value.normalize("NFKC").replace(/[\x00-\x1f\x7f\\/:*?"<>|]+/g," ").replace(/\s+/g," ").trim().replace(/^\.+/,"").slice(0,120);
  }
  function splitNote(text){
    const lines=text.split("\n");
    if(lines[0]!=="---")return {front:null,body:text};
    const end=lines.findIndex((line,i)=>i>0&&(line.trim()==="---"||line.trim()==="..."));
    if(end<0)return {front:null,body:text};
    return {front:lines.slice(1,end),body:lines.slice(end+1).join("\n")};
  }
  const compose=tab=>tab.front?"---\n"+(tab.front.length?tab.front.join("\n")+"\n":"")+"---\n"+tab.body:tab.body;
  const clean=value=>value.trim().replace(/^["']|["']$/g,"").replace(/^#/,"").trim().toLowerCase();
  function readProps(front){
    const props={tags:[],pinned:false};
    if(!front)return props;
    front.forEach((line,i)=>{
      const tags=/^tags:\s*(.*)$/i.exec(line);
      if(tags){
        const value=tags[1].trim();
        if(value.startsWith("["))props.tags=value.replace(/^\[|\]$/g,"").split(",").map(clean).filter(Boolean);
        else if(value)props.tags=value.split(",").map(clean).filter(Boolean);
        else for(const next of front.slice(i+1)){const item=/^\s+-\s*(.+)$/.exec(next);if(!item)break;props.tags.push(clean(item[1]));}
      }
      if(/^pinned:\s*(true|yes)\s*$/i.test(line))props.pinned=true;
    });
    props.tags=[...new Set(props.tags)];
    return props;
  }
  function writeProps(front,tags,pinned){
    const out=[];let at=-1,skipping=false;
    for(const line of front??[]){
      if(skipping&&/^\s+-\s*/.test(line))continue;
      skipping=false;
      if(/^tags:/i.test(line)){if(at<0)at=out.length;skipping=true;continue;}
      if(/^pinned:/i.test(line)){if(at<0)at=out.length;continue;}
      out.push(line);
    }
    const added=[];
    if(tags.length)added.push("tags: ["+tags.join(", ")+"]");
    if(pinned)added.push("pinned: true");
    out.splice(at<0?out.length:at,0,...added);
    return out.length||front?.length?out:null;
  }
  function parseTags(value){
    const tags=[...new Set(value.split(/[,\s]+/).map(clean).filter(Boolean))];
    if(tags.length>32)throw Error("Use up to 32 tags.");
    if(tags.some(tag=>!TAG.test(tag)||/^\d+$/.test(tag)))throw Error("Tags use letters, digits, '-', '_' or '/', and are not only digits.");
    return tags;
  }
  function headings(body){
    const out=[];let fenced=false;
    for(const [index,line] of body.split("\n").entries()){
      if(/^\s{0,3}(```|~~~)/.test(line)){fenced=!fenced;continue;}
      const match=!fenced&&/^ {0,3}(#{1,6})[ \t]+(.+?)\s*#*\s*$/.exec(line);
      if(match)out.push({level:match[1].length,text:match[2],line:index});
    }
    return out;
  }

  function mount(host,requests){
    if(!host)return null;
    const editing=window.laurenNoteEditing;
    const frame=el("div",null,"vault"), side=el("aside",null,"vault-side"), center=el("section",null,"vault-center"), context=el("aside",null,"vault-context");
    const status=el("p",null,"vault-status");status.setAttribute("role","status");
    // Sidebar
    const sideHead=el("header",null,"vault-side-head"), sideTools=el("div",null,"vault-side-tools");
    const newNote=button("New note",()=>void createNote(),"primary"), switcherOpen=button("Quick switcher",()=>openSwitcher());
    const newPrivate=button("",()=>void createNote("Untitled","",PRIVATE),"vault-new-private");
    newPrivate.append(lockIcon(),el("span","Private note"));newPrivate.title="New note in the Private folder, encrypted on disk";
    switcherOpen.setAttribute("aria-keyshortcuts","Control+O");
    const graphOpen=button("Graph",()=>openGraph(),"vault-graph-open");graphOpen.title="See how notes link to each other";
    const todayOpen=button("Today",()=>void openDaily(),"vault-today"), templateOpen=button("From template",()=>void openTemplates());
    todayOpen.title="Open today's note in the Daily folder";templateOpen.title="New note from a note in the Templates folder";
    const search=el("input");search.type="search";search.placeholder="Search notes";search.maxLength=256;search.setAttribute("aria-label","Search notes");
    const results=el("ul",null,"vault-results"), pinnedList=el("ul",null,"vault-pinned"), tagBar=el("div",null,"vault-tags"), tree=el("ul",null,"vault-tree");
    const pinnedHead=el("h3","Pinned"), tagsHead=el("h3","Tags"), treeHead=el("h3","Notes"), truncatedNote=el("p",null,"note");
    const lockedNote=el("p",null,"vault-locked");lockedNote.hidden=true;lockedNote.setAttribute("role","note");
    const legacyOpen=button("Private notes (encrypted)",()=>void showLegacy(),"vault-legacy-open");
    results.setAttribute("aria-label","Search results");tree.setAttribute("aria-label","Notes by folder");
    tagBar.setAttribute("role","group");tagBar.setAttribute("aria-label","Filter by tag");
    sideTools.append(newNote,newPrivate,todayOpen,templateOpen,switcherOpen,graphOpen);sideHead.append(el("h2","Notes"),sideTools);
    side.append(sideHead,search,results,pinnedHead,pinnedList,tagsHead,tagBar,treeHead,truncatedNote,lockedNote,tree,legacyOpen);
    // Center: tabs, note header, properties, editor
    const tabs=el("div",null,"vault-tabs");tabs.setAttribute("role","tablist");tabs.setAttribute("aria-label","Open notes");
    const noteView=el("div",null,"vault-note"), empty=el("div",null,"vault-empty");
    const titleInput=el("input",null,"vault-title");titleInput.setAttribute("aria-label","Note title");titleInput.maxLength=120;
    const pathLine=el("small",null,"vault-path"), modes=el("div",null,"vault-modes"), noteActions=el("div",null,"vault-actions");
    const sealBadge=el("span",null,"vault-seal");sealBadge.append(lockIcon(),el("span","Encrypted on disk"));
    sealBadge.title="Agents, terminals and other apps only see ciphertext. Lauren opens it here.";
    const plainWarning=el("div",null,"vault-plain-warning");plainWarning.setAttribute("role","note");
    const encryptNow=button("Encrypt now",()=>void encryptActive(),"primary");
    plainWarning.append(el("p","This note is in Private but is still plain text on disk."),encryptNow);
    modes.setAttribute("role","group");modes.setAttribute("aria-label","Editing mode");
    const sourceMode=button("Source",()=>setMode("source")), visualMode=button("Visual",()=>setMode("visual")), previewMode=button("Preview",()=>setMode("preview"));
    previewMode.setAttribute("aria-keyshortcuts","Control+E");
    modes.append(sourceMode,visualMode,previewMode);
    const copyPath=button("Copy path",()=>{const tab=active();if(tab)navigator.clipboard?.writeText(tab.path).then(()=>say("Path copied."),()=>say("Copy is not available in this browser."));});
    const pathRow=el("div",null,"vault-path-row");pathRow.append(sealBadge,pathLine);
    const moveNote=button("Move",()=>moveForm()), trashNote=button("Move to trash",()=>void trashActive());
    const historyNote=button("History",()=>void showHistory());historyNote.title="Earlier versions of this note";
    const shareNote=button("Share",()=>void openShare());shareNote.title="Make a read-only link to this note";shareNote.hidden=true;
    noteActions.append(copyPath,historyNote,shareNote,moveNote,trashNote);
    const head=el("header",null,"vault-note-head"), titles=el("div");titles.append(titleInput,pathRow);head.append(titles,modes,noteActions);
    const props=el("div",null,"vault-props"), tagsLabel=el("label","Tags "), tagsInput=el("input"), pinLabel=el("label"), pinBox=el("input");
    tagsInput.placeholder="work, ideas";tagsInput.autocomplete="off";tagsInput.spellcheck=false;tagsInput.maxLength=600;tagsLabel.append(tagsInput);
    pinBox.type="checkbox";pinLabel.append(pinBox," Pinned");props.append(tagsLabel,pinLabel);
    const conflict=el("div",null,"workspace-conflict");conflict.hidden=true;conflict.setAttribute("role","alert");
    const body=el("textarea",null,"vault-source");body.maxLength=MAX_CHARS;body.spellcheck=true;body.setAttribute("aria-label","Note text");
    const suggest=el("ul",null,"vault-suggest");suggest.setAttribute("role","listbox");suggest.setAttribute("aria-label","Link suggestions");suggest.hidden=true;
    const preview=el("div",null,"vault-preview workspace-markdown");preview.setAttribute("aria-label","Note preview");
    const saveState=el("small",null,"vault-save-state");saveState.setAttribute("aria-live","polite");
    const formattingUI=editing?.formatting?editing.formatting(body):null;
    const visualUI=editing?.visualFormatting?editing.visualFormatting(body,message=>{if(message)say(message);else changed();}):null;
    const formForm=el("form",null,"workspace-form vault-move");formForm.hidden=true;
    noteView.append(head,plainWarning,props,conflict,formForm);
    if(formattingUI)noteView.append(formattingUI.toolbar,formattingUI.link);
    noteView.append(body,suggest);
    if(visualUI)noteView.append(visualUI.toolbar,visualUI.root);
    noteView.append(preview,saveState);
    const legacyHost=el("div",null,"vault-legacy");legacyHost.hidden=true;
    center.append(status,tabs,empty,noteView,legacyHost);
    // Context panel
    const outline=el("ul",null,"vault-outline"), outgoing=el("ul",null,"vault-links"), backlinks=el("ul",null,"vault-links");
    context.append(el("h3","Outline"),outline,el("h3","Links"),outgoing,el("h3","Backlinks"),backlinks);
    context.setAttribute("aria-label","Note details");
    // Quick switcher
    const switcher=el("dialog",null,"action-dialog vault-switcher"), switchInput=el("input"), switchList=el("ul");
    switcher.setAttribute("aria-label","Open a note");switchInput.setAttribute("aria-label","Note name");switchInput.placeholder="Type a note name";
    switchList.setAttribute("role","listbox");switchList.setAttribute("aria-label","Matching notes");
    switcher.append(el("h4","Open a note"),switchInput,switchList,button("Close",()=>switcher.close()));
    // Version history
    const historyDialog=el("dialog",null,"action-dialog vault-history");historyDialog.setAttribute("aria-labelledby","vault-history-title");
    const historyTitle=el("h4","Version history");historyTitle.id="vault-history-title";
    const historyList=el("ul",null,"vault-history-list"), historyView=el("div",null,"vault-history-view");
    historyList.setAttribute("aria-label","Saved versions");
    const historyFoot=el("div",null,"button-row");
    const historyNoteText=el("p","Lauren keeps the text a save replaces, at most once every five minutes, and the last 50 versions. Versions of Private notes stay encrypted.","note");
    const historyBody=el("div",null,"vault-history-body");historyBody.append(historyList,historyView);
    historyDialog.append(historyTitle,historyNoteText,historyBody,historyFoot);
    // Templates
    const templateDialog=el("dialog",null,"action-dialog vault-templates");templateDialog.setAttribute("aria-labelledby","vault-templates-title");
    const templateTitle=el("h4","New note from a template");templateTitle.id="vault-templates-title";
    const templateForm=el("form",null,"vault-template-form"), templateList=el("ul",null,"vault-template-list"), templateName=el("input");
    templateList.setAttribute("role","radiogroup");templateList.setAttribute("aria-label","Templates");
    templateName.maxLength=120;templateName.required=true;templateName.autocomplete="off";
    const templateNameLabel=el("label","Note name ");templateNameLabel.append(templateName);
    const templateCreate=el("button","Create note","primary");templateCreate.type="submit";
    const templateRow=el("div",null,"button-row");templateRow.append(button("Cancel",()=>templateDialog.close()),templateCreate);
    templateForm.append(templateList,templateNameLabel,el("p","{{date}}, {{time}}, {{weekday}} and {{title}} in a template are filled in.","note"),templateRow);
    templateDialog.append(templateTitle,templateForm);
    // Graph view
    const graphDialog=el("dialog",null,"action-dialog vault-graph");graphDialog.setAttribute("aria-labelledby","vault-graph-title");
    const graphTitle=el("h4","Graph");graphTitle.id="vault-graph-title";
    const graphTools=el("div",null,"vault-graph-tools"), graphLocal=el("input"), graphOrphans=el("input");
    graphLocal.type=graphOrphans.type="checkbox";
    const graphLocalLabel=el("label"), graphOrphansLabel=el("label");
    graphLocalLabel.append(graphLocal," Only the open note and its neighbours");graphOrphansLabel.append(graphOrphans," Show notes with no links");
    graphTools.append(graphLocalLabel,graphOrphansLabel);
    const graphStage=el("div",null,"vault-graph-stage"), graphInfo=el("p",null,"note");graphInfo.setAttribute("aria-live","polite");
    const graphRow=el("div",null,"button-row");graphRow.append(button("Close",()=>graphDialog.close()));
    graphDialog.append(graphTitle,graphTools,graphStage,graphInfo,graphRow);
    // Share links
    const shareDialog=el("dialog",null,"action-dialog vault-share");shareDialog.setAttribute("aria-labelledby","vault-share-title");
    const shareTitle=el("h4","Share a read-only link");shareTitle.id="vault-share-title";
    const shareIntro=el("p",null,"note");
    const shareForm=el("form"), shareTimes=el("fieldset");shareTimes.append(el("legend","Link works for"));
    for(const [hours,label] of [[1,"1 hour"],[24,"1 day"],[168,"7 days"]]){
      const option=el("label"), radio=el("input");radio.type="radio";radio.name="vault-share-hours";radio.value=String(hours);radio.checked=hours===24;
      option.append(radio," "+label);shareTimes.append(option);
    }
    const shareCreate=el("button","Create link","primary");shareCreate.type="submit";
    const shareRow=el("div",null,"button-row");shareRow.append(button("Close",()=>shareDialog.close()),shareCreate);
    shareForm.append(shareTimes,shareRow);
    const shareResult=el("div");shareResult.hidden=true;
    const shareUrl=el("input");shareUrl.readOnly=true;shareUrl.setAttribute("aria-label","Shared link");
    const shareCopy=button("Copy",()=>{navigator.clipboard?.writeText(shareUrl.value).then(()=>shareStatus.textContent="Link copied.",()=>{shareUrl.select();shareStatus.textContent="Select the link and copy it.";});},"primary");
    const shareUrlRow=el("div",null,"vault-share-link");shareUrlRow.append(shareUrl,shareCopy);
    shareResult.append(shareUrlRow,el("p","Copy the link now. Lauren keeps only a fingerprint of it and can't show it again.","note"));
    const shareStatus=el("p",null,"note");shareStatus.setAttribute("role","status");
    const shareListHead=el("h5","Links to this note"), shareList=el("ul",null,"vault-share-list");
    shareDialog.append(shareTitle,shareIntro,shareForm,shareResult,shareStatus,shareListHead,shareList);
    frame.append(side,center,context);
    host.replaceChildren(frame,switcher,historyDialog,templateDialog,graphDialog,shareDialog);

    let scope="",epoch=0,writable=false,vaultOn=false,legacyOn=false,legacyUI=null,notes=[],tagCounts=[];
    let open=[],current=-1,mode="source",saveTimer=null,indexTimer=null,searchTimer=null,collapsed=new Set(),folderTarget="",suggestion=null;
    let shownPath=null,pendingPath=null,locked=0;
    const pictureUrls=new Map();
    const active=()=>open[current]??null;
    const say=message=>{
      status.textContent=message||"";
      status.classList.remove("is-fresh");
      if(message){void status.offsetWidth;status.classList.add("is-fresh");}
    };
    const dirty=tab=>compose(tab)!==tab.saved;

    function clear(){
      epoch++;forgetPictures();clearTimeout(saveTimer);clearTimeout(indexTimer);clearTimeout(searchTimer);
      scope="";writable=vaultOn=legacyOn=false;notes=[];tagCounts=[];open=[];current=-1;folderTarget="";collapsed=new Set();
      shownPath=null;locked=0;
      search.value="";say("");legacyUI?.clear();legacyUI=null;legacyHost.replaceChildren();legacyHost.hidden=true;
      formattingUI?.clear();visualUI?.clear();closeSuggest();
      if(switcher.open)switcher.close();
      if(historyDialog.open)historyDialog.close();
      if(templateDialog.open)templateDialog.close();
      if(graphDialog.open)graphDialog.close();
      if(shareDialog.open)shareDialog.close();
      draw();
    }
    async function boot(name,path=null){
      clear();scope=name;pendingPath=path;const token=epoch;say("Loading notes…");frame.setAttribute("aria-busy","true");
      const [listing,legacy]=await Promise.allSettled([requests.files({name,op:"list",path:""}),
        requests.notes?requests.notes({name,op:"search",query:""}):Promise.reject(Error("Private notes unavailable."))]);
      if(token!==epoch)return;
      vaultOn=listing.status==="fulfilled";legacyOn=legacy.status==="fulfilled";
      writable=vaultOn&&listing.value.writable===true;
      if(legacyOn)legacyOpen.textContent=`Private notes (encrypted, ${legacy.value.total??legacy.value.notes.length})`;
      frame.removeAttribute("aria-busy");
      if(!vaultOn&&!legacyOn){say((listing.reason??legacy.reason).message);draw();return;}
      say("");
      if(vaultOn)await loadIndex(token);
      if(token!==epoch)return;
      draw();
      const wanted=pendingPath;pendingPath=null;
      if(wanted&&vaultOn)await openNote(wanted);
      else if(!vaultOn&&legacyOn)await showLegacy();
    }
    async function loadIndex(token=epoch){
      try{
        const vault=await requests.files({name:scope,op:"vault"});
        if(token!==epoch)return;
        notes=vault.notes;tagCounts=vault.tags;truncatedNote.textContent=vault.truncated?"Showing part of a large vault. Search still covers the notes shown.":"";
        locked=vault.locked??0;
        lockedNote.hidden=!locked;
        lockedNote.textContent=locked===1?"1 private note can't be opened with this server's key.":`${locked} private notes can't be opened with this server's key.`;
        drawSide();drawContext();
      }catch(error){if(token===epoch)fail(error);}
    }
    function scheduleIndex(){clearTimeout(indexTimer);indexTimer=setTimeout(()=>void loadIndex(),INDEX_DELAY);}
    function fail(error){
      if(error.status===401||error.status===403){const name=scope;say(error.message);if(error.status===401)clear();else if(name)void boot(name);return;}
      say(error.message);
    }

    // Sidebar
    function noteButton(info){
      const b=button("",()=>void openNote(info.path),"vault-note-link");
      const name=el("span",null,"vault-note-name");name.append(el("span",info.title||stem(info.path)));
      if(isSealed(info.path)){name.append(lockIcon(),el("span"," (encrypted)","sr-only"));}
      else if(isPrivate(info.path)){const dot=el("span",null,"vault-plain-dot");dot.title="Not encrypted yet";name.append(dot,el("span"," (not encrypted yet)","sr-only"));}
      b.append(name);
      if(current>=0&&active()?.path===info.path)b.setAttribute("aria-current","page");
      b.title=info.path;return b;
    }
    function drawSide(){
      newNote.hidden=newPrivate.hidden=templateOpen.hidden=!writable;switcherOpen.hidden=search.hidden=graphOpen.hidden=!vaultOn;
      todayOpen.hidden=!vaultOn||(!writable&&!notes.some(n=>n.path===DAILY+"/"+dayName()+".md"));
      legacyOpen.hidden=!legacyOn;legacyOpen.setAttribute("aria-pressed",String(!legacyHost.hidden));
      const pinned=notes.filter(n=>n.pinned);
      pinnedHead.hidden=pinnedList.hidden=!pinned.length;
      pinnedList.replaceChildren(...pinned.map(n=>{const li=el("li");li.append(noteButton(n));return li;}));
      tagsHead.hidden=tagBar.hidden=!tagCounts.length;
      tagBar.replaceChildren(...tagCounts.slice(0,60).map(t=>{
        const chip=button("#"+t.tag+" "+t.count,()=>{search.value="#"+t.tag;void runSearch();},"quiet vault-tag");
        return chip;
      }));
      treeHead.hidden=tree.hidden=!vaultOn;
      const root={folders:new Map(),notes:[]};
      for(const n of notes){
        let node=root;
        for(const part of n.folder?n.folder.split("/"):[]){
          if(!node.folders.has(part))node.folders.set(part,{folders:new Map(),notes:[]});
          node=node.folders.get(part);
        }
        node.notes.push(n);
      }
      const build=(node,prefix)=>[
        ...[...node.folders].sort(([a],[b])=>a.localeCompare(b)).map(([name,child])=>{
          const path=join(prefix,name), li=el("li"), ul=el("ul"), shut=collapsed.has(path);
          const toggle=button("",()=>{folderTarget=path;if(collapsed.has(path))collapsed.delete(path);else collapsed.add(path);drawSide();},"vault-folder");
          toggle.append(el("span",name,"vault-folder-name"));
          if(path===PRIVATE){toggle.classList.add("vault-folder-private");toggle.append(lockIcon());toggle.title="Notes here are encrypted on disk";}
          toggle.setAttribute("aria-expanded",String(!shut));
          if(folderTarget===path)toggle.setAttribute("aria-current","true");
          ul.hidden=shut;ul.append(...build(child,path));li.append(toggle,ul);return li;
        }),
        ...node.notes.sort((a,b)=>stem(a.path).localeCompare(stem(b.path))).map(n=>{const li=el("li");li.append(noteButton(n));return li;}),
      ];
      tree.replaceChildren(...build(root,""));
      if(vaultOn&&!notes.length)tree.append(el("li",writable?"No notes yet. Start one with New note, or a Private note to keep it encrypted.":"No notes yet.","note"));
    }
    async function runSearch(){
      const text=search.value.trim(), token=epoch;
      if(!text){results.replaceChildren();results.hidden=true;return;}
      const words=text.split(/\s+/), tag=words.find(w=>w.startsWith("#")&&w.length>1);
      const query=words.filter(w=>w!==tag).join(" ");
      try{
        const found=await requests.files({name:scope,op:"search",query,...(tag?{tag:clean(tag)}:{})});
        if(token!==epoch||search.value.trim()!==text)return;
        results.hidden=false;
        results.replaceChildren(...found.hits.map(hit=>{
          const li=el("li"), b=noteButton(hit);
          if(hit.snippet)b.append(el("small",hit.snippet,"vault-snippet"));
          li.append(b);return li;
        }));
        if(!found.hits.length)results.append(el("li","No matches.","note"));
        else if(found.total>found.hits.length)results.append(el("li",`Showing ${found.hits.length} of ${found.total}.`,"note"));
      }catch(error){if(token===epoch)fail(error);}
    }
    search.oninput=()=>{clearTimeout(searchTimer);searchTimer=setTimeout(()=>void runSearch(),250);};

    // Tabs and editor
    function drawTabs(){
      tabs.replaceChildren(...open.map((tab,index)=>{
        const wrap=el("div",null,"vault-tab"), pick=button("",()=>activate(index));
        if(isSealed(tab.path))pick.append(lockIcon());
        pick.append(el("span",stem(tab.path)));
        if(dirty(tab))pick.append(el("span",null,"vault-tab-dirty"),el("span"," (unsaved)","sr-only"));
        if(tab.fresh){wrap.classList.add("is-new");tab.fresh=false;}
        pick.setAttribute("role","tab");pick.setAttribute("aria-selected",String(index===current));pick.title=tab.path;
        const close=button("×",()=>void closeTab(index),"quiet vault-tab-close");close.setAttribute("aria-label","Close "+stem(tab.path));
        wrap.append(pick,close);return wrap;
      }));
      tabs.hidden=!open.length||!legacyHost.hidden;
    }
    function draw(){
      drawSide();drawTabs();
      const tab=active(), showLegacy=!legacyHost.hidden;
      noteView.hidden=!tab||showLegacy;context.hidden=!tab||showLegacy;
      empty.hidden=Boolean(tab)||showLegacy||!scope;
      const art=el("div",null,"vault-empty-art");art.setAttribute("aria-hidden","true");art.append(el("span"),el("span"),el("span"));
      empty.replaceChildren(art,el("h3",notes.length?"Open a note":"Your notes live here"),
        el("p",!vaultOn?"":writable?"Notes are Markdown files in this workspace. Open one from the list, press Ctrl+O, or start a new note. Notes in the Private folder stay encrypted on disk.":"Open a note from the list or press Ctrl+O."));
      if(!tab){shownPath=null;return;}
      if(shownPath!==tab.path){
        shownPath=tab.path;noteView.classList.remove("is-entering");void noteView.offsetWidth;noteView.classList.add("is-entering");
      }
      titleInput.value=stem(tab.path);titleInput.readOnly=!writable;
      pathLine.textContent=shown(tab.path);
      sealBadge.hidden=!isSealed(tab.path);
      plainWarning.hidden=!(writable&&isPrivate(tab.path)&&!isSealed(tab.path)&&/\.(md|markdown)$/i.test(tab.path));
      const p=readProps(tab.front);tagsInput.value=p.tags.join(", ");pinBox.checked=p.pinned;
      tagsInput.disabled=pinBox.disabled=!writable;moveNote.hidden=trashNote.hidden=!writable;
      historyNote.hidden=!vaultOn;
      shareNote.hidden=!vaultOn||!requests.share||!canShare(tab.path);
      visualMode.hidden=!writable||!visualUI;sourceMode.hidden=!writable;
      if(!writable&&mode!=="preview")mode="preview";
      if(body.value!==tab.body)body.value=tab.body;
      body.readOnly=!writable;
      renderMode();drawConflict();drawSaveState();drawContext();
    }
    function renderMode(){
      for(const [b,m] of [[sourceMode,"source"],[visualMode,"visual"],[previewMode,"preview"]])b.setAttribute("aria-pressed",String(mode===m));
      body.hidden=mode!=="source";if(formattingUI)formattingUI.toolbar.hidden=mode!=="source";
      if(visualUI){visualUI.root.hidden=visualUI.toolbar.hidden=mode!=="visual";}
      preview.hidden=mode!=="preview";closeSuggest();
      if(mode==="preview")renderPreview();
    }
    function setMode(next){
      const tab=active();if(!tab||next===mode)return;
      if(mode==="visual"&&visualUI){if(!visualUI.sync())return;visualUI.clear();}
      if(next==="visual"){
        if(!visualUI?.enter()){say("This note has Markdown that must be edited in Source mode.");return;}
        say("");
      }
      mode=next;renderMode();
      if(mode==="source")body.focus();else if(mode==="visual")visualUI.root.focus();
    }
    function renderPreview(){
      const tab=active();preview.replaceChildren();if(!tab)return;
      if(typeof window.renderChatMarkdown==="function")window.renderChatMarkdown(preview,tab.body);
      else preview.textContent=tab.body;
      decorate(preview,tab);
    }
    // Turn [[links]] and #tags in rendered prose into controls. Code stays literal.
    function decorate(root,tab){
      embedPictures(root,tab);
      const walker=document.createTreeWalker(root,NodeFilter.SHOW_TEXT,{acceptNode:node=>node.parentElement.closest("code,pre,a,button")?NodeFilter.FILTER_REJECT:NodeFilter.FILTER_ACCEPT});
      const texts=[];while(walker.nextNode())texts.push(walker.currentNode);
      const pattern=/\[\[([^\[\]\n|#]{1,256})(?:#[^\[\]\n|]*)?(?:\|([^\[\]\n]{1,256}))?\]\]|(^|\s)#([\p{L}\p{N}_\/-]{1,64})/gu;
      for(const node of texts){
        const value=node.data;let left=0,changed=false;const frag=document.createDocumentFragment();
        for(const match of value.matchAll(pattern)){
          if(match[4]&&/^\d+$/.test(match[4]))continue;
          changed=true;
          const start=match.index+(match[3]?.length??0);
          frag.append(value.slice(left,start));
          if(match[1]){
            const target=match[1].trim(), resolved=resolve(target,tab.path);
            const link=button(match[2]??target,()=>void followLink(target,tab.path),"vault-wikilink");
            if(!resolved){link.classList.add("unresolved");link.title="Create "+target;}
            frag.append(link);
          }else{
            const tag=match[4].toLowerCase();
            frag.append(button("#"+match[4],()=>{search.value="#"+tag;void runSearch();},"vault-inline-tag"));
          }
          left=match.index+match[0].length;
        }
        if(changed){frag.append(value.slice(left));node.replaceWith(frag);}
      }
    }
    // Shows ![[picture]] embeds in the preview. Pictures load through the
    // Files API and are shown from blob: URLs, which the page policy allows.
    function forgetPictures(){for(const url of pictureUrls.values())if(url)URL.revokeObjectURL(url);pictureUrls.clear();}
    function pictureCandidates(target,from){
      const clean=target.trim().replace(/^\/+/,"");
      if(clean.includes("/"))return [clean];
      return [...new Set([join(ATTACHMENTS,clean),join(parent(from),clean),clean])];
    }
    async function pictureUrl(target,from){
      for(const path of pictureCandidates(target,from)){
        if(pictureUrls.has(path)){const url=pictureUrls.get(path);if(url)return {url,path};continue;}
        try{
          const file=await requests.files({name:scope,op:"download",path});
          if(!file.image){pictureUrls.set(path,"");continue;}
          const url=URL.createObjectURL(new Blob([bytesOf(file.data)],{type:file.mime}));
          pictureUrls.set(path,url);return {url,path};
        }catch(error){if(error.status!==404&&error.status!==400)throw error;pictureUrls.set(path,"");}
      }
      return null;
    }
    function embedPictures(root,tab){
      const walker=document.createTreeWalker(root,NodeFilter.SHOW_TEXT,{acceptNode:node=>node.parentElement.closest("code,pre,a,button")?NodeFilter.FILTER_REJECT:NodeFilter.FILTER_ACCEPT});
      const texts=[];while(walker.nextNode())texts.push(walker.currentNode);
      const token=epoch;
      for(const node of texts){
        const value=node.data;let left=0,changed=false;const frag=document.createDocumentFragment();
        for(const match of value.matchAll(EMBED)){
          changed=true;frag.append(value.slice(left,match.index));left=match.index+match[0].length;
          const target=match[1], width=Number(match[2]||0);
          const figure=el("figure",null,"vault-picture is-loading");figure.setAttribute("aria-busy","true");
          figure.append(el("span","Loading "+target.split("/").at(-1)+"…","note"));
          frag.append(figure);
          pictureUrl(target,tab.path).then(found=>{
            if(token!==epoch)return;
            figure.removeAttribute("aria-busy");figure.classList.remove("is-loading");
            if(!found){figure.classList.add("is-missing");figure.replaceChildren(el("span","Picture not found: "+target,"note"));return;}
            const img=el("img");img.alt=found.path.split("/").at(-1);img.decoding="async";img.loading="lazy";
            if(width)img.style.width=Math.min(width,2000)+"px";
            img.onerror=()=>figure.replaceChildren(el("span","The picture could not be shown: "+target,"note"));
            img.src=found.url;figure.replaceChildren(img);
          },error=>{
            if(token!==epoch)return;
            figure.removeAttribute("aria-busy");figure.classList.remove("is-loading");
            figure.replaceChildren(el("span",error.message,"note"));
          });
        }
        if(changed){frag.append(value.slice(left));node.replaceWith(frag);}
      }
    }
    function resolve(target,from){
      const info=notes.find(n=>n.path===from);
      const known=info?.links.find(l=>l.target.toLowerCase()===target.toLowerCase());
      if(known?.resolved)return known.resolved;
      const want=target.toLowerCase().replace(NOTE_EXT,"");
      const matches=notes.filter(n=>{const p=n.path.toLowerCase().replace(NOTE_EXT,"");return p===want||p.split("/").at(-1)===want;});
      matches.sort((a,b)=>{
        const exact=x=>x.path.toLowerCase().replace(NOTE_EXT,"")===want?0:1, near=x=>parent(x.path)===parent(from)?0:1;
        return exact(a)-exact(b)||near(a)-near(b)||a.path.length-b.path.length||a.path.localeCompare(b.path);
      });
      return matches[0]?.path??null;
    }
    async function followLink(target,from){
      const found=resolve(target,from);
      if(found)return openNote(found);
      if(!writable){say("No note named "+target+" yet.");return;}
      const parts=target.split("/").map(safeName).filter(Boolean);
      if(!parts.length)return;
      const token=epoch;
      try{
        for(let i=1;i<parts.length;i++){
          try{await requests.files({name:scope,op:"mkdir",path:parts.slice(0,i).join("/")});}
          catch(error){if(error.status!==409)throw error;}
        }
        const path=parts.join("/")+noteExt(parts.slice(0,-1).join("/"));
        await requests.files({name:scope,op:"write",path,text:""});
        if(token!==epoch)return;
        await loadIndex(token);await openNote(path);say("Created "+shown(path)+".");
      }catch(error){if(token===epoch)fail(error);}
    }
    async function openNote(path){
      if(!scope)return;
      if(!legacyHost.hidden)hideLegacy();
      const existing=open.findIndex(tab=>tab.path===path);
      if(existing>=0){activate(existing);return;}
      const token=epoch;
      try{
        const reply=await requests.files({name:scope,op:"preview",path});
        if(token!==epoch)return;
        const parts=splitNote(reply.text);
        const tab={path:reply.path,front:parts.front,body:parts.body,revision:reply.revision,saved:reply.text,conflict:false,saving:false,again:false,fresh:true};
        tab.saved=compose(tab)===reply.text?reply.text:compose(tab);
        if(open.length>=MAX_TABS){
          const spare=open.findIndex((t,i)=>i!==current&&!dirty(t));
          if(spare<0){say("Close a tab with unsaved changes first.");return;}
          open.splice(spare,1);if(spare<current)current--;
        }
        flush();
        open.push(tab);current=open.length-1;formattingUI?.clear();
        if(mode==="visual"){visualUI?.clear();mode="source";}
        say("");draw();
      }catch(error){if(token===epoch)fail(error);}
    }
    function activate(index){
      if(index===current||!open[index])return;
      if(mode==="visual"&&visualUI){visualUI.sync();visualUI.clear();mode="source";}
      flush();current=index;formattingUI?.clear();draw();
    }
    async function closeTab(index){
      const tab=open[index];if(!tab)return;
      if(dirty(tab)){await save(tab);if(dirty(tab)&&!window.confirm("Close without saving the latest changes?"))return;}
      open.splice(index,1);
      if(current>=open.length||index<current)current=Math.max(0,current-1);
      if(!open.length)current=-1;
      if(mode==="visual"){visualUI?.clear();mode="source";}
      draw();
    }
    function changed(){
      const tab=active();if(!tab||!writable)return;
      tab.body=body.value;drawTabs();drawSaveState();
      clearTimeout(saveTimer);saveTimer=setTimeout(()=>void save(tab),SAVE_DELAY);
    }
    function flush(){const tab=active();if(tab&&dirty(tab)){clearTimeout(saveTimer);void save(tab);}}
    async function save(tab){
      if(!writable||tab.conflict||!dirty(tab))return;
      if(tab.saving){tab.again=true;return;}
      tab.saving=true;tab.again=false;drawSaveState();
      const text=compose(tab), token=epoch;
      try{
        const reply=await requests.files({name:scope,op:"write",path:tab.path,text,revision:tab.revision});
        if(token!==epoch)return;
        tab.revision=reply.revision;tab.saved=text;scheduleIndex();
      }catch(error){
        if(token!==epoch)return;
        if(error.status===409)tab.conflict=true;else fail(error);
      }finally{
        tab.saving=false;
        if(token===epoch){
          if(tab.again&&!tab.conflict)void save(tab);
          if(tab===active()){drawConflict();drawSaveState();}
          drawTabs();
        }
      }
    }
    function drawSaveState(){
      const tab=active();if(!tab)return;
      const state=!writable?"readonly":tab.conflict?"conflict":tab.saving?"saving":dirty(tab)?"dirty":"saved";
      saveState.dataset.state=state;
      saveState.textContent={readonly:"Read only",conflict:"Not saved",saving:isSealed(tab.path)?"Encrypting and saving…":"Saving…",dirty:"Unsaved changes",saved:isSealed(tab.path)?"Saved, encrypted":"Saved"}[state];
    }
    function drawConflict(){
      const tab=active();conflict.hidden=!tab?.conflict;if(!tab?.conflict)return;
      conflict.replaceChildren(el("p","This note changed somewhere else since you opened it. Autosave is paused."),
        button("Load the newer version",()=>void reloadTab(tab,false)),button("Keep my version",()=>void reloadTab(tab,true)));
    }
    async function reloadTab(tab,keepMine){
      const token=epoch;
      try{
        const reply=await requests.files({name:scope,op:"preview",path:tab.path});
        if(token!==epoch)return;
        tab.revision=reply.revision;tab.conflict=false;
        if(keepMine){tab.saved=reply.text;await save(tab);}
        else{const parts=splitNote(reply.text);Object.assign(tab,{front:parts.front,body:parts.body,saved:reply.text});}
        if(tab===active())draw();
      }catch(error){if(token===epoch)fail(error);}
    }
    body.addEventListener("input",()=>{changed();updateSuggest();});
    function pictureFiles(list){return [...(list||[])].filter(file=>PICTURE_TYPES[file.type]);}
    function pictureName(file){
      const ext=PICTURE_TYPES[file.type];
      const now=new Date(), stamp=`${now.getFullYear()}${pad(now.getMonth()+1)}${pad(now.getDate())}${pad(now.getHours())}${pad(now.getMinutes())}${pad(now.getSeconds())}`;
      const given=safeName((file.name||"").replace(/\.[^.]*$/,""));
      return (!given||/^image$/i.test(given)?"Pasted image "+stamp:given)+"."+ext;
    }
    async function addPictures(files){
      const tab=active();
      if(!tab||!writable||!files.length)return;
      if(isPrivate(tab.path)){say("Pictures are not encrypted, so they can't be added to Private notes.");return;}
      const big=files.filter(file=>file.size>MAX_PICTURE);
      if(big.length){say("Pictures over 4 MB can't be added.");return;}
      const at=body.selectionStart, end=body.selectionEnd;
      say(files.length===1?"Adding picture…":"Adding "+files.length+" pictures…");
      try{
        try{await requests.files({name:scope,op:"mkdir",path:ATTACHMENTS});}
        catch(error){if(error.status!==409)throw error;}
        const embeds=[];
        for(const file of files){
          const data=await asBase64(file), name=pictureName(file), dot=name.lastIndexOf(".");
          let saved=null;
          for(let n=1;n<=50&&!saved;n++){
            const path=join(ATTACHMENTS,n===1?name:`${name.slice(0,dot)} ${n}${name.slice(dot)}`);
            try{saved=await requests.files({name:scope,op:"upload",path,data});}
            catch(error){if(error.status!==409)throw error;}
          }
          if(!saved)throw Error("A picture with that name already exists many times over.");
          pictureUrls.delete(saved.path);
          embeds.push(`![[${saved.path}]]`);
        }
        if(active()!==tab){say("Pictures saved to "+ATTACHMENTS+".");return;}
        const insert=embeds.join("\n");
        body.focus();body.setSelectionRange(at,end);
        if(!document.execCommand?.("insertText",false,insert))body.setRangeText(insert,at,end,"end");
        body.dispatchEvent(new Event("input",{bubbles:true}));
        say(files.length===1?"Picture added.":files.length+" pictures added.");
      }catch(error){say(error.message);}
    }
    body.addEventListener("paste",event=>{
      const files=pictureFiles(event.clipboardData?.files);
      if(!files.length)return;
      event.preventDefault();void addPictures(files);
    });
    body.addEventListener("dragover",event=>{
      if(!writable||![...(event.dataTransfer?.items||[])].some(item=>item.kind==="file"))return;
      event.preventDefault();event.dataTransfer.dropEffect="copy";body.classList.add("is-dropping");
    });
    body.addEventListener("dragleave",()=>body.classList.remove("is-dropping"));
    body.addEventListener("drop",event=>{
      body.classList.remove("is-dropping");
      const files=pictureFiles(event.dataTransfer?.files);
      if(!files.length)return;
      event.preventDefault();void addPictures(files);
    });
    body.addEventListener("click",updateSuggest);
    body.addEventListener("blur",()=>setTimeout(closeSuggest,150));
    function propsChanged(){
      const tab=active();if(!tab||!writable)return;
      let tags;
      try{tags=parseTags(tagsInput.value);}catch(error){say(error.message);return;}
      say("");tab.front=writeProps(tab.front,tags,pinBox.checked);changed();
    }
    tagsInput.onchange=propsChanged;pinBox.onchange=propsChanged;

    // Rename by title, move to a folder, trash
    titleInput.onkeydown=event=>{if(event.key==="Enter"){event.preventDefault();titleInput.blur();}if(event.key==="Escape"){titleInput.value=stem(active()?.path??"");titleInput.blur();}};
    titleInput.onchange=()=>{
      const tab=active(), name=safeName(titleInput.value);
      if(!tab||!writable)return;
      if(!name){titleInput.value=stem(tab.path);return;}
      const ext=isSealed(tab.path)?".md.enc":/\.markdown$/i.test(tab.path)?".markdown":".md";
      void movePath(tab,join(parent(tab.path),name+ext));
    };
    async function movePath(tab,to){
      if(to===tab.path||(isSealed(tab.path)&&shown(to)===shown(tab.path)))return;
      await save(tab);
      const token=epoch;
      try{
        const was=tab.path, reply=await requests.files({name:scope,op:"rename",path:tab.path,to});
        if(token!==epoch)return;
        const moved=reply.path??to;
        const preview=await requests.files({name:scope,op:"preview",path:moved});
        if(token!==epoch)return;
        tab.path=moved;tab.revision=preview.revision;
        say(isSealed(moved)&&!isSealed(was)?"Encrypted and moved to "+shown(moved)+".":
          isSealed(was)&&!isSealed(moved)?"Moved to "+moved+". It is now plain text on disk.":"Moved to "+shown(moved)+".");
        await loadIndex(token);draw();
      }catch(error){if(token!==epoch)return;titleInput.value=stem(tab.path);fail(error);}
    }
    function moveForm(){
      const tab=active();if(!tab)return;
      const input=el("input"), label=el("label","New path from the workspace root ");input.value=shown(tab.path);input.maxLength=1024;label.append(input);
      const go=el("button","Move","primary");go.type="submit";
      const hint=el("p",null,"vault-move-hint");hint.setAttribute("aria-live","polite");
      const update=()=>{
        const to=input.value.trim(), into=isPrivate(to)&&!isPrivate(tab.path), out=!isPrivate(to)&&isSealed(tab.path);
        hint.dataset.tone=out?"warn":into?"ok":"";
        hint.textContent=out?"Moving it out of Private saves it as plain text that agents and other apps can read.":
          into?"It will be encrypted on disk. No plain copy is kept.":"";
        hint.hidden=!hint.textContent;go.textContent=out?"Move and decrypt":into?"Move and encrypt":"Move";
      };
      input.oninput=update;update();
      formForm.replaceChildren(label,hint,go,button("Cancel",()=>{formForm.hidden=true;}));
      formForm.onsubmit=event=>{event.preventDefault();formForm.hidden=true;const to=input.value.trim();if(to)void movePath(tab,to);};
      formForm.hidden=false;input.focus();input.select();
    }
    async function trashActive(){
      const tab=active();if(!tab)return;
      clearTimeout(saveTimer);
      const token=epoch;
      try{
        const reply=await requests.files({name:scope,op:"trash",path:tab.path});
        if(token!==epoch)return;
        open.splice(current,1);current=open.length?Math.min(current,open.length-1):-1;
        await loadIndex(token);draw();
        say(stem(tab.path)+" moved to trash."+(isSealed(tab.path)?" It stays encrypted there.":""));
        const undo=button("Undo",async()=>{
          undo.remove();
          try{const back=await requests.files({name:scope,op:"restore",id:reply.id});await loadIndex();await openNote(back.path);say("Restored "+back.path+".");}
          catch(error){fail(error);}
        });
        status.append(" ",undo);
      }catch(error){if(token===epoch)fail(error);}
    }
    async function encryptActive(){
      const tab=active();if(!tab||!writable||isSealed(tab.path))return;
      encryptNow.disabled=true;
      try{await movePath(tab,tab.path.replace(/\.(md|markdown)$/i,".md")+".enc");}
      finally{encryptNow.disabled=false;}
    }
    async function ensureFolder(path){
      const parts=path.split("/").filter(Boolean);
      for(let i=1;i<=parts.length;i++){
        try{await requests.files({name:scope,op:"mkdir",path:parts.slice(0,i).join("/")});}
        catch(error){if(error.status!==409)throw error;}
      }
    }
    async function createNote(name="Untitled",text="",into=null){
      if(!writable)return null;
      const folder=into??(folderTarget||parent(active()?.path??"")), token=epoch, base=safeName(name)||"Untitled";
      try{
        if(into)await ensureFolder(into);
        if(token!==epoch)return null;
        for(let i=0;i<50;i++){
          const path=join(folder,(i?`${base} ${i+1}`:base)+noteExt(folder));
          try{await requests.files({name:scope,op:"write",path,text});}
          catch(error){if(error.status===409)continue;throw error;}
          if(token!==epoch)return null;
          await loadIndex(token);await openNote(path);
          if(!text&&writable){mode="source";renderMode();titleInput.focus();titleInput.select();}
          return path;
        }
        say("Pick another name, that one is taken.");
      }catch(error){if(token===epoch)fail(error);}
      return null;
    }

    // Version history: earlier text of the open note, restorable in place.
    async function showHistory(){
      const tab=active();if(!tab||!vaultOn)return;
      flush();
      const token=epoch, path=tab.path;
      historyTitle.textContent="Version history: "+stem(path);
      historyList.replaceChildren(el("li","Loading versions…","note"));historyView.replaceChildren();historyFoot.replaceChildren(button("Close",()=>historyDialog.close()));
      if(!historyDialog.open)historyDialog.showModal();
      try{
        const reply=await requests.files({name:scope,op:"history",path});
        if(token!==epoch||active()?.path!==path)return;
        if(!reply.versions.length){
          historyList.replaceChildren();
          historyView.replaceChildren(el("p","No earlier versions yet. They appear here after this note is changed and saved.","note"));
          return;
        }
        historyList.replaceChildren(...reply.versions.map((v,i)=>{
          const li=el("li"), pick=button("",()=>void showVersion(path,v,pick),"vault-history-item");
          pick.append(el("span",ago(v.saved_at)),el("small",when.format(new Date(v.saved_at))));
          pick.setAttribute("aria-pressed","false");pick.title=when.format(new Date(v.saved_at));
          if(i===0)queueMicrotask(()=>void showVersion(path,v,pick));
          li.append(pick);return li;
        }));
      }catch(error){
        if(token!==epoch)return;
        historyList.replaceChildren();historyView.replaceChildren(el("p",error.message,"note"));
      }
    }
    async function showVersion(path,version,pick){
      for(const b of historyList.querySelectorAll("button"))b.setAttribute("aria-pressed",String(b===pick));
      const token=epoch;
      historyView.replaceChildren(el("p","Loading…","note"));
      try{
        const old=await requests.files({name:scope,op:"version",path,id:version.id});
        if(token!==epoch||pick.getAttribute("aria-pressed")!=="true")return;
        const shownText=el("div",null,"vault-history-text workspace-markdown");
        const {body}=splitNote(old.text);
        if(typeof window.renderChatMarkdown==="function")window.renderChatMarkdown(shownText,body);else shownText.textContent=body;
        historyView.replaceChildren(el("p",`Saved ${when.format(new Date(old.saved_at))}`,"vault-history-when"),shownText);
        historyView.classList.remove("is-entering");void historyView.offsetWidth;historyView.classList.add("is-entering");
        const close=button("Close",()=>historyDialog.close());
        if(writable){
          const restore=button("Restore this version",()=>void restoreVersion(path,old,restore),"primary");
          historyFoot.replaceChildren(close,restore);
        }else historyFoot.replaceChildren(close);
      }catch(error){if(token===epoch)historyView.replaceChildren(el("p",error.message,"note"));}
    }
    async function restoreVersion(path,old,control){
      const tab=open.find(t=>t.path===path);if(!tab||!writable)return;
      control.disabled=true;
      clearTimeout(saveTimer);
      await save(tab);
      const token=epoch;
      if(tab.conflict){control.disabled=false;historyDialog.close();say("This note changed somewhere else. Reload it before restoring a version.");return;}
      try{
        const reply=await requests.files({name:scope,op:"write",path,text:old.text,revision:tab.revision,keep:true});
        if(token!==epoch)return;
        const parts=splitNote(old.text);
        Object.assign(tab,{front:parts.front,body:parts.body,saved:old.text,revision:reply.revision});
        historyDialog.close();
        if(mode==="visual"){visualUI?.clear();mode="source";}
        shownPath=null;draw();scheduleIndex();
        say(`Restored the version from ${when.format(new Date(old.saved_at))}. The text it replaced is kept in history.`);
      }catch(error){
        if(token!==epoch)return;
        control.disabled=false;
        if(error.status===409){tab.conflict=true;historyDialog.close();draw();}
        else historyView.prepend(el("p",error.message,"vault-history-error"));
      }
    }

    // Daily note and templates
    async function openDaily(){
      if(!vaultOn)return;
      const date=dayName(), path=DAILY+"/"+date+".md";
      if(notes.some(n=>n.path===path))return openNote(path);
      if(!writable){say("There is no note for today yet.");return;}
      const token=epoch;
      try{
        const template=notes.find(n=>new RegExp("^"+TEMPLATES+"/daily\\.(md|markdown)$","i").test(n.path));
        let text=`# ${date}\n\n`;
        if(template)text=fillTemplate((await requests.files({name:scope,op:"preview",path:template.path})).text,date);
        await ensureFolder(DAILY);
        if(token!==epoch)return;
        try{await requests.files({name:scope,op:"write",path,text});}
        catch(error){if(error.status!==409)throw error;}
        if(token!==epoch)return;
        await loadIndex(token);await openNote(path);
        say(template?"Today's note, from your Daily template.":"Today's note. Add Templates/Daily.md to start each day from your own layout.");
      }catch(error){if(token===epoch)fail(error);}
    }
    let templateChoice=null;
    function openTemplates(){
      if(!writable)return;
      const found=notes.filter(n=>isTemplate(n.path)).sort((a,b)=>a.path.localeCompare(b.path));
      templateChoice=found[0]?.path??null;
      if(!found.length){
        templateForm.hidden=true;
        const intro=el("div",null,"vault-template-empty");
        intro.append(el("p","No templates yet. Any note in the Templates folder can be used as one."),
          el("div",null,"button-row"));
        intro.lastChild.append(button("Close",()=>templateDialog.close()),
          button("Create a sample template",async()=>{templateDialog.close();await createNote("Meeting",SAMPLE_TEMPLATE,TEMPLATES);},"primary"));
        templateDialog.querySelector(".vault-template-empty")?.remove();
        templateDialog.append(intro);
      }else{
        templateDialog.querySelector(".vault-template-empty")?.remove();
        templateForm.hidden=false;
        templateList.replaceChildren(...found.map(n=>{
          const li=el("li"), label=el("label"), radio=el("input");
          radio.type="radio";radio.name="vault-template";radio.value=n.path;radio.checked=n.path===templateChoice;
          radio.onchange=()=>{templateChoice=n.path;};
          label.append(radio,el("span",stem(n.path)));li.append(label);return li;
        }));
        templateName.value="";
      }
      templateDialog.showModal();
      if(found.length)templateName.focus();
    }
    templateForm.onsubmit=async event=>{
      event.preventDefault();
      const name=safeName(templateName.value), path=templateChoice;
      if(!name||!path)return;
      templateCreate.disabled=true;
      try{
        const source=await requests.files({name:scope,op:"preview",path});
        templateDialog.close();
        // New notes go where New note would put them, but never into Templates.
        let folder=folderTarget||parent(active()?.path??"");
        if(folder===TEMPLATES||folder.startsWith(TEMPLATES+"/"))folder="";
        await createNote(name,fillTemplate(source.text,name),folder);
      }catch(error){fail(error);}
      finally{templateCreate.disabled=false;}
    };

    // [[ link autocomplete in Source mode
    function closeSuggest(){suggest.hidden=true;suggest.replaceChildren();suggestion=null;body.removeAttribute("aria-activedescendant");}
    function updateSuggest(){
      if(mode!=="source"||body.readOnly){closeSuggest();return;}
      const before=body.value.slice(0,body.selectionStart), match=/\[\[([^\[\]\n|#]{0,80})$/.exec(before);
      if(!match){closeSuggest();return;}
      const want=match[1].toLowerCase();
      const hits=notes.filter(n=>stem(n.path).toLowerCase().includes(want)||n.path.toLowerCase().includes(want)).slice(0,8);
      if(!hits.length){closeSuggest();return;}
      suggestion={start:before.length-match[1].length,hits,index:0};
      suggest.replaceChildren(...hits.map((n,i)=>{
        const li=el("li",stem(n.path));li.id="vault-suggest-"+i;li.setAttribute("role","option");
        if(n.folder)li.append(el("small"," "+n.folder));
        li.onpointerdown=event=>{event.preventDefault();pick(i);};
        return li;
      }));
      suggest.hidden=false;markSuggest();
    }
    function markSuggest(){
      [...suggest.children].forEach((li,i)=>li.setAttribute("aria-selected",String(i===suggestion.index)));
      body.setAttribute("aria-activedescendant","vault-suggest-"+suggestion.index);
    }
    function pick(index){
      const s=suggestion;if(!s)return;
      const n=s.hits[index], unique=notes.filter(x=>stem(x.path).toLowerCase()===stem(n.path).toLowerCase()).length===1;
      const label=unique?stem(n.path):n.path.replace(NOTE_EXT,"");
      const end=body.selectionStart, after=body.value.slice(end).startsWith("]]")?"":"]]";
      body.setRangeText(label+after,s.start,end,"end");
      if(!after)body.setSelectionRange(s.start+label.length+2,s.start+label.length+2);
      closeSuggest();changed();body.focus();
    }
    body.addEventListener("keydown",event=>{
      if(!suggestion)return;
      if(event.key==="ArrowDown"||event.key==="ArrowUp"){
        event.preventDefault();
        suggestion.index=(suggestion.index+(event.key==="ArrowDown"?1:-1)+suggestion.hits.length)%suggestion.hits.length;markSuggest();
      }else if(event.key==="Enter"||event.key==="Tab"){event.preventDefault();pick(suggestion.index);}
      else if(event.key==="Escape"){event.preventDefault();closeSuggest();}
    });

    // Outline, outgoing links and backlinks for the open note
    function drawContext(){
      const tab=active();if(!tab)return;
      outline.replaceChildren(...headings(tab.body).slice(0,60).map(h=>{
        const li=el("li");li.style.setProperty("--depth",String(h.level-1));
        li.append(button(h.text,()=>jumpTo(h)));return li;
      }));
      if(!outline.children.length)outline.append(el("li","No headings.","note"));
      const info=notes.find(n=>n.path===tab.path);
      outgoing.replaceChildren(...(info?.links??[]).slice(0,80).map(l=>{
        const li=el("li");
        li.append(button(l.resolved?stem(l.resolved):l.target+" (new)",()=>void followLink(l.target,tab.path),l.resolved?"":"unresolved"));
        return li;
      }));
      if(!outgoing.children.length)outgoing.append(el("li","No links.","note"));
      const incoming=notes.filter(n=>n.path!==tab.path&&n.links.some(l=>l.resolved===tab.path));
      backlinks.replaceChildren(...incoming.slice(0,80).map(n=>{const li=el("li");li.append(noteButton(n));return li;}));
      if(!backlinks.children.length)backlinks.append(el("li","No notes link here yet.","note"));
    }
    function jumpTo(h){
      if(mode==="preview"){
        const index=headings(active().body).findIndex(x=>x.line===h.line);
        preview.querySelectorAll("h1,h2,h3,h4,h5,h6")[index]?.scrollIntoView({block:"start"});
        return;
      }
      if(mode==="visual")setMode("source");
      const offset=body.value.split("\n").slice(0,h.line).join("\n").length+(h.line?1:0);
      body.focus();body.setSelectionRange(offset,offset);
    }

    // Graph view: notes are dots, [[links]] are lines. The layout is a small
    // force simulation run to rest before drawing, so nothing moves on screen.
    const SVG="http://www.w3.org/2000/svg", GRAPH_MAX=300;
    const svgEl=(tag,attrs={},cls)=>{const node=document.createElementNS(SVG,tag);for(const [k,v] of Object.entries(attrs))node.setAttribute(k,String(v));if(cls)node.setAttribute("class",cls);return node;};
    function graphData(){
      const byPath=new Map(notes.map(n=>[n.path,n])), edges=new Map();
      for(const n of notes)for(const l of n.links??[]){
        if(!l.resolved||l.resolved===n.path||!byPath.has(l.resolved))continue;
        const key=[n.path,l.resolved].sort().join("\n");edges.set(key,[n.path,l.resolved]);
      }
      const degree=new Map();for(const [a,b] of edges.values()){degree.set(a,(degree.get(a)??0)+1);degree.set(b,(degree.get(b)??0)+1);}
      let keep=new Set(notes.map(n=>n.path));
      const here=active()?.path;
      if(graphLocal.checked&&here&&byPath.has(here)){
        keep=new Set([here]);
        for(const [a,b] of edges.values()){if(a===here)keep.add(b);if(b===here)keep.add(a);}
      }else if(!graphOrphans.checked)keep=new Set([...keep].filter(p=>degree.get(p)||p===here));
      let paths=[...keep];
      const total=paths.length;
      if(paths.length>GRAPH_MAX){paths.sort((a,b)=>(degree.get(b)??0)-(degree.get(a)??0)||(a===here?-1:b===here?1:0));paths=paths.slice(0,GRAPH_MAX);if(here&&keep.has(here)&&!paths.includes(here))paths[GRAPH_MAX-1]=here;}
      const shown=new Set(paths);
      return {nodes:paths.map(p=>({path:p,title:byPath.get(p).title||stem(p),degree:degree.get(p)??0})),
        edges:[...edges.values()].filter(([a,b])=>shown.has(a)&&shown.has(b)),total,here};
    }
    function layout(nodes,edges,size){
      const index=new Map(nodes.map((n,i)=>[n.path,i])), count=nodes.length;
      // Start on a circle in a fixed order so the same vault looks the same each time.
      nodes.forEach((n,i)=>{const a=i/Math.max(count,1)*Math.PI*2, r=size*.35;n.x=size/2+Math.cos(a)*r;n.y=size/2+Math.sin(a)*r;});
      const k=Math.sqrt(size*size/Math.max(count,1))*.75, pairs=edges.map(([a,b])=>[index.get(a),index.get(b)]);
      let heat=size/8;
      for(let step=0;step<160;step++){
        const dx=new Float64Array(count), dy=new Float64Array(count);
        for(let i=0;i<count;i++)for(let j=i+1;j<count;j++){
          let x=nodes[i].x-nodes[j].x, y=nodes[i].y-nodes[j].y, d=Math.hypot(x,y)||.01;
          if(d>k*4)continue;
          const f=k*k/d;x=x/d*f;y=y/d*f;dx[i]+=x;dy[i]+=y;dx[j]-=x;dy[j]-=y;
        }
        for(const [i,j] of pairs){
          let x=nodes[i].x-nodes[j].x, y=nodes[i].y-nodes[j].y, d=Math.hypot(x,y)||.01;
          const f=d*d/k;x=x/d*f;y=y/d*f;dx[i]-=x;dy[i]-=y;dx[j]+=x;dy[j]+=y;
        }
        for(let i=0;i<count;i++){
          // A weak pull to the middle keeps separate groups on screen.
          dx[i]+=(size/2-nodes[i].x)*.02*k/10;dy[i]+=(size/2-nodes[i].y)*.02*k/10;
          const d=Math.hypot(dx[i],dy[i])||.01, move=Math.min(d,heat);
          nodes[i].x=Math.min(size-20,Math.max(20,nodes[i].x+dx[i]/d*move));
          nodes[i].y=Math.min(size-20,Math.max(20,nodes[i].y+dy[i]/d*move));
        }
        heat=Math.max(heat*.96,1);
      }
    }
    function drawGraph(){
      const {nodes,edges,total,here}=graphData(), size=1000;
      graphStage.replaceChildren();
      if(!nodes.length){graphStage.append(el("p",graphLocal.checked?"Open a note to see its neighbours.":"No linked notes yet. Link notes with [[Note name]].","note"));graphInfo.textContent="";return;}
      layout(nodes,edges,size);
      const svg=svgEl("svg",{viewBox:`0 0 ${size} ${size}`,role:"group","aria-label":"Note graph"},"vault-graph-svg");
      const view=svgEl("g");svg.append(view);
      const at=new Map(nodes.map(n=>[n.path,n]));
      const lines=svgEl("g",{"aria-hidden":"true"},"vault-graph-edges");
      for(const [a,b] of edges){const p=at.get(a),q=at.get(b);lines.append(svgEl("line",{x1:p.x.toFixed(1),y1:p.y.toFixed(1),x2:q.x.toFixed(1),y2:q.y.toFixed(1),"data-a":a,"data-b":b}));}
      view.append(lines);
      const dots=svgEl("g",{},"vault-graph-nodes");
      const labelAll=nodes.length<=40;
      for(const n of nodes){
        const g=svgEl("g",{tabindex:0,role:"button","aria-label":"Open "+n.title+(n.degree?`, ${n.degree} link${n.degree===1?"":"s"}`:", no links")},"vault-graph-node"+(n.path===here?" is-current":"")+(isSealed(n.path)?" is-sealed":""));
        g.setAttribute("transform",`translate(${n.x.toFixed(1)} ${n.y.toFixed(1)})`);
        const r=Math.min(5+Math.sqrt(n.degree)*2.5,16);
        g.append(svgEl("circle",{r:r.toFixed(1)}));
        const label=svgEl("text",{y:(r+14).toFixed(1),"text-anchor":"middle"},labelAll||n.degree>=3||n.path===here?"":"is-quiet");
        label.textContent=n.title.length>32?n.title.slice(0,31)+"…":n.title;g.append(label);
        const title=svgEl("title");title.textContent=n.path;g.append(title);
        const go=()=>{graphDialog.close();void openNote(n.path);};
        g.addEventListener("click",()=>{if(!panned)go();});
        g.addEventListener("keydown",event=>{if(event.key==="Enter"||event.key===" "){event.preventDefault();go();}});
        const focusOn=on=>{g.classList.toggle("is-hover",on);for(const line of lines.children)if(line.dataset.a===n.path||line.dataset.b===n.path)line.classList.toggle("is-near",on);};
        g.addEventListener("pointerenter",()=>focusOn(true));g.addEventListener("pointerleave",()=>focusOn(false));
        g.addEventListener("focus",()=>focusOn(true));g.addEventListener("blur",()=>focusOn(false));
        dots.append(g);
      }
      view.append(dots);
      // Drag to pan, wheel or pinch to zoom.
      let scale=1,ox=0,oy=0,drag=null,panned=false;
      const apply=()=>view.setAttribute("transform",`translate(${ox} ${oy}) scale(${scale})`);
      const toSvg=(cx,cy)=>{const box=svg.getBoundingClientRect();return [(cx-box.left)/box.width*size,(cy-box.top)/box.height*size];};
      svg.addEventListener("wheel",event=>{
        event.preventDefault();
        const [x,y]=toSvg(event.clientX,event.clientY), next=Math.min(4,Math.max(.4,scale*(event.deltaY<0?1.15:1/1.15)));
        ox=x-(x-ox)*next/scale;oy=y-(y-oy)*next/scale;scale=next;apply();
      },{passive:false});
      svg.addEventListener("pointerdown",event=>{if(event.button!==0)return;drag={x:event.clientX,y:event.clientY,ox,oy};panned=false;});
      svg.addEventListener("pointermove",event=>{
        if(!drag)return;
        const box=svg.getBoundingClientRect(), mx=(event.clientX-drag.x)/box.width*size, my=(event.clientY-drag.y)/box.height*size;
        if(!panned&&Math.hypot(mx,my)<6)return;
        if(!panned){panned=true;svg.setPointerCapture(event.pointerId);svg.classList.add("is-panning");}
        ox=drag.ox+mx;oy=drag.oy+my;apply();
      });
      const end=()=>{drag=null;svg.classList.remove("is-panning");setTimeout(()=>{panned=false;},0);};
      svg.addEventListener("pointerup",end);svg.addEventListener("pointercancel",end);
      graphStage.append(svg);
      graphInfo.textContent=`${nodes.length} note${nodes.length===1?"":"s"}, ${edges.length} link${edges.length===1?"":"s"}`+(total>nodes.length?`. Showing the ${nodes.length} most linked of ${total}.`:".");
    }
    function openGraph(){
      if(!vaultOn)return;
      graphLocal.disabled=!active();if(!active())graphLocal.checked=false;
      drawGraph();
      if(!graphDialog.open)graphDialog.showModal();
      (graphStage.querySelector(".vault-graph-node.is-current")??graphStage.querySelector(".vault-graph-node"))?.focus();
    }
    graphLocal.onchange=graphOrphans.onchange=()=>drawGraph();

    // Read-only links. Only plain Markdown outside Private can be shared, and
    // the page shows the last saved text.
    function canShare(path){return !isPrivate(path)&&!isSealed(path)&&/\.(md|markdown)$/i.test(path);}
    const untilText=seconds=>new Intl.DateTimeFormat(undefined,{dateStyle:"medium",timeStyle:"short"}).format(new Date(seconds*1000));
    let sharePath="";
    async function drawShares(){
      const path=sharePath, token=epoch;
      try{
        const listed=await requests.share({name:scope,op:"list",path});
        if(token!==epoch||path!==sharePath)return;
        shareListHead.hidden=!listed.shares.length;
        shareList.replaceChildren(...listed.shares.map(item=>{
          const li=el("li");li.append(el("span","Works until "+untilText(item.expires_at)));
          li.append(button("Remove",async()=>{
            try{await requests.share({name:scope,op:"revoke",id:item.id});shareStatus.textContent="Link removed. It no longer opens the note.";shareResult.hidden=true;}
            catch(error){shareStatus.textContent=error.message;}
            void drawShares();
          },"quiet"));
          return li;
        }));
      }catch(error){if(token===epoch)shareStatus.textContent=error.message;}
    }
    async function openShare(){
      const tab=active();if(!tab||!requests.share||!canShare(tab.path))return;
      sharePath=tab.path;shareResult.hidden=true;shareUrl.value="";shareStatus.textContent="";
      shareListHead.hidden=true;shareList.replaceChildren();
      const access=document.documentElement.dataset.accessProxy==="true";
      shareIntro.textContent=`Anyone with the link can read ${stem(tab.path)} until it expires. They see the last saved text, without pictures or front matter.`+(access?" They still have to sign in through Cloudflare Access.":"");
      if(dirty(tab))shareStatus.textContent="This note has unsaved changes. The link shows the saved version.";
      if(!shareDialog.open)shareDialog.showModal();
      shareCreate.focus();
      await drawShares();
    }
    shareForm.addEventListener("submit",async event=>{
      event.preventDefault();
      const hours=Number(shareTimes.querySelector("input:checked")?.value||24), path=sharePath;
      shareCreate.disabled=true;shareStatus.textContent="Creating link…";
      try{
        const made=await requests.share({name:scope,op:"create",path,hours});
        if(path!==sharePath)return;
        shareUrl.value=location.origin+made.url_path;shareResult.hidden=false;
        shareStatus.textContent="Link ready. It works until "+untilText(made.expires_at)+".";
        shareUrl.focus();shareUrl.select();
        void drawShares();
      }catch(error){shareStatus.textContent=error.message;}
      finally{shareCreate.disabled=false;}
    });
    shareDialog.addEventListener("close",()=>{shareUrl.value="";shareResult.hidden=true;sharePath="";});

    // Quick switcher
    function openSwitcher(){
      if(!vaultOn||switcher.open)return;
      switchInput.value="";drawSwitcher();switcher.showModal();switchInput.focus();
    }
    let switchIndex=0,switchItems=[];
    function drawSwitcher(){
      const words=switchInput.value.trim().toLowerCase().split(/\s+/).filter(Boolean);
      const hits=notes.filter(n=>words.every(w=>n.path.toLowerCase().includes(w))).slice(0,12);
      switchItems=hits.map(n=>({label:stem(n.path),hint:n.folder,sealed:isSealed(n.path),run:()=>openNote(n.path)}));
      const typed=safeName(switchInput.value);
      if(writable&&typed&&!notes.some(n=>stem(n.path).toLowerCase()===typed.toLowerCase()))
        switchItems.push({label:"Create "+typed,hint:"",run:()=>createNote(typed)});
      switchIndex=Math.min(switchIndex,Math.max(0,switchItems.length-1));
      switchList.replaceChildren(...switchItems.map((item,i)=>{
        const li=el("li"), b=button("",()=>choose(i));
        const name=el("span",null,"vault-note-name");name.append(el("span",item.label));if(item.sealed)name.append(lockIcon());b.append(name);
        b.setAttribute("role","option");b.setAttribute("aria-selected",String(i===switchIndex));
        if(item.hint)b.append(el("small",item.hint));
        li.append(b);return li;
      }));
      if(!switchItems.length)switchList.append(el("li","No matching notes.","note"));
    }
    function choose(i){const item=switchItems[i];if(!item)return;switcher.close();void item.run();}
    switchInput.oninput=()=>{switchIndex=0;drawSwitcher();};
    switchInput.onkeydown=event=>{
      if(event.key==="ArrowDown"||event.key==="ArrowUp"){
        event.preventDefault();if(!switchItems.length)return;
        switchIndex=(switchIndex+(event.key==="ArrowDown"?1:-1)+switchItems.length)%switchItems.length;drawSwitcher();
      }else if(event.key==="Enter"){event.preventDefault();choose(switchIndex);}
    };

    // Private encrypted notes from earlier versions
    async function showLegacy(){
      if(!legacyOn||!window.laurenWorkspaceNotes)return;
      flush();
      legacyHost.hidden=false;
      legacyUI=window.laurenWorkspaceNotes.mount(legacyHost,requests.notes,writable?{moveToVault}:{});
      await legacyUI.open(scope);
      draw();
    }
    function hideLegacy(){legacyUI?.clear();legacyUI=null;legacyHost.replaceChildren();legacyHost.hidden=true;draw();}
    legacyOpen.onclick=()=>{if(legacyHost.hidden)void showLegacy();else hideLegacy();};
    async function moveToVault(content){
      const name=safeName(content.title)||"Untitled", front=[];
      if(content.tags?.length)front.push("tags: ["+content.tags.join(", ")+"]");
      if(content.pinned)front.push("pinned: true");
      if(content.knowledge_source)front.push("source: "+JSON.stringify(content.knowledge_source));
      const heading=name===content.title?"":"# "+content.title+"\n\n";
      const text=(front.length?"---\n"+front.join("\n")+"\n---\n":"")+heading+content.markdown.replace(/\s*$/,"\n");
      const saved=folderTarget;folderTarget="";
      try{
        await ensureFolder(PRIVATE);
        for(let i=0;i<50;i++){
          const path=PRIVATE+"/"+(i?`${name} ${i+1}`:name)+".md.enc";
          try{await requests.files({name:scope,op:"write",path,text});}
          catch(error){if(error.status===409)continue;throw error;}
          scheduleIndex();return path;
        }
        throw Error("Pick another title, that one is taken in the Private folder.");
      }finally{folderTarget=saved;}
    }

    host.addEventListener("keydown",event=>{
      if(!(event.ctrlKey||event.metaKey)||event.altKey||!scope)return;
      const key=event.key.toLowerCase();
      if(key==="o"&&vaultOn){event.preventDefault();openSwitcher();}
      else if(key==="e"&&active()&&legacyHost.hidden){event.preventDefault();setMode(mode==="preview"?(writable?"source":"preview"):"preview");}
      else if(key==="s"&&active()&&legacyHost.hidden){event.preventDefault();clearTimeout(saveTimer);void save(active());}
    });
    window.addEventListener("beforeunload",event=>{if(open.some(dirty)){event.preventDefault();}});
    clear();
    return {open:(name,path=null)=>void boot(name,path).catch(fail),clear};
  }
  window.laurenWorkspaceVault={mount};
})();
