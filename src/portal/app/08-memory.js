async function updateAutomaticMemory(change = {}) {
  const name = selected, epoch = ++automaticEpoch;
  const toggle = $("automatic-memory-toggle");
  const clear = $("automatic-memory-clear");
  const list = $("automatic-memory-list");
  const label = $("automatic-memory-status");
  const renderable = () => name === selected && epoch === automaticEpoch;
  toggle.disabled = clear.disabled = true;
  $("studio-memory-form").querySelector("button").disabled = true;
  list.replaceChildren();
  label.textContent = "Loading automatic memory…";
  try {
    const result = await api("memory/automatic", {name, revision, ...change});
    if (!renderable()) return;
    if (change.clear || change.forget || change.enabled === false) {
      correctionUndo = null;
      for (const thread of chats.get(name)?.threads ?? []) delete thread.memoryProof;
    }
    toggle.checked = result.enabled;
    toggle.disabled = false;
    clear.disabled = !result.records.length;
    renderStudioMemory(result.records, name, renderable);
    if (change.remember) {
      $("studio-memory-form").reset();
      $("studio-memory-add").open = false;
    }
  } catch (error) {
    if (!renderable()) return;
    label.textContent = error.message;
    if (Object.keys(change).length) {
      const reload = document.createElement("button");
      reload.type = "button";
      reload.textContent = "Reload memory";
      reload.onclick = () => updateAutomaticMemory();
      label.append(" ",reload);
    }
  } finally {
    if (renderable()) $("studio-memory-form").querySelector("button").disabled = false;
  }
}
let studioMemoryRender = () => {};
function renderStudioMemory(records, name, renderable) {
    const list = $("automatic-memory-list"), label = $("automatic-memory-status");
    studioMemoryRender = () => { if (renderable()) renderStudioMemory(records, name, renderable); };
    list.replaceChildren();
    const query = $("studio-memory-query").value.trim().toLocaleLowerCase();
    const kind = $("studio-memory-kind").value;
    const matches = records.filter(row => (!kind || kind === row.kind) &&
      (!query || row.text.toLocaleLowerCase().includes(query)));
    label.textContent = records.length ? records.length + " retained statements." : "No retained statements.";
    if ((kind || query) && matches.length !== records.length) label.textContent += " " + matches.length + " matches.";
    if (correctionUndo?.name === name) {
      const undo = document.createElement("button"), candidate = correctionUndo;
      undo.type = "button"; undo.textContent = "Undo last correction";
      undo.onclick = async () => {
        if (candidate !== correctionUndo) return;
        correctionUndo = null;
        await updateAutomaticMemory({correct:{id:candidate.id, expected:candidate.corrected,
          text:candidate.previous, expected_version:candidate.version}});
      };
      label.append(" ",undo);
    }
    for (const row of matches) {
      const title = (row.kind === "fact" ? "Owner-stated fact" : "Tentative assumption") + " · " + row.observations + " observations";
      const item = appendRecord(list, title, row.text);
      const explain = document.createElement("details");
      const summary = document.createElement("summary");
      summary.textContent = "Why remembered?";
      const provenance = document.createElement("p");
      const date = value => new Date(value * 1000).toLocaleDateString();
      provenance.textContent = row.reason + " Source: " + row.source +
        ". Last observed " + date(row.observed_at) + "; expires " + date(row.expires_at) + ".";
      explain.append(summary, provenance);
      const editor = document.createElement("form");
      editor.hidden = true;
      const field = document.createElement("textarea");
      field.setAttribute("aria-label", "Corrected owner statement");
      field.value = row.text;
      field.required = true;
      field.maxLength = 300;
      const save = document.createElement("button");
      save.textContent = "Save correction";
      const cancel = document.createElement("button");
      cancel.type = "button";
      cancel.textContent = "Cancel";
      cancel.onclick = () => { field.value = row.text; editor.hidden = true; };
      const notice = document.createElement("p");
      notice.setAttribute("role","status");
      editor.append(field, save, cancel, notice);
      editor.onsubmit = async event => {
        event.preventDefault();
        save.disabled = true;
        try {
          const corrected = field.value.trim();
          const result = await api("memory/automatic", {name, revision,
            correct:{id:row.id, expected:row.text, text:corrected}});
          if (renderable()) {
            correctionUndo = typeof result.correction_version === "string"
              ? {name,id:row.id,previous:row.text,corrected,version:result.correction_version}
              : null;
            await updateAutomaticMemory();
          }
        } catch (error) {
          if (renderable()) notice.textContent = error.message;
        } finally { save.disabled = false; }
      };
      const edit = document.createElement("button");
      edit.type = "button";
      edit.textContent = "Correct";
      edit.onclick = () => { editor.hidden = !editor.hidden; if (!editor.hidden) field.focus(); };
      const forget = document.createElement("button");
      forget.type = "button";
      forget.textContent = "Forget";
      forget.onclick = () => {
        if (confirm("Forget this statement?")) updateAutomaticMemory({forget:row.id});
      };
      item.append(explain,edit,forget,editor);
    }
}
$("studio-memory-query").oninput = $("studio-memory-kind").onchange = () => studioMemoryRender();
$("studio-memory-form").onsubmit = event => {
  event.preventDefault();
  void updateAutomaticMemory({remember:event.currentTarget.elements.statement.value});
};
$("automatic-memory-toggle").onchange = event => updateAutomaticMemory({enabled:event.target.checked});
$("automatic-memory-clear").onclick = () => {
  if (confirm("Clear all automatically retained statements for this profile?")) updateAutomaticMemory({clear:true});
};
let knowledgeEpoch = 0;
async function updateIndexedKnowledge(rebuild = false, models) {
  const name = selected, epoch = ++knowledgeEpoch;
  const form = $("indexed-knowledge");
  const label = $("knowledge-status");
  const results = $("knowledge-results");
  const settings = $("knowledge-models");
  const modelStatus = $("knowledge-model-status");
  const controls = [...form.querySelectorAll("button"), ...settings.querySelectorAll("button, input")];
  const renderable = () => name === selected && epoch === knowledgeEpoch;
  controls.forEach(button => button.disabled = true);
  results.replaceChildren();
  label.textContent = rebuild ? "Indexing profile documents…" : "Checking local index…";
  try {
    const query = models ? "" : form.elements.query.value;
    const result = await api("knowledge", {name, revision, rebuild, query, models});
    if (!renderable()) return;
    label.textContent = result.last_indexed_at === null ? "No index yet." :
      result.documents + " documents · " + result.chunks + " excerpts." +
      (query && !result.hits.length ? " No matching excerpts." : "") +
      (result.semantic_hits ? " Semantic matches included." : "") +
      (result.reranked ? " Locally reranked." : "");
    for (const kind of ["embedding","reranker"]) {
      const option = result.models[kind];
      settings.elements[kind + "_enabled"].checked = Boolean(option);
      settings.elements[kind + "_port"].value = option?.port ?? "";
      settings.elements[kind + "_name"].value = option?.name ?? "";
    }
    modelStatus.textContent = models
      ? "Saved. Rebuild the index after changing embeddings." : "";
    for (const hit of result.hits) {
      const row = appendRecord(results, hit.source + ":" + hit.start_line + "-" + hit.end_line, hit.excerpt);
      if (hit.source.startsWith("/portal/")) row.append(studioButton("Open document", () => studioRead(hit.source.slice(8))));
    }
  } catch (error) {
    if (renderable()) (models ? modelStatus : label).textContent = error.message;
  } finally {
    if (renderable()) controls.forEach(button => button.disabled = false);
  }
}
$("indexed-knowledge").onsubmit = event => { event.preventDefault(); updateIndexedKnowledge(); };
$("knowledge-rebuild").onclick = () => updateIndexedKnowledge(true);
$("knowledge-models").onsubmit = event => {
  event.preventDefault();
  const elements = event.currentTarget.elements;
  for (const kind of ["embedding","reranker"]) {
    if (!elements[kind+"_enabled"].checked) continue;
    const port = Number(elements[kind+"_port"].value);
    if (!Number.isInteger(port) || port < 1024 || port > 65535 || !elements[kind+"_name"].value.trim()) {
      $("knowledge-model-status").textContent = "Enter a port from 1024 to 65535 and a model name for each enabled service.";
      elements[kind+"_port"].focus();
      return;
    }
  }
  const models = Object.fromEntries(["embedding","reranker"].map(kind => [kind,
    elements[kind+"_enabled"].checked
      ? {port:Number(elements[kind+"_port"].value),name:elements[kind+"_name"].value.trim()}
      : null
  ]));
  updateIndexedKnowledge(false,models);
};
let studioTab = "current", studioProfile = null, studioDocEpoch = 0, studioBrainEpoch = 0;
let studioFiles = [], studioDocument = null;
const studioForm = $("studio-doc-form");
function studioButton(text, run) {
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = text;
  button.onclick = run;
  return button;
}
function studioSelect(tab) {
  studioTab = tab;
  for (const button of document.querySelectorAll("[data-studio-tab]")) {
    button.setAttribute("aria-pressed", String(button.dataset.studioTab === tab));
  }
  for (const panel of document.querySelectorAll("[data-studio-view]")) {
    panel.hidden = panel.dataset.studioView !== tab;
  }
  if (tab === "current") void updateAutomaticMemory();
  if (tab === "knowledge") {
    void updateIndexedKnowledge();
    void studioList();
  }
  if (tab === "references") void refreshReferences();
  if (tab === "brain") void studioMap();
}
function studioResetDocument(open) {
  studioDocument = null;
  studioForm.reset();
  studioForm.elements.title.readOnly = false;
  studioForm.elements.file.closest("label").hidden = false;
  $("studio-doc-editor").hidden = !open;
  $("studio-doc-editor").open = open;
}
function openStudio() {
  if (studioProfile !== selected) {
    studioProfile = selected;
    ++studioDocEpoch;
    studioResetDocument(false);
    $("studio-doc-status").textContent = "";
    $("studio-doc-filter").value = "";
    $("studio-memory-query").value = "";
    $("studio-memory-kind").value = "";
    $("studio-memory-form").reset();
    $("studio-memory-add").open = false;
    $("indexed-knowledge").reset();
    $("reference-filter").reset();
    referenceFilter = {query:"",kind:""};
    referencePage = 1;
    skyPage = 0;
    skyQuery = "";
    skySearch.reset();
    skyReset();
    studioTab = "current";
  }
  studioSelect(studioTab);
}
for (const button of document.querySelectorAll("[data-studio-tab]")) {
  button.onclick = () => studioSelect(button.dataset.studioTab);
}
function studioRenderFiles() {
  const list = $("studio-doc-list");
  list.replaceChildren();
  const query = $("studio-doc-filter").value.trim().toLocaleLowerCase();
  for (const title of studioFiles.filter(item => item.toLocaleLowerCase().includes(query))) {
    const li = document.createElement("li");
    const label = document.createElement("strong");
    label.textContent = title;
    li.append(label, " ", studioButton("Open", () => studioRead(title)));
    list.append(li);
  }
}
async function studioList() {
  const name = selected;
  studioFiles = [];
  studioRenderFiles();
  try {
    const result = await api("knowledge", {name,document:{action:"list"}});
    if (name !== selected) return;
    studioFiles = result.files;
    studioRenderFiles();
    if (!studioFiles.length) $("studio-doc-status").textContent = "No documents managed from this portal yet.";
  } catch (error) {
    if (name === selected) $("studio-doc-status").textContent = error.message;
  }
}
async function studioRead(title) {
  if (studioForm.querySelector('[type=submit]').disabled) return;
  const name = selected, epoch = ++studioDocEpoch;
  studioResetDocument(false);
  try {
    const result = await api("knowledge", {name,document:{action:"read",title}});
    if (name !== selected || epoch !== studioDocEpoch) return;
    studioDocument = result;
    studioForm.elements.title.value = title;
    studioForm.elements.title.readOnly = true;
    studioForm.elements.content.value = result.text;
    studioForm.elements.file.closest("label").hidden = true;
    $("studio-doc-editor").hidden = false;
    $("studio-doc-editor").open = true;
    studioForm.elements.content.focus();
    $("studio-doc-status").replaceChildren(
      "Editing " + title + ". ",
      studioButton("Copy into Notes", async () => {
        if(!ownerAccounts || !confirm("Copy this saved Knowledge document to your private Notes?"))return;
        try{
          await api("workspace/notes",{op:"copy_knowledge",name,title,revision:result.revision});
          if(name===selected && epoch===studioDocEpoch) navigate("notes");
        }catch(error){if(name===selected && epoch===studioDocEpoch) $("studio-doc-status").textContent=error.message;}
      }),
      studioButton("Delete document", () => {
        if (confirm("Delete this document and its indexed excerpts?")) {
          void studioSave({action:"delete",title,expected:result.revision});
        }
      })
    );
  } catch (error) {
    if (name === selected && epoch === studioDocEpoch) $("studio-doc-status").textContent = error.message;
  }
}
async function studioSave(document) {
  const name = selected, epoch = ++studioDocEpoch;
  const submit = studioForm.querySelector('[type=submit]');
  if (submit.disabled) return;
  submit.disabled = true;
  $("studio-doc-status").textContent = "Updating the local index…";
  try {
    await api("knowledge", {name,revision,document});
    if (name !== selected || epoch !== studioDocEpoch) return;
    studioResetDocument(false);
    await Promise.all([studioList(),updateIndexedKnowledge()]);
    if (name === selected && epoch === studioDocEpoch) {
      $("studio-doc-status").textContent = document.action === "delete" ? "Document deleted." : "Document saved and indexed.";
    }
  } catch (error) {
    if (name === selected && epoch === studioDocEpoch) $("studio-doc-status").textContent = error.message;
  } finally { submit.disabled = false; }
}
$("studio-doc-filter").oninput = studioRenderFiles;
$("studio-doc-new").onclick = () => {
  if (studioForm.querySelector('[type=submit]').disabled) return;
  ++studioDocEpoch;
  studioResetDocument(true);
  $("studio-doc-status").textContent = "";
  studioForm.elements.title.focus();
};
$("studio-doc-cancel").onclick = () => {
  if (studioForm.querySelector('[type=submit]').disabled) return;
  ++studioDocEpoch;
  studioResetDocument(false);
  $("studio-doc-status").textContent = "";
};
studioForm.elements.file.onchange = async () => {
  const file = studioForm.elements.file.files?.[0], epoch = ++studioDocEpoch;
  if (!file) return;
  try {
    if (file.size > 256 * 1024) throw Error("File exceeds 256 KiB.");
    const text = new TextDecoder("utf-8",{fatal:true}).decode(await file.arrayBuffer());
    if (epoch !== studioDocEpoch) return;
    studioForm.elements.title.value = file.name;
    studioForm.elements.content.value = text;
    $("studio-doc-status").textContent = "File loaded. Save and index to import it.";
  } catch (error) {
    if (epoch === studioDocEpoch) $("studio-doc-status").textContent = error.message;
  }
};
studioForm.onsubmit = event => {
  event.preventDefault();
  const text = studioForm.elements.content.value;
  if (new TextEncoder().encode(text).length > 256 * 1024) {
    $("studio-doc-status").textContent = "Document exceeds 256 KiB.";
    return;
  }
  void studioSave({action:"save",title:studioForm.elements.title.value.trim(),text,expected:studioDocument?.revision});
};
const sky = $("universe-sky"), skyLayer = $("universe-layer"), skySearch = $("universe-search");
const details = $("universe-details");
const universeGroups = [
  {kind:"facts", label:"Facts", x:200, y:161},
  {kind:"assumptions", label:"Assumptions", x:200, y:435},
  {kind:"knowledge", label:"Knowledge", x:559, y:303}
];
const universeStopWords = new Set(("about after again also another before could does from have here into " +
  "just like more only other same should some than that their them then there these they this through " +
  "under used very want what when where which while with work would your buat dalam dari dengan jadi " +
  "kalau karena lagi lebih pada pakai punya rasa sama saya sudah supaya tanpa terus tidak untuk yang").split(" "));
