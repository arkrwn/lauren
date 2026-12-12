"use strict";

// Shows one shared note. The text is untrusted, so it goes through the same
// small Markdown renderer as chat replies, which never builds raw HTML.
(() => {
  const token = location.pathname.slice(3);
  const main = document.getElementById("main");
  const title = document.getElementById("shared-title");
  const expiry = document.getElementById("shared-expiry");
  const body = document.getElementById("shared-body");
  const embed = /!\[\[[^\[\]\n]{1,300}\]\]/g;
  const link = /\[\[([^\[\]\n|#]{1,256})(?:#[^\[\]\n|]*)?(?:\|([^\[\]\n]{1,256}))?\]\]/g;

  // Notes this page can't reach are shown as their names, and pictures as a
  // short placeholder, since neither is part of the share.
  function plain(root) {
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, {
      acceptNode: node => node.parentElement.closest("code,pre") ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT
    });
    const texts = [];
    while (walker.nextNode()) texts.push(walker.currentNode);
    for (const node of texts) {
      const next = node.data
        .replace(embed, "[picture not shared]")
        .replace(link, (_, target, label) => (label || target).trim());
      if (next !== node.data) node.data = next;
    }
  }

  function done(heading, line) {
    title.textContent = heading;
    document.title = heading + " · Lauren";
    expiry.textContent = line;
    main.removeAttribute("aria-busy");
    main.classList.add("is-ready");
  }

  fetch("/api/share/" + token, {credentials: "same-origin", cache: "no-store", referrerPolicy: "no-referrer"})
    .then(async response => {
      const note = await response.json().catch(() => ({}));
      if (!response.ok || typeof note.text !== "string") {
        done("Link not available", note.error || "This link has expired or was removed.");
        return;
      }
      const until = new Date(note.expires_at * 1000);
      const when = new Intl.DateTimeFormat(undefined, {dateStyle: "medium", timeStyle: "short"}).format(until);
      if (typeof window.renderChatMarkdown === "function") window.renderChatMarkdown(body, note.text);
      else body.textContent = note.text;
      plain(body);
      done(note.title || "Shared note", "Available until " + when + ".");
    })
    .catch(() => done("Link not available", "The note could not be loaded. Check your connection and try again."));
})();
