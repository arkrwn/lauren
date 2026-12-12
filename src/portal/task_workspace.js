/* Lauren's native DOM adapter. Layout reference: official Astryx templates
 * dashboard, table-grouped, IDE, file-explorer (https://astryx.atmeta.com/templates).
 * No React source was copied; keep existing Astryx MIT notice for other adaptations.
 */
(() => {
  "use strict";
  const groups = [
    ["running", "Running"], ["scheduled", "Scheduled"],
    ["needs_review", "Needs review"], ["complete", "Completed"],
    ["failed", "Failed"], ["cancelled", "Cancelled"], ["other", "Other"]
  ];
  const labels = new Map(groups);
  const stateOf = job => labels.has(job.state) ? job.state : "other";
  const string = value => typeof value === "string" ? value : "";
  const make = (tag, content, cls) => {
    const el = document.createElement(tag);
    if (content !== undefined) el.textContent = content;
    if (cls) el.className = cls;
    return el;
  };
  const asJob = input => {
    if (!input || !Number.isSafeInteger(input.id) || input.id < 1) return null;
    return {
      id: input.id, run_ref: string(input.run_ref), checkpoint: string(input.checkpoint), state: stateOf(input), source: string(input.source), target: string(input.target),
      mode: input.mode === "worker" ? "worker" : "consult", task: string(input.task),
      reply: string(input.reply), error: string(input.error),
      run_at: Number.isSafeInteger(input.run_at) ? input.run_at : null,
      durable: input.durable === true, series: !!input.series
    };
  };
  const timeText = value => {
    if (value === null) return "-";
    const date = new Date(value * 1000);
    return Number.isNaN(date.getTime()) ? "-" : date.toLocaleString();
  };
  function mount(host, {cancel} = {}) {
    const metrics = make("section", undefined, "button-row task-workspace-metrics");
    metrics.setAttribute("aria-label", "Task summary");
    const controls = make("div", undefined, "button-row");
    const searchLabel = make("label", "Filter tasks ");
    const search = make("input");
    search.type = "search";
    search.maxLength = 128;
    search.autocomplete = "off";
    search.placeholder = "ID, prompt, profile";
    searchLabel.append(search);
    const stateLabel = make("label", "Task status ");
    const filter = make("select");
    filter.add(new Option("All statuses", ""));
    groups.forEach(([id, label]) => filter.add(new Option(label, id)));
    stateLabel.append(filter);
    controls.append(searchLabel, stateLabel);
    const columns = make("div", undefined, "task-workspace-layout");
    const listing = make("section", undefined, "task-workspace-list");
    listing.setAttribute("aria-label", "Grouped task runs");
    const inspector = make("aside", undefined, "surface task-workspace-inspector");
    inspector.setAttribute("aria-label", "Task inspector");
    inspector.hidden = true;
    const announcement = make("p", undefined, "note");
    announcement.setAttribute("role", "status");
    host.replaceChildren(metrics, controls, columns, announcement);
    columns.append(listing, inspector);
    let profile = "", activeId = null, section = "input", snapshot = "", jobs = [], epoch = 0;
    let pending = null;
    let unfilteredRows = false;
    const collapsed = new Set();
    const button = (label, click) => {
      const b = make("button", label);
      b.type = "button";
      b.addEventListener("click", click);
      return b;
    };
    const recordLabel = j => j.mode === "worker" ? "Worker: " + j.target : j.source + " → " + j.target;
    function drawMetrics() {
      const count = ids => jobs.reduce((n,j)=>n+Number(ids.includes(j.state)),0);
      metrics.replaceChildren(...[
        ["Running", count(["running"])], ["Scheduled", count(["scheduled"])],
        ["Needs review", count(["needs_review","failed"])], ["Completed", count(["complete"])]
      ].map(([k,v])=>{
        const card = make("div", undefined, "surface task-workspace-stat");
        card.append(make("span", k), make("strong", String(v)));
        return card;
      }));
    }
    function drawRows() {
      // Read the old native details before replacing them. Their async toggle
      // events can still be pending when a new task snapshot arrives.
      if (unfilteredRows) for (const block of listing.querySelectorAll("details[data-task-group]")) {
        const group = block.dataset.taskGroup;
        if (block.open) collapsed.delete(group);
        else collapsed.add(group);
      }
      const keyword = search.value.trim().toLowerCase();
      const filtering = Boolean(keyword || filter.value);
      const matching = jobs.filter(j => (!filter.value || filter.value === j.state) &&
        (!keyword || (j.id + " " + j.source + " " + j.target + " " + j.task).toLowerCase().includes(keyword)));
      const records = [];
      for (const [group, label] of groups) {
        const current = matching.filter(j=>j.state===group);
        if (!current.length) continue;
        const block = make("details", undefined, "surface task-workspace-group");
        block.dataset.taskGroup = group;
        block.open = filtering || !collapsed.has(group);
        block.append(make("summary", label + " · " + current.length));
        const scroller = make("div", undefined, "table-wrap");
        scroller.tabIndex=0;
        scroller.setAttribute("aria-label", label + " runs");
        scroller.setAttribute("role", "region");
        const table = make("table"), head = make("thead"), heading = make("tr"), body = make("tbody");
        table.setAttribute("aria-label", label + " tasks");
        for (const label of ["Run", "Profile", "Scheduled"]) {
          const cell = make("th", label);
          cell.scope = "col";
          heading.append(cell);
        }
        head.append(heading);
        for (const job of current) {
          const row = make("tr"), cell = make("th");
          cell.scope = "row";
          const open = button("Task #" + job.id, () => {
            activeId = job.id;
            section = "input";
            for (const b of listing.querySelectorAll("[data-task-id]"))
              b.setAttribute("aria-current", String(b === open));
            drawInspector(true);
          });
          open.dataset.taskId = String(job.id);
          open.setAttribute("aria-current", String(activeId === job.id));
          cell.append(open);
          row.append(cell, make("td", recordLabel(job)), make("td", timeText(job.run_at)));
          body.append(row);
        }
        table.append(head, body);
        scroller.append(table);
        block.append(scroller);
        records.push(block);
      }
      if (!records.length) records.push(make("p", jobs.length ? "No tasks match your filters." : "No jobs yet.", "note"));
      const focused = document.activeElement?.dataset?.taskId;
      listing.replaceChildren(...records);
      unfilteredRows = !filtering;
      if (focused) listing.querySelector('[data-task-id="' + focused + '"]')?.focus({preventScroll:true});
    }
    function drawInspector(focus = false) {
      const job = jobs.find(j=>j.id===activeId);
      inspector.hidden = !job;
      if (!job) {inspector.replaceChildren(); return;}
      const header = make("div", undefined, "button-row");
      const title = make("h3", "Task #" + job.id);
      title.tabIndex = -1;
      header.append(title, make("span", labels.get(job.state), "note"));
      header.append(button("Close inspector", () => {
        const returnTo = listing.querySelector('[data-task-id="' + activeId + '"]');
        activeId = null;
        drawInspector();
        returnTo?.setAttribute("aria-current", "false");
        (returnTo ?? search).focus();
      }));
      const nav = make("div", undefined, "button-row");
      nav.setAttribute("aria-label", "Task details");
      const artifact = make("pre", undefined, "task-workspace-artifact");
      const change = id => {
        section = id;
        for (const item of nav.querySelectorAll("button")) item.setAttribute("aria-pressed", String(item.dataset.section === id));
        artifact.textContent = id === "input" ? job.task || "No input." :
          id === "output" ? job.reply || job.error || "No output yet." :
          [recordLabel(job), "Scheduled: " + timeText(job.run_at),
            job.run_ref ? "Run reference: " + job.run_ref : "", job.checkpoint ? "Checkpoint: " + job.checkpoint.replaceAll("_", " ") : "",
            job.durable ? "Durable run" : "Portal run", job.series ? "Part of a recurring series" : ""].filter(Boolean).join("\n");
      };
      for (const [id,label] of [["input","Input"],["output","Output"],["details","Details"]]) {
        const item=button(label,()=>change(id));
        item.dataset.section=id;
        nav.append(item);
      }
      const actions=make("div",undefined,"button-row");
      if (typeof cancel === "function" && job.source === profile && ["running","scheduled"].includes(job.state)) {
        const add = (label,series) => {
          const action=button(label,async()=>{
            if (pending !== null) return;
            const token={epoch,profile,id:job.id,run_ref:job.run_ref};
            pending=token;
            for (const b of actions.querySelectorAll("button")) b.disabled=true;
            try {
              await cancel({profile:token.profile,id:token.id,run_ref:token.run_ref,series});
              if (epoch===token.epoch) announcement.textContent=series?"Future repeats cancelled.":"Cancellation requested.";
            } catch {
              if (epoch===token.epoch) announcement.textContent="Could not cancel this task. Refresh and try again.";
            } finally {
              if (pending===token) {
                pending=null;
                if (epoch===token.epoch) for (const b of inspector.querySelectorAll("[data-task-action]")) b.disabled=false;
              }
            }
          });
          action.dataset.taskAction="true";
          action.disabled=pending!==null;
          actions.append(action);
        };
        add(job.state==="scheduled"?"Cancel schedule":"Stop task",false);
        if (job.series && job.state==="scheduled") add("Cancel future repeats",true);
      }
      const activeSection=document.activeElement?.dataset?.section;
      inspector.replaceChildren(header,nav,artifact,actions);
      change(section);
      if (focus) title.focus({preventScroll:true});
      else if (activeSection) nav.querySelector('[data-section="'+activeSection+'"]')?.focus({preventScroll:true});
    }
    function clear() {
      epoch++;
      profile = snapshot = search.value = filter.value = announcement.textContent = "";
      pending = activeId = null;
      section="input";
      collapsed.clear();
      unfilteredRows=false;
      jobs=[];
      drawMetrics();drawRows();drawInspector();
    }
    function update({profile: nextProfile, jobs: rows}) {
      if (typeof nextProfile !== "string" || !nextProfile || !Array.isArray(rows)) {clear();return;}
      if (profile!==nextProfile) {clear();profile=nextProfile;}
      const next=rows.map(asJob).filter(Boolean).sort((a,b)=>groups.findIndex(g=>g[0]===a.state)-groups.findIndex(g=>g[0]===b.state)
        || (a.state==="scheduled" ? (a.run_at ?? Infinity)-(b.run_at ?? Infinity) : 0) || b.id-a.id);
      const payload=JSON.stringify(next);
      if (payload===snapshot) return;
      snapshot=payload;
      jobs=next;
      if (!jobs.some(j=>j.id===activeId)) activeId=null;
      drawMetrics();drawRows();drawInspector();
    }
    search.addEventListener("input", drawRows);
    filter.addEventListener("change", drawRows);
    clear();
    return Object.freeze({update, clear});
  }
  window.laurenTaskWorkspace = Object.freeze({mount});
})();
