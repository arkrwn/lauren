"use strict";

(() => {
  // A deliberately small Markdown subset. Model output is untrusted: never
  // construct HTML, load embedded assets, or activate non-HTTPS destinations.
  const inline = /(\x60[^\x60\n]{1,512}\x60)|(\*\*[^*\n]{1,512}\*\*)|(?<!!)\[([^\]\n]{1,180})\]\((https:\/\/[^\s()<>]{1,1500})\)|(\*[^*\n]{1,512}\*)/g;
  const heading = /^ {0,3}(#{1,6})[ \t]+(.+)$/;
  const fence = /^ {0,3}(\x60{3,})[ \t]*([\w+-]{0,30})[ \t]*$/;
  const closeFence = /^ {0,3}(\x60{3,})[ \t]*$/;
  const bullet = /^ {0,3}[-*+][ \t]+(.+)$/;
  const ordered = /^ {0,3}(\d{1,6})[.)][ \t]+(.+)$/;
  const quote = /^ {0,3}>[ \t]?(.*)$/;

  function text(node, value) {
    let left = 0;
    for (const match of value.matchAll(inline)) {
      node.append(value.slice(left,match.index));
      let element;
      if (match[1]) {
        element = document.createElement("code");
        element.textContent = match[1].slice(1,-1);
      } else if (match[2]) {
        element = document.createElement("strong");
        element.textContent = match[2].slice(2,-2);
      } else if (match[5]) {
        element = document.createElement("em");
        element.textContent = match[5].slice(1,-1);
      } else {
        let url;
        try { url = new URL(match[4]); } catch {}
        if (url?.protocol === "https:" && !url.username && !url.password) {
          element = document.createElement("a");
          element.textContent = match[3];
          element.href = url.href;
          element.target = "_blank";
          element.rel = "noopener noreferrer";
          element.title = url.hostname;
        }
      }
      node.append(element ?? match[0]);
      left = match.index + match[0].length;
    }
    node.append(value.slice(left));
  }
  function beginsBlock(line) {
    return !line.trim() || heading.test(line) || fence.test(line) || bullet.test(line) || ordered.test(line) || quote.test(line);
  }
  function codeBlock(content, language, canCopy) {
    const code = document.createElement("code"), pre = document.createElement("pre");
    code.textContent = content;
    pre.append(code);
    if(!canCopy) return pre;
    const block=document.createElement("div"), header=document.createElement("div");
    const label=document.createElement("span"), feedback=document.createElement("span");
    const copy=document.createElement("button");
    block.className="markdown-code-block";
    header.className="markdown-code-header";
    label.textContent=language || "Code";
    copy.type="button";
    copy.className="quiet";
    copy.textContent="Copy code";
    feedback.setAttribute("role","status");
    copy.onclick=async()=>{
      try {
        await navigator.clipboard.writeText(content);
        feedback.textContent="Copied";
      } catch {
        feedback.textContent="Select the code to copy it.";
      }
    };
    header.append(label,feedback,copy);
    block.append(header,pre);
    return block;
  }
  function render(parent, markdown, {copyCode=false}={}) {
    const lines = markdown.replace(/\r\n?/g,"\n").split("\n",2001);
    if (markdown.length > 256 * 1024 || lines.length > 2000) {
      parent.textContent = markdown;
      return;
    }
    for (let i = 0; i < lines.length;) {
      const line = lines[i++];
      if (!line.trim()) continue;
      let match, element;
      if ((match = fence.exec(line))) {
        const block = [];
        while (i < lines.length) {
          const end=closeFence.exec(lines[i++]);
          if(end && end[1].length >= match[1].length) break;
          block.push(lines[i-1]);
        }
        element=codeBlock(block.join("\n"),match[2],copyCode);
      } else if ((match = heading.exec(line))) {
        element = document.createElement("h" + Math.min(6,match[1].length+2));
        text(element,match[2]);
      } else if ((match = bullet.exec(line) || ordered.exec(line))) {
        const order = match.length === 3;
        element = document.createElement(order ? "ol" : "ul");
        if (order) element.start = Number(match[1]);
        do {
          if (element.childElementCount) i++;
          const item = document.createElement("li");
          text(item,match.at(-1));
          element.append(item);
        } while ((match = (order ? ordered : bullet).exec(lines[i] ?? "")));
      } else if ((match = quote.exec(line))) {
        const block = [match[1]];
        while (i < lines.length && (match = quote.exec(lines[i]))) {
          block.push(match[1]);
          i++;
        }
        element = document.createElement("blockquote");
        text(element,block.join("\n"));
      } else {
        const block = [line];
        while (i < lines.length && !beginsBlock(lines[i])) block.push(lines[i++]);
        element = document.createElement("p");
        text(element,block.join("\n"));
      }
      parent.append(element);
    }
  }
  window.renderChatMarkdown = render;
})();
