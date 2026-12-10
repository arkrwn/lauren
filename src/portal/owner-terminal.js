(() => {
  "use strict";
  function el(tag, text) {
    const node = document.createElement(tag);
    if (text !== undefined) node.textContent = text;
    return node;
  }
  function mount(host, request) {
    if (!host) return null;
    const start = el("form"), command = el("form"), status = el("p"), output = el("pre");
    const password = el("input"), code = el("input"), input = el("input");
    const open = el("button", "Unlock terminal"), send = el("button", "Send input");
    const close = el("button", "Close terminal"), interrupt = el("button", "Send Ctrl+C");
    const passwordLabel = el("label", "Owner password "), codeLabel = el("label", "Fresh authenticator code ");
    const inputLabel = el("label", "Shell input ");
    password.type = "password";
    password.autocomplete = "current-password";
    password.required = true;
    code.inputMode = "numeric";
    code.autocomplete = "one-time-code";
    code.pattern = "[0-9]{6}";
    code.required = true;
    input.autocomplete = "off";
    input.spellcheck = false;
    input.maxLength = 512;
    status.setAttribute("role", "status");
    output.style.overflow = "auto";
    output.style.maxHeight = "44vh";
    passwordLabel.append(password);
    codeLabel.append(code);
    inputLabel.append(input);
    start.append(passwordLabel, codeLabel, open);
    close.type = interrupt.type = "button";
    command.append(inputLabel, send, interrupt, close);
    host.replaceChildren(el("h2", "Private terminal"), status, start, output, command);
    let id = "", generation = 0, timer = null, busy = false, decoder = new TextDecoder();
    const pending = [], queueLimit = 4;
    function draw() {
      start.hidden = Boolean(id);
      command.hidden = output.hidden = !id;
      open.disabled = busy;
      send.disabled = interrupt.disabled = pending.length >= queueLimit;
    }
    function disconnect() {
      const previous = id; id = "";
      clearTimeout(timer); generation++;
      busy = false;
      pending.length = 0;
      password.value = code.value = input.value = output.textContent = "";
      decoder = new TextDecoder();
      draw();
      if (previous) void request("close", {id:previous}).catch(() => {});
    }
    function clear() {
      disconnect();
      status.textContent = "";
      host.hidden = true;
    }
    async function check() {
      const mark = generation;
      try {
        const result = await request("status", {});
        if (mark === generation) host.hidden = !result.enabled;
      } catch {
        if (mark === generation) host.hidden = true;
      }
    }
    function queue(value) {
      if (!id || pending.length >= queueLimit) return false;
      pending.push(value);
      if (busy) draw();
      else void pump();
      return true;
    }
    async function pump() {
      if (!id || busy) return;
      clearTimeout(timer);
      const value = pending.shift();
      const mark = generation;
      busy = true; draw();
      try {
        const result = await request("io", {id,...(value === undefined ? {} : {input:value})});
        if (mark !== generation) return;
        if (result.closed) { disconnect();status.textContent = "Terminal session ended.";return; }
        if (result.output) {
          const bytes = Uint8Array.from(atob(result.output), character => character.charCodeAt(0));
          const characters = decoder.decode(bytes, {stream:true}).replace(/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]/g, "");
          output.textContent = (output.textContent + characters).slice(-32768);
          output.scrollTop = output.scrollHeight;
        }
      } catch (error) {
        if (mark === generation) {disconnect();status.textContent=error.message;}
      } finally {
        if (mark === generation) {
          busy=false;draw();
          if (id) timer=setTimeout(pump,pending.length ? 0 : 350);
        }
      }
    }
    start.onsubmit = async event => {
      event.preventDefault();
      if (busy || id) return;
      const mark = generation;
      busy=true;draw();
      try {
        const result=await request("open",{password:password.value,code:code.value});
        if (mark !== generation) {void request("close",{id:result.id}).catch(()=>{});return;}
        id=result.id;
        status.textContent="Connected to the local machine.";
        input.focus();
      } catch (error) {
        if (mark===generation) status.textContent=error.message;
      } finally {
        password.value=code.value="";
        if (mark===generation) {busy=false;draw();if(id){input.focus();void pump();}}
      }
    };
    command.onsubmit = event => {
      event.preventDefault();
      if (queue(input.value+"\n")) input.value="";
    };
    interrupt.onclick=()=>queue("\u0003");
    close.onclick=()=>{disconnect();status.textContent="Terminal closed.";};
    window.addEventListener("pagehide",clear);
    clear();
    return {check,clear};
  }
  window.laurenOwnerTerminal = {mount};
})();
