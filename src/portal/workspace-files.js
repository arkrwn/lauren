(() => {
  "use strict";
  const el=(tag,text)=>{const node=document.createElement(tag);if(text!==undefined)node.textContent=text;return node;};
  const button=(label,click)=>{const b=el("button",label);b.type="button";b.onclick=click;return b;};
  function size(bytes){
    if(!Number.isFinite(bytes))return "";
    if(bytes<1024)return bytes+" B";
    return new Intl.NumberFormat(undefined,{maximumFractionDigits:1}).format(bytes/(bytes>=1048576?1048576:1024))+(bytes>=1048576?" MB":" KB");
  }
  function mount(host,request){
    if(!host)return null;
    const bar=el("nav"), status=el("p"), retry=button("Retry",()=>{}), dirs=el("ul");
    const preview=el("pre"), detail=el("section"), title=el("h3","Preview"), blank=el("p","Select a text file to preview it.");
    const empty=el("p"), layout=el("div"), directory=el("section"), tools=el("div");
    tools.className="workspace-files-tools";
    bar.className="workspace-breadcrumbs";bar.setAttribute("aria-label","File breadcrumbs");
    status.setAttribute("role","status");dirs.className="workspace-files-list";dirs.setAttribute("aria-label","Folder contents");
    preview.className="task-workspace-artifact";preview.setAttribute("aria-label","File preview");
    layout.className="workspace-files-layout";directory.className=detail.className="workspace-pane";
    blank.className=empty.className="note";
    detail.append(title,blank,preview);directory.append(el("h3","Folder contents"),empty,dirs);
    layout.append(directory,detail);tools.append(bar,retry);
    host.replaceChildren(tools,status,layout);
    let scope="",epoch=0,currentPath="";
    function clearPreview(){
      title.textContent="Preview";preview.textContent="";preview.hidden=true;blank.hidden=false;
      for(const row of dirs.querySelectorAll("[aria-current]"))row.removeAttribute("aria-current");
    }
    function clear(){
      epoch++;scope=currentPath="";bar.replaceChildren();dirs.replaceChildren();
      status.textContent=empty.textContent="";retry.hidden=true;clearPreview();
    }
    function failed(error,token,retryAction){
      if(token!==epoch)return;
      if(error.status===403||error.status===401)clear();
      else {retry.hidden=false;retry.onclick=retryAction;}
      status.textContent=error.message;
    }
    function start(message){
      retry.hidden=true;status.textContent=message;
      return ++epoch;
    }
    async function list(path){
      if(!scope)return;
      const token=start("Loading files…");clearPreview();dirs.replaceChildren();empty.textContent="";
      try{
        const reply=await request({name:scope,op:"list",path});
        if(token!==epoch)return;
        currentPath=reply.path;
        const parts=currentPath.split("/").filter(Boolean);
        bar.replaceChildren(button("Files",()=>void list("")));
        parts.forEach((part,i)=>bar.append(button(part,()=>void list(parts.slice(0,i+1).join("/")))));
        bar.lastElementChild.setAttribute("aria-current","location");
        dirs.replaceChildren(...reply.entries.map(entry=>{
          const li=el("li"), target=[currentPath,entry.name].filter(Boolean).join("/");
          const caption=el("small",entry.kind==="directory"?"Folder":size(entry.size));
          const label=el("span",entry.name);
          if(entry.kind==="directory" || entry.previewable){
            const row=button("",()=>entry.kind==="directory"?void list(target):void read(target,row));
            row.setAttribute("aria-label",entry.name);row.append(label,caption);li.append(row);
          }else{
            const row=el("div");row.append(label,caption);li.append(row);
          }
          return li;
        }));
        status.textContent=reply.truncated?"Showing the first files.":"";
        if(!reply.entries.length)empty.textContent="This folder is empty.";
      }catch(error){failed(error,token,()=>void list(path));}
    }
    async function read(path,row){
      if(!scope)return;
      const token=start("Loading preview…");clearPreview();
      try{
        const reply=await request({name:scope,op:"preview",path});
        if(token!==epoch)return;
        title.textContent=reply.path.split("/").at(-1);preview.textContent=reply.text;
        preview.hidden=false;blank.hidden=true;row.setAttribute("aria-current","true");status.textContent="";
      }catch(error){failed(error,token,()=>void read(path,row));}
    }
    clear();
    return {open(name){clear();scope=name;void list("");},clear};
  }
  window.laurenWorkspaceFiles={mount};
})();
