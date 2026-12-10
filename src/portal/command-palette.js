"use strict";

window.mountCommandPalette = function ({ownerAllowed, ownerPages, memberAllowed, memberPages, navigate}) {
  const byId=id=>document.getElementById(id);
  const dialog=byId("command-palette"), query=byId("command-palette-query");
  const owner=byId("owner-palette-open"), member=byId("member-palette-open");
  const results=byId("command-palette-results"), status=byId("command-palette-status");
  let generation=0, mode="", available=[], loading=false, origin=null;
  const eligible=()=>ownerAllowed() && !owner.hidden ? "owner" : memberAllowed() ? "member" : "";
  function clear() {
    generation++;
    mode="";
    available=[];
    origin=null;
    loading=false;
    query.value="";
    results.replaceChildren();
    status.textContent="";
    if(dialog.open) dialog.close();
  }
  function render() {
    const terms=query.value.toLowerCase().trim().split(/\s+/).filter(Boolean);
    const matching=available.filter(item=>terms.every(term=>
      (item.title+" "+item.group).toLowerCase().includes(term)));
    results.replaceChildren(...matching.map(item=>{
      const row=document.createElement("li"), button=document.createElement("button");
      button.type="button";
      button.textContent=item.title;
      const group=document.createElement("small");
      group.textContent=item.group;
      group.setAttribute("aria-hidden","true");
      button.append(group);
      button.onclick=()=>choose(item.id);
      row.append(button);
      return row;
    }));
    status.textContent=loading ? "Checking page access…" : matching.length ? "" : "No pages found.";
  }
  async function open(opener=document.activeElement) {
    const role=eligible();
    if(!role || document.querySelector("dialog[open]")) return;
    mode=role;
    origin=opener;
    const current=++generation;
    loading=mode==="member";
    available=loading ? [] : ownerPages();
    render();
    dialog.showModal();
    query.focus();
    if(!loading) return;
    try {
      const allowed=await memberPages();
      if(current!==generation || !dialog.open) return;
      available=allowed;
      loading=false;
      render();
    } catch {
      if(current!==generation || !dialog.open) return;
      loading=false;
      status.textContent="Could not check page access.";
    }
  }
  async function choose(id) {
    if(!dialog.open || loading || mode!==eligible()) return;
    const current=++generation;
    const role=mode;
    const opener=origin;
    if(role==="member") {
      loading=true;
      available=[];
      render();
      query.focus();
      try {
        const allowed=await memberPages();
        if(current!==generation || !dialog.open) return;
        available=allowed;
      } catch {
        if(current!==generation || !dialog.open) return;
        loading=false;
        status.textContent="Could not check page access.";
        return;
      }
    }
    if(current!==generation || !dialog.open || role!==eligible()) return;
    if(!available.some(item=>item.id===id)) {
      loading=false;
      render();
      return;
    }
    clear();
    navigate(id,role,opener);
  }
  function dismiss() {
    const previous=origin;
    clear();
    previous?.focus({preventScroll:true});
  }
  owner.onclick=member.onclick=event=>void open(event.currentTarget);
  byId("command-palette-close").onclick=dismiss;
  dialog.addEventListener("cancel",event=>{
    event.preventDefault();
    dismiss();
  });
  query.addEventListener("input",render);
  dialog.addEventListener("keydown",event=>{
    if(event.isComposing) return;
    if(event.key==="Escape") {
      event.preventDefault();
      dismiss();
      return;
    }
    if(!["ArrowDown","ArrowUp","Enter"].includes(event.key)) return;
    const buttons=[...results.querySelectorAll("button")];
    if(!buttons.length) return;
    const index=buttons.indexOf(document.activeElement);
    if(event.key==="Enter") {
      if(document.activeElement!==query) return;
      event.preventDefault();
      buttons[0].click();
      return;
    }
    if(document.activeElement!==query && index<0) return;
    event.preventDefault();
    if(event.key==="ArrowDown") (buttons[index+1]||query).focus();
    else (index<0 ? buttons.at(-1) : buttons[index-1]||query).focus();
  });
  document.addEventListener("keydown",event=>{
    if(event.defaultPrevented || event.isComposing || event.repeat || event.code!=="KeyK"
      || !event.altKey || !event.shiftKey || event.metaKey || event.ctrlKey || !eligible()) return;
    if(document.querySelector("dialog[open]")) return;
    event.preventDefault();
    void open();
  });
  return {clear};
};
