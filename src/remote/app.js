"use strict";

const byId = (id) => document.getElementById(id);
const headerEl = byId("header");
const content = byId("content");
const tabbar = byId("tabbar");
const tabIndicator = byId("tab-indicator");
const agentsDot = byId("agents-dot");
const composeFab = byId("compose-fab");
const headerActions = byId("header-actions");
const addProjectBtn = byId("add-project-btn");
const stopBtn = byId("stop");
const pillDivider = byId("pill-divider");
const chatNewBtn = byId("chat-new-btn");
const composer = byId("composer");
const composerBox = byId("composer-box");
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
const pickerRail = byId("picker-rail");
const pickerHeading = byId("picker-heading");
const pickerSearch = byId("picker-search");
const pickerModels = byId("picker-models");
const pickerOptions = byId("picker-options");
const pickerEffort = byId("picker-effort");
const projectSheet = byId("project-sheet");
const projectBackdrop = byId("project-backdrop");
const projectList = byId("project-list");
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
const pendingModelQueue = new Map();
const optimisticModels = new Map();

const STATUS_LABELS = {
  Idle: "Idle",
  Running: "Working",
  WaitingApproval: "Needs you",
  Stopping: "Stopping",
  Failed: "Failed",
  Cancelled: "Stopped",
};
const AGENT_GROUPS = [
  { key: "needs", heading: "Needs your attention", muted: false, icon: "warning" },
  { key: "working", heading: "Working", muted: false, icon: "working" },
  { key: "failed", heading: "Failed", muted: false, icon: "xcircle" },
  { key: "stopping", heading: "Stopping", muted: false, icon: "stopcircle" },
  { key: "finished", heading: "Finished", muted: true, icon: "checkcircle" },
  { key: "cancelled", heading: "Cancelled", muted: true, icon: "stop" },
  { key: "idle", heading: "Idle", muted: true, icon: "circle" },
];
const TAB_INDEX = { home: 0, agents: 1, usage: 2 };
const SVG = "http://www.w3.org/2000/svg";
const PATHS = {
  folder: ["M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"],
  folderPlus: ["M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z", "M12 10.5v5", "M9.5 13h5"],
  chevron: ["M9 5l7 7-7 7"],
  chevronDown: ["M6 9l6 6 6-6"],
  check: ["M5 12.5l4.5 4.5L19 7.5"],
  star: ["M12 2.8l2.8 5.7 6.3.9-4.55 4.4 1.07 6.26L12 17.1l-5.62 2.96 1.07-6.26L2.9 9.4l6.3-.9z"],
  wrench: ["M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z"],
  warning: ["M12 9v4", "M12 17h.01", "M10.3 3.9L1.8 18.2A2 2 0 0 0 3.5 21h17a2 2 0 0 0 1.7-2.8L13.7 3.9a2 2 0 0 0-3.4 0z"],
  working: ["M21 12a9 9 0 1 1-6.2-8.55"],
  xcircle: ["M15 9l-6 6", "M9 9l6 6"],
  stopcircle: ["M9 9h6v6H9z"],
  checkcircle: ["M8.5 12.5l2.5 2.5 4.5-5"],
  stop: ["M7 7h10v10H7z"],
  refresh: ["M21 12a9 9 0 1 1-2.64-6.36", "M21 3v6h-6"],
  gauge: ["M12 14l4-4", "M3.34 19a10 10 0 1 1 17.32 0"],
  cube: ["M12 3l8 4.5v9L12 21l-8-4.5v-9L12 3z", "M12 12l8-4.5", "M12 12v9", "M12 12L4 7.5"],
};
const MAX_FILES = 4;
const MAX_FILE_BYTES = 5 * 1024 * 1024;
const MAX_TOTAL_BYTES = 10 * 1024 * 1024;
const LOW_PLAN_PERCENT = 10;
const LEO_ONLY = "Commands starting with /leo: only work on your Mac.";
const OFF = "That provider is turned off in Settings on your Mac.";
const WALLED_FILE = "Walled threads cannot read non-image attachments.";
const darkMedia = window.matchMedia ? window.matchMedia("(prefers-color-scheme: dark)") : null;
const measureCanvas = document.createElement("canvas");
const measureCtx = measureCanvas.getContext("2d");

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
let projectSheetOpen = false;
let pickerTab = "";
let pickerQuery = "";
let catalogLoaded = false;
let seededThread = "";
let pendingSig = "";
let usageCache = null;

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

function icon(name, cls) {
  const svg = shape("svg", { class: cls || "glyph", viewBox: "0 0 24 24", "aria-hidden": "true" });
  if (name === "xcircle" || name === "stopcircle" || name === "checkcircle" || name === "circle") {
    svg.append(shape("circle", { cx: 12, cy: 12, r: 9 }));
  }
  for (const d of PATHS[name] || []) svg.append(shape("path", { d }));
  return svg;
}

function loadingSkeleton() {
  const box = el("div", "loading-bars");
  box.setAttribute("aria-label", "Loading");
  box.append(el("div", "loading-bar"), el("div", "loading-bar short"), el("div", "loading-bar"));
  return box;
}

function stateCard(title, body, iconNode, extra) {
  const card = el("div", "state-card");
  if (iconNode) card.append(iconNode);
  card.append(el("h3", "", title), el("p", "", body));
  if (extra) card.append(extra);
  return card;
}

