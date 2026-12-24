"use strict";

const byId = (id) => document.getElementById(id);
const content = byId("content");
const composer = byId("composer");
const message = byId("message");
const picked = new Map();
const typed = new Map();
const opened = new Set();
const labels = { Idle: "Idle", Running: "Working", WaitingApproval: "Needs you", Stopping: "Stopping", Failed: "Failed", Cancelled: "Stopped" };

let token = localStorage.getItem("leo-token") || "";
let current = "";
let rev = "";
let shown = "";
let round = 0;
let failures = 0;
let timer = 0;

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

async function act(action, body, control) {
  if (control) control.disabled = true;
  try {
    await api(`/api/threads/${current}/${action}`, body);
    note("");
  } catch (error) {
    note(error === 409 ? "That was already answered." : "That did not go through. Try again.");
    if (control) control.disabled = false;
    return false;
  }
  rev = "";
  poll();
  return true;
}

function showList(threads) {
  const key = JSON.stringify(threads);
  if (key === shown) return;
  shown = key;
  content.replaceChildren();
  const projects = new Map();
  for (const thread of threads) {
    if (!projects.has(thread.project)) projects.set(thread.project, []);
    projects.get(thread.project).push(thread);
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
  if (item.waiting) {
    const row = el("div", "actions");
    const allow = button("Allow", "primary", () => act("approvals/" + item.id, { allow: true }, allow));
    const deny = button("Deny", "", () => act("approvals/" + item.id, { allow: false }, deny));
    row.append(allow, deny);
    card.append(row);
  } else {
    card.append(el("p", "meta", item.answer ? "Allowed" : "Denied"));
  }
  return card;
}

function questions(card, item) {
  if (!picked.has(item.id)) picked.set(item.id, item.questions.map(() => []));
  const chosen = picked.get(item.id);
  item.questions.forEach((question, index) => {
    card.append(el("strong", "", question.question));
    const choices = el("div", "choices");
    for (const [label, description] of question.options) {
      const choice = button(label, chosen[index].includes(label) ? "choice on" : "choice", () => {
        const on = chosen[index].includes(label);
        if (question.multi) chosen[index] = on ? chosen[index].filter((c) => c !== label) : [...chosen[index], label];
        else chosen[index] = on ? [] : [label];
        for (const other of choices.children) other.classList.toggle("on", chosen[index].includes(other.firstChild.textContent));
      });
      if (description) choice.append(el("small", "", description));
      choices.append(choice);
    }
    const own = el("input", "");
    own.placeholder = "Or type an answer";
    own.value = typed.get(item.id + index) || "";
    own.addEventListener("input", () => typed.set(item.id + index, own.value));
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
    else act("approvals/" + item.id, { answers }, send);
  });
  const skip = button("Skip", "", () => act("approvals/" + item.id, { allow: false }, skip));
  row.append(send, skip);
  card.append(row);
}

function entry(item) {
  if (item.kind === "approval") return approval(item);
  if (item.kind === "tool" && item.detail) {
    const fold = el("details", "tool");
    fold.open = opened.has(item.id);
    fold.addEventListener("toggle", () => (fold.open ? opened.add(item.id) : opened.delete(item.id)));
    fold.append(el("summary", "", item.text), el("pre", "", item.detail));
    return fold;
  }
  return el("div", item.kind, item.text);
}

function showThread(data) {
  byId("title").textContent = data.thread.title;
  byId("stop").hidden = !["Running", "WaitingApproval"].includes(data.thread.status);
  byId("stop").disabled = false;
  if (!data.items) return;
  const atEnd = shown !== current || window.innerHeight + window.scrollY >= document.body.scrollHeight - 80;
  const focused = document.activeElement && document.activeElement.tagName === "INPUT";
  if (focused) return;
  rev = data.rev;
  shown = current;
  content.replaceChildren(...data.items.map(entry));
  if (data.thread.status === "Running") content.append(el("div", "working", "Working…"));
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
    if (error === 401) return note("This link no longer works. Copy a new one from Leo Code, under Settings, Phone.");
    if (error === 404) {
      location.hash = "";
      return;
    }
    failures += 1;
    note("Cannot reach your Mac.");
    if (failures >= 10) return note("Disconnected. Reload to try again.");
  }
  timer = setTimeout(poll, 2000);
}

function route() {
  const hash = new URLSearchParams(location.hash.slice(1));
  if (hash.get("token")) {
    token = hash.get("token");
    localStorage.setItem("leo-token", token);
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

byId("back").addEventListener("click", () => (location.hash = ""));
byId("stop").addEventListener("click", () => act("stop", {}, byId("stop")));
composer.addEventListener("submit", async (event) => {
  event.preventDefault();
  const text = message.value.trim();
  const send = composer.querySelector("button");
  if (text && (await act("messages", { text }, send))) {
    message.value = "";
    send.disabled = false;
  }
});
window.addEventListener("hashchange", route);
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "visible" && token) {
    failures = 0;
    poll();
  }
});
route();
