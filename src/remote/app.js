"use strict";

const byId = (id) => document.getElementById(id);
const content = byId("content");
const composer = byId("composer");
const message = byId("message");
const attachInput = byId("attach-input");
const attachBtn = byId("attach-btn");
const sendBtn = byId("send-btn");
const modelChip = byId("model-chip");
const composerHint = byId("composer-hint");
const pendingEl = byId("pending-files");
const noteEl = byId("note");
const noteText = byId("note-text");
const noteClose = byId("note-close");
const pickerEl = byId("picker");
const pickerBackdrop = byId("picker-backdrop");
const pickerTabs = byId("picker-tabs");
const pickerSearch = byId("picker-search");
const pickerModels = byId("picker-models");
const pickerEfforts = byId("picker-efforts");
const skyEl = byId("sky");

const picked = new Map();
const typed = new Map();
const unfolded = new Set();
const sending = new Set();
const unsent = new Map();
const built = new Map();
const scrolled = new Map();
const pendingFiles = new Map();
const newChoices = new Map();
const projectIcons = new Map();
const seenItemIds = new Set();
const labels = { Idle: "Idle", Running: "Working", WaitingApproval: "Needs you", Stopping: "Stopping", Failed: "Failed", Cancelled: "Stopped" };
const SVG = "http://www.w3.org/2000/svg";
const FOLDER = "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z";
const CHEVRON = "M9 5l7 7-7 7";
const MAX_FILES = 4;
const MAX_FILE_BYTES = 5 * 1024 * 1024;
const darkMedia = window.matchMedia ? window.matchMedia("(prefers-color-scheme: dark)") : null;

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
let catalog = { providers: [], favorites: [], defaultProvider: "", defaultModel: "", defaultEffort: "" };
let projectsCache = [];
let activeThread = null;
let currentSky = "";
let skyScene = "";
let skyBlobUrl = "";
let pickerOpen = false;
let pickerTab = "";
let pickerQuery = "";
let catalogLoaded = false;
let seededThread = "";
let pendingSig = "";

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

function draftKey() {
  if (current) return current;
  if (view.name === "new") return "new:" + view.arg;
  return "";
}

