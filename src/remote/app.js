"use strict";

const byId = (id) => document.getElementById(id);
const content = byId("content");
const composer = byId("composer");
const message = byId("message");
const picked = new Map();
const typed = new Map();
const unfolded = new Set();
const sending = new Set();
const unsent = new Map();
const built = new Map();
const labels = { Idle: "Idle", Running: "Working", WaitingApproval: "Needs you", Stopping: "Stopping", Failed: "Failed", Cancelled: "Stopped" };

let token = stored();
let current = "";
let rev = "";
let shown = "";
let items = [];
let workers = 0;
let round = 0;
let failures = 0;
let timer = 0;
let draft = null;
let held = false;

function stored() {
  try {
    return localStorage.getItem("leo-token") || "";
  } catch {
    return "";
  }
}

function keep(value) {
  try {
    localStorage.setItem("leo-token", value);
  } catch {}
}

function el(tag, cls, text) {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  if (text !== undefined) node.textContent = text;
  return node;
}

function button(text, cls, press) {
  const node = el("button", cls, text);
  node.type = "button";
  node.addEventListener("click", press);
  return node;
}

const BLOT = "M50 17.4C55.4 17.3 61.1 21.3 66.6 24.2C72.1 27.1 80.7 30 82.9 35C85 40 80.6 47.9 79.5 54.2C78.4 60.6 79.7 68.3 76.4 72.9C73 77.4 65.1 80.8 59.3 81.7C53.5 82.6 47.6 79.9 41.7 78.4C35.7 76.9 27.3 76.7 23.9 72.6C20.4 68.6 21.7 60.3 20.9 54.2C20.1 48.1 17.1 40.8 19.3 36C21.5 31.1 28.8 28 33.9 25C39 21.9 44.6 17.6 50 17.4Z";

function blot() {
  const space = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(space, "svg");
  svg.setAttribute("class", "blot");
  svg.setAttribute("viewBox", "14 14 72 72");
  svg.setAttribute("aria-hidden", "true");
  const path = document.createElementNS(space, "path");
  path.setAttribute("d", BLOT);
  svg.append(path);
  return svg;
}

function subtitle(text) {
  byId("subtitle").textContent = text;
}

function summary(threads) {
  const running = threads.filter((t) => t.status === "Running").length;
  const waiting = threads.filter((t) => t.status === "WaitingApproval").length;
  const line = running ? `${running} agent${running > 1 ? "s" : ""} running.` : "Nothing running.";
  return waiting ? `${line} ${waiting} need${waiting > 1 ? "" : "s"} you.` : line;
}

function tile(name) {
  let sum = 0;
  for (const letter of name) sum = (sum + letter.codePointAt(0)) % 6;
  return el("span", "tile tile" + sum, [...name][0]?.toUpperCase() || "?");
}

function inline(node, text) {
  text.split(/(`[^`\n]+`|\*\*[^*\n]+\*\*)/).forEach((part, at) => {
    if (!part) return;
    if (at % 2 === 0) node.append(part);
    else if (part[0] === "`") node.append(el("code", "", part.slice(1, -1)));
    else node.append(el("strong", "", part.slice(2, -2)));
  });
  return node;
}

function markdown(text) {
  const root = el("div", "assistant");
  let list = null;
  let paragraph = [];
  let fence = null;
  const flush = () => {
    if (paragraph.length) root.append(inline(el("p"), paragraph.join("\n")));
    paragraph = [];
    list = null;
  };
  for (const line of text.split("\n")) {
    if (line.trimStart().startsWith("```")) {
      if (fence) {
        fence = null;
      } else {
        flush();
        fence = el("code");
        const block = el("pre");
        block.append(fence);
        root.append(block);
      }
      continue;
    }
    if (fence) {
      fence.append(line + "\n");
      continue;
    }
    const heading = line.match(/^#{1,6}\s+(.*)/);
    const entry = line.match(/^\s*(?:([-*])|\d+[.)])\s+(.*)/);
    if (heading) {
      flush();
      root.append(inline(el("h3"), heading[1]));
    } else if (entry) {
      const tag = entry[1] ? "ul" : "ol";
      if (!list || list.localName !== tag) {
        flush();
        list = el(tag);
        root.append(list);
      }
      list.append(inline(el("li"), entry[2]));
    } else if (!line.trim()) {
      flush();
    } else {
      if (list) flush();
      paragraph.push(line);
    }
  }
  flush();
  return root;
}

function note(text) {
  byId("note").textContent = text;
  byId("note").hidden = !text;
}

async function api(path, body) {
  const options = { headers: { Authorization: "Bearer " + token }, signal: AbortSignal.timeout(10000) };
  if (body) {
    options.method = "POST";
    options.body = JSON.stringify(body);
  }
  const response = await fetch(path, options);
  if (!response.ok) throw response.status;
  return response.status === 202 ? null : response.json();
}

