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
const jumpLatestBtn = byId("jump-latest");
const composer = byId("composer");
const composerBox = byId("composer-box");
const message = byId("message");
const attachInput = byId("attach-input");
const attachBtn = byId("attach-btn");
const readonlyBar = byId("readonly");
const unarchiveBtn = byId("unarchive");
const sendBtn = byId("send-btn");
const modelChip = byId("model-chip");
const composerHint = byId("composer-hint");
const pendingEl = byId("pending-files");
const noteEl = byId("note");
const noteText = byId("note-text");
const noteClose = byId("note-close");
const notifyBanner = byId("notify-banner");
const notifyFace = byId("notify-face");
const notifyKind = byId("notify-kind");
const notifyTitle = byId("notify-title");
const notifyDetail = byId("notify-detail");
const notifyOpen = byId("notify-open");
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
const filterBtn = byId("filter-btn");
const searchBtn = byId("search-btn");
const noteRetry = byId("note-retry");

const picked = new Map();
const typed = new Map();
const unfolded = new Set();
const promotedGroups = new Set();
const sending = new Set();
const unsent = new Map();
const built = new Map();
const scrolled = new Map();
const pendingFiles = new Map();
const pendingChipNodes = new Map();
const newChoices = new Map();
const projectIcons = new Map();
const seenItemIds = new Set();
const pendingModelQueue = new Map();
const optimisticModels = new Map();
const viewCache = new Map();
const rowPreview = new Map();
const pendingOutbound = new Map();
const usageResetEls = new Map();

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
const TAB_INDEX = { home: 0, agents: 1, history: 1, usage: 2, settings: 3, setting: 3 };
const SCENES = [["constellation", "Constellation"], ["galaxy", "Galaxy"], ["moonrise", "Moonrise"]];
const THEMES = [["system", "Auto"], ["light", "Light"], ["dark", "Dark"]];
const ACCENTS = [["", "Default"], ["teal", "Teal"], ["green", "Green"], ["purple", "Purple"], ["orange", "Orange"], ["rose", "Rose"]];
const OFFLINE = "Offline. Showing the last synced settings. Edits pause until your Mac reconnects.";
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
  lock: ["M7 11V8a5 5 0 0 1 10 0v3", "M5 11h14v10H5z"],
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
const motionMedia = window.matchMedia ? window.matchMedia("(prefers-reduced-motion: reduce)") : null;
const reducedMotion = () => Boolean(motionMedia?.matches) || Boolean(look().motion);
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
let lastPickerSig = "";
let catalogLoaded = false;
let seededThread = "";
let pendingKey = "";
let usageCache = null;
let navDir = "";
let lastDepth = history.state?.depth || 0;
let pinnedToBottom = true;
let hasUnseenReply = false;
let workingNode = null;
let lastFocusedBeforeSheet = null;
let noteClearTimer = 0;
let boxAnimTimer = 0;
let settingsData = null;
let settingsViews = [];
let offline = false;
let searching = false;
let query = "";
let editableOnly = false;
let macLook = recall("leo-look-mac");
let myLook = recall("leo-look");
const saving = new Map();
let flushingSettings = false;
let seenThreads = null;
let bannerQueue = [];
let bannerCurrent = null;
let bannerTimer = 0;
let lastBgPoll = 0;
const savedPrefs = recall("leo-push-prefs");
let pushPrefs = {
  approval: savedPrefs.approval !== false,
  finished: savedPrefs.finished !== false,
  failed: savedPrefs.failed !== false,
};
let pushState = { loaded: false, httpsHost: null, publicKey: null, subscribed: false, endpoint: "", busy: false, error: "" };
let swReadyPromise = null;
const themeRules = [];
const motionRules = [];
const searchField = document.createElement("input");
searchField.type = "search";
searchField.className = "setting-search";
searchField.placeholder = "Search settings";
searchField.autocomplete = "off";
searchField.setAttribute("aria-label", "Search settings");
for (const rule of document.styleSheets[0]?.cssRules || []) {
  const media = rule.media?.mediaText || "";
  if (media.includes("prefers-color-scheme")) themeRules.push(rule);
  else if (media.includes("prefers-reduced-motion")) motionRules.push(rule);
}

function recall(key) {
  try {
    return JSON.parse(localStorage.getItem(key)) || {};
  } catch {
    return {};
  }
}

function store(key, value) {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {}
}

function look() {
  return {
    theme: myLook.theme || macLook.theme || "system",
    accent: myLook.accent || "",
    background: myLook.background || macLook.background || "",
    motion: myLook.motion ?? macLook.motion ?? false,
  };
}

const isDark = () => look().theme === "dark" || (look().theme === "system" && Boolean(darkMedia?.matches));

function applyLook() {
  const { theme, accent, motion } = look();
  const scheme = theme === "dark" ? "all" : theme === "light" ? "not all" : "(prefers-color-scheme: dark)";
  for (const rule of themeRules) if (rule.media.mediaText !== scheme) rule.media.mediaText = scheme;
  const still = motion ? "all" : "(prefers-reduced-motion: reduce)";
  for (const rule of motionRules) if (rule.media.mediaText !== still) rule.media.mediaText = still;
  const root = document.documentElement;
  root.style.colorScheme = isDark() ? "dark" : "light";
  if (accent) root.dataset.accent = accent;
  else delete root.dataset.accent;
  for (const meta of document.querySelectorAll('meta[name="theme-color"]')) meta.content = isDark() ? "#0b0c11" : "#faf9f6";
  if (skyScene && token) syncSky(skyScene);
}

function followMac(data) {
  if (!data.theme) return;
  const next = { theme: data.theme, background: data.background, motion: Boolean(data.reduceMotion) };
  if (JSON.stringify(next) === JSON.stringify(macLook)) return;
  macLook = next;
  store("leo-look-mac", next);
  applyLook();
}

function setLook(key, value) {
  myLook = key ? { ...myLook, [key]: value } : {};
  store("leo-look", myLook);
  applyLook();
  paintSettings();
}

function isStandalone() {
  return Boolean(window.matchMedia?.("(display-mode: standalone)")?.matches || window.navigator?.standalone);
}

function isIOS() {
  return /iPad|iPhone|iPod/.test(navigator.userAgent || "") || (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1);
}

function readTokenCookie() {
  const match = document.cookie.match(/(?:^|;\s*)leo_token=([^;]+)/);
  if (!match) return "";
  try {
    return decodeURIComponent(match[1]);
  } catch {
    return "";
  }
}

function setTokenCookie(value) {
  const secure = location.protocol === "https:" ? "; Secure" : "";
  if (value) {
    document.cookie = `leo_token=${encodeURIComponent(value)}; Path=/; Max-Age=86400; SameSite=Strict${secure}`;
  } else {
    document.cookie = `leo_token=; Path=/; Max-Age=0; SameSite=Strict${secure}`;
  }
}

function stored() {
  try {
    const saved = localStorage.getItem("leo-token") || "";
    if (saved) return saved;
  } catch {}
  const fromCookie = readTokenCookie();
  if (fromCookie) {
    try {
      localStorage.setItem("leo-token", fromCookie);
    } catch {}
    if (isStandalone()) setTokenCookie("");
    return fromCookie;
  }
  return "";
}

function keep(value) {
  try {
    localStorage.setItem("leo-token", value);
  } catch {}
  if (value && !isStandalone() && location.protocol === "https:") setTokenCookie(value);
  else if (!value) setTokenCookie("");
}

function extractToken(raw) {
  const value = String(raw || "").trim();
  if (!value) return "";
  if (/^[a-f0-9]{16,128}$/i.test(value)) return value;
  try {
    const url = new URL(value);
    const hash = new URLSearchParams(url.hash.slice(1)).get("token") || "";
    if (/^[a-f0-9]{16,128}$/i.test(hash)) return hash;
  } catch {}
  return "";
}

function urlBase64ToUint8Array(base64String) {
  const padding = "=".repeat((4 - (base64String.length % 4)) % 4);
  const base64 = (base64String + padding).replace(/-/g, "+").replace(/_/g, "/");
  const rawData = atob(base64);
  const out = new Uint8Array(rawData.length);
  for (let i = 0; i < rawData.length; i += 1) out[i] = rawData.charCodeAt(i);
  return out;
}

function isBusyStatus(status) {
  return status === "Running" || status === "WaitingApproval" || status === "Stopping";
}

const ALERT_LABELS = {
  approval: "Needs your approval",
  finished: "Finished",
  failed: "Failed",
};

function dismissBanner() {
  clearTimeout(bannerTimer);
  bannerCurrent = null;
  notifyBanner.classList.remove("is-visible");
  notifyBanner.setAttribute("aria-hidden", "true");
  if (bannerQueue.length) {
    const next = bannerQueue.shift();
    setTimeout(() => showBanner(next), reducedMotion() ? 10 : 220);
  }
}

function showBanner(alert) {
  if (view.name === "thread" && decodeURIComponent(current) === alert.thread.id) {
    if (bannerQueue.length) showBanner(bannerQueue.shift());
    return;
  }
  bannerCurrent = alert;
  notifyBanner.dataset.kind = alert.kind;
  const urgent = alert.kind === "approval" || alert.kind === "failed";
  notifyBanner.setAttribute("role", urgent ? "alert" : "status");
  notifyBanner.setAttribute("aria-live", urgent ? "assertive" : "polite");
  const face = mark(alert.thread, alert.thread.status);
  face.querySelector(".dot")?.remove();
  notifyFace.replaceChildren(face);
  notifyKind.textContent = ALERT_LABELS[alert.kind] || "Alert";
  notifyTitle.textContent = alert.thread.captain?.name || alert.thread.title || "Agent";
  const detail = alert.detail || "";
  notifyDetail.textContent = detail;
  notifyDetail.hidden = !detail;
  notifyBanner.setAttribute("aria-hidden", "false");
  notifyBanner.classList.add("is-visible");
  clearTimeout(bannerTimer);
  bannerTimer = setTimeout(dismissBanner, 7000);
}

function enqueueBanner(alert) {
  if (!pushPrefs[alert.kind]) return;
  if (view.name === "thread" && decodeURIComponent(current) === alert.thread.id) return;
  if (bannerCurrent && bannerCurrent.thread.id === alert.thread.id && bannerCurrent.kind === alert.kind) return;
  if (!bannerCurrent) {
    showBanner(alert);
    return;
  }
  if (bannerQueue.length >= 3) bannerQueue.shift();
  bannerQueue.push(alert);
}

function observeAlerts(threads) {
  if (!Array.isArray(threads)) return;
  const next = new Map();
  const events = [];
  for (const t of threads) {
    if (!t?.id || t.parent || t.archived || t.closed) continue;
    next.set(t.id, { status: t.status, group: t.group });
    if (!seenThreads) continue;
    const prev = seenThreads.get(t.id);
    if (t.status === "WaitingApproval" && prev?.status !== "WaitingApproval") {
      events.push({ kind: "approval", thread: t, detail: t.walled ? "" : t.activity || "" });
    } else if (prev && isBusyStatus(prev.status) && !isBusyStatus(t.status)) {
      if (t.status === "Failed") {
        events.push({ kind: "failed", thread: t, detail: t.walled ? "" : t.activity || "" });
      } else if (t.group === "finished") {
        events.push({ kind: "finished", thread: t, detail: t.walled ? "" : t.activity || "" });
      }
    }
  }
  seenThreads = next;
  for (const ev of events) enqueueBanner(ev);
}