function draftId(key, text, files) {
  const sig = text + "\0" + (files || []).join(",");
  if (!draft || draft.key !== key || draft.sig !== sig) {
    draft = { key, sig, id: Date.now().toString(36) + Math.random().toString(36).slice(2) };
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

function shape(tag, attributes) {
  const node = document.createElementNS(SVG, tag);
  for (const [name, value] of Object.entries(attributes)) node.setAttribute(name, value);
  return node;
}

function glyph(path) {
  const svg = shape("svg", { class: "glyph", viewBox: "0 0 24 24", "aria-hidden": "true" });
  svg.append(shape("path", { d: path }));
  return svg;
}

function loadingSkeleton() {
  const box = el("div", "loading-bars");
  box.setAttribute("aria-label", "Loading");
  box.append(el("div", "loading-bar"), el("div", "loading-bar short"), el("div", "loading-bar"));
  return box;
}

function stateCard(title, body, iconNode) {
  const card = el("div", "state-card");
  if (iconNode) card.append(iconNode);
  card.append(el("h3", "", title), el("p", "", body));
  return card;
}

function animateOnce(node, cls) {
  node.classList.add(cls);
  node.addEventListener("animationend", () => node.classList.remove(cls), { once: true });
}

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

function projectMark(project) {
  const cached = projectIcons.get(project.id);
  if (cached?.state === "ready" && cached.url) {
    const img = el("img", "project-icon");
    img.src = cached.url;
    img.alt = "";
    img.dataset.projectIcon = project.id;
    return img;
  }
  const fallback = tile(project.name);
  fallback.dataset.projectIcon = project.id;
  if (!cached) loadProjectIcon(project.id);
  return fallback;
}

async function loadProjectIcon(projectId) {
  projectIcons.set(projectId, { state: "loading", url: "" });
  try {
    const response = await fetch(`/api/projects/${encodeURIComponent(projectId)}/icon`, {
      headers: { Authorization: "Bearer " + token },
      signal: AbortSignal.timeout(10000),
    });
    if (response.status === 401) return signedOut();
    if (!response.ok) {
      projectIcons.set(projectId, { state: "missing", url: "" });
      return;
    }
    const blob = await response.blob();
    if (!token) return;
    const url = URL.createObjectURL(blob);
    projectIcons.set(projectId, { state: "ready", url });
    for (const node of document.querySelectorAll(`[data-project-icon="${CSS.escape(projectId)}"]`)) {
      if (node.tagName === "IMG") {
        node.src = url;
      } else {
        const img = el("img", "project-icon");
        img.src = url;
        img.alt = "";
        img.dataset.projectIcon = projectId;
        node.replaceWith(img);
      }
    }
  } catch {
    projectIcons.delete(projectId);
  }
}

async function syncSky(scene) {
  if (!scene || !token) return;
  skyScene = scene;
  const tone = darkMedia?.matches ? "dark" : "light";
  const key = `${scene}:${tone}`;
  if (key === currentSky) return;
  currentSky = key;
  try {
    const response = await fetch(`/api/sky/${encodeURIComponent(scene)}?tone=${tone}`, {
      headers: { Authorization: "Bearer " + token },
      signal: AbortSignal.timeout(10000),
    });
    if (response.status === 401) return signedOut();
    if (!response.ok || currentSky !== key) return;
    const blob = await response.blob();
    if (currentSky !== key || !token) return;
    const nextUrl = URL.createObjectURL(blob);
    if (skyBlobUrl) URL.revokeObjectURL(skyBlobUrl);
    skyBlobUrl = nextUrl;
    skyEl.src = nextUrl;
    skyEl.hidden = false;
  } catch {
    if (currentSky === key) currentSky = "";
  }
}

if (darkMedia?.addEventListener) {
  darkMedia.addEventListener("change", () => {
    if (skyScene && token) {
      currentSky = "";
      syncSky(skyScene);
    }
  });
}

function storeCatalog(data) {
  if (!Array.isArray(data.providers)) return;
  catalog = {
    providers: data.providers,
    favorites: Array.isArray(data.favorites) ? data.favorites : [],
    defaultProvider: data.defaultProvider || data.provider || "",
    defaultModel: data.defaultModel || "",
    defaultEffort: data.defaultEffort || "",
  };
  catalogLoaded = true;
  if (Array.isArray(data.projects)) projectsCache = data.projects;
}

function providerInfo(id) {
  return catalog.providers.find((p) => p.id === id) || null;
}

function allowedProviders() {
  if (activeThread?.walled) return catalog.providers.filter((p) => p.id !== "agy");
  return catalog.providers;
}

function defaultChoiceFor(projectId) {
  const saved = newChoices.get(projectId);
  if (saved && providerInfo(saved.provider)) return saved;
  const prov = providerInfo(catalog.defaultProvider) || catalog.providers[0];
  if (!prov) return { provider: "", model: "", effort: "" };
  const model = prov.models.some((m) => m.id === catalog.defaultModel)
    ? catalog.defaultModel
    : prov.defaultModel || prov.models[0]?.id || "default";
  const effort = prov.efforts.some((e) => e.id === catalog.defaultEffort)
    ? catalog.defaultEffort
    : prov.defaultEffort || (prov.efforts.some((e) => e.id === "high") ? "high" : prov.efforts[0]?.id || "");
  return { provider: prov.id, model, effort };
}

function currentChoice() {
  if (view.name === "new") return defaultChoiceFor(view.arg);
  if (activeThread) {
    return {
      provider: activeThread.engine,
      model: activeThread.model,
      effort: activeThread.effort || "",
      modelLabel: activeThread.modelLabel,
      effortLabel: activeThread.effortLabel,
    };
  }
  return { provider: "", model: "", effort: "" };
}

function labelForModel(providerId, modelId, fallback) {
  if (fallback) return fallback;
  const prov = providerInfo(providerId);
  const found = prov?.models.find((m) => m.id === modelId);
  if (found) return found.label;
  return modelId === "default" ? "Default" : modelId || (catalogLoaded ? "Model" : "Loading models");
}

function labelForEffort(providerId, effortId, fallback) {
  if (fallback) return fallback;
  const prov = providerInfo(providerId);
  const found = prov?.efforts.find((e) => e.id === effortId);
  if (found) return found.label;
  if (!effortId) return prov?.efforts.some((e) => e.id === "high") ? "High" : prov?.efforts[0]?.label || "";
  return effortId[0].toUpperCase() + effortId.slice(1);
}

function updateComposerControls() {
  const key = draftKey();
  const visible = Boolean(key);
  composer.hidden = !visible;
  if (!visible) return;
  const busy = Boolean(activeThread?.busy);
  const choice = currentChoice();
  const prov = providerInfo(choice.provider);
  const modelText = labelForModel(choice.provider, choice.model, choice.modelLabel);
  const effortText = labelForEffort(choice.provider, choice.effort, choice.effortLabel);
  modelChip.replaceChildren();
  if (choice.provider) modelChip.append(logo(choice.provider));
  modelChip.append(el("span", "chip-model", modelText));
  if (effortText && choice.provider) modelChip.append(el("span", "chip-effort", effortText));
  modelChip.append(el("span", "caret"));
  modelChip.disabled = (Boolean(current) && busy) || (!catalogLoaded && !choice.provider);
  modelChip.setAttribute("aria-label", `Model: ${prov?.short || choice.provider} ${modelText} ${effortText}`.trim());
  modelChip.setAttribute("aria-expanded", String(pickerOpen));
  const list = pendingFiles.get(key) || [];
  const uploading = list.some((f) => f.uploading);
  const isSending = sending.has("send" + key);
  composerHint.textContent = current && busy ? "Change model after this turn" : uploading ? "Uploading attachment…" : isSending ? "Sending…" : "";
  sendBtn.classList.toggle("is-sending", isSending);
  sendBtn.disabled = uploading || isSending;
  attachBtn.disabled = list.length >= MAX_FILES;
  renderPendingFiles(key);
}

function formatBytes(bytes) {
  if (bytes >= 1024 * 1024) return (bytes / (1024 * 1024)).toFixed(1) + " MB";
  if (bytes >= 1024) return Math.round(bytes / 1024) + " KB";
  return bytes + " B";
}

function renderPendingFiles(key) {
  const list = pendingFiles.get(key) || [];
  const sig = key + "\0" + list.map((f) => `${f.localId}:${f.uploading}:${f.name}:${f.size}:${f.image}`).join("|");
  if (sig === pendingSig) return;
  pendingSig = sig;
  pendingEl.hidden = !list.length;
  pendingEl.replaceChildren(
    ...list.map((file) => {
      const chip = el("div", `pending-chip ${file.image ? "is-image" : "is-file"}${file.uploading ? " uploading" : ""}`);
      if (file.image && file.previewUrl) {
        const img = el("img");
        img.src = file.previewUrl;
        img.alt = file.name;
        chip.append(img);
      } else {
        chip.append(el("span", "pending-name", file.name), el("span", "pending-size", file.uploading ? "Uploading" : formatBytes(file.size)));
      }
      const remove = button("×", "pending-remove", () => removePendingFile(key, file.localId));
      remove.setAttribute("aria-label", "Remove " + file.name);
      chip.append(remove);
      return chip;
    }),
  );
}

function removePendingFile(key, localId) {
  const list = pendingFiles.get(key) || [];
  const kept = [];
  for (const file of list) {
    if (file.localId === localId) {
      if (file.previewUrl) URL.revokeObjectURL(file.previewUrl);
    } else {
      kept.push(file);
    }
  }
  if (kept.length) pendingFiles.set(key, kept);
  else pendingFiles.delete(key);
  updateComposerControls();
}

function clearPendingFiles(key) {
  const list = pendingFiles.get(key) || [];
  for (const file of list) {
    if (file.previewUrl) URL.revokeObjectURL(file.previewUrl);
  }
  pendingFiles.delete(key);
}

async function uploadSelectedFiles(files) {
  const key = draftKey();
  if (!key || !files.length) return;
  const list = pendingFiles.get(key) || [];
  const room = MAX_FILES - list.length;
  if (room <= 0) {
    note(`You can attach up to ${MAX_FILES} files per message.`, "error");
    return;
  }
  const chosen = [...files].slice(0, room);
  if (files.length > room) note(`Only the first ${MAX_FILES} files were added.`);
  for (const file of chosen) {
    if (file.size === 0) {
      note(`${file.name || "That file"} is empty.`, "error");
      continue;
    }
    if (file.size > MAX_FILE_BYTES) {
      note(`${file.name || "That file"} is over 5 MB.`, "error");
      continue;
    }
    const localId = Date.now().toString(36) + Math.random().toString(36).slice(2);
    const isImage = file.type && file.type.startsWith("image/") && file.type !== "image/svg+xml";
    const entry = {
      localId,
      name: file.name || "attachment",
      size: file.size,
      image: Boolean(isImage),
      previewUrl: isImage ? URL.createObjectURL(file) : "",
      id: "",
      uploading: true,
    };
    list.push(entry);
    pendingFiles.set(key, list);
    updateComposerControls();
    try {
      const response = await fetch("/api/attachments", {
        method: "POST",
        headers: {
          Authorization: "Bearer " + token,
          "X-File-Name": encodeURIComponent(entry.name),
        },
        body: file,
        signal: AbortSignal.timeout(30000),
      });
      if (response.status === 401) return signedOut();
      if (!response.ok) throw response.status;
      const saved = await response.json();
      entry.id = saved.id;
      entry.name = saved.name || entry.name;
      entry.image = Boolean(saved.image);
      entry.uploading = false;
      note("");
    } catch (error) {
      removePendingFile(key, localId);
      if (error === 413) note(`${entry.name} is over 5 MB.`, "error");
      else if (error === 400) note(`${entry.name} is not a supported file type.`, "error");
      else note(`Could not upload ${entry.name}. Try again.`, "error");
      continue;
    }
    updateComposerControls();
  }
}

function resizeTextarea() {
  message.style.height = "auto";
  message.style.height = Math.max(44, Math.min(message.scrollHeight, 168)) + "px";
}

function closePicker(returnFocus) {
  if (!pickerOpen) return;
  pickerOpen = false;
  pickerEl.classList.remove("is-open");
  pickerBackdrop.classList.remove("is-open");
  pickerEl.setAttribute("aria-hidden", "true");
  pickerBackdrop.setAttribute("aria-hidden", "true");
  modelChip.setAttribute("aria-expanded", "false");
  if (returnFocus) modelChip.focus();
}

async function openPicker() {
  if (current && activeThread?.busy) return;
  if (token) {
    try {
      const data = await api("/api/threads");
      storeCatalog(data);
    } catch (error) {
      if (error === 401) return signedOut();
    }
  }
  const providers = allowedProviders();
  if (!providers.length) return note(OFF, "error");
  const choice = currentChoice();
  pickerQuery = "";
  pickerSearch.value = "";
  pickerTab = providers.some((p) => p.id === choice.provider) ? choice.provider : providers[0].id;
  pickerOpen = true;
  pickerEl.setAttribute("aria-hidden", "false");
  pickerBackdrop.setAttribute("aria-hidden", "false");
  pickerEl.classList.add("is-open");
  pickerBackdrop.classList.add("is-open");
  modelChip.setAttribute("aria-expanded", "true");
  renderPicker();
}

async function applyModelChoice(providerId, modelId, effortId) {
  const prov = providerInfo(providerId);
  if (!prov) return;
  const effort = prov.efforts.some((e) => e.id === effortId)
    ? effortId
    : prov.efforts.some((e) => e.id === "high")
      ? "high"
      : prov.efforts[0]?.id || "";
  if (view.name === "new") {
    newChoices.set(view.arg, { provider: providerId, model: modelId, effort });
    updateComposerControls();
    renderPicker();
    return;
  }
  if (!current) return;
  const body = { provider: providerId, model: modelId };
  if (effort) body.effort = effort;
  const done = await act(current, "model", body, "model" + current, {
    400: "That model or effort is not available.",
    403: "Global captains and their jobs cannot use Antigravity.",
    409: "Change the model after this turn finishes.",
  });
  if (done) {
    updateComposerControls();
    renderPicker();
  }
}

function renderPicker() {
  if (!pickerOpen) return;
  const providers = allowedProviders();
  const choice = currentChoice();
  const searching = pickerQuery.trim().length > 0;
  const query = pickerQuery.trim().toLowerCase();

  const tabs = [];
  if (catalog.favorites.length) {
    const fav = button("Favorites", "picker-tab", () => {
      pickerTab = "favorites";
      pickerQuery = "";
      pickerSearch.value = "";
      renderPicker();
    });
    fav.setAttribute("role", "tab");
    fav.setAttribute("aria-selected", String(!searching && pickerTab === "favorites"));
    tabs.push(fav);
  }
  for (const prov of providers) {
    const tab = button("", "picker-tab", () => {
      pickerTab = prov.id;
      pickerQuery = "";
      pickerSearch.value = "";
      renderPicker();
    });
    tab.setAttribute("role", "tab");
    tab.setAttribute("aria-selected", String(!searching && pickerTab === prov.id));
    tab.append(logo(prov.id), prov.short || prov.label);
    tabs.push(tab);
  }
  pickerTabs.replaceChildren(...tabs);

  const rows = [];
  for (const prov of providers) {
    const list = prov.models.length ? prov.models : prov.id === "codex" ? [{ id: "default", label: "Default" }] : [];
    for (const model of list) {
      const match = searching
        ? model.label.toLowerCase().includes(query) || (prov.short || "").toLowerCase().includes(query) || (prov.label || "").toLowerCase().includes(query)
        : pickerTab === "favorites"
          ? catalog.favorites.includes(model.id)
          : pickerTab === prov.id;
      if (!match) continue;
      rows.push({ prov, model });
    }
  }

  if (!rows.length) {
    const why = searching
      ? "No model matches."
      : pickerTab === "favorites"
        ? "Star a model on your Mac to keep it here."
        : "Loading models on your Mac.";
    pickerModels.replaceChildren(el("p", "hint", why));
  } else {
    pickerModels.replaceChildren(
      ...rows.map(({ prov, model }) => {
        const selected = choice.provider === prov.id && choice.model === model.id;
        const row = button("", "picker-model", () => applyModelChoice(prov.id, model.id, choice.effort));
        row.setAttribute("aria-pressed", String(selected));
        row.append(logo(prov.id), el("span", "picker-model-name", model.label));
        if (searching || pickerTab === "favorites") row.append(el("span", "picker-model-tag", prov.short || prov.id));
        return row;
      }),
    );
  }

  const activeProv = providerInfo(choice.provider) || providers.find((p) => p.id === pickerTab) || providers[0];
  if (!activeProv) {
    pickerEfforts.replaceChildren();
    return;
  }
  const activeEffort = choice.effort || activeProv.defaultEffort || (activeProv.efforts.some((e) => e.id === "high") ? "high" : "");
  const activeModel = choice.model || activeProv.defaultModel || activeProv.models[0]?.id || "default";
  pickerEfforts.replaceChildren(
    ...activeProv.efforts.map((effort) => {
      const selected = activeEffort === effort.id;
      const btn = button("", "picker-effort", async () => {
        await applyModelChoice(activeProv.id, activeModel, effort.id);
        closePicker(true);
      });
      btn.setAttribute("aria-pressed", String(selected));
      btn.append(el("span", "", effort.label));
      if (!selected && activeProv.defaultEffort === effort.id) btn.append(el("span", "picker-default", "Default"));
      return btn;
    }),
  );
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

function note(text, tone) {
  noteText.textContent = text;
  if (tone) noteEl.dataset.tone = tone;
  else delete noteEl.dataset.tone;
  noteEl.hidden = !text;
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
  updateComposerControls();
  shown = current;
  rev = "";
  let done = true;
  try {
    await api(`/api/threads/${thread}/${action}`, body);
    note("");
  } catch (error) {
    if (error === 401) signedOut();
    else {
      done = false;
      note(refused[error] || "That did not go through. Try again.", "error");
    }
  }
  sending.delete(key);
  built.delete(key);
  updateComposerControls();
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
  storeCatalog(data);
  if (data.background) syncSky(data.background);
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
    if (!leads.length) captains.append(el("p", "empty-box", "No captains yet. Create one on your Mac."));

    const section = el("section", "block");
    section.append(heading("Projects", button("Add project", "small", () => go("add", 1))));
    for (const project of projects) {
      const card = el("div", "group");
      card.dataset.project = project.id;
      const head = el("div", "project");
      const start = button("New thread", "small", () => go("new=" + project.id));
      start.setAttribute("aria-label", "New thread in " + project.name);
      head.append(projectMark(project), el("h3", "", project.name), start);
      card.append(head);
      const roots = threads.filter((t) => !t.captain && t.project === project.id && !leadOf(t));
      for (const root of roots) card.append(...[[root, 0], ...under(root.id, 1)].map((found) => worker(found)));
      if (!roots.length) card.append(el("p", "hint", "No threads yet."));
      section.append(card);
    }
    if (!projects.length) section.append(el("p", "empty-box", "No projects yet. Add one to start an agent."));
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
    else if (view === at) note(refused[error] || "That did not go through. Try again.", "error");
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
  storeCatalog(data);
  if (data.background) syncSky(data.background);
  const project = data.projects.find((p) => p.id === view.arg);
  if (!project) return replace("");
  activeThread = null;
  byId("title").textContent = "New thread";
  subtitle(project.name);
  byId("agent").replaceChildren(projectMark(project));
  byId("agent").hidden = false;
  updateComposerControls();
  draw([project.id, project.name, data.providers.length], () => {
    if (!data.providers.length) {
      return [stateCard("No providers available", "Turn on Claude Code, Codex, or Antigravity in Settings on your Mac.")];
    }
    return [stateCard(project.name, "Send a message or attach a file to start this thread.", projectMark(project))];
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
    name.placeholder = "project-name";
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
      if (!value) return note("Name the new project first.", "error");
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
    if (answers.some((a) => !a.length)) note("Answer every question first.", "error");
    else reply(item, { answers }, send);
  });
  const skip = button("Skip", "", () => reply(item, { allow: false }, skip));
  send.disabled = skip.disabled = sending.has(item.id);
  row.append(send, skip);
  card.append(row);
}

function toolSummary(run) {
  let read = 0, searched = 0, edited = 0, ran = 0, other = 0, failed = 0;
  for (const item of run) {
    const first = (item.text || "").split(" ")[0];
    if (first === "Read" || first === "NotebookRead") read += 1;
    else if (["Grep", "Glob", "Search", "ToolSearch", "WebSearch"].includes(first)) searched += 1;
    else if (["Write", "Edit", "MultiEdit", "NotebookEdit"].includes(first)) edited += 1;
    else if (first === "$" || first === "Bash") ran += 1;
    else other += 1;
    if (item.failed) failed += 1;
  }
  const s = (n) => (n === 1 ? "" : "s");
  const parts = [
    [read, `read ${read} file${s(read)}`],
    [searched, `searched ${searched}`],
    [edited, `edited ${edited}`],
    [ran, `ran ${ran} command${s(ran)}`],
    [other, `used ${other} other tool${s(other)}`],
    [failed, `${failed} failed`],
  ].filter(([n]) => n > 0).map(([, text]) => text);
  const line = parts.join(", ");
  return line ? line[0].toUpperCase() + line.slice(1) : "Ran tool";
}

function toolNode(item) {
  const firstLine = (item.text || "").split("\n")[0];
  if (item.detail || item.diff) {
    const fold = el("details", item.failed ? "tool-item failed" : "tool-item");
    const pre = el("pre", "", item.diff || item.detail);
    fold.open = unfolded.has(item.id);
    let wasOpen = fold.open;
    fold.addEventListener("toggle", () => {
      if (fold.open && !wasOpen) {
        unfolded.add(item.id);
        animateOnce(pre, "tool-opening");
      } else if (!fold.open) {
        unfolded.delete(item.id);
      }
      wasOpen = fold.open;
    });
    const head = el("summary");
    head.append(el("span", "tool-label", firstLine));
    fold.append(head, pre);
    return fold;
  }
  return el("div", item.failed ? "tool-line failed" : "tool-line", firstLine);
}

function toolGroup(run) {
  const groupKey = "group:" + run[0].id;
  const hasFailed = run.some((i) => i.failed);
  const fold = el("details", hasFailed ? "tool-group has-failed" : "tool-group");
  const list = el("div", "tool-list");
  for (const item of run) list.append(toolNode(item));
  fold.open = unfolded.has(groupKey);
  let wasOpen = fold.open;
  fold.addEventListener("toggle", () => {
    if (fold.open && !wasOpen) {
      unfolded.add(groupKey);
      animateOnce(list, "tool-opening");
    } else if (!fold.open) {
      unfolded.delete(groupKey);
    }
    wasOpen = fold.open;
  });
  fold.append(el("summary", "", toolSummary(run)), list);
  return fold;
}

function entry(item) {
  if (item.kind === "approval") return approval(item);
  if (item.kind === "tool") return toolNode(item);
  if (item.kind === "child") {
    const child = button("", "child", () => go("t=" + item.thread));
    const agent = item.agent;
    child.append(agent ? mark(agent, agent.status) : el("span", "status-dot"), el("span", "name", item.text));
    if (agent) child.append(el("span", "state", labels[agent.status] || agent.status));
    return child;
  }
  const pictures = item.attachments ? ` [${item.attachments} image${item.attachments > 1 ? "s" : ""}]` : "";
  if (item.kind === "assistant") return markdown(item.text + pictures);
  if (item.kind === "user") return userBubble(item);
  return el("div", item.kind, item.text + pictures);
}

// Attached files reach the agent as @paths; show each as a chip, not the path on the Mac.
function userBubble(item) {
  const files = [];
  const text = item.text
    .replace(/@(?:"[^"\n]*\/attachments\/[^"\n]*"|[^\s"]*\/attachments\/\S+)/g, (path) => {
      files.push(path.replace(/"$/, "").split(".").pop().toUpperCase() + " file");
      return "";
    })
    .trim();
  if (item.attachments) files.push(item.attachments + (item.attachments > 1 ? " images" : " image"));
  const bubble = el("div", "user");
  if (text) bubble.append(el("div", "", text));
  if (files.length) {
    const chips = el("div", "sent-files");
    chips.append(...files.map((name) => el("span", "sent-file", name)));
    bubble.append(chips);
  }
  return bubble;
}

function cached(key, value, make, animateNew) {
  const json = JSON.stringify(value);
  const old = built.get(key);
  if (old && old.json === json) return old.node;
  const node = make();
  if (!old && animateNew) animateOnce(node, "msg-enter");
  built.set(key, { json, node });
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
  activeThread = thread;
  if (data.background) syncSky(data.background);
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
  updateComposerControls();
  if (pickerOpen) renderPicker();
  if (data.items) {
    items = data.items;
    rev = data.rev;
  }
  const key = current + JSON.stringify([items, thread.status, thread.queue, thread.crew, thread.model, thread.effort]);
  if (key === shown) return;
  const isInitial = seededThread !== current;
  const atEnd = !shown || content.scrollHeight - content.scrollTop - content.clientHeight < 96;
  shown = key;
  const crew = new Map(thread.crew.map((agent) => [agent.id, agent]));
  const nodes = [];
  for (let i = 0; i < items.length; ) {
    if (items[i].kind === "tool") {
      let j = i;
      while (j < items.length && items[j].kind === "tool") j += 1;
      const run = items.slice(i, j);
      const groupId = "group:" + run[0].id;
      const isNew = !isInitial && !seenItemIds.has(groupId);
      seenItemIds.add(groupId);
      for (const step of run) seenItemIds.add(step.id);
      if (run.length >= 2) nodes.push(cached(groupId, run, () => toolGroup(run), isNew));
      else nodes.push(cached(run[0].id, run[0], () => toolNode(run[0]), isNew));
      i = j;
      continue;
    }
    const item = items[i];
    const isNew = !isInitial && !seenItemIds.has(item.id);
    seenItemIds.add(item.id);
    const enriched = item.kind === "child" ? { ...item, agent: crew.get(item.thread) } : item;
    nodes.push(cached(item.id, enriched, () => entry(enriched), isNew));
    i += 1;
  }
  seededThread = current;
  for (const text of thread.queue) nodes.push(el("div", "user queued", "Queued: " + text));
  if (thread.status === "Running") {
    const working = el("div", "working");
    working.append(el("span", "pulse"), "Working…");
    nodes.push(working);
  }
  if (!nodes.length) {
    nodes.push(stateCard("No messages yet", "Send a message or attach a file below."));
  }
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
    if (at.name === "thread" && !catalogLoaded) {
      api("/api/threads").then((list) => {
        if (list) {
          storeCatalog(list);
          updateComposerControls();
        }
      }).catch(() => {});
    }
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
      content.replaceChildren(
        stateCard(
          "Folder unavailable",
          error === 403 ? "That folder cannot be opened from your phone." : "That folder no longer exists.",
        ),
      );
      return;
    }
    if (error === 404) return replace("");
    failures += 1;
    note("Cannot reach your Mac. Retrying…", "error");
  }
  if (mine === round) timer = setTimeout(poll, held ? 500 : failures < 10 ? 2000 : 30000);
}

function revokeAllMedia() {
  if (skyBlobUrl) {
    URL.revokeObjectURL(skyBlobUrl);
    skyBlobUrl = "";
  }
  skyEl.removeAttribute("src");
  skyEl.hidden = true;
  currentSky = "";
  skyScene = "";
  for (const cached of projectIcons.values()) {
    if (cached.url) URL.revokeObjectURL(cached.url);
  }
  projectIcons.clear();
  for (const key of [...pendingFiles.keys()]) clearPendingFiles(key);
}

function signedOut() {
  clearTimeout(timer);
  round += 1;
  token = "";
  closePicker(false);
  revokeAllMedia();
  content.replaceChildren(
    stateCard(
      "Phone signed out",
      "This link no longer works. On your Mac, open Settings, Phone, and choose Pair a phone.",
    ),
  );
  shown = "";
  activeThread = null;
  composer.hidden = true;
  byId("stop").hidden = true;
  note("");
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
  closePicker(false);
  if (shown && view.name !== "thread") scrolled.set(view.name + view.arg, content.scrollTop);
  view = parse(new URLSearchParams(location.hash.slice(1)));
  current = view.name === "thread" ? view.arg : "";
  activeThread = null;
  seededThread = "";
  seenItemIds.clear();
  rev = "";
  shown = "";
  items = [];
  built.clear();
  failures = 0;
  content.classList.toggle("chat", view.name === "thread" || view.name === "new");
  content.classList.remove("screen-enter");
  void content.offsetWidth;
  content.classList.add("screen-enter");
  if (token) {
    content.replaceChildren(loadingSkeleton());
    note("");
  } else {
    content.replaceChildren(
      stateCard(
        "Pair this phone",
        "On your Mac, open Settings, Phone, choose Pair a phone, then scan the code with this phone's camera.",
      ),
    );
    note("");
  }
  const key = draftKey();
  message.value = unsent.get(key) || "";
  resizeTextarea();
  byId("back").hidden = view.name === "home";
  byId("mark").style.display = view.name === "home" ? "" : "none";
  byId("agent").hidden = true;
  byId("agent").dataset.face = "";
  subtitle("");
  byId("stop").hidden = true;
  byId("title").textContent = { home: "Leo Code", thread: "", new: "New thread", add: "Add project" }[view.name];
  if (view.name === "new") {
    const project = projectsCache.find((p) => p.id === view.arg);
    if (project) {
      subtitle(project.name);
      byId("agent").replaceChildren(projectMark(project));
      byId("agent").hidden = false;
    }
  }
  updateComposerControls();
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
window.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && pickerOpen) closePicker(true);
});
noteClose.addEventListener("click", () => note(""));
byId("back").addEventListener("click", () => {
  if (history.state?.depth > 0) history.back();
  else replace("");
});
byId("stop").addEventListener("click", () => {
  if (workers && !confirm(`Stop this agent and its ${workers} working agent${workers > 1 ? "s" : ""}?`)) return;
  byId("stop").disabled = true;
  act(current, "stop", {}, "stop" + current, {});
});
attachBtn.addEventListener("click", () => attachInput.click());
attachInput.addEventListener("change", () => {
  if (attachInput.files?.length) uploadSelectedFiles(attachInput.files);
  attachInput.value = "";
});
modelChip.addEventListener("click", () => (pickerOpen ? closePicker(true) : openPicker()));
byId("picker-close").addEventListener("click", () => closePicker(true));
pickerBackdrop.addEventListener("click", () => closePicker(true));
pickerSearch.addEventListener("input", () => {
  pickerQuery = pickerSearch.value;
  renderPicker();
});
composer.addEventListener("submit", async (event) => {
  event.preventDefault();
  const key = draftKey();
  if (!key) return;
  const text = message.value.trim();
  const files = pendingFiles.get(key) || [];
  if (files.some((f) => f.uploading)) return;
  const attachments = files.map((f) => f.id).filter(Boolean);
  if (!text && !attachments.length) return;
  if (tooLong(text)) return note("That message is too long to send from here.", "error");

  if (view.name === "new") {
    const projectId = view.arg;
    const choice = defaultChoiceFor(projectId);
    if (!choice.provider) return note(OFF, "error");
    const body = { provider: choice.provider, model: choice.model, text, id: draftId(key + choice.provider + choice.model, text, attachments) };
    if (choice.effort) body.effort = choice.effort;
    if (attachments.length) body.attachments = attachments;
    sending.add("send" + key);
    updateComposerControls();
    try {
      const made = await api(`/api/projects/${encodeURIComponent(projectId)}/threads`, body);
      draft = null;
      unsent.delete(key);
      clearPendingFiles(key);
      sending.delete("send" + key);
      if (view.name === "new" && view.arg === projectId) {
        message.value = "";
        resizeTextarea();
        replace(made.thread ? "t=" + made.thread : "");
      }
      return;
    } catch (error) {
      sending.delete("send" + key);
      updateComposerControls();
      if (error === 401) return signedOut();
      if (error === 404) return note("That project is no longer open on your Mac.", "error");
      if (error === 409) return note(OFF, "error");
      if (error === 413) return note("Attachments exceed the size limit.", "error");
      return note(error === 400 ? LEO_ONLY : "That did not go through. Try again.", "error");
    }
  }

  const thread = current;
  const body = { text, id: draftId(thread, text, attachments) };
  if (attachments.length) body.attachments = attachments;
  sendBtn.disabled = true;
  const sent = await act(thread, "messages", body, "send" + thread, { 400: LEO_ONLY, 409: OFF, 413: "Attachments exceed the size limit." });
  updateComposerControls();
  if (!sent) return;
  draft = null;
  clearPendingFiles(thread);
  const kept = current === thread ? message.value : unsent.get(thread) || "";
  if (kept.trim() === text) {
    unsent.delete(thread);
    if (current === thread) {
      message.value = "";
      resizeTextarea();
    }
  }
  updateComposerControls();
});
message.addEventListener("input", () => {
  const key = draftKey();
  if (key) unsent.set(key, message.value);
  if (!message.value) draft = null;
  resizeTextarea();
});
window.addEventListener("popstate", route);
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "visible" && token) {
    failures = 0;
    poll();
  }
});
route();
