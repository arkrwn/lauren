(() => {
  "use strict";
  function el(tag, text) {
    const node = document.createElement(tag);
    if (text !== undefined) node.textContent = text;
    return node;
  }
  function mount(host, request) {
    if (!host) return null;
    const heading = el("h2", "My tasks"), form = el("form"), status = el("p"), list = el("ul");
    const title = el("input"), input = el("textarea"), output = el("pre"), phase = el("p");
    const titleLabel = el("label", "Title "), inputLabel = el("label", "Task instructions ");
    title.required = input.required = true;
    title.maxLength = 256;
    input.maxLength = 4096;
    titleLabel.append(title);
    inputLabel.append(input);
    status.setAttribute("role", "status");
    list.setAttribute("aria-label", "My saved tasks");
    list.className = "record-list";
    let name = "", task = null, sequence = 0, busy = false, canRun = false;
    const caption = {
      pending: "Pending", running: "Running", done: "Done", needs_review: "Needs review"
    };
    function button(label, action) {
      const node = el("button", label);
      node.type = "button";
      node.onclick = action;
      return node;
    }
    const save = el("button", "Save task"), newTask = button("New task", () => show(null));
    save.type = "submit";
    const useModel = button("Run with shared model", () => {
      if (task && canRun) void call("run", {id:task.id, revision:task.revision});
    });
    const finish = button("Mark done / stop saving result", () => {
      if (task) void call("close", {id:task.id, revision:task.revision});
    });
    const remove = button("Delete task", () => {
      if (task && confirm("Delete this task?")) void call("delete", {id:task.id, revision:task.revision});
    });
    const refresh = button("Refresh tasks", () => void listTasks(sequence));
    function controls() {
      const running = task?.task.phase === "running";
      save.disabled = !name || busy || running;
      newTask.disabled = !name || busy;
      useModel.disabled = !name || busy || !canRun || task?.task.phase !== "pending";
      finish.disabled = !task || busy || task.task.phase === "done";
      remove.disabled = !task || busy;
      title.readOnly = input.readOnly = busy || running;
    }
    function show(value) {
      task = value;
      title.value = value?.title ?? "";
      input.value = value?.task.instructions ?? "";
      phase.textContent = value ? caption[value.task.phase] ?? "Unknown" : "New task";
      output.textContent = value?.task.output ?? "";
      output.hidden = !output.textContent;
      controls();
    }
    function clear() {
      sequence++;
      name = "";
      busy = canRun = false;
      list.replaceChildren();
      status.textContent = "";
      show(null);
    }
    function failed(error) {
      if (error.status === 401 || error.status === 403) clear();
      status.textContent = error.message;
    }
    async function listTasks(mark) {
      if (!name) return;
      try {
        const result = await request({name, op:"list"});
        if (mark !== sequence) return;
        list.replaceChildren(...result.tasks.map(item => {
          const li = el("li");
          li.append(button(item.title, () => void call("open", {id:item.id})));
          return li;
        }));
        if (!list.children.length) list.append(el("li", "No saved tasks yet."));
      } catch (error) {
        if (mark === sequence) failed(error);
      }
    }
    async function call(op, fields) {
      if (!name || busy) return;
      const mark = ++sequence;
      busy = true;
      status.textContent = op === "run" ? "Running…" : "";
      controls();
      try {
        const result = await request({name, op, ...fields});
        if (mark !== sequence) return;
        show(op === "delete" ? null : result);
        if (op !== "open") await listTasks(mark);
        if (mark === sequence) status.textContent = "";
      } catch (error) {
        if (mark === sequence) failed(error);
      } finally {
        if (mark === sequence) {busy = false; controls();}
      }
    }
    form.onsubmit = event => {
      event.preventDefault();
      if (!form.reportValidity()) return;
      const fields = {title:title.value, instructions:input.value};
      if (task) Object.assign(fields,{id:task.id,revision:task.revision});
      void call(task ? "edit" : "create",fields);
    };
    form.append(titleLabel, inputLabel, save, useModel, finish, remove);
    host.replaceChildren(heading, status, newTask, refresh, list, phase, form, output);
    clear();
    return {open(profile, run){clear();name=profile;canRun=run;controls();return listTasks(sequence);},clear};
  }
  window.laurenMemberTasks = {mount};
})();
