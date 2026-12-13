function chatView(showActivity) {
  if (showActivity) window.laurenChatWorkspace?.close();
  $("conversation-panel").hidden = showActivity;
  $("activity-panel").hidden = !showActivity;
  $("conversation-tab").setAttribute("aria-pressed",String(!showActivity));
  $("activity-tab").setAttribute("aria-pressed",String(showActivity));
  if (showActivity) refreshHandoffs();
  else handoffEpoch++;
}
$("conversation-tab").onclick = () => chatView(false);
$("activity-tab").onclick = () => chatView(true);
const taskWorkspace=window.laurenTaskWorkspace?.mount($("task-workspace"),{cancel:async({profile,id,run_ref,series})=>{
  if(profile!==selected || panel!=="tasks" || taskView!=="runs" || !run_ref) throw Error("Task context changed.");
  await api("chat/jobs/cancel",{name:profile,run_ref,...(series?{series:true}:{})});
  if(profile===selected && panel==="tasks" && taskView==="runs") await refreshTasks();
}});
const notesRequest=body=>api("workspace/notes",body);
const filesRequest=body=>api("workspace/files",body);
const ownerNotes=window.laurenWorkspaceVault?.mount($("owner-notes"),{files:filesRequest,notes:notesRequest,share:body=>api("workspace/share",body)});
const memberNotes=window.laurenWorkspaceVault?.mount($("member-notes"),{files:filesRequest,notes:notesRequest});
const ownerFiles=window.laurenWorkspaceFiles?.mount($("owner-files"),filesRequest,{openNote:path=>{ownerNotePending=path;navigate("notes");}});
const ownerTerminal=window.laurenOwnerTerminal?.mount($("owner-terminal"),(op,body)=>api("workspace/terminal/"+op,body));
const memberFiles=window.laurenWorkspaceFiles?.mount($("member-files"),filesRequest,{openNote:path=>{
  const notes=$("member-notes");
  if(notes.hidden||!memberNotes)return;
  memberNotes.open(notes.dataset.profile,path);
  notes.scrollIntoView({behavior:matchMedia("(prefers-reduced-motion: reduce)").matches?"auto":"smooth",block:"start"});
}});
const memberTasks=window.laurenMemberTasks?.mount($("member-tasks"),body=>api("workspace/tasks",body));
async function refreshTasks() {
  clearTimeout(taskTimer);
  const epoch = ++taskEpoch, name = selected, list = $("job-list"), status = $("job-status");
  const isCurrent = () => panel === "tasks" && taskView === "runs" && epoch === taskEpoch && name === selected;
  if (list.dataset.profile !== name) {
    list.dataset.profile = name;
    list.replaceChildren();
    status.textContent = "";
  }
  try {
    const {jobs,durable_available} = await api("chat/jobs",{name});
    if (!isCurrent()) return;
    $("schedule-durable-row").hidden = !durable_available;
    $("schedule-form").elements.durable.disabled = !durable_available;
    $("recurring-create").hidden = !durable_available;
    list.replaceChildren();
    const rank = job => job.state === "running" ? 0 : job.state === "scheduled" ? 1 : 2;
    jobs.sort((a,b)=>rank(a)-rank(b) || (rank(a) === 1 ? a.run_at-b.run_at : b.id-a.id));
    list.hidden=Boolean(taskWorkspace);
    taskWorkspace?.update({profile:name,jobs});
    for (const job of taskWorkspace ? [] : jobs) {
      const state = job.state === "needs_review" ? "Needs review" : job.state;
      const reference = job.durable ? "Run " + job.run_ref.slice(0,10) : "#" + job.id;
      const phase = {pending:"Pending",claimed:"Dispatch claimed",completed:"Result saved",failed:"No result saved",stopped:"Stopped",interrupted:"Interrupted after claim",missed:"Missed before claim",configuration_changed:"Configuration changed",capacity:"Capacity reached",uncertain:"Outcome uncertain"}[job.checkpoint];
      const title = reference + " · " + (job.mode === "worker" ? "Worker: " + job.target : job.source + " → " + job.target) + " · " + state;
      const time = job.run_at ? "\n\nScheduled for " + new Date(job.run_at * 1000).toLocaleString() + (job.durable && job.state === "scheduled" ? " · Survives portal restart" : "") : "";
      const checkpoint = phase ? "\n\nCheckpoint: " + phase : "";
      const row = appendRecord(list,title,job.task + time + checkpoint + (job.reply ? "\n\nResult: " + job.reply : job.error ? "\n\n" + job.error : ""));
      row.dataset.runRef = job.run_ref;
      if (job.checkpoint) row.dataset.checkpoint = job.checkpoint;
      if (["scheduled","running"].includes(job.state) && job.source === name) {
        const stop = document.createElement("button");
        stop.type = "button";
        stop.textContent = job.state === "scheduled" ? "Cancel schedule" : "Stop task";
        stop.onclick = async () => {
          stop.disabled = true;
          try {
            await api("chat/jobs/cancel",{name,run_ref:job.run_ref});
            if (selected === name && panel === "tasks") {
              status.textContent = (job.state === "scheduled" ? "Schedule " + reference + " cancelled." : "Task " + reference + " stopped locally.");
              await refreshTasks();
            }
          } catch (error) {
            if (selected === name && panel === "tasks") status.textContent = error.message;
          } finally { stop.disabled = false; }
        };
        row.append(stop);
        if (job.series && job.state === "scheduled") {
          const cancelPlan = document.createElement("button");
          cancelPlan.type = "button";
          cancelPlan.textContent = "Cancel future repeats";
          cancelPlan.onclick = async () => {
            cancelPlan.disabled = true;
            try {
              const result = await api("chat/jobs/cancel",{name,run_ref:job.run_ref,series:true});
              if (selected === name && panel === "tasks") {
                status.textContent = "Cancelled " + result.cancelled + " pending runs.";
                await refreshTasks();
              }
            } catch (error) {
              if (selected === name && panel === "tasks") status.textContent = error.message;
            } finally { cancelPlan.disabled = false; }
          };
          row.append(cancelPlan);
        }
      }
    }
    if (lastTaskLaunch?.name === name) {
      const latest = jobs.find(job=>job.run_ref === lastTaskLaunch.runRef);
      if (latest?.state === "failed") {
        setTaskFeedback("Task #" + latest.id + " failed. " + (latest.error || "Check the task result."),true,Boolean(latest.error?.includes("Vault")));
        lastTaskLaunch = null;
      } else if (latest && ["complete","cancelled"].includes(latest.state)) {
        setTaskFeedback("Task #" + latest.id + " " + latest.state + ". See Recent tasks.");
        lastTaskLaunch = null;
      }
    }
    if (!taskWorkspace && !jobs.length) appendRecord(list,"No jobs yet","Start a worker or consultation above.");
    if (jobs.some(j=>["scheduled","running"].includes(j.state))) taskTimer = setTimeout(refreshTasks,1100);
  } catch(error) {
    if (isCurrent()) {if(error.status===401 || error.status===403) taskWorkspace?.clear(); $("job-status").textContent = error.message;}
  }
}
async function refreshPrepared() {
  const name = selected, epoch = ++preparedEpoch, list = $("prepared-list"), status = $("prepared-status");
  const current = () => panel === "tasks" && taskView === "drafts" && selected === name && preparedEpoch === epoch;
  if (list.dataset.profile !== name) {
    list.dataset.profile = name;
    list.replaceChildren();
    status.textContent = "";
  }
  try {
    const {drafts} = await api("chat/prepared",{name});
    if (!current()) return;
    list.replaceChildren();
    if (!drafts.length) {
      status.textContent = "No prepared drafts. Complete a worker task or consultation first.";
      return;
    }
    status.textContent = "";
    for (const item of drafts) {
      const article = document.createElement("article"), heading = document.createElement("h3");
      const source = document.createElement("p"), state = document.createElement("p");
      const draft = document.createElement("div"), buttons = document.createElement("div");
      article.className = "surface prepared-draft";
      heading.textContent = item.requested_task;
      source.className = "note";
      source.textContent = (item.scheduled ? "Scheduled task" : item.mode === "consult" ? "Consultation" : "Worker task") + " · " + item.target + " · " + (item.durable ? "Run " + item.run_ref.slice(0,10) : "#" + item.id);
      state.textContent = {pending:"Needs review",reviewed:"Reviewed locally",dismissed:"Dismissed"}[item.review];
      state.className = "prepared-state";
      draft.className = "prepared-text";
      window.renderChatMarkdown(draft,item.draft);
      buttons.className = "button-row prepared-actions";
      for (const [value,label] of [["reviewed","Mark reviewed"],["dismissed","Dismiss draft"],["pending","Return to review"]]) {
        if (value === item.review) continue;
        const button = document.createElement("button");
        button.type = "button";
        button.textContent = label;
        button.onclick = async () => {
          for (const child of buttons.children) child.disabled = true;
          try {
            await api("chat/prepared/review",{name,run_ref:item.run_ref,review:value});
            if (current()) {
              await refreshPrepared();
              list.querySelector("[data-draft='" + item.id + "'] h3")?.focus({preventScroll:true});
            }
          } catch (error) {
            if (current()) status.textContent = error.message;
          } finally { for (const child of buttons.children) child.disabled = false; }
        };
        buttons.append(button);
      }
      const copy = document.createElement("button");
      copy.type = "button";
      copy.textContent = "Copy draft";
      copy.onclick = async () => {
        try {
          await navigator.clipboard.writeText(item.draft);
          if (current()) status.textContent = "Draft copied.";
        } catch { if (current()) status.textContent = "Clipboard is unavailable. Select the draft text to copy it."; }
      };
      buttons.append(copy);
      article.dataset.draft = item.id;
      heading.tabIndex = -1;
      article.append(heading,source,state,draft,buttons);
      list.append(article);
    }
  } catch(error) {
    if (current()) status.textContent = error.message;
  }
}
$("prepared-refresh").onclick = refreshPrepared;
async function refreshHandoffs() {
  const epoch = ++handoffEpoch, name = selected, list = $("handoff-list");
  const isCurrent = () => panel === "chat" && !$("activity-panel").hidden && epoch === handoffEpoch && name === selected;
  if (list.dataset.profile !== name) {
    list.dataset.profile = name;
    list.replaceChildren();
    $("handoff-status").textContent = "";
  }
  try {
    const {handoffs} = await api("chat/handoffs",{name});
    if (!isCurrent()) return;
    list.replaceChildren();
    $("handoff-status").textContent = handoffs.length ? "" : "No outstanding reviewed handoffs.";
    for (const item of handoffs) appendRecord(list,"#" + item.id + " · " + item.source + " → " + item.target,item.state);
  } catch(error) {
    if (isCurrent()) $("handoff-status").textContent = error.message;
  }
}
$("activity-refresh").onclick = refreshTasks;
function showTaskView(tab, updateUrl = false) {
  taskView = tab;
  const drafts = tab === "drafts";
  if (updateUrl && location.hash !== (drafts ? "#task-drafts" : "#tasks"))
    history.pushState(null,"",drafts ? "#task-drafts" : "#tasks");
  $("task-runs").hidden = drafts;
  $("task-drafts").hidden = !drafts;
  $("task-runs-tab").setAttribute("aria-pressed",String(!drafts));
  $("task-drafts-tab").setAttribute("aria-pressed",String(drafts));
  if (drafts) { clearTimeout(taskTimer); taskEpoch++; taskWorkspace?.clear(); refreshPrepared(); }
  else { preparedEpoch++; refreshTasks(); }
}
$("task-runs-tab").onclick = () => showTaskView("runs",true);
$("task-drafts-tab").onclick = () => showTaskView("drafts",true);
function setTaskFeedback(text, failed = false, needsVault = false) {
  const feedback = $("job-feedback");
  feedback.textContent = text;
  feedback.classList.toggle("error",failed);
  $("job-open-vault").hidden = !needsVault;
}
$("job-form").elements.mode.onchange = event => {
  $("job-target").hidden = event.target.value !== "consult";
  setTaskFeedback("");
};
action($("job-form"), async () => {
  const form = $("job-form");
  if (dirty || fallbackDirty) { setTaskFeedback("Save or discard profile changes first.",true); return; }
  const mode = form.elements.mode.value, source = selected;
  const name = mode === "consult" ? form.elements.target.value : source;
  const prompt = form.elements.prompt.value.trim();
  if (!name || !prompt) { setTaskFeedback("Choose a bot and enter the task to share.",true); return; }
  const body = {name,mode,revision,prompt};
  if (mode === "consult") body.source = source;
  lastTaskLaunch = null;
  setTaskFeedback("Starting task…");
  try {
    const result = await api("chat/jobs/start",body);
    if (selected !== source) return;
    form.elements.prompt.value = "";
    lastTaskLaunch = {name:source,runRef:result.run_ref};
    setTaskFeedback("Task #" + result.id + " started. Follow it in Recent tasks.");
    if (panel === "tasks" && taskView === "runs") await refreshTasks();
  } catch(error) {
    if (selected === source) setTaskFeedback(error.message,true,error.message.includes("Vault"));
  }
});
action($("schedule-form"), async () => {
  const form = $("schedule-form"), name = selected, feedback = $("schedule-status");
  const runAt = Math.floor(new Date(form.elements.run_at.value).getTime() / 1000);
  const prompt = form.elements.prompt.value.trim();
  if (dirty || fallbackDirty) { feedback.textContent = "Save or discard profile changes first."; return; }
  if (!form.elements.confirmed.checked || !prompt || !Number.isFinite(runAt)) {
    feedback.textContent = "Enter a task and future time, then confirm the model can run.";
    return;
  }
  try {
    const result = await api("chat/jobs/schedule",{name,revision,prompt,run_at:runAt,durable:!form.elements.durable.disabled && form.elements.durable.checked});
    if (name !== selected || panel !== "tasks") return;
    form.reset();
    feedback.textContent = "Task #" + result.id + " scheduled.";
    await refreshTasks();
  } catch (error) {
    if (name === selected && panel === "tasks") feedback.textContent = error.message;
  }
});
action($("recurring-form"), async () => {
  const form = $("recurring-form"), name = selected, feedback = $("recurring-status");
  const runAt = Math.floor(new Date(form.elements.run_at.value).getTime() / 1000);
  const prompt = form.elements.prompt.value.trim();
  if (dirty || fallbackDirty) { feedback.textContent = "Save or discard profile changes first."; return; }
  if (!form.elements.confirmed.checked || !prompt || !Number.isFinite(runAt)) {
    feedback.textContent = "Enter a task and first run, then confirm the plan.";
    return;
  }
  try {
    const {ids} = await api("chat/jobs/plan",{name,revision,prompt,run_at:runAt,
      interval:form.elements.interval.value,count:Number(form.elements.count.value)});
    if (name !== selected || panel !== "tasks") return;
    form.reset();
    feedback.textContent = ids.length + " runs scheduled.";
    await refreshTasks();
  } catch (error) {
    if (name === selected && panel === "tasks") feedback.textContent = error.message;
  }
});
let automaticEpoch = 0;
let learningEpoch = 0;
const learningForm = $("skill-learning-form");
async function skillLearning(action, values = {}) {
  const name = selected, epoch = ++learningEpoch;
  const status = $("skill-learning-status"), proposal = $("skill-learning-proposal");
  const evidence = $("skill-learning-evidence"), review = $("skill-learning-review");
  const fixtures = $("skill-learning-fixtures"), evaluation = $("skill-learning-evaluation-status");
  const versions = $("skill-learning-versions"), history = $("skill-learning-history");
  const current = () => name === selected && epoch === learningEpoch;
  review.hidden = fixtures.hidden = versions.hidden = true;
  history.replaceChildren(); evaluation.textContent = "";
  proposal.replaceChildren();
  evidence.replaceChildren();
  status.textContent = "Loading workflow evidence…";
  try {
    const result = await api("skills/learning", {name, action,
      workflow:learningForm.elements.workflow.value.trim(), ...values});
    if (!current()) return;
    const states = {insufficient:"Needs three distinct successful runs.",
      inconsistent:"The runs do not agree on a clear procedure.",
      counterexample:"A counterexample blocks the proposal.",
      ready:result.reviewed ? "Proposal reviewed; not enabled." :
        result.evaluation?.passed ? "Proposal ready to review." : "Check this proposal with offline fixtures."};
    status.textContent = result.deleted ? "No evidence remains." : states[result.state] || "No workflow evidence.";
    for (const step of result.proposal || []) {
      const item = document.createElement("li");
      item.textContent = step;
      proposal.append(item);
    }
    for (const record of result.observations || []) {
      const item = appendRecord(evidence, record.run + " · " + record.outcome, record.steps.join("\n"));
      const forget = document.createElement("button");
      forget.textContent = "Forget run";
      forget.onclick = () => skillLearning("forget",{workflow:result.workflow,run:record.run,revision:result.revision});
      item.append(forget);
    }
    const lines = value => value.split(/\r?\n/).map(s=>s.trim()).filter(Boolean);
    fixtures.hidden = result.state !== "ready" || result.reviewed;
    fixtures.elements.positive.value = result.evaluation?.positive?.join("\n") ?? "";
    fixtures.elements.negative.value = result.evaluation?.negative?.join("\n") ?? "";
    fixtures.onsubmit = event => {
      event.preventDefault();
      void skillLearning("evaluate", {workflow:result.workflow,revision:result.revision,
        positive:lines(fixtures.elements.positive.value),negative:lines(fixtures.elements.negative.value)});
    };
    if (result.evaluation) {
      evaluation.textContent = "Positive fixture: " + (result.evaluation.positive_ok ? "pass" : "fail") +
        " · Negative fixture: " + (result.evaluation.negative_ok ? "pass" : "fail");
    }
    review.hidden = result.state !== "ready" || result.reviewed || !result.evaluation?.passed;
    review.onclick = () => skillLearning("review",{workflow:result.workflow,revision:result.revision});
    versions.hidden = !result.versions?.length;
    for (const version of result.versions ?? []) {
      const chosen = version.revision === result.reference;
      const item = appendRecord(history,(chosen ? "Reference draft" : "Reviewed version") + " · " +
        new Date(version.reviewed_at * 1000).toLocaleString(),version.steps.join("\n"));
      const restore = document.createElement("button");
      restore.type = "button"; restore.textContent = "Reopen for review";
      restore.disabled = chosen;
      restore.onclick = () => {
        if (confirm("Reopen this version as a comparison draft? Current approval and fixture results will reset.")) {
          void skillLearning("rollback",{workflow:result.workflow,revision:result.revision,version:version.revision});
        }
      };
      item.append(restore);
    }
    if (action === "observe") {
      learningForm.elements.run.value = "";
      learningForm.elements.steps.value = "";
    }
  } catch (error) {
    if (current()) status.textContent = error.message;
  }
}
learningForm.onsubmit = event => {
  event.preventDefault();
  skillLearning("observe",{run:learningForm.elements.run.value.trim(),
    outcome:learningForm.elements.outcome.value,
    steps:learningForm.elements.steps.value.split(/\r?\n/).map(line=>line.trim()).filter(Boolean)});
};
$("skill-learning-load").onclick = () => skillLearning("inspect");
let correctionUndo = null;