async function act(thread, action, body, key, refused) {
  if (sending.has(key)) return false;
  sending.add(key);
  shown = current;
  rev = "";
  let done = true;
  try {
    await api(`/api/threads/${thread}/${action}`, body);
    note("");
  } catch (error) {
    done = false;
    note(refused[error] || "That did not go through. Try again.");
  }
  sending.delete(key);
  built.delete(key);
  shown = current;
  rev = "";
  poll();
  return done;
}

function reply(item, body, control) {
  for (const other of control.parentElement.children) other.disabled = true;
  act(current, "approvals/" + item.id, body, item.id, { 409: "That was already answered or has expired." });
}

function showList(threads) {
  const key = JSON.stringify(threads);
  if (key === shown) return;
  shown = key;
  content.replaceChildren();
  subtitle(summary(threads));
  const ids = new Set(threads.map((t) => t.id));
  const under = (id) => threads.filter((t) => t.parent === id).flatMap((t) => [t, ...under(t.id)]);
  const projects = new Map();
  for (const thread of threads.filter((t) => !ids.has(t.parent))) {
    if (!projects.has(thread.project)) projects.set(thread.project, []);
    projects.get(thread.project).push(thread, ...under(thread.id));
  }
  if (!threads.length) content.append(el("p", "empty", "No agents yet. Start one on your Mac."));
  for (const [project, rows] of projects) {
    const heading = el("h2", "");
    heading.append(tile(project || ""), project || "No project");
    const group = el("section", "group");
    for (const thread of rows) {
      const row = button("", "row " + thread.status + (thread.parent ? " worker" : ""), () => (location.hash = "t=" + thread.id));
      const label = el("span", "label");
      const waiting = thread.status === "WaitingApproval";
      const state = waiting ? thread.provider : `${thread.provider} · ${labels[thread.status] || thread.status}`;
      label.append(el("span", "name", thread.title), el("span", "meta", state));
      row.append(blot(), label);
      if (waiting) row.append(el("span", "pill", "Needs you"));
      group.append(row);
    }
    content.append(heading, group);
  }
}

function approval(item) {
  const card = el("section", item.waiting ? "card approval open" : "card approval");
  if (item.questions) {
    questions(card, item);
    return card;
  }
  card.append(el("strong", "", item.text));
  if (item.detail) card.append(el("pre", "", item.detail));
  if (item.diff) card.append(el("pre", "", item.diff));
  if (item.waiting) {
    const row = el("div", "actions");
    const allow = button("Allow", "primary", () => reply(item, { allow: true }, allow));
    const deny = button("Deny", "", () => reply(item, { allow: false }, deny));
    allow.disabled = deny.disabled = sending.has(item.id);
    row.append(allow, deny);
    card.append(row);
  } else {
    const [yes, no] = item.question ? ["Answered", "Skipped"] : ["Allowed", "Denied"];
    card.append(el("p", "meta", item.answer ? yes : no));
  }
  return card;
}

function questions(card, item) {
  if (!picked.has(item.id)) picked.set(item.id, item.questions.map(() => []));
  const chosen = picked.get(item.id);
  item.questions.forEach((question, index) => {
    card.append(el("strong", "", question.question));
    const choices = el("div", "choices");
    const marks = [];
    const mark = () => marks.forEach(([choice, label]) => choice.setAttribute("aria-pressed", chosen[index].includes(label)));
    for (const [label, description] of question.options) {
      const choice = button(label, "choice", () => {
        const on = chosen[index].includes(label);
        if (question.multi) chosen[index] = on ? chosen[index].filter((c) => c !== label) : [...chosen[index], label];
        else chosen[index] = on ? [] : [label];
        mark();
      });
      if (description) choice.append(el("small", "", description));
      marks.push([choice, label]);
      choices.append(choice);
    }
    mark();
    const own = el("input", "");
    const slot = item.id + index;
    own.placeholder = "Or type an answer";
    own.setAttribute("aria-label", question.question);
    own.value = typed.get(slot) || "";
    own.addEventListener("input", () => typed.set(slot, own.value));
    card.append(choices, own);
  });
  const row = el("div", "actions");
  const send = button("Send answer", "primary", () => {
    const answers = item.questions.map((question, index) => {
      const own = (typed.get(item.id + index) || "").trim();
      return own ? [...chosen[index], own] : chosen[index];
    });
    if (answers.some((a) => !a.length)) note("Answer every question first.");
    else reply(item, { answers }, send);
  });
  const skip = button("Skip", "", () => reply(item, { allow: false }, skip));
  send.disabled = skip.disabled = sending.has(item.id);
  row.append(send, skip);
  card.append(row);
}

function entry(item) {
  if (item.kind === "approval") return approval(item);
  if (item.kind === "tool" && (item.detail || item.diff)) {
    const fold = el("details", "tool");
    fold.open = unfolded.has(item.id);
    fold.addEventListener("toggle", () => (fold.open ? unfolded.add(item.id) : unfolded.delete(item.id)));
    fold.append(el("summary", "", item.text), el("pre", "", item.diff || item.detail));
    return fold;
  }
  if (item.kind === "child") {
    const child = button("", "child", () => (location.hash = "t=" + item.thread));
    child.append(blot(), item.text);
    return child;
  }
  const pictures = item.attachments ? ` [${item.attachments} image${item.attachments > 1 ? "s" : ""}]` : "";
  if (item.kind === "assistant") return markdown(item.text + pictures);
  return el("div", item.kind, item.text + pictures);
}