function ensureSW() {
  if (!("serviceWorker" in navigator)) return null;
  if (location.protocol !== "https:" && location.hostname !== "localhost" && location.hostname !== "127.0.0.1") return null;
  if (!swReadyPromise) {
    swReadyPromise = navigator.serviceWorker.register("/sw.js").catch(() => null);
  }
  return swReadyPromise;
}

function isLocalHost() {
  return location.hostname === "localhost" || location.hostname === "127.0.0.1";
}

function detectNotifyState() {
  if (location.protocol !== "https:" && !isLocalHost()) return "insecure";
  if (!("Notification" in window && "serviceWorker" in navigator && "PushManager" in window)) return "unsupported";
  if (isIOS() && !isStandalone()) return "home-screen";
  if (Notification.permission === "denied") return "denied";
  if (pushState.subscribed && Notification.permission === "granted") return "subscribed";
  if (!pushState.publicKey) return "no-key";
  return "ready";
}

function phoneAlertsSummary() {
  const mode = detectNotifyState();
  if (mode === "subscribed") return "On";
  if (mode === "denied") return "Blocked";
  if (mode === "insecure") return "Needs HTTPS";
  if (mode === "home-screen") return "Add to Home";
  if (mode === "unsupported") return "Unsupported";
  return "Off";
}

async function refreshPushState() {
  if (!token) return;
  try {
    const info = await api("/api/push");
    pushState.httpsHost = info.httpsHost || null;
    pushState.publicKey = info.publicKey || null;
    pushState.loaded = true;
    const reg = await ensureSW()?.then((r) => r || navigator.serviceWorker?.getRegistration());
    const sub = reg?.pushManager ? await reg.pushManager.getSubscription().catch(() => null) : null;
    if (sub?.endpoint) {
      pushState.endpoint = sub.endpoint;
      const status = await api("/api/push/status", { endpoint: sub.endpoint });
      pushState.subscribed = Boolean(status.subscribed);
      if (status.subscribed && status.prefs) {
        pushPrefs = {
          approval: status.prefs.approval !== false,
          finished: status.prefs.finished !== false,
          failed: status.prefs.failed !== false,
        };
        store("leo-push-prefs", pushPrefs);
      }
    } else {
      pushState.endpoint = "";
      pushState.subscribed = false;
    }
  } catch (error) {
    if (error === 401) return signedOut();
  }
  if (view.name === "setting" && view.arg === "phone-alerts") paintPhoneAlerts();
  else if (view.name === "settings") paintSettings();
}

async function enablePush() {
  if (pushState.busy || !pushState.publicKey) return;
  pushState.busy = true;
  pushState.error = "";
  paintPhoneAlerts();
  try {
    const permission = await Notification.requestPermission();
    if (permission !== "granted") {
      pushState.busy = false;
      paintPhoneAlerts();
      return;
    }
    const reg = (await ensureSW()) || (await navigator.serviceWorker.ready);
    if (!reg?.pushManager) throw new Error("push unavailable");
    let sub = await reg.pushManager.getSubscription();
    if (!sub) {
      sub = await reg.pushManager.subscribe({
        userVisibleOnly: true,
        applicationServerKey: urlBase64ToUint8Array(pushState.publicKey),
      });
    }
    const raw = sub.toJSON();
    const res = await api("/api/push/subscribe", {
      endpoint: raw.endpoint,
      keys: raw.keys,
      prefs: pushPrefs,
    });
    pushState.endpoint = raw.endpoint;
    pushState.subscribed = Boolean(res.subscribed);
    note("Notifications turned on", "good");
    noteClearTimer = setTimeout(() => note(""), 1800);
  } catch (error) {
    if (error === 401) return signedOut();
    pushState.error = error === 409 ? "Too many phones are subscribed. Reset pairing on your Mac to clear old ones." : "Could not turn on notifications. Try again.";
  }
  pushState.busy = false;
  paintPhoneAlerts();
}

async function disablePush() {
  if (pushState.busy) return;
  pushState.busy = true;
  pushState.error = "";
  paintPhoneAlerts();
  try {
    const reg = await navigator.serviceWorker?.getRegistration();
    const sub = reg?.pushManager ? await reg.pushManager.getSubscription() : null;
    const endpoint = sub?.endpoint || pushState.endpoint;
    if (sub) await sub.unsubscribe().catch(() => {});
    if (endpoint) await api("/api/push/unsubscribe", { endpoint });
    pushState.endpoint = "";
    pushState.subscribed = false;
  } catch (error) {
    if (error === 401) return signedOut();
    pushState.error = "Could not turn off notifications. Try again.";
  }
  pushState.busy = false;
  paintPhoneAlerts();
}

async function togglePushPref(key) {
  pushPrefs = { ...pushPrefs, [key]: !pushPrefs[key] };
  store("leo-push-prefs", pushPrefs);
  paintPhoneAlerts();
  if (!pushState.endpoint || !pushState.subscribed) return;
  try {
    await api("/api/push/prefs", { endpoint: pushState.endpoint, prefs: pushPrefs }, "PATCH");
  } catch (error) {
    if (error === 401) return signedOut();
    pushState.error = "Could not save notification preferences.";
    paintPhoneAlerts();
  }
}

function bellIcon() {
  const svg = shape("svg", { viewBox: "0 0 24 24", "aria-hidden": "true" });
  svg.append(
    shape("path", { d: "M18 9a6 6 0 1 0-12 0c0 6-2.5 7-2.5 7h17S18 15 18 9z" }),
    shape("path", { d: "M10 20a2.2 2.2 0 0 0 4 0" }),
  );
  return svg;
}

function paintPhoneAlerts() {
  if (view.name !== "setting" || view.arg !== "phone-alerts") return;
  byId("title").textContent = "Notifications";
  subtitle("");
  const mode = detectNotifyState();
  const sig = "phone-alerts:" + JSON.stringify([mode, pushState.httpsHost, pushState.busy, pushState.error, pushPrefs]);
  if (sig === shown) return;
  const hero = el("div", "group notify-hero");
  const bell = el("span", "notify-bell");
  bell.append(bellIcon());
  let heading = "Get told when an agent needs you";
  let copy = "Alerts on your lock screen, even with this page closed.";
  let actionNode = null;
  let hint = "On iPhone, add Leo to your Home Screen first: Share, then Add to Home Screen.";
  if (mode === "subscribed") {
    bell.classList.add("is-on");
    heading = "Notifications are on";
    copy = "Leo sends encrypted alerts to this phone when an agent needs you, finishes, or fails.";
    actionNode = button(pushState.busy ? "Working…" : "Turn off notifications", "notify-cta is-secondary", disablePush);
    actionNode.disabled = pushState.busy;
  } else if (mode === "ready") {
    actionNode = button(pushState.busy ? "Turning on…" : "Turn on notifications", "notify-cta", enablePush);
    actionNode.disabled = pushState.busy;
  } else if (mode === "insecure") {
    bell.classList.add("is-warn");
    heading = "HTTPS is required";
    if (pushState.httpsHost) {
      copy = "This page is open on plain HTTP. Reopen Leo on your Tailscale HTTPS address to turn on push notifications.";
      actionNode = button("Open HTTPS link", "notify-cta", () => {
        location.href = `https://${pushState.httpsHost}/#token=${encodeURIComponent(token)}`;
      });
      hint = "After opening the HTTPS link on iPhone, tap Share, then Add to Home Screen.";
    } else {
      copy = "Enable MagicDNS and HTTPS Certificates in the Tailscale admin console, then pair again on the https:// link Leo shows on your Mac.";
      hint = "Tailscale admin console → DNS → Enable MagicDNS and HTTPS Certificates.";
    }
  } else if (mode === "home-screen") {
    bell.classList.add("is-warn");
    heading = "Add Leo to your Home Screen";
    copy = "On iPhone, web notifications only work inside the installed Home Screen app.";
    hint = "Tap Share, then Add to Home Screen. Open Leo from its icon and pair once if asked.";
  } else if (mode === "denied") {
    bell.classList.add("is-bad");
    heading = "Notifications are blocked";
    copy = "Allow notifications for Leo in your device or browser Settings, then come back here.";
    hint = "On iPhone: Settings → Notifications → Leo.";
  } else if (mode === "no-key") {
    bell.classList.add("is-warn");
    heading = "Getting push keys ready";
    copy = "Wait a moment for Leo on your Mac to finish connecting to Tailscale, then try again.";
  } else {
    bell.classList.add("is-warn");
    heading = "Not supported here";
    copy = "This browser does not support Web Push notifications. Use Safari on iOS 16.4+ (from the Home Screen) or a modern desktop browser.";
  }
  hero.append(bell, el("strong", "", heading), el("p", "", copy));
  if (actionNode) hero.append(actionNode);
  if (pushState.error) hero.append(el("p", "", pushState.error));

  const list = el("div", "group");
  for (const [key, label, noteText] of [
    ["approval", "Needs approval", "Commands and questions"],
    ["finished", "Finished", "An agent is done"],
    ["failed", "Failed", "A run stopped with an error"],
  ]) {
    const row = button("", "notify-toggle", () => togglePushPref(key));
    row.setAttribute("role", "switch");
    row.setAttribute("aria-checked", String(Boolean(pushPrefs[key])));
    const text = el("span", "notify-toggle-text");
    text.append(el("span", "notify-toggle-label", label), el("span", "notify-toggle-note", noteText));
    row.append(text, el("span", "notify-switch"));
    list.append(row);
  }
  const section = el("section", "block");
  section.append(sectionLabel("Tell me about"), list);
  shown = sig;
  content.replaceChildren(hero, section, el("p", "hint", hint));
}

function pairCard() {
  const form = el("form", "pair-form");
  const input = el("input", "pair-input");
  input.type = "text";
  input.placeholder = "Paste pairing link or token";
  input.autocomplete = "off";
  input.autocapitalize = "none";
  input.spellcheck = false;
  input.setAttribute("aria-label", "Pairing link or token");
  const submitBtn = el("button", "primary", "Connect");
  submitBtn.type = "submit";
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    const candidate = extractToken(input.value);
    if (!candidate) return note("Paste the full pairing link or token from Leo on your Mac.", "error");
    submitBtn.disabled = true;
    try {
      const response = await fetch("/api/threads", { headers: { Authorization: "Bearer " + candidate }, signal: AbortSignal.timeout(10000) });
      if (!response.ok) throw response.status;
      token = candidate;
      keep(token);
      note("");
      route();
    } catch {
      note("That pairing link is no longer valid. Choose Pair a phone on your Mac.", "error");
    }
    submitBtn.disabled = false;
  });
  form.append(input, submitBtn);
  return stateCard(
    "Pair this phone",
    "On your Mac, open Settings, Phone, choose Pair a phone, then scan the code or paste the link below.",
    null,
    form,
  );
}

