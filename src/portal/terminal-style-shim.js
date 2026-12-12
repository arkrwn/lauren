// xterm.js styles itself through <style> elements and style attributes, which
// the portal's Content-Security-Policy (style-src 'self') blocks. This shim
// routes that styling through the CSSOM instead, which the policy allows:
// <style> text and rules land in constructable stylesheets adopted by the
// document, and style attributes that xterm sets on its cell spans become
// element.style.cssText. Markup rendered into the page still cannot add
// styles, since parsed style elements and attributes stay blocked.
(() => {
  "use strict";
  if (window.laurenTerminalStyles) return;
  const supported = "adoptedStyleSheets" in Document.prototype
    && typeof CSSStyleSheet === "function"
    && typeof CSSStyleSheet.prototype.replaceSync === "function";
  const sheets = new WeakMap(), adopted = new Set();
  let active = false;
  function sheetFor(element) {
    let sheet = sheets.get(element);
    if (!sheet) {
      sheet = new CSSStyleSheet();
      sheets.set(element, sheet);
      adopted.add(sheet);
      document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
    }
    return sheet;
  }
  if (supported) {
    for (const [owner, name] of [[Node.prototype, "textContent"], [HTMLElement.prototype, "innerText"]]) {
      const original = Object.getOwnPropertyDescriptor(owner, name);
      Object.defineProperty(HTMLStyleElement.prototype, name, {
        configurable: true,
        enumerable: original.enumerable,
        get() { return original.get.call(this); },
        set(value) { sheetFor(this).replaceSync(String(value ?? "")); },
      });
    }
    Object.defineProperty(HTMLStyleElement.prototype, "sheet", {
      configurable: true,
      enumerable: true,
      get() { return sheetFor(this); },
    });
    const setAttribute = Element.prototype.setAttribute;
    Element.prototype.setAttribute = function (name, value) {
      if (active && this instanceof HTMLSpanElement && String(name).toLowerCase() === "style") {
        this.style.cssText = String(value);
        return;
      }
      return setAttribute.call(this, name, value);
    };
  }
  window.laurenTerminalStyles = {
    supported,
    // Turns on the style attribute route while a terminal is on screen.
    activate() { active = supported; },
    // Drops the generated sheets once the terminal is disposed.
    release() {
      active = false;
      const ours = new Set(adopted);
      adopted.clear();
      document.adoptedStyleSheets = document.adoptedStyleSheets.filter(sheet => !ours.has(sheet));
    },
  };
})();
