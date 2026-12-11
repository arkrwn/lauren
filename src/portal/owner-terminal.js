(() => {
  "use strict";
  const assets = [
    ["script", "/terminal-style-shim.js"],
    ["link", "/vendor/xterm.css"],
    ["script", "/vendor/xterm.js"],
    ["script", "/vendor/xterm-fit.js"],
  ];
  let loading = null;
  function load() {
    if (window.Terminal && window.FitAddon && window.laurenTerminalStyles) return Promise.resolve();
    if (loading) return loading;
    loading = assets.reduce((chain, [tag, src]) => chain.then(() => new Promise((resolve, reject) => {
      const node = document.createElement(tag);
      if (tag === "link") { node.rel = "stylesheet"; node.href = src; }
      else { node.src = src; node.async = false; }
      node.onload = resolve;
      node.onerror = () => reject(new Error("Could not load the terminal."));
      document.head.append(node);
    })), Promise.resolve()).catch(error => { loading = null; throw error; });
    return loading;
  }
  function el(tag, text) {
    const node = document.createElement(tag);
    if (text !== undefined) node.textContent = text;
    return node;
  }
  const RESIZE_DELAY = 120;
  function mount(host, request) {
    if (!host) return null;
    const start = el("form"), status = el("p"), screen = el("div"), tools = el("div");
    const password = el("input"), code = el("input");
    const open = el("button", "Unlock terminal");
    const close = el("button", "Close terminal"), interrupt = el("button", "Send Ctrl+C");
    const passwordLabel = el("label", "Owner password "), codeLabel = el("label", "Fresh authenticator code ");
    password.type = "password";
    password.autocomplete = "current-password";
    password.required = true;
    code.inputMode = "numeric";
    code.autocomplete = "one-time-code";
    code.pattern = "[0-9]{6}";
    code.required = true;
    status.setAttribute("role", "status");
    screen.className = "owner-terminal-screen";
    screen.setAttribute("aria-label", "Shell");
    tools.className = "owner-terminal-tools";
    passwordLabel.append(password);
    codeLabel.append(code);
    start.append(passwordLabel, codeLabel, open);
    close.type = interrupt.type = "button";
    tools.append(interrupt, close);
    const details = el("p", "Owner only. Unlock with your password and a fresh authenticator code.");
    details.className = "note";
    host.replaceChildren(el("h2", "Private terminal"), details, status, start, screen, tools);
    let id = "", generation = 0, busy = false, available = false;
    let socket = null, term = null, fit = null, observer = null, resizeTimer = null, lastSize = "";
    const encoder = new TextEncoder();
    function draw() {
      start.hidden = !available || Boolean(id);
      screen.hidden = tools.hidden = !id;
      open.disabled = busy;
    }
    function sendSize() {
      if (!socket || socket.readyState !== WebSocket.OPEN || !term) return;
      const size = term.cols + "x" + term.rows;
      if (size === lastSize) return;
      lastSize = size;
      socket.send(JSON.stringify({resize:[term.cols, term.rows]}));
    }
    function refit() {
      clearTimeout(resizeTimer);
      resizeTimer = setTimeout(() => {
        if (!term || !fit || screen.hidden) return;
        try { fit.fit(); } catch {}
        sendSize();
      }, RESIZE_DELAY);
    }
    function teardown() {
      clearTimeout(resizeTimer);
      observer?.disconnect(); observer = null;
      if (socket) {
        socket.onopen = socket.onmessage = socket.onclose = socket.onerror = null;
        try { socket.close(1000); } catch {}
        socket = null;
      }
      term?.dispose(); term = null; fit = null; lastSize = "";
      window.laurenTerminalStyles?.release();
      screen.replaceChildren();
    }
    function disconnect() {
      const previous = id; id = "";
      generation++;
      busy = false;
      teardown();
      password.value = code.value = "";
      draw();
      if (previous) void request("close", {id:previous}).catch(() => {});
    }
    function clear() {
      available = false;
      disconnect();
      status.textContent = "";
    }
    async function check() {
      const mark = generation;
      status.textContent = "Checking terminal availability…";
      try {
        const result = await request("status", {});
        if (mark !== generation) return;
        available = result.enabled === true;
        status.textContent = available ? "" : "Terminal is not enabled on this host.";
      } catch (error) {
        if (mark !== generation) return;
        available = false;
        status.textContent = error.status === 404
          ? "Terminal is available only on an enabled private Linux portal. Use the private SSH-forwarded portal, not the public URL."
          : error.message;
      } finally {
        if (mark === generation) draw();
      }
    }
    function attach(mark) {
      if (!window.laurenTerminalStyles.supported) throw new Error("This browser cannot show the terminal. Use a current Chrome, Edge, Firefox or Safari.");
      window.laurenTerminalStyles.activate();
      term = new window.Terminal({
        cursorBlink: true,
        scrollback: 5000,
        convertEol: false,
        allowProposedApi: false,
        fontFamily: "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace",
        fontSize: 14,
        linkHandler: {activate() {}},
      });
      fit = new window.FitAddon.FitAddon();
      term.loadAddon(fit);
      term.open(screen);
      try { fit.fit(); } catch {}
      const url = (location.protocol === "https:" ? "wss://" : "ws://") + location.host + "/api/workspace/terminal/stream";
      socket = new WebSocket(url);
      socket.binaryType = "arraybuffer";
      socket.onopen = () => {
        if (mark !== generation) return;
        socket.send(JSON.stringify({id}));
        sendSize();
        term.focus();
      };
      socket.onmessage = event => {
        if (mark !== generation || !term) return;
        if (event.data instanceof ArrayBuffer) term.write(new Uint8Array(event.data));
      };
      socket.onclose = event => {
        if (mark !== generation) return;
        const message = event.code === 1000 ? "Terminal session ended." : "Terminal connection closed.";
        disconnect();
        status.textContent = message;
      };
      term.onData(data => {
        if (socket?.readyState === WebSocket.OPEN) socket.send(encoder.encode(data));
      });
      term.onBinary(data => {
        if (socket?.readyState !== WebSocket.OPEN) return;
        socket.send(Uint8Array.from(data, character => character.charCodeAt(0) & 255));
      });
      observer = new ResizeObserver(refit);
      observer.observe(screen);
    }
    start.onsubmit = async event => {
      event.preventDefault();
      if (!available || busy || id) return;
      const mark = generation;
      busy = true; draw();
      try {
        await load();
        if (mark !== generation) return;
        if (!window.laurenTerminalStyles.supported) throw new Error("This browser cannot show the terminal. Use a current Chrome, Edge, Firefox or Safari.");
        const result = await request("open", {password:password.value, code:code.value});
        if (mark !== generation) { void request("close", {id:result.id}).catch(() => {}); return; }
        id = result.id;
        status.textContent = "Connected to the local machine.";
        draw();
        attach(mark);
      } catch (error) {
        if (mark === generation) {
          if (id) { disconnect(); } else { teardown(); }
          status.textContent = error.message;
        }
      } finally {
        password.value = code.value = "";
        if (mark === generation) { busy = false; draw(); }
      }
    };
    interrupt.onclick = () => {
      if (socket?.readyState === WebSocket.OPEN) socket.send(Uint8Array.of(3));
      term?.focus();
    };
    close.onclick = () => { disconnect(); status.textContent = "Terminal closed."; };
    window.addEventListener("pagehide", clear);
    clear();
    return {check, clear};
  }
  window.laurenOwnerTerminal = {mount};
})();
