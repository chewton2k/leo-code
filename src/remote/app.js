"use strict";

const byId = (id) => document.getElementById(id);
const content = byId("content");
const composer = byId("composer");
const message = byId("message");
const picked = new Map();
const typed = new Map();
const unfolded = new Set();
const sending = new Set();
const labels = { Idle: "Idle", Running: "Working", WaitingApproval: "Needs you", Stopping: "Stopping", Failed: "Failed", Cancelled: "Stopped" };

let token = stored();
let current = "";
let rev = "";
let shown = "";
let workers = 0;
let round = 0;
let failures = 0;
let timer = 0;
let draft = null;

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
  shown = "";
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
  shown = "";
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
  const ids = new Set(threads.map((t) => t.id));
  const under = (id) => threads.filter((t) => t.parent === id).flatMap((t) => [t, ...under(t.id)]);
  const projects = new Map();
  for (const thread of threads.filter((t) => !ids.has(t.parent))) {
    if (!projects.has(thread.project)) projects.set(thread.project, []);
    projects.get(thread.project).push(thread, ...under(thread.id));
  }
  if (!threads.length) content.append(el("p", "empty", "No agents yet. Start one on your Mac."));
  for (const [project, rows] of projects) {
    content.append(el("h2", "", project));
    for (const thread of rows) {
      const row = button("", "row " + thread.status + (thread.parent ? " worker" : ""), () => (location.hash = "t=" + thread.id));
      row.append(el("span", "name", thread.title), el("span", "meta", `${thread.provider} · ${labels[thread.status] || thread.status}`));
      content.append(row);
    }
  }
}

function approval(item) {
  const card = el("section", "card approval");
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
    own.dataset.key = item.id + index;
    own.placeholder = "Or type an answer";
    own.setAttribute("aria-label", question.question);
    own.value = typed.get(own.dataset.key) || "";
    own.addEventListener("input", () => typed.set(own.dataset.key, own.value));
    card.append(choices, own);
  });
  const row = el("div", "actions");
  const send = button("Send answer", "primary", () => {
    const answers = item.questions.map((question, index) => {
      const own = (typed.get(item.id + index) || "").trim();
      if (!own) return chosen[index];
      return question.multi ? [...chosen[index], own] : [own];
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
    return button(item.text, "child", () => (location.hash = "t=" + item.thread));
  }
  const pictures = item.attachments ? ` [${item.attachments} image${item.attachments > 1 ? "s" : ""}]` : "";
  return el("div", item.kind, item.text + pictures);
}

function showThread(data) {
  byId("title").textContent = data.thread.title;
  workers = data.thread.workers;
  byId("stop").hidden = !data.thread.busy && !workers;
  byId("stop").disabled = sending.has("stop" + current);
  if (!data.items) return;
  rev = data.rev;
  const key = current + JSON.stringify([data.items, data.thread.status]);
  if (key === shown) return;
  const atEnd = !shown.startsWith(current) || !shown || window.innerHeight + window.scrollY >= document.body.scrollHeight - 80;
  shown = key;
  const focused = document.activeElement;
  const field = focused && focused.dataset.key;
  const caret = field && focused.selectionStart;
  content.replaceChildren(...data.items.map(entry));
  if (data.thread.status === "Running") content.append(el("div", "working", "Working…"));
  const again = field && content.querySelector(`[data-key="${CSS.escape(field)}"]`);
  if (again) {
    again.focus({ preventScroll: true });
    again.setSelectionRange(caret, caret);
  }
  if (atEnd) window.scrollTo(0, document.body.scrollHeight);
}

async function poll() {
  clearTimeout(timer);
  const mine = ++round;
  try {
    const data = await api(current ? `/api/threads/${current}?rev=${rev}` : "/api/threads");
    if (mine !== round) return;
    if (current) showThread(data);
    else showList(data.threads);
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
  note("This link no longer works. Make a new one in Leo Code, under Settings, Phone.");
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
  failures = 0;
  content.replaceChildren();
  message.value = "";
  note(token ? "" : "Open the pairing link from Leo Code, under Settings, Phone.");
  byId("back").hidden = !current;
  byId("stop").hidden = true;
  composer.hidden = !current;
  byId("title").textContent = "Leo Code";
  if (token) poll();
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
  if (current === thread && message.value.trim() === text) message.value = "";
});
window.addEventListener("hashchange", route);
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "visible" && token) {
    failures = 0;
    poll();
  }
});
route();