function stateIcon(name) {
  const wrap = el("div", "state-icon");
  wrap.append(icon(name, ""));
  return wrap;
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

const providerDisplayName = (prov) => (prov?.id === "agy" ? "Antigravity" : prov?.short || prov?.label || prov?.id || "");

function mark(thread, status, group) {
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
  if (group) dot.dataset.group = group;
  else dot.dataset.status = status;
  node.append(dot);
  return node;
}

function subtitle(text) {
  byId("subtitle").textContent = text;
  content.classList.toggle("has-subtitle", Boolean(text) && isTabView(view.name));
}

function isTabView(name) {
  return name === "home" || name === "agents" || name === "usage";
}

function summary(threads) {
  const running = threads.filter((t) => t.status === "Running" || t.group === "working").length;
  const waiting = threads.filter((t) => t.status === "WaitingApproval" || t.group === "needs").length;
  const line = running ? `${running} agent${running > 1 ? "s" : ""} working` : "Nothing running";
  return waiting ? `${line} · ${waiting} need${waiting > 1 ? "" : "s"} you` : line;
}

function syncAgentsDot(threads) {
  const active = threads.some((t) => t.status === "Running" || t.status === "WaitingApproval" || t.group === "working" || t.group === "needs");
  agentsDot.hidden = !active;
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
  const opt = current && optimisticModels.get(current);
  if (opt) return opt;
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

function shouldExpandComposer() {
  const key = draftKey();
  const list = key ? pendingFiles.get(key) || [] : [];
  if (list.length > 0) return true;
  const text = message.value;
  if (!text) return false;
  if (text.includes("\n")) return true;
  const boxWidth = composerBox.clientWidth || Math.min(window.innerWidth - 24, 656);
  const avail = Math.max(80, boxWidth - 166);
  if (measureCtx) {
    const cs = getComputedStyle(message);
    measureCtx.font = `${cs.fontWeight} ${cs.fontSize} ${cs.fontFamily}`;
    return measureCtx.measureText(text).width > avail;
  }
  return text.length > Math.floor(avail / 9);
}

function syncComposerLayout() {
  const expanded = shouldExpandComposer();
  composerBox.classList.toggle("is-expanded", expanded);
  composerBox.classList.toggle("is-pill", !expanded);
  if (expanded) {
    message.style.height = "auto";
    message.style.height = Math.max(44, Math.min(message.scrollHeight, 168)) + "px";
  } else {
    message.style.height = "";
  }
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
  const hint = current && busy ? "Change model after this turn" : uploading ? "Uploading attachment…" : isSending ? "Sending…" : "";
  composerHint.textContent = hint;
  composerHint.hidden = !hint;
  sendBtn.classList.toggle("is-sending", isSending);
  sendBtn.disabled = uploading || isSending;
  attachBtn.disabled = list.length >= MAX_FILES;
  renderPendingFiles(key);
  syncComposerLayout();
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

function clearSentFiles(key, sentLocalIds) {
  const list = pendingFiles.get(key) || [];
  const kept = [];
  for (const file of list) {
    if (sentLocalIds.has(file.localId)) {
      if (file.previewUrl) URL.revokeObjectURL(file.previewUrl);
    } else {
      kept.push(file);
    }
  }
  if (kept.length) pendingFiles.set(key, kept);
  else pendingFiles.delete(key);
}

function clearAllPendingFiles(key) {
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
  let totalBytes = list.reduce((sum, f) => sum + (f.size || 0), 0);
  const walled = Boolean(current && activeThread?.walled);
  for (const file of chosen) {
    const isImage = Boolean(file.type && file.type.startsWith("image/") && file.type !== "image/svg+xml");
    if (walled && !isImage) {
      note(WALLED_FILE, "error");
      continue;
    }
    if (file.size === 0) {
      note(`${file.name || "That file"} is empty.`, "error");
      continue;
    }
    if (file.size > MAX_FILE_BYTES) {
      note(`${file.name || "That file"} is over 5 MB.`, "error");
      continue;
    }
    if (totalBytes + file.size > MAX_TOTAL_BYTES) {
      note("Attachments cannot exceed 10 MB per message.", "error");
      continue;
    }
    totalBytes += file.size;
    const localId = Date.now().toString(36) + Math.random().toString(36).slice(2);
    const entry = {
      localId,
      name: file.name || "attachment",
      size: file.size,
      image: isImage,
      previewUrl: isImage ? URL.createObjectURL(file) : "",
      id: "",
      uploading: true,
    };
    list.push(entry);
    pendingFiles.set(key, list);
    updateComposerControls();
    try {
      const headers = {
        Authorization: "Bearer " + token,
        "X-File-Name": encodeURIComponent(entry.name),
      };
      if (current) headers["X-Thread-Id"] = current;
      const response = await fetch("/api/attachments", {
        method: "POST",
        headers,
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
    } catch (error) {
      totalBytes -= file.size;
      removePendingFile(key, localId);
      if (error === 413) note(`${entry.name} is over 5 MB.`, "error");
      else if (error === 403) note(WALLED_FILE, "error");
      else if (error === 400) note(`${entry.name} is not a supported file type.`, "error");
      else note(`Could not upload ${entry.name}. Try again.`, "error");
      continue;
    }
    updateComposerControls();
  }
}

function closePicker(returnFocus) {
  if (!pickerOpen) return;
  pickerOpen = false;
  pickerEl.style.transform = "";
  pickerEl.classList.remove("is-open", "is-dragging");
  pickerBackdrop.classList.remove("is-open");
  pickerEl.setAttribute("aria-hidden", "true");
  pickerBackdrop.setAttribute("aria-hidden", "true");
  modelChip.setAttribute("aria-expanded", "false");
  if (returnFocus) modelChip.focus();
}

function closeProjectSheet() {
  if (!projectSheetOpen) return;
  projectSheetOpen = false;
  projectSheet.style.transform = "";
  projectSheet.classList.remove("is-open", "is-dragging");
  projectBackdrop.classList.remove("is-open");
  projectSheet.setAttribute("aria-hidden", "true");
  projectBackdrop.setAttribute("aria-hidden", "true");
}

function openProjectSheet() {
  if (!projectsCache.length) return go("add", 1);
  if (projectsCache.length === 1) return go("new=" + projectsCache[0].id);
  const card = el("div", "group");
  for (const project of projectsCache) {
    const row = button("", "row chooser-row", () => {
      closeProjectSheet();
      go("new=" + project.id);
    });
    row.append(projectMark(project), el("span", "name", project.name), icon("chevron", "row-chevron"));
    card.append(row);
  }
  const addRow = button("", "row chooser-row", () => {
    closeProjectSheet();
    go("add", 1);
  });
  addRow.append(icon("folderPlus", "glyph"), el("span", "name", "Add project"), icon("chevron", "row-chevron"));
  card.append(addRow);
  projectList.replaceChildren(card);
  projectSheetOpen = true;
  projectSheet.setAttribute("aria-hidden", "false");
  projectBackdrop.setAttribute("aria-hidden", "false");
  projectSheet.classList.add("is-open");
  projectBackdrop.classList.add("is-open");
}

function bindSheetDrag(sheetEl, closeFn) {
  const grab = sheetEl.querySelector(".sheet-grab");
  if (!grab) return;
  let startY = 0;
  let delta = 0;
  let dragging = false;
  grab.addEventListener("pointerdown", (e) => {
    startY = e.clientY;
    delta = 0;
    dragging = true;
    sheetEl.classList.add("is-dragging");
    grab.setPointerCapture(e.pointerId);
  });
  grab.addEventListener("pointermove", (e) => {
    if (!dragging) return;
    delta = Math.max(0, e.clientY - startY);
    sheetEl.style.transform = `translateY(${delta}px)`;
  });
  const end = () => {
    if (!dragging) return;
    dragging = false;
    sheetEl.classList.remove("is-dragging");
    sheetEl.style.transform = "";
    if (delta > 84) closeFn();
  };
  grab.addEventListener("pointerup", end);
  grab.addEventListener("pointercancel", end);
}

bindSheetDrag(pickerEl, () => closePicker(true));
bindSheetDrag(projectSheet, closeProjectSheet);

async function openPicker() {
  if (current && activeThread?.busy) return;
  if (token && !catalogLoaded) {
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
  if (token) {
    api("/api/threads").then((data) => {
      if (data) {
        storeCatalog(data);
        if (pickerOpen) renderPicker();
      }
    }).catch(() => {});
  }
}

async function flushModelQueue(threadId) {
  const key = "model" + threadId;
  if (sending.has(key)) return;
  const next = pendingModelQueue.get(threadId);
  if (!next) return;
  pendingModelQueue.delete(threadId);
  const body = { provider: next.provider, model: next.model };
  if (next.effort) body.effort = next.effort;
  const done = await act(threadId, "model", body, key, {
    400: "That model or effort is not available.",
    403: "Global captains and their jobs cannot use Antigravity.",
    409: "Change the model after this turn finishes.",
  });
  if (pendingModelQueue.has(threadId)) {
    flushModelQueue(threadId);
    return;
  }
  optimisticModels.delete(threadId);
  if (!done && current === threadId) {
    updateComposerControls();
    if (pickerOpen) renderPicker();
  }
}

function applyModelChoice(providerId, modelId, effortId) {
  const prov = providerInfo(providerId);
  if (!prov) return;
  const effort = prov.efforts.some((e) => e.id === effortId)
    ? effortId
    : prov.defaultEffort && prov.efforts.some((e) => e.id === prov.defaultEffort)
      ? prov.defaultEffort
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
  const threadId = current;
  optimisticModels.set(threadId, { provider: providerId, model: modelId, effort });
  pendingModelQueue.set(threadId, { provider: providerId, model: modelId, effort });
  updateComposerControls();
  renderPicker();
  flushModelQueue(threadId);
}

async function toggleFavorite(prov, model) {
  const isFav = catalog.favorites.includes(model.id);
  const nextFav = !isFav;
  const prev = [...catalog.favorites];
  catalog.favorites = nextFav
    ? (catalog.favorites.includes(model.id) ? catalog.favorites : [...catalog.favorites, model.id])
    : catalog.favorites.filter((id) => id !== model.id);
  renderPicker();
  try {
    const out = await api("/api/favorites", { provider: prov.id, model: model.id, favorite: nextFav });
    if (Array.isArray(out?.favorites)) catalog.favorites = out.favorites;
  } catch (error) {
    catalog.favorites = prev;
    if (error === 401) return signedOut();
    note("Could not update favorites. Try again.", "error");
  }
  if (pickerOpen) renderPicker();
}

function renderPicker() {
  if (!pickerOpen) return;
  const providers = allowedProviders();
  const choice = currentChoice();
  const searching = pickerQuery.trim().length > 0;
  const query = pickerQuery.trim().toLowerCase();

  const railButtons = [];
  const favBtn = button("", "rail-btn fav-rail", () => {
    pickerTab = "favorites";
    pickerQuery = "";
    pickerSearch.value = "";
    renderPicker();
  });
  favBtn.setAttribute("role", "tab");
  favBtn.setAttribute("aria-label", "Favorites");
  favBtn.setAttribute("aria-selected", String(!searching && pickerTab === "favorites"));
  favBtn.append(icon("star", ""));
  railButtons.push(favBtn);

  for (const prov of providers) {
    const tab = button("", "rail-btn", () => {
      pickerTab = prov.id;
      pickerQuery = "";
      pickerSearch.value = "";
      renderPicker();
    });
    tab.setAttribute("role", "tab");
    tab.setAttribute("aria-label", prov.label || prov.short || prov.id);
    tab.setAttribute("aria-selected", String(!searching && pickerTab === prov.id));
    tab.append(logo(prov.id));
    railButtons.push(tab);
  }
  pickerRail.replaceChildren(...railButtons);

  pickerHeading.replaceChildren();
  if (searching) {
    pickerHeading.append(el("span", "", "Results"));
  } else if (pickerTab === "favorites") {
    pickerHeading.append(icon("star", ""), el("span", "", "Favorites"));
  } else {
    const headingProv = providerInfo(pickerTab) || providers[0];
    if (headingProv) {
      pickerHeading.append(logo(headingProv.id), el("span", "", providerDisplayName(headingProv)));
    }
  }

  const rows = [];
  for (const prov of providers) {
    const list = prov.models.length ? prov.models : prov.id === "codex" ? [{ id: "default", label: "Default" }] : [];
    for (const model of list) {
      const match = searching
        ? model.label.toLowerCase().includes(query) || model.id.toLowerCase().includes(query) || (prov.short || "").toLowerCase().includes(query) || (prov.label || "").toLowerCase().includes(query)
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
        ? "Tap the star on a model to keep it here."
        : "Loading models on your Mac.";
    pickerModels.replaceChildren(el("p", "hint", why));
  } else {
    pickerModels.replaceChildren(
      ...rows.map(({ prov, model }) => {
        const selected = choice.provider === prov.id && choice.model === model.id;
        const fav = catalog.favorites.includes(model.id);
        const wrap = el("div", selected ? "picker-model-row is-selected" : "picker-model-row");
        const pick = button("", "picker-model-pick", () => applyModelChoice(prov.id, model.id, choice.effort));
        pick.setAttribute("aria-pressed", String(selected));
        if (searching || pickerTab === "favorites") pick.append(logo(prov.id));
        pick.append(el("span", "picker-model-name", model.label));
        if (prov.defaultModel === model.id) pick.append(el("span", "picker-badge", "Default"));
        if (selected) pick.append(icon("check", "picker-check"));
        const star = button("", "picker-star", (e) => {
          e.stopPropagation();
          toggleFavorite(prov, model);
        });
        star.setAttribute("aria-pressed", String(fav));
        star.setAttribute("aria-label", fav ? `Remove ${model.label} from favorites` : `Add ${model.label} to favorites`);
        star.append(icon("star", ""));
        wrap.append(pick, star);
        return wrap;
      }),
    );
  }

  const activeProv = providerInfo(choice.provider) || providers.find((p) => p.id === pickerTab) || providers[0];
  if (!activeProv || !activeProv.efforts?.length) {
    pickerOptions.hidden = true;
    pickerEffort.replaceChildren();
    return;
  }
  pickerOptions.hidden = false;
  const activeEffort = activeProv.efforts.some((e) => e.id === choice.effort)
    ? choice.effort
    : activeProv.defaultEffort && activeProv.efforts.some((e) => e.id === activeProv.defaultEffort)
      ? activeProv.defaultEffort
      : activeProv.efforts.some((e) => e.id === "high")
        ? "high"
        : activeProv.efforts[0]?.id || "";
  pickerEffort.replaceChildren(
    ...activeProv.efforts.map((effort) => {
      const opt = el("option", "", effort.label);
      opt.value = effort.id;
      opt.selected = activeEffort === effort.id;
      return opt;
    }),
  );
  pickerEffort.value = activeEffort;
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

function sectionLabel(text, opts) {
  const wrap = el("div", "section-label");
  if (opts?.group) wrap.dataset.group = opts.group;
  const left = el("span", "section-label-left");
  if (opts?.iconName) left.append(icon(opts.iconName, "section-icon"));
  left.append(el("span", "", text));
  if (opts?.count !== undefined) left.append(el("span", "section-count", String(opts.count)));
  wrap.append(left);
  if (opts?.right) wrap.append(opts.right);
  return wrap;
}

function agentRow(thread, depth, name, meta, status, opts) {
  const cls = ["row"];
  if (depth > 0) cls.push("depth" + Math.min(depth, 2));
  if (opts?.muted) cls.push("is-muted");
  const node = button("", cls.join(" "), () => go("t=" + thread.id));
  node.dataset.status = status;
  if (opts?.group) node.dataset.group = opts.group;
  const label = el("span", "label");
  label.append(el("span", "name", name));
  const metaLine = meta.filter(Boolean).join(" · ");
  if (metaLine) label.append(el("span", "meta meta-clip", metaLine));
  if (opts?.activity) label.append(el("span", "activity-line", opts.activity));
  node.append(mark(thread, status, opts?.group), label);
  const trailing = el("span", "row-trailing");
  if (opts?.trailing) trailing.append(el("span", "row-status", opts.trailing));
  trailing.append(icon("chevron", "row-chevron"));
  node.append(trailing);
  return node;
}

function captainStatus(lead, threads) {
  const crew = [lead, ...threads.filter((t) => t.parent === lead.id || t.home === lead.id)];
  if (crew.some((t) => t.status === "WaitingApproval")) return "WaitingApproval";
  if (crew.some((t) => t.status === "Running" || t.status === "Stopping")) return "Running";
  return lead.status === "Failed" ? "Failed" : "Idle";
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
  syncAgentsDot(data.threads);
  if (data.background) syncSky(data.background);
  subtitle(summary(data.threads));
  draw(data, () => {
    const { threads, projects } = data;
    const ids = new Set(threads.map((t) => t.id));
    const leadOf = (t) => [t.parent, t.home].find((id) => ids.has(id));
    const names = new Map(projects.map((p) => [p.id, p.name]));
    const under = (id, depth) => threads.filter((t) => leadOf(t) === id).flatMap((t) => [[t, depth], ...under(t.id, depth + 1)]);
    const worker = ([t, depth], where) =>
      agentRow(t, depth, t.title, [where && names.get(t.project), t.provider, t.statusLabel || STATUS_LABELS[t.status]], t.status);

    const captains = el("section", "block");
    captains.append(sectionLabel("Captains"));
    const leads = threads.filter((t) => t.captain).sort((a, b) => b.captain.chief - a.captain.chief);
    if (leads.length) {
      for (const lead of leads) {
        const status = captainStatus(lead, threads);
        const card = el("div", "group");
        card.append(
          agentRow(lead, 0, lead.captain.name, [lead.captain.role, STATUS_LABELS[status]], status),
          ...under(lead.id, 1).map((found) => worker(found, true)),
        );
        captains.append(card);
      }
    } else {
      const card = el("div", "group");
      card.append(el("div", "quiet-row", "No captains yet. Create one on your Mac."));
      captains.append(card);
    }

    const section = el("section", "block");
    section.append(sectionLabel("Projects"));
    if (!projects.length) {
      const card = el("div", "group");
      card.append(el("p", "hint", "No projects yet. Tap Add project to start an agent."));
      section.append(card);
    }
    for (const project of projects) {
      const card = el("div", "group");
      card.dataset.project = project.id;
      const head = el("div", "project");
      const roots = threads.filter((t) => !t.captain && t.project === project.id && !leadOf(t));
      const start = button("", "project-add", () => go("new=" + project.id));
      start.setAttribute("aria-label", "New thread in " + project.name);
      start.append(shape("svg", { viewBox: "0 0 24 24", "aria-hidden": "true" }));
      start.lastChild.append(shape("path", { d: "M12 5v14M5 12h14" }));
      head.append(projectMark(project), el("h3", "", project.name));
      if (roots.length) head.append(el("span", "project-count", String(roots.length)));
      head.append(start);
      card.append(head);
      for (const root of roots) {
        card.append(...[[root, 0], ...under(root.id, 1)].map((found) => worker(found)));
      }
      if (!roots.length) card.append(el("p", "hint", "No threads yet."));
      section.append(card);
    }
    return [captains, section];
  });
  const card = [...content.querySelectorAll("[data-project]")].find((node) => node.dataset.project === reveal);
  if (card) content.scrollTop = Math.max(0, card.offsetTop - 108);
  reveal = "";
}

function showAgents(data) {
  storeCatalog(data);
  syncAgentsDot(data.threads);
  if (data.background) syncSky(data.background);
  const { threads, projects } = data;
  const active = threads.filter((t) => t.group === "needs" || t.group === "working").length;
  subtitle(threads.length ? (active ? `${active} active · ${threads.length} total` : `${threads.length} total · all quiet`) : "All quiet");
  draw(data, () => {
    if (!threads.length) {
      return [stateCard("Quiet desk right now", "Agent activity across your projects will appear here.", stateIcon("cube"))];
    }
    const names = new Map(projects.map((p) => [p.id, p.name]));
    const blocks = [];
    for (const def of AGENT_GROUPS) {
      const rows = threads
        .filter((t) => (t.group || "idle") === def.key)
        .sort((a, b) => (b.lastActive || 0) - (a.lastActive || 0));
      if (!rows.length) continue;
      const section = el("section", "block");
      section.append(sectionLabel(def.heading, { group: def.key, iconName: def.icon, count: rows.length }));
      const card = el("div", "group");
      for (const t of rows) {
        const meta = [names.get(t.project), t.provider];
        if (t.stepsTotal) meta.push(`${t.stepsDone || 0}/${t.stepsTotal} steps`);
        if (t.queueCount) meta.push(`${t.queueCount} queued`);
        if (t.contextPercent) meta.push(`${t.contextPercent}% context`);
        card.append(
          agentRow(t, 0, t.captain?.name || t.title, meta, t.status, {
            group: def.key,
            muted: def.muted,
            activity: t.activity || "",
            trailing: t.statusLabel || STATUS_LABELS[t.status] || "",
          }),
        );
      }
      section.append(card);
      blocks.push(section);
    }
    return blocks;
  });
}

function formatDuration(secs) {
  const s = Math.max(0, Math.round(secs));
  if (s < 60) return "soon";
  const d = Math.floor(s / 86400);
  const h = Math.floor((s % 86400) / 3600);
  const m = Math.floor((s % 3600) / 60);
  if (d > 0) return h > 0 ? `${d}d ${h}h` : `${d}d`;
  if (h > 0) return m > 0 ? `${h}h ${m}m` : `${h}h`;
  return `${m}m`;
}

function paceText(remaining, paceLeft) {
  if (paceLeft === null || paceLeft === undefined) return "";
  const diff = remaining - paceLeft;
  if (diff < -4) return "Ahead of pace";
  if (diff > 4) return "Under pace";
  return "On pace";
}

function showUsage(data) {
  usageCache = data;
  const providers = Array.isArray(data?.providers) ? data.providers : [];
  const hasAny = providers.some((p) => Array.isArray(p.limits) && p.limits.length > 0);
  const now = typeof data?.now === "number" ? data.now : Math.floor(Date.now() / 1000);
  subtitle("Plan limits");
  draw(data, () => {
    if (!hasAny) {
      const pills = providers.length ? el("div", "provider-pills") : null;
      if (pills) {
        for (const p of providers) {
          const pill = el("span", "provider-pill");
          pill.append(logo(p.id), el("span", "", providerDisplayName(p)));
          pills.append(pill);
        }
      }
      const copy = providers.length
        ? "Plan limits appear here after Claude, Codex, or Antigravity runs on your Mac."
        : "Enable a provider in Settings on your Mac to see its plan limits.";
      return [stateCard("No limit data yet", copy, stateIcon("gauge"), pills)];
    }
    return providers.map((prov) => {
      const card = el("section", "usage-card");
      const head = el("div", "usage-head");
      head.append(logo(prov.id), el("h3", "", providerDisplayName(prov)));
      card.append(head);
      if (!prov.limits?.length) {
        card.append(el("p", "usage-empty-line", "No limit data yet."));
        return card;
      }
      for (const win of prov.limits) {
        const rem = Math.max(0, Math.min(100, Number(win.remaining) || 0));
        const used = Math.max(0, Math.round(100 - rem));
        const low = rem <= LOW_PLAN_PERCENT;
        const wrap = el("div", "usage-window");
        const top = el("div", "usage-row");
        top.append(
          el("span", "usage-label", win.label || win.window || "Plan"),
          el("span", low ? "usage-pct is-low" : "usage-pct", `${Math.round(rem)}% left`),
        );
        const track = el("div", "usage-track");
        const fill = el("div", `usage-fill ${prov.id}${low ? " is-low" : ""}`);
        fill.style.width = `${rem}%`;
        track.append(fill);
        if (typeof win.paceLeft === "number") {
          const markEl = el("span", "usage-pace-mark");
          markEl.style.left = `${Math.max(0, Math.min(100, win.paceLeft))}%`;
          track.append(markEl);
        }
        wrap.append(top, track);
        const resetAt = typeof win.resetsAt === "number" ? win.resetsAt : null;
        const pace = paceText(rem, win.paceLeft);
        if (resetAt !== null || pace) {
          const meta = el("div", "usage-meta");
          if (resetAt !== null) {
            const left = resetAt - now;
            const dur = formatDuration(left);
            const resetCopy = dur === "soon" ? "Resets soon" : used > 0 ? `+${used}% in ${dur}` : `Resets in ${dur}`;
            const resetEl = el("span", "usage-reset");
            resetEl.append(icon("refresh", ""), el("span", "", resetCopy));
            meta.append(resetEl);
          } else {
            meta.append(el("span"));
          }
          if (pace) meta.append(el("span", "usage-pace", pace));
          wrap.append(meta);
        }
        card.append(wrap);
      }
      return card;
    });
  });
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
    list.append(sectionLabel("Folders"));
    const card = el("div", "group");
    for (const name of found.folders) {
      const path = found.path ? found.path + "/" + name : name;
      const row = button("", "row folder", () => go("add=" + encodeURIComponent(path), (history.state?.add || 0) + 1));
      row.append(icon("folder", "glyph"), el("span", "name", name), icon("chevron", "row-chevron"));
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
    const create = el("button", "primary", "Create project");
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
    const sync = () => marks.forEach(([choice, label]) => choice.setAttribute("aria-pressed", chosen[index].includes(label)));
    for (const [label, description] of question.options) {
      const choice = button(label, "choice", () => {
        const on = chosen[index].includes(label);
        if (question.multi) chosen[index] = on ? chosen[index].filter((c) => c !== label) : [...chosen[index], label];
        else chosen[index] = on ? [] : [label];
        sync();
      });
      if (description) choice.append(el("small", "", description));
      marks.push([choice, label]);
      choices.append(choice);
    }
    sync();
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

function toolNode(item, insideGroup) {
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
    if (!insideGroup) head.append(icon("wrench", "tool-ico"));
    head.append(el("span", "tool-label", firstLine), icon("chevronDown", "tool-chevron"));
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
  for (const item of run) list.append(toolNode(item, true));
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
  const head = el("summary");
  head.append(icon("wrench", "tool-ico"), el("span", "tool-summary-text", toolSummary(run)), icon("chevronDown", "tool-chevron"));
  fold.append(head, list);
  return fold;
}

function entry(item) {
  if (item.kind === "approval") return approval(item);
  if (item.kind === "tool") return toolNode(item);
  if (item.kind === "child") {
    const child = button("", "child", () => go("t=" + item.thread));
    const agent = item.agent;
    child.append(agent ? mark(agent, agent.status) : el("span", "status-dot"), el("span", "name", item.text));
    if (agent) child.append(el("span", "state", STATUS_LABELS[agent.status] || agent.status));
    return child;
  }
  const pictures = item.attachments ? ` [${item.attachments} image${item.attachments > 1 ? "s" : ""}]` : "";
  if (item.kind === "assistant") return markdown(item.text + pictures);
  if (item.kind === "user") return userBubble(item);
  return el("div", item.kind, item.text + pictures);
}

// Attached files reach the agent as @"path" or @path (or legacy bare "path"); render chips instead of Mac paths.
function userBubble(item) {
  const files = [];
  const text = item.text
    .replace(/@"([^"\n]*\/attachments\/[^"\n]*)"|@([^\s"]*\/attachments\/\S+)|"([^"\n]*\/attachments\/[^"\n]*)"/g, (_, q, bare, legacy) => {
      const path = q || bare || legacy || "";
      const ext = path.replace(/[",.;:)]+$/, "").split(".").pop();
      files.push((ext || "FILE").toUpperCase() + " file");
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
  const projName = projectsCache.find((p) => p.id === thread.project)?.name;
  subtitle([projName, thread.provider, thread.statusLabel || STATUS_LABELS[thread.status] || thread.status].filter(Boolean).join(" · "));
  const face = JSON.stringify([current, thread.art, thread.engine, thread.status]);
  if (byId("agent").dataset.face !== face) {
    byId("agent").dataset.face = face;
    byId("agent").replaceChildren(mark(thread, thread.status));
  }
  byId("agent").hidden = false;
  workers = thread.workers;
  const showStop = Boolean(thread.busy || workers);
  stopBtn.hidden = !showStop;
  stopBtn.disabled = sending.has("stop" + current);
  pillDivider.hidden = !showStop;
  chatNewBtn.hidden = false;
  headerActions.hidden = false;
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

const screens = {
  home: showHome,
  agents: showAgents,
  usage: showUsage,
  thread: showThread,
  new: showNew,
  add: showAdd,
};

function fetched(at) {
  if (at.name === "thread") return api(`/api/threads/${at.arg}?rev=${rev}`);
  if (at.name === "add") return api("/api/folders", { path: at.arg });
  if (at.name === "usage") return api("/api/usage");
  return api("/api/threads");
}

async function poll() {
  clearTimeout(timer);
  const mine = ++round;
  const at = view;
  try {
    art ||= await api("/art.json");
    if ((at.name === "thread" || at.name === "usage") && !catalogLoaded) {
      api("/api/threads").then((list) => {
        if (list) {
          storeCatalog(list);
          syncAgentsDot(list.threads || []);
          if (list.background) syncSky(list.background);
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
  for (const key of [...pendingFiles.keys()]) clearAllPendingFiles(key);
}

function signedOut() {
  clearTimeout(timer);
  round += 1;
  token = "";
  closePicker(false);
  closeProjectSheet();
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
  tabbar.hidden = true;
  headerActions.hidden = true;
  note("");
}

function parse(hash) {
  if (hash.get("t")) return { name: "thread", arg: encodeURIComponent(hash.get("t")) };
  if (hash.get("new")) return { name: "new", arg: hash.get("new") };
  if (hash.has("add")) return { name: "add", arg: hash.get("add") };
  const tab = hash.get("tab");
  if (tab === "agents" || tab === "usage") return { name: tab, arg: "" };
  return { name: "home", arg: "" };
}

function syncTabs(name) {
  const show = isTabView(name) && Boolean(token);
  tabbar.hidden = !show;
  if (!show) return;
  const idx = TAB_INDEX[name] ?? 0;
  tabIndicator.style.setProperty("--tab-index", String(idx));
  tabbar.style.setProperty("--tab-index", String(idx));
  for (const btn of tabbar.querySelectorAll(".tab-btn")) {
    btn.setAttribute("aria-selected", String(btn.dataset.tab === name));
  }
}

function route() {
  const hash = new URLSearchParams(location.hash.slice(1));
  if (hash.get("token")) {
    token = hash.get("token");
    keep(token);
    history.replaceState(null, "", "/");
  }
  closePicker(false);
  closeProjectSheet();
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
  const tabView = isTabView(view.name);
  const chatView = view.name === "thread" || view.name === "new";
  headerEl.dataset.mode = tabView ? "tab" : chatView ? "chat" : "sub";
  headerEl.classList.remove("is-scrolled");
  content.classList.toggle("chat", chatView);
  content.classList.toggle("sub", view.name === "add");
  content.classList.remove("screen-enter");
  void content.offsetWidth;
  content.classList.add("screen-enter");
  if (token) {
    if (view.name === "usage" && usageCache) showUsage(usageCache);
    else content.replaceChildren(loadingSkeleton());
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
  byId("back").hidden = tabView;
  byId("agent").hidden = true;
  byId("agent").dataset.face = "";
  subtitle("");
  addProjectBtn.hidden = !(view.name === "home" && token);
  stopBtn.hidden = true;
  pillDivider.hidden = true;
  chatNewBtn.hidden = true;
  headerActions.hidden = !(view.name === "home" && token);
  byId("title").textContent = {
    home: "Threads",
    agents: "Agents",
    usage: "Usage",
    thread: "",
    new: "New thread",
    add: "Add project",
  }[view.name];
  if (view.name === "new") {
    const project = projectsCache.find((p) => p.id === view.arg);
    if (project) {
      subtitle(project.name);
      byId("agent").replaceChildren(projectMark(project));
      byId("agent").hidden = false;
    }
  }
  syncTabs(view.name);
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

content.addEventListener("scroll", () => {
  headerEl.classList.toggle("is-scrolled", content.scrollTop > 8);
}, { passive: true });

for (const btn of tabbar.querySelectorAll(".tab-btn")) {
  btn.addEventListener("click", () => {
    const target = btn.dataset.tab;
    if (!target || view.name === target) return;
    replace(target === "home" ? "" : "tab=" + target);
  });
}

composeFab.addEventListener("click", () => openProjectSheet());
addProjectBtn.addEventListener("click", () => go("add", 1));
chatNewBtn.addEventListener("click", () => {
  if (activeThread?.project) go("new=" + activeThread.project);
  else openProjectSheet();
});

// A redraw under a finger or a held mouse button drops the tap.
window.addEventListener("pointerdown", () => (held = true), true);
for (const name of ["pointerup", "pointercancel", "blur"]) {
  window.addEventListener(name, () => setTimeout(() => (held = false)), name !== "blur");
}
window.addEventListener("keydown", (event) => {
  if (event.key === "Escape") {
    if (pickerOpen) closePicker(true);
    else if (projectSheetOpen) closeProjectSheet();
  }
});
window.addEventListener("resize", () => {
  if (!composer.hidden) syncComposerLayout();
});
noteClose.addEventListener("click", () => note(""));
byId("back").addEventListener("click", () => {
  if (history.state?.depth > 0) history.back();
  else replace("");
});
stopBtn.addEventListener("click", () => {
  if (workers && !confirm(`Stop this agent and its ${workers} working agent${workers > 1 ? "s" : ""}?`)) return;
  stopBtn.disabled = true;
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
byId("project-close").addEventListener("click", closeProjectSheet);
projectBackdrop.addEventListener("click", closeProjectSheet);
pickerSearch.addEventListener("input", () => {
  pickerQuery = pickerSearch.value;
  renderPicker();
});
pickerEffort.addEventListener("change", () => {
  const providers = allowedProviders();
  const choice = currentChoice();
  const prov = providerInfo(choice.provider) || providers.find((p) => p.id === pickerTab) || providers[0];
  if (!prov) return;
  const model = choice.provider === prov.id && choice.model
    ? choice.model
    : prov.defaultModel || prov.models[0]?.id || "default";
  applyModelChoice(prov.id, model, pickerEffort.value);
});
composer.addEventListener("submit", async (event) => {
  event.preventDefault();
  const key = draftKey();
  if (!key) return;
  const text = message.value.trim();
  const files = pendingFiles.get(key) || [];
  if (files.some((f) => f.uploading)) return;
  const sentLocalIds = new Set(files.map((f) => f.localId));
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
      clearSentFiles(key, sentLocalIds);
      sending.delete("send" + key);
      if (view.name === "new" && view.arg === projectId) {
        message.value = "";
        syncComposerLayout();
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
  const sent = await act(thread, "messages", body, "send" + thread, {
    400: LEO_ONLY,
    403: WALLED_FILE,
    409: OFF,
    413: "Attachments exceed the size limit.",
  });
  updateComposerControls();
  if (!sent) return;
  draft = null;
  clearSentFiles(thread, sentLocalIds);
  const kept = current === thread ? message.value : unsent.get(thread) || "";
  if (kept.trim() === text) {
    unsent.delete(thread);
    if (current === thread) {
      message.value = "";
      syncComposerLayout();
    }
  }
  updateComposerControls();
});
message.addEventListener("input", () => {
  const key = draftKey();
  if (key) unsent.set(key, message.value);
  if (!message.value) draft = null;
  syncComposerLayout();
});
window.addEventListener("popstate", route);
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "visible" && token) {
    failures = 0;
    poll();
  }
});
route();
