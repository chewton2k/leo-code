(() => {
  if (Object.hasOwn(window, "leoPoint")) return;
  const state = { on: false, hover: null, picked: [], hits: [], was: new Map() };
  const KINDS = { a: "link", button: "button", h1: "heading", h2: "heading", h3: "heading", h4: "heading", h5: "heading", h6: "heading", img: "image", input: "field", textarea: "field", select: "menu", label: "label", li: "list item", p: "text", td: "cell", th: "column heading" };
  const short = (text) => String(text || "").slice(0, 600).replace(/\s+/g, " ").trim().slice(0, 60);
  const here = () => {
    try {
      return (location.protocol === "file:" ? decodeURIComponent(location.pathname) : location.origin + location.pathname).slice(0, 200);
    } catch {
      return "";
    }
  };
  const describe = (element) => {
    const input = element.localName === "input";
    const type = input ? element.type : "";
    const pressed = ["button", "submit", "reset"].includes(type);
    const name = short(
      element.getAttribute("aria-label") || (pressed && element.value) || element.labels?.[0]?.innerText ||
      element.alt || element.placeholder || (input ? element.name : element.innerText) || element.getAttribute("title"),
    );
    const kind = pressed ? "button" : type === "checkbox" ? "checkbox" : KINDS[element.localName] || element.localName;
    return name ? `${name} ${kind}` : kind;
  };
  const selector = (element) => {
    const steps = [];
    for (let node = element; node && node !== document.documentElement; node = node.parentElement) {
      const id = node.getAttribute("id");
      if (id && id.length <= 40 && document.querySelectorAll(`#${CSS.escape(id)}`).length === 1) {
        steps.unshift(`#${CSS.escape(id)}`);
        break;
      }
      let at = 1;
      for (let before = node.previousElementSibling; before; before = before.previousElementSibling) {
        if (before.localName === node.localName) at += 1;
      }
      steps.unshift(`${CSS.escape(node.localName)}:nth-of-type(${at})`);
    }
    while (steps.length > 1 && steps.join(" > ").length > 200) steps.shift();
    return steps.join(" > ") || "html";
  };
  const paint = () => {
    const want = new Map();
    if (state.on && state.hover) want.set(state.hover, "#58a6ff");
    const page = here();
    for (const [on, query] of state.picked) {
      if (on !== page) continue;
      try {
        const element = document.querySelector(query);
        if (element) want.set(element, "#0969da");
      } catch {}
    }
    for (const [element, [outline, offset]] of state.was) {
      if (want.has(element)) continue;
      element.style.outline = outline;
      element.style.outlineOffset = offset;
      state.was.delete(element);
    }
    for (const [element, color] of want) {
      if (!state.was.has(element)) state.was.set(element, [element.style.outline, element.style.outlineOffset]);
      element.style.setProperty("outline", `2px solid ${color}`, "important");
      element.style.setProperty("outline-offset", "3px", "important");
    }
  };
  const target = (event) => {
    const element = event.target instanceof Element ? event.target : null;
    return element && (element.closest("a, button, input, textarea, select, label, summary, img, h1, h2, h3, h4, h5, h6, li, p, td, th, [role=button]") || element);
  };
  const hold = (event) => {
    if (!state.on || !event.isTrusted) return false;
    event.preventDefault();
    event.stopImmediatePropagation();
    return true;
  };
  for (const type of ["pointerdown", "pointerup", "mousedown", "mouseup", "dblclick", "auxclick"]) window.addEventListener(type, hold, true);
  window.addEventListener("click", (event) => {
    if (!hold(event)) return;
    const element = target(event);
    if (element && state.hits.length < 20) state.hits.push([describe(element), selector(element), here()]);
  }, true);
  window.addEventListener("mouseover", (event) => {
    if (!state.on || !event.isTrusted) return;
    state.hover = target(event);
    paint();
  }, true);
  let cursor = null;
  window.leoPoint = {
    sync(on, picked) {
      if (on && !state.on) {
        cursor = document.documentElement.style.cursor;
        document.documentElement.style.cursor = "crosshair";
      }
      if (!on && state.on) {
        document.documentElement.style.cursor = cursor;
        state.hover = null;
      }
      state.on = on;
      state.picked = picked;
      paint();
      return JSON.stringify({ at: here(), hits: state.hits.splice(0) });
    },
  };
})();