const tooLong = (text) => new TextEncoder().encode(text).length > 32000;

function viewKey(v) {
  return v.name === "thread" ? "thread:" + v.arg : v.name === "add" ? "add:" + v.arg : v.name;
}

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

const BLOT = "M50 17.4C55.4 17.3 61.1 21.3 66.6 24.2C72.1 27.1 80.7 30 82.9 35C85 40 80.6 47.9 79.5 54.2C78.4 60.6 79.7 68.3 76.4 72.9C73 77.4 65.1 80.8 59.3 81.7C53.5 82.6 47.6 79.9 41.7 78.4C35.7 76.9 27.3 76.7 23.9 72.6C20.4 68.6 21.7 60.3 20.9 54.2C20.1 48.1 17.1 40.8 19.3 36C21.5 31.1 28.8 28 33.9 25C39 21.9 44.6 17.6 50 17.4Z";

function landing(project, captain) {
  const box = el("div", "landing");
  const blot = shape("svg", { class: "blot", viewBox: "0 0 100 100", "aria-hidden": "true" });
  blot.append(shape("path", { d: BLOT }), shape("circle", { cx: 80, cy: 84, r: 4 }), shape("circle", { cx: 88, cy: 74, r: 2.4 }));
  box.append(blot, el("h3", "", captain ? `What should ${captain.name} do?` : "What should we build?"));
  if (project) box.append(el("p", "", project));
  return box;
}

function stateIcon(name) {
  const wrap = el("div", "state-icon");
  wrap.append(icon(name, ""));
  return wrap;
}