let skyPage = 0, skyQuery = "", skySelection = null;
let skyView = {x:0, y:0, scale:1}, skyDrag = null;
function svgNode(tag, attributes = {}) {
  const el = document.createElementNS("http://www.w3.org/2000/svg",tag);
  for (const [key,value] of Object.entries(attributes)) el.setAttribute(key,String(value));
  return el;
}
for (let i=0; i<100; i++) {
  $("universe-stars").append(svgNode("circle", {
    cx:(i*157.37 + 11)%760, cy:(i*71.77 + 19)%610, r:i%11===0?1.7:.75,
    fill:"#ddd2ff",opacity:i%11===0?.65:.24
  }));
}
function skyTransform() {
  skyLayer.setAttribute("transform", "translate("+skyView.x+" "+skyView.y+") scale("+skyView.scale+")");
}
function skyZoom(factor, x=380, y=305) {
  const next = Math.min(4,Math.max(.65,skyView.scale*factor));
  const ratio = next/skyView.scale;
  skyView = {x:x-(x-skyView.x)*ratio,y:y-(y-skyView.y)*ratio,scale:next};
  skyTransform();
}
function skyReset() {
  skyView = {x:0,y:0,scale:1};
  skyTransform();
}
function skyPoint(event) {
  const matrix = sky.getScreenCTM();
  if (!matrix) return new DOMPoint(380,305);
  return new DOMPoint(event.clientX,event.clientY).matrixTransform(matrix.inverse());
}
$("universe-zoom-in").onclick = () => skyZoom(1.25);
$("universe-zoom-out").onclick = () => skyZoom(.8);
$("universe-fit").onclick = skyReset;
sky.addEventListener("wheel", event => {
  // Plain wheel scroll still moves Settings. Pinch/modified wheel zooms here.
  if (!event.ctrlKey && !event.metaKey) return;
  event.preventDefault();
  const point = skyPoint(event);
  skyZoom(event.deltaY < 0 ? 1.12 : .89,point.x,point.y);
},{passive:false});
// One pointer pans the map. Two pointers (a pinch on a phone) zoom and pan together.
const skyPointers = new Map();
let skyPinch = null;
function skyPinchState() {
  const [a,b] = [...skyPointers.values()];
  return {distance:Math.hypot(a.x-b.x,a.y-b.y) || 1, mid:{x:(a.x+b.x)/2, y:(a.y+b.y)/2}};
}
sky.onpointerdown = event => {
  if (event.button !== 0) return;
  if (!skyPointers.size && event.target.closest(".universe-node")) return;
  if (skyPointers.size >= 2) return;
  skyPointers.set(event.pointerId, skyPoint(event));
  sky.setPointerCapture(event.pointerId);
  if (skyPointers.size === 2) {
    skyDrag = null;
    skyPinch = skyPinchState();
  } else skyDrag = {id:event.pointerId, point:skyPointers.get(event.pointerId)};
  sky.classList.add("is-panning");
};
sky.onpointermove = event => {
  if (!skyPointers.has(event.pointerId)) return;
  const point = skyPoint(event);
  skyPointers.set(event.pointerId, point);
  if (skyPinch && skyPointers.size === 2) {
    const next = skyPinchState();
    skyView.x += next.mid.x-skyPinch.mid.x;
    skyView.y += next.mid.y-skyPinch.mid.y;
    skyZoom(next.distance/skyPinch.distance,next.mid.x,next.mid.y);
    skyPinch = next;
    return;
  }
  if (skyDrag?.id !== event.pointerId) return;
  skyView.x += point.x-skyDrag.point.x;
  skyView.y += point.y-skyDrag.point.y;
  skyDrag.point = point;
  skyTransform();
};
for (const type of ["pointerup","pointercancel","lostpointercapture"]) {
  sky.addEventListener(type,event => {
    if (!skyPointers.delete(event.pointerId)) return;
    skyPinch = null;
    const [rest] = skyPointers.entries();
    skyDrag = rest ? {id:rest[0], point:rest[1]} : null;
    if (!skyPointers.size) sky.classList.remove("is-panning");
  });
}
// Keyboard: arrows pan, plus and minus zoom, 0 resets. Works while the map or a node has focus.
sky.addEventListener("keydown", event => {
  if (event.altKey || event.ctrlKey || event.metaKey) return;
  const step = event.shiftKey ? 90 : 35;
  const pan = {ArrowLeft:[step,0],ArrowRight:[-step,0],ArrowUp:[0,step],ArrowDown:[0,-step]}[event.key];
  if (pan) {
    skyView.x += pan[0];
    skyView.y += pan[1];
    skyTransform();
  } else if (event.key === "+" || event.key === "=") skyZoom(1.25);
  else if (event.key === "-" || event.key === "_") skyZoom(.8);
  else if (event.key === "0") skyReset();
  else return;
  event.preventDefault();
});
function universeWords(text) {
  return new Set((text.toLocaleLowerCase().match(/[\p{L}\p{N}]{4,}/gu) ?? [])
    .filter(w => /\p{L}/u.test(w) && !universeStopWords.has(w)).slice(0,80));
}
function universeSatellites(records, group) {
  return records.map((item,i) => {
    const middle = i < 8;
    const n = Math.min(middle ? 8 : 16, middle ? records.length : records.length - 8);
    const angle = ((middle ? i : i-8)*2*Math.PI/Math.max(n,4)) - Math.PI/2 + (middle ? .12 : .31);
    const radius = middle ? 76 : 125;
    return {...item, x:group.x+radius*Math.cos(angle), y:group.y+radius*Math.sin(angle)};
  });
}
let skyEdges = [];
function universeDetail(node, graphNode, links) {
  skySelection?.removeAttribute("data-selected");
  skySelection = graphNode;
  graphNode.setAttribute("data-selected","");
  for (const edge of skyEdges) edge.el.classList.toggle("is-active", edge.a === node || edge.b === node);
  sky.classList.add("has-selection");
  details.replaceChildren();
  const heading = document.createElement("h3");
  heading.textContent = node.label;
  details.append(heading);
  if (node.kind === "root" || node.hub) {
    const intro = document.createElement("p");
    intro.textContent = node.intro;
    details.append(intro);
    return;
  }
  const caption = document.createElement("p");
  const body = document.createElement("p");
  if (node.memory) {
    caption.textContent = (node.kind === "facts" ? "Owner-stated fact" : "Assumption") +
      " · "+node.memory.source+" · "+node.memory.reason;
    body.textContent = node.memory.text;
  } else {
    caption.textContent = node.hit.source+":"+node.hit.start_line+"-"+node.hit.end_line;
    body.textContent = node.hit.excerpt;
  }
  details.append(caption,body);
  const related = links.filter(l => l.a===node || l.b===node);
  if (related.length) {
    const summary = document.createElement("p");
    summary.textContent = "Shared words: "+Array.from(new Set(related.flatMap(l=>l.words))).join(", ")+".";
    details.append(summary);
    for (const edge of related) {
      const peer = edge.a===node ? edge.b : edge.a;
      details.append(studioButton("Inspect "+peer.label, () => peer.el.dispatchEvent(new MouseEvent("click"))));
    }
  }
  if (node.memory) details.append(studioButton("Manage this memory", () => {
    $("studio-memory-query").value = node.memory.text;
    $("studio-memory-kind").value = node.memory.kind;
    studioSelect("current");
  }));
  else if (node.hit.source.startsWith("/portal/")) details.append(studioButton("Open managed document", () => {
    studioSelect("knowledge");
    void studioRead(node.hit.source.slice(8));
  }));
}
function drawUniverse(profile, groups) {
  const root = {kind:"root",label:profile,x:380,y:305,hub:true,
    intro:"This profile's facts, assumptions and indexed knowledge share one map."};
  const nodes = [root], lines = [], orbits = [], links = [];
  for (const [group,records] of groups) {
    const hub = {...group, hub:true, label:group.label+" ("+records.length+")",
      intro:records.length ? records.length+" records shown in this cluster on this page."
        : "Nothing in this cluster on this page."};
    // Rings match where universeSatellites places nodes: 8 inside, the rest outside.
    if (records.length) orbits.push(svgNode("circle",{cx:hub.x,cy:hub.y,r:76,class:"universe-orbit"}));
    if (records.length > 8) orbits.push(svgNode("circle",{cx:hub.x,cy:hub.y,r:125,class:"universe-orbit"}));
    nodes.push(hub);
    lines.push([root,hub]);
    for (const node of universeSatellites(records,group)) {
      nodes.push(node);
      lines.push([hub,node]);
    }
  }
  const relatedWords = new Map();
  for (const node of nodes.filter(n => n.hit)) {
    for (const word of universeWords(node.hit.source+" "+node.hit.excerpt)) {
      if (!relatedWords.has(word)) relatedWords.set(word, []);
      relatedWords.get(word).push(node);
    }
  }
  for (const node of nodes.filter(n => n.memory)) {
    const relevance = new Map();
    for (const word of universeWords(node.memory.text)) {
      const peers = relatedWords.get(word) ?? [];
      // Ignore ubiquitous words within the visible knowledge page.
      if (peers.length > 3) continue;
      for (const peer of peers) {
        if (!relevance.has(peer)) relevance.set(peer,[]);
        relevance.get(peer).push(word);
      }
    }
    for (const [peer,words] of [...relevance].sort((a,b)=>b[1].length-a[1].length).slice(0,2)) {
      links.push({a:node,b:peer,words});
    }
  }
  skyEdges = [...lines.map(([a,b])=>({a,b,kind:""})),...links.map(({a,b})=>({a,b,kind:" universe-edge-link"}))];
  for (const edge of skyEdges) {
    edge.el = svgNode("line",{x1:edge.a.x,y1:edge.a.y,x2:edge.b.x,y2:edge.b.y,class:"universe-edge"+edge.kind});
  }
  skyLayer.replaceChildren(...orbits,...skyEdges.map(edge=>edge.el));
  for (const node of nodes) {
    const radius = node.kind === "root" ? 25 : node.hub ? 19 : 8;
    const el = svgNode("g",{class:"universe-node star-"+node.kind+(node.hub?" universe-hub":""),
      role:"button",tabindex:"0","aria-label":node.label,transform:"translate("+node.x+" "+node.y+")"});
    const title = svgNode("title");
    title.textContent = node.label;
    const label = svgNode("text",{y:radius+23});
    label.textContent = node.label.length > 30 ? node.label.slice(0,28)+"…" : node.label;
    el.append(title,svgNode("circle",{r:radius+6,class:"universe-halo"}),svgNode("circle",{r:radius}),label);
    el.onclick = () => universeDetail(node,el,links);
    el.onkeydown = event => {
      if (event.key !== "Enter" && event.key !== " ") return;
      event.preventDefault();
      universeDetail(node,el,links);
    };
    node.el = el;
    skyLayer.append(el);
  }
  skySelection = null;
  sky.classList.remove("has-selection");
  details.textContent = "Select a node to inspect it.";
}
async function studioMap() {
  const name = selected, epoch = ++studioBrainEpoch, page = skyPage;
  const kind = skySearch.elements.kind.value;
  const status = $("studio-brain-status");
  const prev = $("universe-prev"), next = $("universe-next");
  prev.disabled = next.disabled = true;
  skyLayer.replaceChildren();
  skyEdges = [];
  skySelection = null;
  sky.classList.remove("has-selection");
  details.textContent = "Select a node to inspect it.";
  status.textContent = "Charting this profile…";
  const current = () => name === selected && epoch === studioBrainEpoch && studioTab === "brain";
  try {
    const [memory,knowledge] = await Promise.all([
      kind === "knowledge" ? {records:[]} : api("memory/automatic",{name}),
      kind && kind !== "knowledge" ? {sources:[],more:false} :
        api("knowledge",{name,query:skyQuery,document:{action:"graph",page}})
    ]);
    if (!current()) return;
    const contains = text => text.toLocaleLowerCase().includes(skyQuery.toLocaleLowerCase());
    const sizes = [];
    const groups = universeGroups.filter(group=>!kind || kind===group.kind).map(group=>{
      if (group.kind === "knowledge") return [group,knowledge.sources.map(hit => ({
        hit, kind:group.kind, label:hit.source.startsWith("/portal/") ? hit.source.slice(8) : hit.source
      }))];
      const records = memory.records.filter(row=>row.kind===(group.kind==="facts"?"fact":"assumption") && contains(row.text));
      sizes.push(records.length);
      return [group,records.slice(page*12,page*12+12).map(row => ({memory:row,label:row.text,kind:group.kind}))];
    });
    const count = groups.reduce((n,[,records])=>n+records.length,0);
    drawUniverse(name,groups);
    prev.disabled = page===0;
    next.disabled = !knowledge.more && !sizes.some(n=>n>(page+1)*12);
    status.textContent = count ? count+" records on page "+(page+1)+"." :
      (skyQuery ? "No matching nodes." : "No indexed or retained records on this page.");
  } catch (error) {
    if (current()) status.textContent = error.message;
  }
}
skySearch.onsubmit = event => {
  event.preventDefault();
  skyQuery = skySearch.elements.query.value.trim();
  skyPage = 0;
  skyReset();
  void studioMap();
};
skySearch.elements.kind.onchange = () => skySearch.requestSubmit();
$("universe-prev").onclick = () => { skyPage = Math.max(0,skyPage-1); skyReset(); void studioMap(); };
$("universe-next").onclick = () => { skyPage++; skyReset(); void studioMap(); };
async function refreshReferences(page = referencePage) {
  const epoch = ++referenceEpoch, name = selected;
  $("reference-list").replaceChildren();
  $("reference-prev").disabled = true;
  $("reference-next").disabled = true;
  $("reference-total").textContent = "";
  $("reference-status").textContent = "Loading profile references…";
  try {
    const result = await api("references", {name, page, ...referenceFilter});
    if (name !== selected || epoch !== referenceEpoch) return;
    referencePage = result.page;
    const pages = Math.max(1,Math.ceil(result.total/result.page_size));
    const start = (result.page-1)*result.page_size+1;
    $("reference-total").textContent = result.total ? start + " to " + (start+result.records.length-1) + " of " + result.total + " records" : "";
    $("reference-page").textContent = "Page " + result.page + " of " + pages;
    $("reference-prev").disabled = result.page === 1;
    $("reference-next").disabled = result.page === pages;
    $("reference-pages").hidden = pages === 1;
    for (const item of result.records) {
      const title = item.kind === "knowledge"
        ? item.key + " · v" + item.version : item.kind + " memory #" + item.id;
      appendRecord($("reference-list"),title,item.text);
    }
    $("reference-status").textContent = result.total ? "" :
      (referenceFilter.query || referenceFilter.kind ? "No references match this filter." : "No local-owner records yet. Add a reference above.");
  } catch(error) {
    if (name === selected && epoch === referenceEpoch) $("reference-status").textContent = error.message;
  }
}
$("reference-filter").onsubmit = event => {
  event.preventDefault();
  referenceFilter = Object.fromEntries(new FormData(event.currentTarget));
  refreshReferences(1);
};
$("reference-prev").onclick = () => { if (referencePage > 1) refreshReferences(referencePage - 1); };
$("reference-next").onclick = () => refreshReferences(referencePage + 1);
const referencesForm = $("references-form");
referencesForm.elements.kind.onchange = () => {
  $("reference-key").hidden = referencesForm.elements.kind.value !== "knowledge";
};
action(referencesForm, async () => {
  const name = selected;
  const fields = Object.fromEntries(new FormData(referencesForm));
  try {
    const result = await api("references/save", {name,revision,...fields});
    if (name !== selected) return;
    referencesForm.elements.text.value = "";
    $("reference-filter").reset();
    referenceFilter = {query:"",kind:""};
    await refreshReferences(1);
    if (name === selected) $("reference-status").textContent = result.message;
  } catch(error) {
    if (name === selected) $("reference-status").textContent = error.message;
  }
});
let webhookRequest = 0;
