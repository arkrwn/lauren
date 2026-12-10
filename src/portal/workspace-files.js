(() => {
  "use strict";
  const el=(tag,text)=>{const node=document.createElement(tag);if(text!==undefined)node.textContent=text;return node;};
  const button=(label,click)=>{const b=el("button",label);b.type="button";b.onclick=click;return b;};
  function mount(host,request){
    if(!host)return null;
    const bar=el("nav"), status=el("p"), dirs=el("ul"), preview=el("pre"), layout=el("div");
    bar.className="button-row";bar.setAttribute("aria-label","File breadcrumbs");
    status.setAttribute("role","status");dirs.className="record-list";
    preview.className="task-workspace-artifact";preview.setAttribute("aria-label","File preview");
    layout.className="task-workspace-layout";layout.append(dirs,preview);
    host.replaceChildren(bar,status,layout);
    let scope="",epoch=0;
    function clear(){epoch++;scope="";bar.replaceChildren();dirs.replaceChildren();preview.textContent=status.textContent="";}
    function failed(error,token){
      if(token!==epoch)return;
      if(error.status===403||error.status===401)clear();
      status.textContent=error.message;
    }
    async function list(path){
      const token=++epoch;status.textContent="Loading files…";preview.textContent="";
      try{
        const reply=await request({name:scope,op:"list",path});
        if(token!==epoch)return;
        const parts=reply.path.split("/").filter(Boolean);
        bar.replaceChildren(button("Files",()=>void list("")));
        parts.forEach((part,i)=>bar.append(button(part,()=>void list(parts.slice(0,i+1).join("/")))));
        dirs.replaceChildren(...reply.entries.map(entry=>{
          const li=el("li"), target=[reply.path,entry.name].filter(Boolean).join("/");
          if(entry.kind==="directory")li.append(button(entry.name+" /",()=>void list(target)));
          else if(entry.previewable)li.append(button(entry.name,()=>void read(target)));
          else li.textContent=entry.name+" · Preview unavailable";
          return li;
        }));
        status.textContent=reply.truncated?"Showing the first files.":reply.entries.length?"":"This workspace is empty.";
      }catch(error){failed(error,token);}
    }
    async function read(path){
      const token=++epoch;preview.textContent="";status.textContent="Loading preview…";
      try{
        const reply=await request({name:scope,op:"preview",path});
        if(token===epoch){preview.textContent=reply.text;status.textContent=reply.path;}
      }catch(error){failed(error,token);}
    }
    return {open(name){clear();scope=name;void list("");},clear};
  }
  window.laurenWorkspaceFiles={mount};
})();