function animateOnce(node, cls) {
  if (reducedMotion()) return;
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
  return name === "home" || name === "agents" || name === "history" || name === "usage" || name === "settings";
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

function setComposerVisible(show, replaced) {
  composer.classList.toggle("is-visible", show);
  composer.setAttribute("aria-hidden", String(!show));
  composer.inert = !show;
  if (show) {
    syncComposerInset();
  } else if (!replaced) {
    document.documentElement.style.setProperty("--composer-h", "0px");
    setJumpVisible(false);
  }
}

function setTabbarVisible(show) {
  tabbar.classList.toggle("is-visible", show);
  tabbar.setAttribute("aria-hidden", String(!show));
  tabbar.inert = !show;
}

function setJumpVisible(show) {
  const active = Boolean(show && current && !pinnedToBottom);
  jumpLatestBtn.classList.toggle("is-visible", active);
  jumpLatestBtn.setAttribute("aria-hidden", String(!active));
  jumpLatestBtn.inert = !active;
  if (!active) hasUnseenReply = false;
}

function syncComposerInset() {
  if (!composer.classList.contains("is-visible")) return;
  const h = Math.ceil(composer.offsetHeight);
  document.documentElement.style.setProperty("--composer-h", `${Math.max(72, h)}px`);
  if (pinnedToBottom && current) {
    content.scrollTop = content.scrollHeight;
  }
}

function syncNoteInset() {
  const visible = noteEl.classList.contains("is-visible");
  const h = visible ? Math.ceil(noteEl.offsetHeight + 10) : 0;
  document.documentElement.style.setProperty("--note-h", `${h}px`);
}

if (typeof ResizeObserver === "function") {
  new ResizeObserver(() => syncComposerInset()).observe(composer);
  new ResizeObserver(() => syncNoteInset()).observe(noteEl);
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
  const chosen = myLook.background || scene;
  const tone = isDark() ? "dark" : "light";
  const key = `${chosen}:${tone}`;
  if (key === currentSky) return;
  currentSky = key;
  try {
    const response = await fetch(`/api/sky/${encodeURIComponent(chosen)}?tone=${tone}`, {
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
  darkMedia.addEventListener("change", () => applyLook());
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
  followMac(data);
  if (Array.isArray(data.projects)) projectsCache = data.projects;
}

function rememberThreads(threads) {
  if (!Array.isArray(threads)) return;
  for (const t of threads) rowPreview.set(t.id, t);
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
  if (view.name === "setting") {
    const row = settingsRow("model");
    return row ? saving.get("model") || row.value : { provider: "", model: "", effort: "" };
  }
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

function syncComposerLayout(animate) {
  const wasVisible = composer.classList.contains("is-visible");
  const canAnimate = Boolean(animate && wasVisible && !reducedMotion());
  const prevH = canAnimate ? composerBox.getBoundingClientRect().height : 0;
  clearTimeout(boxAnimTimer);
  composerBox.style.height = "";

  const expanded = shouldExpandComposer();
  composerBox.classList.toggle("is-expanded", expanded);
  composerBox.classList.toggle("is-pill", !expanded);
  if (expanded) {
    message.style.height = "auto";
    message.style.height = Math.max(44, Math.min(message.scrollHeight, 174)) + "px";
  } else {
    message.style.height = "";
  }

  if (canAnimate && prevH > 0) {
    const nextH = composerBox.getBoundingClientRect().height;
    if (Math.abs(nextH - prevH) > 1) {
      composerBox.style.height = prevH + "px";
      void composerBox.offsetHeight;
      composerBox.style.height = nextH + "px";
      boxAnimTimer = setTimeout(() => {
        composerBox.style.height = "";
      }, 220);
    }
  }
  syncComposerInset();
}

function updateComposerControls(animateLayout) {
  const key = draftKey();
  const opened = current ? activeThread || rowPreview.get(decodeURIComponent(current)) : null;
  const locked = Boolean(opened?.archived || opened?.closed);
  const visible = Boolean(key) && !locked;
  setComposerVisible(visible, locked);
  syncReadonly(opened);
  if (!visible) return;
  const busy = Boolean(activeThread?.busy);
  const choice = currentChoice();
  const prov = providerInfo(choice.provider);
  const modelText = labelForModel(choice.provider, choice.model, choice.modelLabel);
  const effortText = labelForEffort(choice.provider, choice.effort, choice.effortLabel);
  const chipLabel = `Model: ${prov?.short || choice.provider} ${modelText} ${effortText}`.trim();
  const chipSig = `${choice.provider}|${modelText}|${effortText}|${Boolean(current && busy)}|${pickerOpen}`;
  if (modelChip.dataset.sig !== chipSig) {
    modelChip.dataset.sig = chipSig;
    modelChip.replaceChildren();
    if (choice.provider) modelChip.append(logo(choice.provider));
    modelChip.append(el("span", "chip-model", modelText));
    if (effortText && choice.provider) modelChip.append(el("span", "chip-effort", effortText));
    modelChip.append(el("span", "caret"));
    modelChip.disabled = (Boolean(current) && busy) || (!catalogLoaded && !choice.provider);
    modelChip.setAttribute("aria-label", chipLabel);
    modelChip.setAttribute("aria-expanded", String(pickerOpen));
  }
  const list = pendingFiles.get(key) || [];
  const uploading = list.some((f) => f.uploading);
  const hint = current && busy ? "Change model after this turn" : uploading ? "Uploading attachment…" : "";
  composerHint.textContent = hint;
  composerHint.hidden = !hint;
  sendBtn.classList.remove("is-sending");
  sendBtn.disabled = uploading;
  attachBtn.disabled = list.length >= MAX_FILES;
  renderPendingFiles(key);
  syncComposerLayout(Boolean(animateLayout));
}

function formatBytes(bytes) {
  if (bytes >= 1024 * 1024) return (bytes / (1024 * 1024)).toFixed(1) + " MB";
  if (bytes >= 1024) return Math.round(bytes / 1024) + " KB";
  return bytes + " B";
}

function createChipNode(key, file) {
  const chip = el("div", `pending-chip ${file.image ? "is-image" : "is-file"}`);
  chip.dataset.localId = file.localId;
  if (file.image && file.previewUrl) {
    const img = el("img");
    img.src = file.previewUrl;
    img.alt = file.name;
    chip.append(img);
  } else {
    chip.append(el("span", "pending-name", file.name), el("span", "pending-size", ""));
  }
  const remove = button("×", "pending-remove", () => removePendingFile(key, file.localId));
  remove.setAttribute("aria-label", "Remove " + file.name);
  chip.append(remove);
  updateChipNode(chip, file);
  return chip;
}

function updateChipNode(chip, file) {
  chip.classList.toggle("uploading", Boolean(file.uploading));
  if (file.image) {
    const img = chip.querySelector("img");
    if (img) {
      if (file.previewUrl && img.getAttribute("src") !== file.previewUrl) img.src = file.previewUrl;
      img.alt = file.name;
    }
  } else {
    const nameEl = chip.querySelector(".pending-name");
    const sizeEl = chip.querySelector(".pending-size");
    if (nameEl && nameEl.textContent !== file.name) nameEl.textContent = file.name;
    const nextSize = file.uploading ? "Uploading" : formatBytes(file.size);
    if (sizeEl && sizeEl.textContent !== nextSize) sizeEl.textContent = nextSize;
  }
  const remove = chip.querySelector(".pending-remove");
  if (remove) remove.setAttribute("aria-label", "Remove " + file.name);
}

function renderPendingFiles(key) {
  const list = pendingFiles.get(key) || [];
  if (pendingKey !== key) {
    pendingKey = key;
    pendingEl.replaceChildren();
    pendingChipNodes.clear();
  }
  const activeIds = new Set(list.map((f) => f.localId));
  for (const [id, node] of [...pendingChipNodes.entries()]) {
    if (!activeIds.has(id) && !node.classList.contains("is-removing")) {
      node.remove();
      pendingChipNodes.delete(id);
    }
  }
  for (const file of list) {
    let chip = pendingChipNodes.get(file.localId);
    if (chip) {
      updateChipNode(chip, file);
    } else {
      chip = createChipNode(key, file);
      pendingChipNodes.set(file.localId, chip);
      pendingEl.append(chip);
      animateOnce(chip, "is-entering");
    }
  }
  pendingEl.hidden = pendingEl.children.length === 0;
}

function removePendingFile(key, localId) {
  const list = pendingFiles.get(key) || [];
  const removed = list.find((f) => f.localId === localId);
  const kept = list.filter((f) => f.localId !== localId);
  if (kept.length) pendingFiles.set(key, kept);
  else pendingFiles.delete(key);

  const node = pendingChipNodes.get(localId);
  const finalize = () => {
    if (removed?.previewUrl) URL.revokeObjectURL(removed.previewUrl);
    if (node) {
      node.remove();
      pendingChipNodes.delete(localId);
    }
    pendingEl.hidden = pendingEl.children.length === 0;
    syncComposerLayout(true);
  };
  if (node && !reducedMotion()) {
    node.classList.add("is-removing");
    let done = false;
    const finish = () => {
      if (done) return;
      done = true;
      finalize();
    };
    node.addEventListener("animationend", finish, { once: true });
    setTimeout(finish, 200);
    updateComposerControls(false);
  } else {
    finalize();
    updateComposerControls(true);
  }
}

function clearSentFiles(key, sentLocalIds) {
  const list = pendingFiles.get(key) || [];
  const kept = [];
  for (const file of list) {
    if (sentLocalIds.has(file.localId)) {
      if (file.previewUrl) URL.revokeObjectURL(file.previewUrl);
      const node = pendingChipNodes.get(file.localId);
      if (node) {
        node.remove();
        pendingChipNodes.delete(file.localId);
      }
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
    const node = pendingChipNodes.get(file.localId);
    if (node) {
      node.remove();
      pendingChipNodes.delete(file.localId);
    }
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
    updateComposerControls(true);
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
    updateComposerControls(false);
  }
}

function setBackgroundInert(active) {
  for (const node of [headerEl, content, tabbar, composer, noteEl, jumpLatestBtn]) {
    if (active) node.inert = true;
    else if (node === composer) node.inert = !composer.classList.contains("is-visible");
    else if (node === tabbar) node.inert = !tabbar.classList.contains("is-visible");
    else if (node === jumpLatestBtn) node.inert = !jumpLatestBtn.classList.contains("is-visible");
    else node.inert = false;
  }
}

function focusInsideSheet(sheetEl) {
  const target = sheetEl.querySelector(".picker-model-pick, .chooser-row, .sheet-close, button");
  if (target) target.focus({ preventScroll: true });
}

function closePicker(returnFocus) {
  if (!pickerOpen) return;
  pickerOpen = false;
  lastPickerSig = "";
  pickerEl.style.transform = "";
  pickerBackdrop.style.opacity = "";
  pickerEl.classList.remove("is-open", "is-dragging");
  pickerBackdrop.classList.remove("is-open");
  pickerEl.setAttribute("aria-hidden", "true");
  pickerBackdrop.setAttribute("aria-hidden", "true");
  modelChip.setAttribute("aria-expanded", "false");
  setBackgroundInert(projectSheetOpen);
  if (returnFocus) {
    const target = lastFocusedBeforeSheet?.isConnected ? lastFocusedBeforeSheet : modelChip;
    target.focus({ preventScroll: true });
  }
  lastFocusedBeforeSheet = null;
}

function closeProjectSheet(returnFocus = true) {
  if (!projectSheetOpen) return;
  projectSheetOpen = false;
  projectSheet.style.transform = "";
  projectBackdrop.style.opacity = "";
  projectSheet.classList.remove("is-open", "is-dragging");
  projectBackdrop.classList.remove("is-open");
  projectSheet.setAttribute("aria-hidden", "true");
  projectBackdrop.setAttribute("aria-hidden", "true");
  setBackgroundInert(pickerOpen);
  if (returnFocus) {
    const target = lastFocusedBeforeSheet?.isConnected ? lastFocusedBeforeSheet : composeFab;
    target.focus({ preventScroll: true });
  }
  lastFocusedBeforeSheet = null;
}

function openProjectSheet() {
  if (!projectsCache.length) return go("add", 1);
  if (projectsCache.length === 1) return go("new=" + projectsCache[0].id);
  lastFocusedBeforeSheet = document.activeElement;
  const card = el("div", "group");
  for (const project of projectsCache) {
    const row = button("", "row chooser-row", () => {
      closeProjectSheet(false);
      go("new=" + project.id);
    });
    row.append(projectMark(project), el("span", "name", project.name), icon("chevron", "row-chevron"));
    card.append(row);
  }
  const addRow = button("", "row chooser-row", () => {
    closeProjectSheet(false);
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
  setBackgroundInert(true);
  focusInsideSheet(projectSheet);
}

function bindSheetDrag(sheetEl, backdropEl, closeFn) {
  const handles = sheetEl.querySelectorAll(".sheet-grab, .sheet-head, .picker-head");
  let startY = 0;
  let delta = 0;
  let lastY = 0;
  let lastT = 0;
  let velocity = 0;
  let dragging = false;
  let activeHandle = null;

  const onDown = (e) => {
    if (e.target.closest("button, input, select, a")) return;
    activeHandle = e.currentTarget;
    startY = e.clientY;
    lastY = e.clientY;
    lastT = performance.now();
    delta = 0;
    velocity = 0;
    dragging = true;
    sheetEl.classList.add("is-dragging");
    activeHandle.setPointerCapture?.(e.pointerId);
  };
  const onMove = (e) => {
    if (!dragging) return;
    const now = performance.now();
    const dt = now - lastT;
    if (dt > 0) velocity = (e.clientY - lastY) / dt;
    lastY = e.clientY;
    lastT = now;
    delta = Math.max(0, e.clientY - startY);
    sheetEl.style.transform = `translateY(${delta}px)`;
    const span = Math.max(240, sheetEl.offsetHeight || 360);
    backdropEl.style.opacity = String(Math.max(0, 1 - delta / span));
  };
  const onEnd = () => {
    if (!dragging) return;
    dragging = false;
    sheetEl.classList.remove("is-dragging");
    sheetEl.style.transform = "";
    backdropEl.style.opacity = "";
    activeHandle = null;
    if (delta > 84 || (velocity > 0.55 && delta > 24)) closeFn();
  };

  for (const h of handles) {
    h.addEventListener("pointerdown", onDown);
    h.addEventListener("pointermove", onMove);
    h.addEventListener("pointerup", onEnd);
    h.addEventListener("pointercancel", onEnd);
  }
}

bindSheetDrag(pickerEl, pickerBackdrop, () => closePicker(true));
bindSheetDrag(projectSheet, projectBackdrop, () => closeProjectSheet(true));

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
  lastFocusedBeforeSheet = document.activeElement;
  const choice = currentChoice();
  pickerQuery = "";
  pickerSearch.value = "";
  pickerTab = providers.some((p) => p.id === choice.provider) ? choice.provider : providers[0].id;
  lastPickerSig = "";
  pickerOpen = true;
  pickerEl.setAttribute("aria-hidden", "false");
  pickerBackdrop.setAttribute("aria-hidden", "false");
  pickerEl.classList.add("is-open");
  pickerBackdrop.classList.add("is-open");
  modelChip.setAttribute("aria-expanded", "true");
  setBackgroundInert(true);
  renderPicker();
  focusInsideSheet(pickerEl);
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
    updateComposerControls(false);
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
    updateComposerControls(false);
    renderPicker();
    return;
  }
  if (view.name === "setting") {
    saveSetting("model", { provider: providerId, model: modelId, effort });
    renderPicker();
    return;
  }
  if (!current) return;
  const threadId = current;
  optimisticModels.set(threadId, { provider: providerId, model: modelId, effort });
  pendingModelQueue.set(threadId, { provider: providerId, model: modelId, effort });
  updateComposerControls(false);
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
    const counted = allScreens().flatMap((screen) => screen.rows).find((row) => row.action === "favorites");
    if (counted) counted.value = `${catalog.favorites.length} starred`;
    paintSettings();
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
  const sig = JSON.stringify([providers, choice.provider, choice.model, choice.effort, catalog.favorites, pickerTab, pickerQuery]);
  if (sig === lastPickerSig) return;
  lastPickerSig = sig;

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

function safeHref(raw) {
  try {
    const parsed = new URL(raw);
    return parsed.protocol === "http:" || parsed.protocol === "https:" ? parsed.href : "";
  } catch {
    return "";
  }
}

const INLINE_RE = /(`[^`\n]+`|\[[^\]\n]+\]\(https?:\/\/[^\s)]+\)|\*\*[^*\n]+\*\*|(?<!\*)\*[^*\n*]+\*(?!\*)|(?<![\w_])_[^_\n_]+_(?![\w_]))/g;

function inline(node, text) {
  let at = 0;
  for (const match of text.matchAll(INLINE_RE)) {
    if (match.index > at) node.append(text.slice(at, match.index));
    const token = match[0];
    if (token[0] === "`") {
      node.append(el("code", "", token.slice(1, -1)));
    } else if (token[0] === "[") {
      const cut = token.indexOf("](");
      const label = token.slice(1, cut);
      const href = safeHref(token.slice(cut + 2, -1));
      if (href) {
        const a = el("a");
        a.href = href;
        a.target = "_blank";
        a.rel = "noopener noreferrer";
        inline(a, label);
        node.append(a);
      } else {
        node.append(token);
      }
    } else if (token.startsWith("**")) {
      const strong = el("strong");
      inline(strong, token.slice(2, -2));
      node.append(strong);
    } else {
      const em = el("em");
      inline(em, token.slice(1, -1));
      node.append(em);
    }
    at = match.index + token.length;
  }
  if (at < text.length) node.append(text.slice(at));
  return node;
}

const TABLE_SEP_RE = /^\s*\|?\s*:?-{3,}:?\s*(\|\s*:?-{3,}:?\s*)*\|?\s*$/;

function splitTableRow(line) {
  const trimmed = line.trim().replace(/^\|/, "").replace(/\|$/, "");
  return trimmed.split("|").map((cell) => cell.trim());
}

function renderTable(lines) {
  const wrap = el("div", "table-wrap");
  const table = el("table");
  const thead = el("thead");
  const headRow = el("tr");
  for (const cell of splitTableRow(lines[0])) headRow.append(inline(el("th"), cell));
  thead.append(headRow);
  const tbody = el("tbody");
  for (const line of lines.slice(2)) {
    const tr = el("tr");
    for (const cell of splitTableRow(line)) tr.append(inline(el("td"), cell));
    tbody.append(tr);
  }
  table.append(thead, tbody);
  wrap.append(table);
  return wrap;
}

function markdown(text) {
  const root = el("div", "assistant");
  const lines = text.split("\n");
  let list = null;
  let paragraph = [];
  let fence = null;
  const flush = () => {
    if (paragraph.length) root.append(inline(el("p"), paragraph.join("\n")));
    paragraph = [];
    list = null;
  };
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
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
    if (line.includes("|") && i + 1 < lines.length && TABLE_SEP_RE.test(lines[i + 1])) {
      flush();
      const tableLines = [line, lines[i + 1]];
      let j = i + 2;
      while (j < lines.length && lines[j].includes("|") && lines[j].trim()) {
        tableLines.push(lines[j]);
        j += 1;
      }
      root.append(renderTable(tableLines));
      i = j - 1;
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

function note(text, tone, retry) {
  clearTimeout(noteClearTimer);
  noteRetry.hidden = !retry;
  noteRetry.onclick = retry || null;
  if (text) {
    noteText.textContent = text;
    if (tone) noteEl.dataset.tone = tone;
    else delete noteEl.dataset.tone;
    noteEl.setAttribute("aria-hidden", "false");
    noteEl.classList.add("is-visible");
    syncNoteInset();
  } else {
    noteEl.classList.remove("is-visible");
    noteEl.setAttribute("aria-hidden", "true");
    syncNoteInset();
    noteClearTimer = setTimeout(() => {
      if (!noteEl.classList.contains("is-visible")) noteText.textContent = "";
    }, 240);
  }
}

async function api(path, body, method) {
  const options = { headers: { Authorization: "Bearer " + token }, signal: AbortSignal.timeout(10000) };
  if (body) {
    options.method = method || "POST";
    options.body = JSON.stringify(body);
  }
  const response = await fetch(path, options);
  if (!response.ok) throw response.status;
  return response.status === 202 ? null : response.json();
}

async function act(thread, action, body, key, refused) {
  if (sending.has(key)) return false;
  sending.add(key);
  updateComposerControls(false);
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
  updateComposerControls(false);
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

function draw(data, nodes, customKey) {
  const key = customKey !== undefined ? customKey : JSON.stringify(data);
  if (key === shown) return false;
  const fresh = !shown;
  shown = key;
  content.replaceChildren(...nodes());
  if (fresh) content.scrollTop = scrolled.get(view.name + view.arg) || 0;
  return true;
}

function showHome(data) {
  viewCache.set("home", data);
  storeCatalog(data);
  rememberThreads(data.threads);
  observeAlerts(data.threads);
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
  viewCache.set("agents", data);
  storeCatalog(data);
  rememberThreads(data.threads);
  observeAlerts(data.threads);
  syncAgentsDot(data.threads);
  if (data.background) syncSky(data.background);
  const { threads, projects } = data;
  const active = threads.filter((t) => t.group === "needs" || t.group === "working").length;
  subtitle(threads.length ? (active ? `${active} active · ${threads.length} total` : `${threads.length} total · all quiet`) : "All quiet");
  draw(data, () => {
    if (!threads.length) {
      return [agentsSwitch("agents"), stateCard("Quiet desk right now", "Agent activity across your projects will appear here.", stateIcon("cube"))];
    }
    const names = new Map(projects.map((p) => [p.id, p.name]));
    const blocks = [agentsSwitch("agents")];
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

function segments(cls, label, options, current, pick) {
  const group = el("div", "segments " + cls);
  group.setAttribute("role", "group");
  group.setAttribute("aria-label", label);
  for (const [value, text] of options) {
    const node = button(text, "segment", () => pick(value));
    node.dataset.value = value;
    node.setAttribute("aria-pressed", String(value === current));
    group.append(node);
  }
  return group;
}

function agentsSwitch(current) {
  return segments("view-switch", "Agents view", [["agents", "Agents"], ["history", "History"]], current, (name) => {
    if (name !== view.name) replace("tab=" + name, name === "history" ? "tab-next" : "tab-prev");
  });
}

const SHELVES = [["all", "All"], ["settled", "Settled"], ["archived", "Archived"]];
let historyQuery = "";
let historyShelf = "all";
let historyPage = null;
let historyTyping = 0;

function historyParts() {
  if (historyPage) return historyPage;
  const root = el("div", "history");
  const search = el("div", "picker-search-wrap");
  const glass = shape("svg", { class: "search-icon", viewBox: "0 0 24 24", "aria-hidden": "true" });
  glass.append(shape("circle", { cx: 11, cy: 11, r: 7 }), shape("path", { d: "M20 20l-3.5-3.5" }));
  const input = el("input", "search-box");
  input.type = "search";
  input.placeholder = "Search title, request or reply";
  input.autocomplete = "off";
  input.setAttribute("autocapitalize", "none");
  input.setAttribute("aria-label", "Search history");
  input.addEventListener("input", () => {
    historyQuery = input.value;
    round += 1;
    clearTimeout(timer);
    clearTimeout(historyTyping);
    historyTyping = setTimeout(() => view.name === "history" && poll(), 250);
  });
  search.append(glass, input);
  const shelves = segments("history-shelves", "Show", SHELVES, historyShelf, pickShelf);
  const list = el("div", "history-list");
  root.append(agentsSwitch("history"), search, shelves, list);
  return (historyPage = { root, input, shelves, list });
}

function pickShelf(shelf) {
  historyShelf = shelf;
  for (const node of historyParts().shelves.children) {
    node.setAttribute("aria-pressed", String(node.dataset.value === shelf));
  }
  poll();
}

function startOfDay(date) {
  return new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
}

function daysAgo(at) {
  return Math.round((startOfDay(new Date()) - startOfDay(new Date(at * 1000))) / 86400000);
}

function dayGroup(at) {
  const days = daysAgo(at);
  if (days <= 0) return "Today";
  if (days === 1) return "Yesterday";
  return days < 7 ? "This week" : "Earlier";
}

function ago(at) {
  if (!at) return "";
  const seconds = Math.max(0, Math.floor(Date.now() / 1000) - at);
  if (seconds < 60) return "Just now";
  if (seconds < 3600) return `${Math.floor(seconds / 60)} min ago`;
  if (seconds < 86400) return `${Math.floor(seconds / 3600)} h ago`;
  const days = daysAgo(at);
  return days === 1 ? "Yesterday" : `${days} days ago`;
}

function historyRow(t) {
  const meta = [t.place, t.closed ? "Closed project" : t.modelLabel || t.provider];
  const row = agentRow(t, 0, t.captain?.name || t.title, meta, t.status, { group: t.group });
  row.querySelector(".dot").remove();
  const side = el("span", "row-trailing is-stacked");
  const word = t.archived ? "Archived" : t.group === "finished" ? "Finished" : t.statusLabel;
  const outcome = el("span", "row-outcome", word);
  if (!t.archived) outcome.dataset.group = t.group;
  side.append(el("span", "row-status", ago(t.lastActive)), outcome);
  row.lastChild.replaceWith(side);
  return row;
}

function historyNodes({ threads, more }) {
  if (!threads.length) {
    const query = historyQuery.trim();
    const [title, body] = query
      ? ["No matching threads", `Nothing matched “${query}”. Try a different title, request or reply.`]
      : historyShelf === "archived"
        ? ["No archived threads", "Threads you archive will be kept here."]
        : historyShelf === "settled"
          ? ["No settled threads", "Finished and stopped threads will appear here."]
          : ["No history yet", "Finished, stopped and archived threads will appear here."];
    const clear = query && button("Clear search", "plain-action", () => {
      historyQuery = historyParts().input.value = "";
      poll();
    });
    const card = stateCard(title, body, stateIcon("cube"), clear);
    card.classList.add("is-plain");
    return [card];
  }
  const days = new Map();
  for (const t of threads) {
    const day = dayGroup(t.lastActive);
    if (!days.has(day)) days.set(day, []);
    days.get(day).push(t);
  }
  const blocks = [...days].map(([day, found]) => {
    const section = el("section", "block");
    const card = el("div", "group");
    card.append(...found.map(historyRow));
    section.append(sectionLabel(day, { count: found.length }), card);
    return section;
  });
  if (more) blocks.push(el("p", "hint", `Showing the newest ${threads.length}. Search to find older ones.`));
  return blocks;
}

function showHistory(data) {
  viewCache.set("history", data);
  rememberThreads(data.threads);
  const { root, input, shelves, list } = historyParts();
  if (content.firstElementChild !== root) {
    input.value = historyQuery;
    content.replaceChildren(root);
  }
  subtitle(data.counts.all === 1 ? "1 thread" : `${data.counts.all} threads`);
  for (const node of shelves.children) {
    const name = SHELVES.find(([value]) => value === node.dataset.value)[1];
    node.textContent = `${name} ${data.counts[node.dataset.value]}`;
  }
  const minute = Math.floor(Date.now() / 60000);
  const key = JSON.stringify([data, historyQuery.trim(), historyShelf, minute]);
  if (key === shown) return;
  shown = key;
  list.replaceChildren(...historyNodes(data));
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

function usageResetCopy(win, now) {
  const rem = Math.max(0, Math.min(100, Number(win.remaining) || 0));
  const used = Math.max(0, Math.round(100 - rem));
  const resetAt = typeof win.resetsAt === "number" ? win.resetsAt : null;
  if (resetAt === null) return "";
  const dur = formatDuration(resetAt - now);
  return dur === "soon" ? "Resets soon" : used > 0 ? `+${used}% in ${dur}` : `Resets in ${dur}`;
}

function showUsage(data) {
  usageCache = data;
  viewCache.set("usage", data);
  const providers = Array.isArray(data?.providers) ? data.providers : [];
  const hasAny = providers.some((p) => Array.isArray(p.limits) && p.limits.length > 0);
  const now = typeof data?.now === "number" ? data.now : Math.floor(Date.now() / 1000);
  subtitle("Plan limits");
  const drawKey = "usage:" + JSON.stringify(
    providers.map((p) => [
      p.id,
      (p.limits || []).map((w) => [w.window, w.label, Math.round(Number(w.remaining) || 0), w.resetsAt]),
    ]),
  );
  const rebuilt = draw(data, () => {
    usageResetEls.clear();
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
        let markEl = null;
        if (typeof win.paceLeft === "number") {
          markEl = el("span", "usage-pace-mark");
          markEl.style.left = `${Math.max(0, Math.min(100, win.paceLeft))}%`;
          track.append(markEl);
        }
        wrap.append(top, track);
        const resetCopy = usageResetCopy(win, now);
        const pace = paceText(rem, win.paceLeft);
        let paceEl = null;
        if (resetCopy || pace) {
          const meta = el("div", "usage-meta");
          let textEl = null;
          if (resetCopy) {
            const resetEl = el("span", "usage-reset");
            textEl = el("span", "", resetCopy);
            resetEl.append(icon("refresh", ""), textEl);
            meta.append(resetEl);
          } else {
            meta.append(el("span"));
          }
          if (pace) {
            paceEl = el("span", "usage-pace", pace);
            meta.append(paceEl);
          }
          usageResetEls.set(`${prov.id}:${win.window || win.label}`, { textEl, markEl, paceEl, rem, win });
          wrap.append(meta);
        } else if (markEl) {
          usageResetEls.set(`${prov.id}:${win.window || win.label}`, { textEl: null, markEl, paceEl: null, rem, win });
        }
        card.append(wrap);
      }
      return card;
    });
  }, drawKey);
  if (!rebuilt) {
    for (const prov of providers) {
      for (const win of prov.limits || []) {
        const slot = usageResetEls.get(`${prov.id}:${win.window || win.label}`);
        if (!slot) continue;
        if (slot.textEl) {
          const next = usageResetCopy(win, now);
          if (next && slot.textEl.textContent !== next) slot.textEl.textContent = next;
        }
        if (slot.markEl && typeof win.paceLeft === "number") {
          const left = `${Math.max(0, Math.min(100, win.paceLeft))}%`;
          if (slot.markEl.style.left !== left) slot.markEl.style.left = left;
        }
        if (slot.paceEl) {
          const pText = paceText(slot.rem, win.paceLeft);
          if (pText && slot.paceEl.textContent !== pText) slot.paceEl.textContent = pText;
        }
      }
    }
  }
}

function settingsScreens() {
  const groups = settingsData.groups.map((group) => ({
    label: group.label,
    screens: group.screens.map((screen) =>
      screen.id === "phone-alerts" ? { ...screen, summary: phoneAlertsSummary() } : screen,
    ),
  }));
  const mine = look();
  const forced = Boolean(motionMedia?.matches);
  const appearance = {
    id: "appearance",
    title: "Appearance",
    summary: THEMES.find(([value]) => value === mine.theme)?.[1] || "Auto",
    footer: "Changes this phone only. Your Mac stays as it is.",
    rows: [
      { local: "theme", label: "Theme", value: mine.theme, options: THEMES },
      { local: "accent", label: "Accent color", value: mine.accent, options: ACCENTS, swatches: true },
      { local: "background", label: "Background", value: mine.background, options: SCENES },
      { local: "motion", label: "Reduce motion", note: forced ? "Set by this phone's settings" : "", value: forced || mine.motion, fixed: forced },
      { local: "", action: "reset", label: "Match my Mac", note: Object.keys(myLook).length ? "" : "Following your Mac", fixed: !Object.keys(myLook).length },
    ],
  };
  const second = groups.find((group) => !group.label);
  second.screens.unshift(appearance);
  return groups;
}

const allScreens = () => (settingsData ? settingsScreens().flatMap((group) => group.screens) : []);
const editable = (row) => Boolean(row.field || row.local !== undefined || row.action);
const canChange = (screen) => screen.id === "phone-alerts" || screen.rows.some(editable);
const settingsRow = (field) => allScreens().flatMap((screen) => screen.rows).find((row) => row.field === field);

const sameValue = (a, b) => (a && typeof a === "object"
  ? Object.keys({ ...a, ...b }).every((key) => a[key] === b?.[key])
  : a === b);

function saveSetting(field, value) {
  const row = settingsRow(field);
  if (!row || offline || sameValue(saving.has(field) ? saving.get(field) : row.value, value)) return;
  saving.set(field, value);
  round += 1;
  clearTimeout(timer);
  note(`Saving “${row.label}”…`);
  paintSettings();
  if (!flushingSettings) flushSettings();
}

async function flushSettings() {
  flushingSettings = true;
  let failed = false;
  while (saving.size) {
    const [field, value] = saving.entries().next().value;
    const row = settingsRow(field);
    if (!row) {
      saving.delete(field);
      continue;
    }
    try {
      settingsData = await api("/api/settings", { field, value, was: row.value }, "PATCH");
      viewCache.set("settings", settingsData);
      if (sameValue(saving.get(field), value)) saving.delete(field);
    } catch (error) {
      saving.delete(field);
      if (error === 401) {
        saving.clear();
        flushingSettings = false;
        return signedOut();
      }
      failed = true;
      if (error === 409) note("That changed on your Mac. Showing the latest.");
      else note("Couldn’t save. Reverted.", "error", () => saveSetting(field, value));
    }
    paintSettings();
  }
  flushingSettings = false;
  if (!failed) {
    note("Saved to Leo Code on your Mac", "good");
    noteClearTimer = setTimeout(() => note(""), 1800);
  }
  poll();
}

function chevron() {
  return icon("chevron", "row-chevron");
}

function settingLabel(title) {
  const label = el("span", "label");
  const name = el("span", "name", title);
  const sub = el("span", "meta");
  label.append(name, sub);
  return { label, set: (text, hint) => {
    if (name.textContent !== text) name.textContent = text;
    if (sub.textContent !== (hint || "")) sub.textContent = hint || "";
    sub.hidden = !hint;
  } };
}

function settingRow(first) {
  let row = first;
  const text = settingLabel(row.label);
  const value = el("span", "setting-value");
  const current = () => (saving.has(row.field) ? saving.get(row.field) : row.value);
  const change = (next) => (row.field ? saveSetting(row.field, next) : setLook(row.local, next));
  const locked = () => Boolean(row.fixed || (row.field && offline));
  let node;
  let update = () => {};

  if (row.screen) {
    node = button("", "row setting", () => go("s=" + row.screen));
    node.append(text.label, value);
    if (row.lock) node.append(icon("lock", "setting-lock"));
    node.append(chevron());
    update = () => (value.textContent = row.value);
  } else if (row.action === "reset") {
    node = button("", "row setting", () => setLook(""));
    node.append(text.label);
    update = () => (node.disabled = locked());
  } else if (row.action === "favorites" || row.field === "model") {
    node = button("", "row setting", async () => {
      await openPicker();
      if (row.action === "favorites") {
        pickerTab = "favorites";
        renderPicker();
      }
    });
    node.append(text.label, value, chevron());
    update = () => {
      const chosen = current();
      value.textContent = row.action ? row.value : saving.has(row.field) ? `${labelForModel(chosen.provider, chosen.model)} · ${labelForEffort(chosen.provider, chosen.effort)}` : row.text;
      node.disabled = offline;
    };
  } else if (row.options) {
    node = el("div", "row setting stacked");
    const group = el("div", row.swatches ? "swatches" : "segments");
    group.setAttribute("role", "group");
    const picks = row.options.map(([choice, name]) => {
      const pick = button(row.swatches ? "" : name, row.swatches ? "swatch " + (choice || "default") : "segment", () => change(choice));
      if (row.swatches) pick.setAttribute("aria-label", name);
      group.append(pick);
      return pick;
    });
    node.append(text.label, group);
    update = () => {
      group.setAttribute("aria-label", row.label);
      picks.forEach((pick, at) => {
        pick.setAttribute("aria-pressed", String(row.options[at][0] === current()));
        pick.disabled = locked();
      });
    };
  } else if (typeof row.value === "boolean") {
    node = button("", "row setting", () => change(!current()));
    node.setAttribute("role", "switch");
    node.append(text.label, el("span", "switch"));
    update = () => {
      node.setAttribute("aria-checked", String(current()));
      node.disabled = locked();
    };
  } else {
    node = el("div", "row setting");
    node.append(text.label, value);
    if (row.lock) node.append(icon("lock", "setting-lock"));
    update = () => (value.textContent = row.value);
  }

  const set = (next) => {
    row = next;
    text.set(row.label, row.note);
    update();
  };
  set(first);
  return { node, set };
}

function settingsList() {
  const needle = searching ? query.trim().toLowerCase() : "";
  const found = [];
  for (const group of settingsScreens()) {
    const rows = [];
    for (const screen of group.screens) {
      if (editableOnly && !canChange(screen)) continue;
      const hits = needle ? screen.rows.filter((row) => `${row.label} ${row.note || ""}`.toLowerCase().includes(needle)) : [];
      if (needle && !hits.length && !screen.title.toLowerCase().includes(needle)) continue;
      rows.push({
        screen: screen.id,
        label: screen.title,
        note: needle ? hits.slice(0, 3).map((row) => row.label).join(", ") : canChange(screen) ? "" : "View on phone",
        value: screen.summary,
        lock: !canChange(screen),
      });
    }
    if (rows.length) found.push({ label: needle ? "" : group.label, rows, footer: "" });
  }
  return found;
}

function paintSettings() {
  if (view.name === "setting" && view.arg === "phone-alerts") return paintPhoneAlerts();
  if (!settingsData || (view.name !== "settings" && view.name !== "setting")) return;
  let sections;
  if (view.name === "settings") {
    sections = settingsList();
  } else {
    const screen = allScreens().find((found) => found.id === view.arg);
    if (!screen) return replace("tab=settings");
    byId("title").textContent = screen.title;
    sections = [{ label: "", rows: screen.rows, footer: screen.footer }];
  }
  const top = view.name === "settings" && searching ? [searchField] : [];
  const signature = "settings:" + top.length + JSON.stringify(sections.map((section) => [
    section.label,
    section.rows.map((row) => [row.screen, row.field, row.local, row.action, row.lock, Boolean(row.options), typeof row.value, row.options ? row.options : row.screen || row.field || row.local ? "" : row.label]),
  ]));
  if (signature === shown) {
    let at = 0;
    for (const section of sections) {
      for (const row of section.rows) settingsViews[at++].set(row);
    }
    return;
  }
  const focused = document.activeElement === searchField;
  const fresh = !shown;
  shown = signature;
  settingsViews = [];
  const blocks = sections.map((section) => {
    const block = el("section", "block");
    if (section.label) block.append(sectionLabel(section.label));
    const card = el("div", "group");
    for (const row of section.rows) {
      const made = settingRow(row);
      settingsViews.push(made);
      card.append(made.node);
    }
    if (!section.rows.length) card.append(el("p", "hint", "Nothing here yet."));
    block.append(card);
    if (section.footer) block.append(el("p", "setting-footer", section.footer));
    return block;
  });
  if (!blocks.length) {
    const clear = button("Clear", "", () => {
      query = searchField.value = "";
      editableOnly = false;
      syncSearch();
      paintSettings();
    });
    blocks.push(stateCard("No settings match", query ? `Nothing matches “${query}”.` : "Nothing to change here.", null, clear));
  }
  place([...top, ...blocks]);
  if (focused) searchField.focus({ preventScroll: true });
  if (fresh) content.scrollTop = scrolled.get(view.name + view.arg) || 0;
}

function syncSearch() {
  const list = view.name === "settings" && Boolean(token);
  filterBtn.hidden = searchBtn.hidden = !list;
  filterBtn.setAttribute("aria-pressed", String(editableOnly));
  searchBtn.setAttribute("aria-expanded", String(searching));
  if (list) {
    headerActions.hidden = false;
    pillDivider.hidden = false;
  }
}

function toggleSearch() {
  searching = !searching;
  if (!searching) query = searchField.value = "";
  syncSearch();
  paintSettings();
  if (searching) searchField.focus({ preventScroll: true });
}

function showSettings(data) {
  settingsData = data;
  viewCache.set("settings", data);
  followMac(data);
  if (data.background) syncSky(data.background);
  paintSettings();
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
  updateComposerControls(false);
  draw([project.id, project.name, data.providers.length], () => {
    if (!data.providers.length) {
      return [stateCard("No providers available", "Turn on Claude Code, Codex, or Antigravity in Settings on your Mac.")];
    }
    return [landing(project.name)];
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
  viewCache.set("add:" + found.path, found);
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
  if (item.questions && !item.locked) {
    questions(card, item);
    return card;
  }
  for (const text of item.questions ? item.questions.map((q) => q.question) : [item.text]) card.append(el("strong", "", text));
  if (item.detail) card.append(el("pre", "", item.detail));
  if (item.diff) card.append(el("pre", "", item.diff));
  if (item.locked) {
    card.append(el("p", "meta", "Answer this on your Mac"));
  } else if (item.waiting) {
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

function bindDisclosure(fold, head, key, body, startOpen, onCloseExtra) {
  fold.open = startOpen;
  fold.dataset.open = startOpen ? "true" : "false";
  head.setAttribute("aria-expanded", String(startOpen));
  let closeTimer = 0;
  head.addEventListener("click", (event) => {
    event.preventDefault();
    clearTimeout(closeTimer);
    const opening = fold.dataset.open !== "true";
    if (opening) {
      unfolded.add(key);
      fold.open = true;
      head.setAttribute("aria-expanded", "true");
      if (reducedMotion()) {
        fold.dataset.open = "true";
      } else {
        fold.dataset.open = "false";
        requestAnimationFrame(() => {
          requestAnimationFrame(() => {
            if (unfolded.has(key)) fold.dataset.open = "true";
          });
        });
      }
    } else {
      unfolded.delete(key);
      if (onCloseExtra) onCloseExtra();
      fold.dataset.open = "false";
      head.setAttribute("aria-expanded", "false");
      if (reducedMotion()) {
        fold.open = false;
      } else {
        const done = () => {
          if (fold.dataset.open === "false") fold.open = false;
        };
        body.addEventListener("transitionend", done, { once: true });
        closeTimer = setTimeout(done, 280);
      }
    }
  });
}

function toolNode(item, insideGroup) {
  const firstLine = (item.text || "").split("\n")[0];
  if (item.detail || item.diff) {
    const fold = el("details", item.failed ? "tool-item failed" : "tool-item");
    const head = el("summary");
    if (!insideGroup) head.append(icon("wrench", "tool-ico"));
    head.append(el("span", "tool-label", firstLine), icon("chevronDown", "tool-chevron"));
    const body = el("div", "tool-collapse");
    const inner = el("div", "tool-collapse-inner");
    inner.append(el("pre", "", item.diff || item.detail));
    body.append(inner);
    bindDisclosure(fold, head, item.id, body, unfolded.has(item.id));
    fold.append(head, body);
    return fold;
  }
  return el("div", item.failed ? "tool-line failed" : "tool-line", firstLine);
}

function toolGroup(run) {
  const groupKey = "group:" + run[0].id;
  if (!promotedGroups.has(groupKey) && run.some((i) => unfolded.has(i.id))) {
    promotedGroups.add(groupKey);
    unfolded.add(groupKey);
  }
  const hasFailed = run.some((i) => i.failed);
  const fold = el("details", hasFailed ? "tool-group has-failed" : "tool-group");
  const head = el("summary");
  head.append(icon("wrench", "tool-ico"), el("span", "tool-summary-text", toolSummary(run)), icon("chevronDown", "tool-chevron"));
  const body = el("div", "tool-collapse");
  const inner = el("div", "tool-collapse-inner");
  const list = el("div", "tool-list");
  for (const item of run) list.append(toolNode(item, true));
  inner.append(list);
  body.append(inner);
  bindDisclosure(fold, head, groupKey, body, unfolded.has(groupKey));
  fold.append(head, body);
  return fold;
}

function entry(item) {
  if (item.kind === "approval") return approval(item);
  if (item.kind === "tool") return toolNode(item, false);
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

const ATTACHMENT_REF_RE = /@"([^"\n]*\/attachments\/[^"\n]*)"|@([^\s"]*\/attachments\/\S+)|"([^"\n]*\/attachments\/[^"\n]*)"/g;

function stripAttachmentRefs(raw) {
  return raw.replace(ATTACHMENT_REF_RE, "").trim();
}

// Attached files reach the agent as @"path" or @path (or legacy bare "path"); render chips instead of Mac paths.
function userBubble(item) {
  const files = [];
  const text = item.text
    .replace(ATTACHMENT_REF_RE, (_, q, bare, legacy) => {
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

function pendingBubble(entry) {
  const bubble = el("div", "user is-sending");
  if (entry.text) bubble.append(el("div", "", entry.text));
  if (entry.files?.length) {
    const chips = el("div", "sent-files");
    chips.append(...entry.files.map((name) => el("span", "sent-file", name)));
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

function syncReadonly(thread) {
  const locked = Boolean(thread?.archived || thread?.closed);
  readonlyBar.classList.toggle("is-visible", locked);
  readonlyBar.setAttribute("aria-hidden", String(!locked));
  readonlyBar.inert = !locked;
  if (!locked) return;
  byId("readonly-text").textContent = thread.closed ? "This project is closed on your Mac" : "This thread is archived";
  unarchiveBtn.hidden = !thread.archived || Boolean(thread.parent);
  unarchiveBtn.disabled = sending.has("unarchive" + current);
  document.documentElement.style.setProperty("--composer-h", `${readonlyBar.offsetHeight + 12}px`);
}

function headerFromThread(thread) {
  byId("title").textContent = thread.captain?.name || thread.title || "";
  const projName = projectsCache.find((p) => p.id === thread.project)?.name;
  const statusText = thread.archived ? "Archived" : thread.statusLabel || STATUS_LABELS[thread.status] || thread.status || "";
  subtitle([statusText, projName, thread.provider].filter(Boolean).join(" · "));
  const face = JSON.stringify([current, thread.art, thread.engine, thread.status]);
  if (byId("agent").dataset.face !== face) {
    byId("agent").dataset.face = face;
    byId("agent").replaceChildren(mark(thread, thread.status));
  }
  byId("agent").hidden = false;
}

function showThread(data) {
  viewCache.set("thread:" + current, data);
  const thread = data.thread;
  activeThread = thread;
  rowPreview.set(thread.id, thread);
  rememberThreads(thread.crew);
  const locked = Boolean(thread.archived || thread.closed);
  if (locked && pickerOpen) closePicker(false);
  if (data.background) syncSky(data.background);
  headerFromThread(thread);
  workers = thread.workers;
  const showStop = !locked && Boolean(thread.busy || workers);
  stopBtn.hidden = !showStop;
  stopBtn.disabled = sending.has("stop" + current);
  pillDivider.hidden = !showStop;
  chatNewBtn.hidden = Boolean(thread.closed);
  headerActions.hidden = Boolean(thread.closed) && !showStop;
  updateComposerControls(false);
  if (pickerOpen) renderPicker();
  if (data.items) {
    items = data.items;
    rev = data.rev;
  }
  const outbound = pendingOutbound.get(current) || [];
  const key = current + JSON.stringify([locked, items, thread.status, thread.queue, thread.crew, thread.model, thread.effort, outbound]);
  if (key === shown) return;
  const isInitial = seededThread !== current;
  const atEnd = isInitial || pinnedToBottom;
  shown = key;
  const crew = new Map(thread.crew.map((agent) => [agent.id, agent]));
  const nodes = [];
  let arrivedNew = false;
  for (let i = 0; i < items.length; ) {
    if (items[i].kind === "tool") {
      let j = i;
      while (j < items.length && items[j].kind === "tool") j += 1;
      const run = items.slice(i, j);
      const groupId = "group:" + run[0].id;
      const isNew = !isInitial && !run.some((step) => seenItemIds.has(step.id));
      if (isNew) arrivedNew = true;
      seenItemIds.add(groupId);
      for (const step of run) seenItemIds.add(step.id);
      if (run.length >= 2) nodes.push(cached(groupId, run, () => toolGroup(run), isNew));
      else nodes.push(cached(run[0].id, run[0], () => toolNode(run[0], false), isNew));
      i = j;
      continue;
    }
    const item = items[i];
    const isNew = !isInitial && !seenItemIds.has(item.id);
    if (isNew) arrivedNew = true;
    seenItemIds.add(item.id);
    let enriched = item;
    if (item.kind === "child") enriched = { ...item, agent: crew.get(item.thread) };
    else if (locked && item.waiting) enriched = { ...item, locked: true };
    nodes.push(cached(item.id, enriched, () => entry(enriched), isNew));
    i += 1;
  }
  seededThread = current;
  const serverUsers = items.filter((i) => i.kind === "user");
  const matchedServerText = new Set(
    serverUsers.map((i) => stripAttachmentRefs(i.text)).concat((thread.queue || []).map((q) => stripAttachmentRefs(q))),
  );
  const serverCount = serverUsers.length + (thread.queue || []).length;
  const keptOutbound = outbound.filter((o) => {
    if (!o.confirmed) return true;
    if (o.text) return !matchedServerText.has(o.text);
    return serverCount <= (o.baseCount ?? -1);
  });
  if (keptOutbound.length !== outbound.length) {
    if (keptOutbound.length) pendingOutbound.set(current, keptOutbound);
    else pendingOutbound.delete(current);
  }
  for (const text of thread.queue) nodes.push(cached("queue:" + text, text, () => el("div", "user queued", "Queued: " + text), false));
  for (const out of keptOutbound) nodes.push(cached("out:" + out.id, out, () => pendingBubble(out), true));
  if (thread.status === "Running") {
    if (!workingNode) {
      workingNode = el("div", "working");
      workingNode.append(el("span", "pulse"), "Working…");
    }
    nodes.push(workingNode);
  }
  if (!nodes.length) {
    nodes.push(landing(projectsCache.find((p) => p.id === thread.project)?.name, thread.captain));
  }
  place(nodes);
  if (atEnd) {
    content.scrollTop = content.scrollHeight;
    pinnedToBottom = true;
    const question = isInitial && !locked && items.findLast((item) => item.waiting && item.questions && !item.locked);
    const top = question ? Math.max(0, built.get(question.id).node.offsetTop - 108) : Infinity;
    if (top < content.scrollTop) {
      content.scrollTop = top;
      pinnedToBottom = false;
    }
    setJumpVisible(false);
  } else if (arrivedNew) {
    hasUnseenReply = true;
    setJumpVisible(true);
  }
}

const screens = {
  home: showHome,
  agents: showAgents,
  history: showHistory,
  usage: showUsage,
  thread: showThread,
  new: showNew,
  add: showAdd,
  settings: showSettings,
  setting: showSettings,
};

function fetched(at) {
  if (at.name === "thread") return api(`/api/threads/${at.arg}?rev=${rev}`);
  if (at.name === "add") return api("/api/folders", { path: at.arg });
  if (at.name === "history") return api("/api/history", { query: historyQuery, shelf: historyShelf });
  if (at.name === "usage") return api("/api/usage");
  if (at.name === "settings" || at.name === "setting") return api("/api/settings");
  return api("/api/threads");
}

async function poll() {
  clearTimeout(timer);
  const mine = ++round;
  const at = view;
  try {
    art ||= await api("/art.json");
    if ((at.name === "thread" || at.name === "usage" || at.name === "setting" || at.name === "settings" || at.name === "history") && (!catalogLoaded || (document.visibilityState === "visible" && Date.now() - lastBgPoll > 3000))) {
      lastBgPoll = Date.now();
      api("/api/threads").then((list) => {
        if (list) {
          storeCatalog(list);
          rememberThreads(list.threads);
          observeAlerts(list.threads);
          syncAgentsDot(list.threads || []);
          if (list.background) syncSky(list.background);
          updateComposerControls(false);
        }
      }).catch(() => {});
    }
    const data = await fetched(at);
    if (mine !== round) return;
    if (failures) note("");
    failures = 0;
    offline = false;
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
    if (at.name === "settings" || at.name === "setting") {
      offline = true;
      paintSettings();
      note(settingsData ? OFFLINE : "Cannot reach your Mac. Retrying…");
    } else {
      note("Cannot reach your Mac. Retrying…", "error");
    }
  }
  const pause = at.name === "history" && !failures ? 10000 : failures < 10 ? 2000 : 30000;
  if (mine === round) timer = setTimeout(poll, held ? 500 : pause);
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
  keep("");
  seenThreads = null;
  dismissBanner();
  bannerQueue = [];
  pushState.subscribed = false;
  pushState.endpoint = "";
  closePicker(false);
  closeProjectSheet(false);
  revokeAllMedia();
  content.replaceChildren(pairCard());
  shown = "";
  activeThread = null;
  setComposerVisible(false);
  syncReadonly(null);
  setTabbarVisible(false);
  headerActions.hidden = true;
  settingsData = null;
  note("");
}

function parse(hash) {
  if (hash.get("t")) return { name: "thread", arg: encodeURIComponent(hash.get("t")) };
  if (hash.get("new")) return { name: "new", arg: hash.get("new") };
  if (hash.has("add")) return { name: "add", arg: hash.get("add") };
  if (hash.get("s")) return { name: "setting", arg: hash.get("s") };
  const tab = hash.get("tab");
  if (tab === "agents" || tab === "history" || tab === "usage" || tab === "settings") return { name: tab, arg: "" };
  return { name: "home", arg: "" };
}

function syncTabs(name) {
  const show = (isTabView(name) || name === "setting") && Boolean(token);
  setTabbarVisible(show);
  if (!show) return;
  const idx = TAB_INDEX[name] ?? 0;
  tabIndicator.style.setProperty("--tab-index", String(idx));
  tabbar.style.setProperty("--tab-index", String(idx));
  for (const btn of tabbar.querySelectorAll(".tab-btn")) {
    const tab = name === "setting" ? "settings" : name === "history" ? "agents" : name;
    btn.setAttribute("aria-selected", String(btn.dataset.tab === tab));
  }
}

function applyNavAnimation(dir) {
  content.classList.remove("nav-forward", "nav-back", "nav-tab-next", "nav-tab-prev");
  if (!dir || reducedMotion()) return;
  void content.offsetWidth;
  content.classList.add("nav-" + dir);
}

function route() {
  const hash = new URLSearchParams(location.hash.slice(1));
  if (hash.get("token")) {
    token = hash.get("token");
    keep(token);
    history.replaceState(null, "", "/");
  }
  closePicker(false);
  closeProjectSheet(false);
  if (shown && view.name !== "thread") scrolled.set(view.name + view.arg, content.scrollTop);
  const prevView = view;
  view = parse(new URLSearchParams(location.hash.slice(1)));
  current = view.name === "thread" ? view.arg : "";
  activeThread = null;
  seededThread = "";
  seenItemIds.clear();
  rev = "";
  shown = "";
  items = [];
  built.clear();
  workingNode = null;
  hasUnseenReply = false;
  pinnedToBottom = true;
  failures = 0;
  const tabView = isTabView(view.name);
  const chatView = view.name === "thread" || view.name === "new";
  headerEl.dataset.mode = tabView ? "tab" : chatView ? "chat" : "sub";
  headerEl.classList.remove("is-scrolled");
  content.classList.toggle("chat", chatView);
  content.classList.toggle("sub", view.name === "add" || view.name === "setting");
  content.classList.toggle("tabbed", view.name === "setting");
  applyNavAnimation(navDir);
  navDir = "";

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
    history: "Agents",
    usage: "Usage",
    settings: "Settings",
    setting: "Settings",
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
  } else if (view.name === "thread") {
    const preview = rowPreview.get(decodeURIComponent(current)) || viewCache.get(viewKey(view))?.thread;
    if (preview) headerFromThread(preview);
  }

  if (view.name === "thread" && bannerCurrent && bannerCurrent.thread.id === decodeURIComponent(current)) {
    dismissBanner();
  }
  if (token) {
    note("");
    if (view.name === "setting" && view.arg === "phone-alerts") {
      if (settingsData) showSettings(settingsData);
      else paintPhoneAlerts();
      refreshPushState();
    } else {
      const cachedData = viewCache.get(view.name === "setting" ? "settings" : viewKey(view));
      if (view.name === "usage" && (cachedData || usageCache)) {
        showUsage(cachedData || usageCache);
      } else if (cachedData && screens[view.name]) {
        screens[view.name](cachedData);
      } else {
        content.replaceChildren(loadingSkeleton());
      }
    }
    if (prevView.name !== view.name || prevView.arg !== view.arg) {
      if (!chatView) content.scrollTop = scrolled.get(view.name + view.arg) || 0;
    }
  } else {
    byId("title").textContent = "Leo Code";
    content.replaceChildren(pairCard());
    note("");
  }
  syncTabs(view.name);
  syncSearch();
  setJumpVisible(false);
  updateComposerControls(false);
  if (token) {
    ensureSW();
    if (!pushState.loaded) refreshPushState();
    poll();
  }
}

function go(hash, add) {
  const depth = (history.state?.depth || 0) + 1;
  lastDepth = depth;
  navDir = "forward";
  history.pushState({ depth, add }, "", "#" + hash);
  route();
}

function replace(hash, dir) {
  navDir = dir || "";
  history.replaceState(history.state, "", hash ? "#" + hash : "/");
  route();
}

content.addEventListener("scroll", () => {
  headerEl.classList.toggle("is-scrolled", content.scrollTop > 8);
  if (current) {
    pinnedToBottom = content.scrollHeight - content.scrollTop - content.clientHeight < 96;
    if (pinnedToBottom) setJumpVisible(false);
  }
}, { passive: true });

jumpLatestBtn.addEventListener("click", () => {
  pinnedToBottom = true;
  setJumpVisible(false);
  content.scrollTo({ top: content.scrollHeight, behavior: reducedMotion() ? "auto" : "smooth" });
});

for (const btn of tabbar.querySelectorAll(".tab-btn")) {
  btn.addEventListener("click", () => {
    const target = btn.dataset.tab;
    if (!target || view.name === target) return;
    const fromIdx = TAB_INDEX[view.name] ?? 0;
    const toIdx = TAB_INDEX[target] ?? 0;
    if (target === "settings" && view.name === "setting" && history.state?.depth > 0) {
      navDir = "back";
      return history.back();
    }
    replace(target === "home" ? "" : "tab=" + target, toIdx >= fromIdx ? "tab-next" : "tab-prev");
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
    if (bannerCurrent) dismissBanner();
    else if (pickerOpen) closePicker(true);
    else if (projectSheetOpen) closeProjectSheet(true);
    else if (view.name === "setting") byId("back").click();
    else if (view.name === "settings" && searching) toggleSearch();
  }
});
window.addEventListener("resize", () => {
  if (composer.classList.contains("is-visible")) syncComposerLayout(false);
});
noteClose.addEventListener("click", () => note(""));
notifyOpen.addEventListener("click", () => {
  const target = bannerCurrent?.thread?.id;
  dismissBanner();
  if (target) go("t=" + encodeURIComponent(target));
});
notifyBanner.addEventListener("click", (event) => {
  if (event.target === notifyOpen) return;
  dismissBanner();
});
if ("serviceWorker" in navigator) {
  navigator.serviceWorker.addEventListener("message", (event) => {
    if (event.data?.type === "open-thread") {
      const target = typeof event.data.thread === "string" ? event.data.thread : "";
      if (target && token) go("t=" + encodeURIComponent(target));
      else if (token) replace("");
    }
  });
}
filterBtn.addEventListener("click", () => {
  editableOnly = !editableOnly;
  syncSearch();
  paintSettings();
});
searchBtn.addEventListener("click", () => toggleSearch());
searchField.addEventListener("input", () => {
  query = searchField.value;
  paintSettings();
});
byId("back").addEventListener("click", () => {
  navDir = "back";
  if (history.state?.depth > 0) history.back();
  else replace(view.name === "setting" ? "tab=settings" : "", "back");
});
stopBtn.addEventListener("click", () => {
  if (workers && !confirm(`Stop this agent and its ${workers} working agent${workers > 1 ? "s" : ""}?`)) return;
  stopBtn.disabled = true;
  act(current, "stop", {}, "stop" + current, {});
});
unarchiveBtn.addEventListener("click", () => {
  unarchiveBtn.disabled = true;
  act(current, "unarchive", {}, "unarchive" + current, {});
});
attachBtn.addEventListener("click", () => attachInput.click());
attachInput.addEventListener("change", () => {
  if (attachInput.files?.length) uploadSelectedFiles(attachInput.files);
  attachInput.value = "";
});
modelChip.addEventListener("click", () => (pickerOpen ? closePicker(true) : openPicker()));
byId("picker-close").addEventListener("click", () => closePicker(true));
pickerBackdrop.addEventListener("click", () => closePicker(true));
byId("project-close").addEventListener("click", () => closeProjectSheet(true));
projectBackdrop.addEventListener("click", () => closeProjectSheet(true));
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
  const sentLabels = files.map((f) => (f.image ? "Image" : f.name));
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
    updateComposerControls(false);
    try {
      const made = await api(`/api/projects/${encodeURIComponent(projectId)}/threads`, body);
      draft = null;
      unsent.delete(key);
      clearSentFiles(key, sentLocalIds);
      sending.delete("send" + key);
      if (view.name === "new" && view.arg === projectId) {
        message.value = "";
        syncComposerLayout(false);
        replace(made.thread ? "t=" + made.thread : "", "forward");
      }
      return;
    } catch (error) {
      sending.delete("send" + key);
      updateComposerControls(false);
      if (error === 401) return signedOut();
      if (error === 404) return note("That project is no longer open on your Mac.", "error");
      if (error === 409) return note(OFF, "error");
      if (error === 413) return note("Attachments exceed the size limit.", "error");
      return note(error === 400 ? LEO_ONLY : "That did not go through. Try again.", "error");
    }
  }

  const thread = current;
  const reqId = draftId(thread, text, attachments);
  const body = { text, id: reqId };
  if (attachments.length) body.attachments = attachments;
  const savedDraftText = message.value;
  const outItem = {
    id: reqId,
    text,
    files: sentLabels,
    confirmed: false,
    baseCount: items.filter((i) => i.kind === "user").length + (activeThread?.queue?.length || 0),
  };
  const list = pendingOutbound.get(thread) || [];
  list.push(outItem);
  pendingOutbound.set(thread, list);

  draft = null;
  unsent.delete(thread);
  clearSentFiles(thread, sentLocalIds);
  if (current === thread) {
    message.value = "";
    pinnedToBottom = true;
    setJumpVisible(false);
    updateComposerControls(true);
    if (activeThread) {
      shown = "";
      showThread({ thread: activeThread, items, rev });
    }
  }

  const sent = await act(thread, "messages", body, "send" + reqId, {
    400: LEO_ONLY,
    403: WALLED_FILE,
    409: OFF,
    413: "Attachments exceed the size limit.",
  });
  if (sent) {
    outItem.confirmed = true;
    return;
  }
  const curOut = pendingOutbound.get(thread) || [];
  const nextOut = curOut.filter((o) => o.id !== reqId);
  if (nextOut.length) pendingOutbound.set(thread, nextOut);
  else pendingOutbound.delete(thread);
  if (!unsent.get(thread)) {
    unsent.set(thread, savedDraftText);
    if (current === thread && !message.value) {
      message.value = savedDraftText;
      updateComposerControls(true);
    }
  }
  if (current === thread && activeThread) {
    shown = "";
    showThread({ thread: activeThread, items, rev });
  }
});
message.addEventListener("input", () => {
  const key = draftKey();
  if (key) unsent.set(key, message.value);
  if (!message.value) draft = null;
  syncComposerLayout(true);
});
window.addEventListener("popstate", () => {
  const depth = history.state?.depth || 0;
  navDir = depth < lastDepth ? "back" : "forward";
  lastDepth = depth;
  route();
});
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "visible" && token) {
    failures = 0;
    poll();
  }
});
applyLook();
route();
