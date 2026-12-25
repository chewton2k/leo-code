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
const chosen = new Map();
const scrolled = new Map();
const labels = { Idle: "Idle", Running: "Working", WaitingApproval: "Needs you", Stopping: "Stopping", Failed: "Failed", Cancelled: "Stopped" };
const SVG = "http://www.w3.org/2000/svg";
const FOLDER = "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z";
const CHEVRON = "M9 5l7 7-7 7";

let token = stored();
let view = { name: "home", arg: "" };
let current = "";
let rev = "";
let shown = "";
let art = null;
let items = [];
let workers = 0;
let round = 0;
let failures = 0;
let timer = 0;
let draft = null;
let held = false;
let reveal = "";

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

const LEO_ONLY = "Commands starting with /leo: only work on your Mac.";
const OFF = "That provider is turned off in Settings on your Mac.";
const tooLong = (text) => new TextEncoder().encode(text).length > 32000;

function draftId(thread, text) {
  if (!draft || draft.thread !== thread || draft.text !== text) {
    draft = { thread, text, id: Date.now().toString(36) + Math.random().toString(36).slice(2) };
  }
  return draft.id;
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

function shape(tag, attributes) {
  const node = document.createElementNS(SVG, tag);
  for (const [name, value] of Object.entries(attributes)) node.setAttribute(name, value);
  return node;
}

function drawing(cls, box, path) {
  const svg = shape("svg", { class: cls, viewBox: box, "aria-hidden": "true" });
  svg.append(shape("path", { d: path }));
  return svg;
}

const blot = () => drawing("blot", "14 14 72 72", BLOT);
const glyph = (path) => drawing("glyph", "0 0 24 24", path);

const portraits = new Map();

function sprite(name) {
  const found = art?.[name];
  if (!found) return null;
  if (portraits.has(name)) return portraits.get(name).cloneNode(true);
  const svg = shape("svg", { viewBox: `0 0 ${found.rows[0].length} ${found.rows.length}`, "shape-rendering": "crispEdges" });
  found.rows.forEach((row, y) => {
    for (const run of row.matchAll(/([^.])\1*/g)) {
      svg.append(shape("rect", { x: run.index, y, width: run[0].length, height: 1, fill: found.colors[run[1]] }));
    }
  });
  portraits.set(name, svg);
  return svg.cloneNode(true);
}

const logo = (engine) => el("span", "logo " + engine);

function mark(thread, status) {
  const node = el("span", "agent");
  node.setAttribute("aria-hidden", "true");
  const portrait = sprite(thread.art);
  if (portrait) {
    const badge = el("span", "badge");
    badge.append(logo(thread.engine));
    node.append(portrait, badge);
  } else {
    node.append(logo(thread.engine));
  }
  const dot = el("span", "dot");
  dot.dataset.status = status;
  node.append(dot);
  return node;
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
  let hash = 2166136261;
  for (const byte of new TextEncoder().encode(name)) hash = Math.imul(hash ^ byte, 16777619) >>> 0;
  return el("span", "tile tile" + (hash % 6), (name.match(/[\p{L}\p{N}]/u)?.[0] || "?").toUpperCase());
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

function agentRow(thread, depth, name, meta, status) {
  const node = button("", "row depth" + Math.min(depth, 2), () => go("t=" + thread.id));
  node.dataset.status = status;
  const label = el("span", "label");
  label.append(el("span", "name", name), el("span", "meta", meta.filter(Boolean).join(" · ")));
  node.append(mark(thread, status), label);
  return node;
}

function captainStatus(lead, threads) {
  const crew = [lead, ...threads.filter((t) => t.parent === lead.id || t.home === lead.id)];
  if (crew.some((t) => t.status === "WaitingApproval")) return "WaitingApproval";
  if (crew.some((t) => t.status === "Running" || t.status === "Stopping")) return "Running";
  return lead.status === "Failed" ? "Failed" : "Idle";
}

function heading(text, action) {
  const node = el("div", "heading");
  node.append(el("h2", "", text));
  if (action) node.append(action);
  return node;
}

function draw(data, nodes) {
  const key = JSON.stringify(data);
  if (key === shown) return;
  const fresh = !shown;
  shown = key;
  content.replaceChildren(...nodes());
  if (fresh) content.scrollTop = scrolled.get(view.name + view.arg) || 0;
}

function showHome(data) {
  subtitle(summary(data.threads));
  draw(data, () => {
    const { threads, projects } = data;
    const ids = new Set(threads.map((t) => t.id));
    const leadOf = (t) => [t.parent, t.home].find((id) => ids.has(id));
    const names = new Map(projects.map((p) => [p.id, p.name]));
    const under = (id, depth) => threads.filter((t) => leadOf(t) === id).flatMap((t) => [[t, depth], ...under(t.id, depth + 1)]);
    const worker = ([t, depth], where) => agentRow(t, depth, t.title, [where && names.get(t.project), t.provider, labels[t.status]], t.status);

    const captains = el("section", "block");
    captains.append(heading("Captains"));
    const leads = threads.filter((t) => t.captain).sort((a, b) => b.captain.chief - a.captain.chief);
    for (const lead of leads) {
      const status = captainStatus(lead, threads);
      const card = el("div", "group");
      card.append(agentRow(lead, 0, lead.captain.name, [lead.captain.role, labels[status]], status), ...under(lead.id, 1).map((found) => worker(found, true)));
      captains.append(card);
    }
    if (!leads.length) captains.append(el("p", "empty", "No captains yet. Create one on your Mac."));

    const section = el("section", "block");
    section.append(heading("Projects", button("Add project", "small", () => go("add", 1))));
    for (const project of projects) {
      const card = el("div", "group");
      card.dataset.project = project.id;
      const head = el("div", "project");
      const start = button("New thread", "small", () => go("new=" + project.id));
      start.setAttribute("aria-label", "New thread in " + project.name);
      head.append(tile(project.name), el("h3", "", project.name), start);
      card.append(head);
      const roots = threads.filter((t) => !t.captain && t.project === project.id && !leadOf(t));
      for (const root of roots) card.append(...[[root, 0], ...under(root.id, 1)].map((found) => worker(found)));
      if (!roots.length) card.append(el("p", "hint", "No threads yet."));
      section.append(card);
    }
    if (!projects.length) section.append(el("p", "empty", "No projects yet. Add one to start an agent."));
    return [captains, section];
  });
  const card = [...content.querySelectorAll("[data-project]")].find((node) => node.dataset.project === reveal);
  if (card) content.scrollTop = card.offsetTop - content.offsetTop - 16;
  reveal = "";
}

async function submit(key, control, path, body, refused, done) {
  if (sending.has(key)) return;
  sending.add(key);
  const at = view;
  const label = control.textContent;
  control.disabled = true;
  control.textContent = "Working…";
  note("");
  try {
    const made = await api(path, body);
    done(made, view === at);
  } catch (error) {
    if (error === 401) signedOut();
    else if (view === at) note(refused[error] || "That did not go through. Try again.");
  }
  sending.delete(key);
  control.disabled = false;
  control.textContent = label;
  if (view !== at && view.name === at.name) {
    shown = "";
    poll();
  }
}

function showNew(data) {
  const project = data.projects.find((p) => p.id === view.arg);
  if (!project) return replace("");
  subtitle(project.name);
  draw([project, data.providers, data.provider], () => {
    if (!data.providers.length) return [el("p", "empty", "Every provider is turned off in Settings on your Mac.")];
    const key = "new " + project.id;
    const offered = data.providers.map((p) => p.id);
    let provider = [chosen.get(key), data.provider].find((id) => offered.includes(id)) || offered[0];

    const form = el("form", "panel");
    const agents = el("fieldset", "");
    const choices = el("div", "choices");
    const marks = data.providers.map((option) => {
      const choice = button("", "choice provider", () => {
        provider = option.id;
        chosen.set(key, provider);
        press();
      });
      choice.append(logo(option.id), option.label);
      choices.append(choice);
      return [choice, option.id];
    });
    const press = () => marks.forEach(([choice, id]) => choice.setAttribute("aria-pressed", id === provider));
    press();
    agents.append(el("legend", "", "Agent"), choices);

    const task = el("textarea", "");
    task.rows = 6;
    task.value = unsent.get(key) || "";
    task.addEventListener("input", () => {
      unsent.set(key, task.value);
      note("");
    });
    const field = el("label", "field");
    field.append(el("span", "", "What should it do?"), task);

    const start = el("button", "primary", "Start");
    start.disabled = sending.has(key);
    form.addEventListener("submit", (event) => {
      event.preventDefault();
      const text = task.value.trim();
      if (!text) return note("Type what the agent should do first.");
      if (tooLong(text)) return note("That message is too long to send from here.");
      submit(
        key,
        start,
        `/api/projects/${project.id}/threads`,
        { provider, text, id: draftId(key + provider, text) },
        { 400: LEO_ONLY, 404: "That project is no longer open on your Mac.", 409: OFF },
        (made, here) => {
          unsent.delete(key);
          draft = null;
          if (here) replace(made.thread ? "t=" + made.thread : "");
        },
      );
    });
    form.append(agents, field, start);
    return [form];
  });
}

function added(made, here) {
  reveal = made.project;
  if (!here) return;
  const steps = history.state?.add;
  if (steps) history.go(-steps);
  else replace("");
}

function showAdd(found) {
  subtitle(found.path ? "~/" + found.path : "Home folder");
  draw(found, () => {
    const nodes = [];
    const refused = {
      400: "Use a plain folder name, without slashes or a leading dot.",
      403: "That folder cannot be added from your phone.",
      404: "That folder no longer exists.",
      409: "Something with that name already exists there.",
    };
    if (found.add) {
      const open = button("Open this folder as a project", "primary", () => submit("add", open, "/api/projects", { path: found.path }, refused, added));
      nodes.push(open);
    }

    const list = el("section", "block");
    list.append(heading("Folders"));
    const card = el("div", "group");
    for (const name of found.folders) {
      const path = found.path ? found.path + "/" + name : name;
      const row = button("", "row folder", () => go("add=" + encodeURIComponent(path), (history.state?.add || 0) + 1));
      row.append(glyph(FOLDER), el("span", "name", name), glyph(CHEVRON));
      card.append(row);
    }
    if (!found.folders.length) card.append(el("p", "hint", "No folders in here."));
    list.append(card);
    if (found.more) list.append(el("p", "hint", "Only the first 500 folders are shown."));

    const key = "name " + found.path;
    const form = el("form", "panel");
    const name = el("input", "");
    name.value = unsent.get(key) || "";
    name.autocapitalize = "none";
    name.autocomplete = "off";
    name.addEventListener("input", () => {
      unsent.set(key, name.value);
      note("");
    });
    const field = el("label", "field");
    field.append(el("span", "", "New empty project in this folder"), name);
    const create = el("button", "", "Create project");
    form.addEventListener("submit", (event) => {
      event.preventDefault();
      const value = name.value.trim();
      if (!value) return note("Name the new project first.");
      submit("add", create, "/api/projects", { path: found.path, name: value }, refused, (made, here) => {
        unsent.delete(key);
        added(made, here);
      });
    });
    form.append(field, create);
    nodes.push(list, form);
    return nodes;
  });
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
    const child = button("", "child", () => go("t=" + item.thread));
    const agent = item.agent;
    child.append(agent ? mark(agent, agent.status) : blot(), el("span", "name", item.text));
    if (agent) child.append(el("span", "state", labels[agent.status] || agent.status));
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
  const thread = data.thread;
  byId("title").textContent = thread.captain?.name || thread.title;
  subtitle(`${thread.provider} · ${labels[thread.status] || thread.status}`);
  const face = JSON.stringify([current, thread.art, thread.engine, thread.status]);
  if (byId("agent").dataset.face !== face) {
    byId("agent").dataset.face = face;
    byId("agent").replaceChildren(mark(thread, thread.status));
  }
  byId("agent").hidden = false;
  workers = thread.workers;
  byId("stop").hidden = !thread.busy && !workers;
  byId("stop").disabled = sending.has("stop" + current);
  if (data.items) {
    items = data.items;
    rev = data.rev;
  }
  const key = current + JSON.stringify([items, thread.status, thread.queue, thread.crew]);
  if (key === shown) return;
  const atEnd = !shown || content.scrollHeight - content.scrollTop - content.clientHeight < 80;
  shown = key;
  const crew = new Map(thread.crew.map((agent) => [agent.id, agent]));
  const nodes = items.map((item) => cached(item.kind === "child" ? { ...item, agent: crew.get(item.thread) } : item));
  for (const text of thread.queue) nodes.push(el("div", "user queued", "Queued: " + text));
  if (thread.status === "Running") {
    const working = el("div", "working");
    working.append(blot(), "Working…");
    nodes.push(working);
  }
  if (!nodes.length) nodes.push(el("p", "empty", "No messages yet."));
  place(nodes);
  if (atEnd) content.scrollTop = content.scrollHeight;
}

const screens = { home: showHome, thread: showThread, new: showNew, add: showAdd };

function fetched(at) {
  if (at.name === "thread") return api(`/api/threads/${at.arg}?rev=${rev}`);
  if (at.name === "add") return api("/api/folders", { path: at.arg });
  return api("/api/threads");
}

async function poll() {
  clearTimeout(timer);
  const mine = ++round;
  const at = view;
  try {
    art ||= await api("/art.json");
    const data = await fetched(at);
    if (mine !== round) return;
    if (failures) note("");
    failures = 0;
    if (!held) {
      screens[at.name](data);
      if (at.name === "add") return;
    }
  } catch (error) {
    if (mine !== round) return;
    if (error === 401) return signedOut();
    if (at.name === "add" && (error === 403 || error === 404)) {
      content.replaceChildren();
      return note(error === 403 ? "That folder cannot be opened from your phone." : "That folder no longer exists.");
    }
    if (error === 404) return replace("");
    failures += 1;
    note("Cannot reach your Mac.");
  }
  if (mine === round) timer = setTimeout(poll, held ? 500 : failures < 10 ? 2000 : 30000);
}

function signedOut() {
  clearTimeout(timer);
  round += 1;
  content.replaceChildren();
  shown = "";
  composer.hidden = true;
  byId("stop").hidden = true;
  note("This link no longer works. On your Mac, open Settings, Phone, and choose Pair a phone.");
}

function parse(hash) {
  if (hash.get("t")) return { name: "thread", arg: encodeURIComponent(hash.get("t")) };
  if (hash.get("new")) return { name: "new", arg: hash.get("new") };
  if (hash.has("add")) return { name: "add", arg: hash.get("add") };
  return { name: "home", arg: "" };
}

function route() {
  const hash = new URLSearchParams(location.hash.slice(1));
  if (hash.get("token")) {
    token = hash.get("token");
    keep(token);
    history.replaceState(null, "", "/");
  }
  if (shown && view.name !== "thread") scrolled.set(view.name + view.arg, content.scrollTop);
  view = parse(new URLSearchParams(location.hash.slice(1)));
  current = view.name === "thread" ? view.arg : "";
  rev = "";
  shown = "";
  items = [];
  built.clear();
  failures = 0;
  content.replaceChildren(el("p", "empty", token ? "Loading…" : ""));
  message.value = unsent.get(current) || "";
  note(token ? "" : "This phone is not paired. On your Mac, open Settings, Phone, choose Pair a phone, then scan the code with this phone's camera.");
  byId("back").hidden = view.name === "home";
  byId("mark").style.display = view.name === "home" ? "" : "none";
  byId("agent").hidden = true;
  byId("agent").dataset.face = "";
  subtitle("");
  byId("stop").hidden = true;
  composer.hidden = !current;
  byId("title").textContent = { home: "Leo Code", thread: "", new: "New thread", add: "Add project" }[view.name];
  if (token) poll();
}

function go(hash, add) {
  history.pushState({ depth: (history.state?.depth || 0) + 1, add }, "", "#" + hash);
  route();
}

function replace(hash) {
  history.replaceState(history.state, "", hash ? "#" + hash : "/");
  route();
}

// A redraw under a finger or a held mouse button drops the tap.
window.addEventListener("pointerdown", () => (held = true), true);
for (const name of ["pointerup", "pointercancel", "blur"]) {
  window.addEventListener(name, () => setTimeout(() => (held = false)), name !== "blur");
}
byId("back").addEventListener("click", () => {
  if (history.state?.depth > 0) history.back();
  else replace("");
});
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
  if (tooLong(text)) return note("That message is too long to send from here.");
  const send = composer.querySelector("button");
  send.disabled = true;
  const sent = await act(thread, "messages", { text, id: draftId(thread, text) }, "send" + thread, { 400: LEO_ONLY, 409: OFF });
  send.disabled = false;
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
window.addEventListener("popstate", route);
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "visible" && token) {
    failures = 0;
    poll();
  }
});
route();