function cached(item) {
  const json = JSON.stringify(item);
  const old = built.get(item.id);
  if (old && old.json === json) return old.node;
  const node = entry(item);
  built.set(item.id, { json, node });
  return node;
}

function place(nodes) {
  const wanted = new Set(nodes);
  for (const child of [...content.children]) if (!wanted.has(child)) child.remove();
  nodes.forEach((node, at) => {
    if (content.children[at] !== node) content.insertBefore(node, content.children[at] || null);
  });
}

function showThread(data) {
  byId("title").textContent = data.thread.title;
  subtitle(`${data.thread.provider} · ${labels[data.thread.status] || data.thread.status}`);
  workers = data.thread.workers;
  byId("stop").hidden = !data.thread.busy && !workers;
  byId("stop").disabled = sending.has("stop" + current);
  if (data.items) {
    items = data.items;
    rev = data.rev;
  }
  const key = current + JSON.stringify([items, data.thread.status, data.thread.queue]);
  if (key === shown) return;
  const atEnd = !shown || window.innerHeight + window.scrollY >= document.body.scrollHeight - 80;
  shown = key;
  const nodes = items.map(cached);
  for (const text of data.thread.queue) nodes.push(el("div", "user queued", "Queued: " + text));
  if (data.thread.status === "Running") {
    const working = el("div", "working");
    working.append(blot(), "Working…");
    nodes.push(working);
  }
  place(nodes);
  if (atEnd) window.scrollTo(0, document.body.scrollHeight);
}

async function poll() {
  clearTimeout(timer);
  const mine = ++round;
  try {
    const data = await api(current ? `/api/threads/${current}?rev=${rev}` : "/api/threads");
    if (mine !== round) return;
    if (!held) {
      if (current) showThread(data);
      else showList(data.threads);
    }
    if (failures) note("");
    failures = 0;
  } catch (error) {
    if (mine !== round) return;
    if (error === 401) return signedOut();
    if (error === 404) return location.replace("#");
    failures += 1;
    note("Cannot reach your Mac.");
  }
  timer = setTimeout(poll, failures < 10 ? 2000 : 30000);
}

function signedOut() {
  content.replaceChildren();
  shown = "";
  composer.hidden = true;
  byId("stop").hidden = true;
  note("This link no longer works. On your Mac, open Settings, Phone, and choose Pair a phone.");
}

function route() {
  const hash = new URLSearchParams(location.hash.slice(1));
  if (hash.get("token")) {
    token = hash.get("token");
    keep(token);
    history.replaceState(null, "", "/");
  }
  current = encodeURIComponent(hash.get("t") || "");
  rev = "";
  shown = "";
  items = [];
  built.clear();
  failures = 0;
  content.replaceChildren();
  message.value = unsent.get(current) || "";
  note(token ? "" : "This phone is not paired. On your Mac, open Settings, Phone, choose Pair a phone, then scan the code with this phone's camera.");
  byId("back").hidden = !current;
  byId("mark").style.display = current ? "none" : "";
  subtitle("");
  byId("stop").hidden = true;
  composer.hidden = !current;
  byId("title").textContent = "Leo Code";
  if (token) poll();
}

// A redraw under a finger or a held mouse button drops the tap.
window.addEventListener("pointerdown", () => (held = true), true);
for (const name of ["pointerup", "pointercancel", "blur"]) {
  window.addEventListener(name, () => setTimeout(() => (held = false)), name !== "blur");
}
byId("back").addEventListener("click", () => location.replace("#"));
byId("stop").addEventListener("click", () => {
  if (workers && !confirm(`Stop this agent and its ${workers} working agent${workers > 1 ? "s" : ""}?`)) return;
  byId("stop").disabled = true;
  act(current, "stop", {}, "stop" + current, {});
});
composer.addEventListener("submit", async (event) => {
  event.preventDefault();
  const thread = current;
  const text = message.value.trim();
  if (!text) return;
  if (new TextEncoder().encode(text).length > 32000) return note("That message is too long to send from here.");
  if (!draft || draft.thread !== thread || draft.text !== text) {
    draft = { thread, text, id: Date.now().toString(36) + Math.random().toString(36).slice(2) };
  }
  const sent = await act(thread, "messages", { text, id: draft.id }, "send" + thread, {
    400: "Commands starting with /leo: only work on your Mac.",
    409: "This agent's provider is turned off in Settings on your Mac.",
  });
  if (!sent) return;
  draft = null;
  const held = current === thread ? message.value : unsent.get(thread) || "";
  if (held.trim() !== text) return;
  unsent.delete(thread);
  if (current === thread) message.value = "";
});
message.addEventListener("input", () => {
  unsent.set(current, message.value);
  if (!message.value) draft = null;
});
window.addEventListener("hashchange", route);
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "visible" && token) {
    failures = 0;
    poll();
  }
});
route();
