"use strict";

const byId = (id) => document.getElementById(id);
const headerEl = byId("header");
const content = byId("content");
const ptrEl = byId("ptr");
const ptrArc = ptrEl?.querySelector(".ptr-arc");
const tabbar = byId("tabbar");
const tabIndicator = byId("tab-indicator");
const agentsDot = byId("agents-dot");
const composeFab = byId("compose-fab");
const headerActions = byId("header-actions");
const addProjectBtn = byId("add-project-btn");
const addMacBtn = byId("add-mac-btn");
const LEVELS = ["look", "send", "approve"];
const NOT_ALLOWED = "This device is not allowed to do that. Change it on your Mac in Settings, Environments.";
let level = "approve";
const may = (need) => LEVELS.indexOf(level) >= LEVELS.indexOf(need);
const levelMin = (a, b) => LEVELS[Math.min(Math.max(0, LEVELS.indexOf(a)), Math.max(0, LEVELS.indexOf(b)))] || "look";
const LEVEL_LABELS = { look: "Look only", send: "Send work", approve: "Send and approve" };

function setLevel(value) {
  if (value === undefined) return;
  const next = LEVELS.includes(value) ? value : "look";
  if (next === level) return;
  level = next;
  composeFab.hidden = !may("send");
  if (view.name === "home") addProjectBtn.hidden = headerActions.hidden = !may("approve");
  if (view.name === "setting" && view.arg === "environments") addMacBtn.hidden = headerActions.hidden = !may("approve");
  if (view.name === "thread" && activeThread) syncThreadHeaderActions(activeThread);
  lastPickerSig = "";
  updateComposerControls(false);
}
const stopBtn = byId("stop");
const pillDivider = byId("pill-divider");
const threadMoreBtn = byId("thread-more-btn");
const jumpLatestBtn = byId("jump-latest");
const composer = byId("composer");
const composerBox = byId("composer-box");
const newWhere = byId("new-where");
const newProject = byId("new-project");
const newFolder = byId("new-folder");
const filesSearchBtn = byId("files-search-btn");
const prLink = byId("pr-link");
const folderChoices = new Map();
const message = byId("message");
const attachInput = byId("attach-input");
const attachBtn = byId("attach-btn");
const readonlyBar = byId("readonly");
const unarchiveBtn = byId("unarchive");
const changesBar = byId("changes-bar");
const changesBarText = byId("changes-bar-text");
const changesBarBtn = byId("changes-bar-btn");
const changesBarAlt = byId("changes-bar-alt");
const commitMessage = byId("commit-message");
const undoBtn = byId("undo-btn");
const runStop = byId("run-stop");
const termMoreBtn = byId("term-more-btn");
const headingEl = byId("heading");
const fileBar = byId("file-bar");
const fileAskBtn = byId("file-ask-btn");
const prBar = byId("pr-bar");
const prBarBtn = byId("pr-bar-btn");
const prBarAlt = byId("pr-bar-alt");
const reviewBar = document.createElement("div");
reviewBar.className = "readonly-bar is-single review-bar";
const reviewBarBtn = document.createElement("button");
reviewBarBtn.type = "button";
reviewBar.append(reviewBarBtn);
prBar.after(reviewBar);
const actionSheet = byId("action-sheet");
const actionBackdrop = byId("action-backdrop");
const actionTitle = byId("action-title");
const actionBody = byId("action-body");
const sendBtn = byId("send-btn");
const modelChip = byId("model-chip");
const composerHint = byId("composer-hint");
const pendingEl = byId("pending-files");
const keyRowEl = byId("key-row");
const noteEl = byId("note");
const noteText = byId("note-text");
const noteClose = byId("note-close");
const notifyBanner = byId("notify-banner");
const notifyFace = byId("notify-face");
const notifyKind = byId("notify-kind");
const notifyTitle = byId("notify-title");
const notifyDetail = byId("notify-detail");
const notifyOpen = byId("notify-open");
const notifyLive = byId("notify-live");
const pickerEl = byId("picker");
const pickerBackdrop = byId("picker-backdrop");
const pickerRail = byId("picker-rail");
const pickerHeading = byId("picker-heading");
const pickerSearch = byId("picker-search");
const pickerModels = byId("picker-models");
const pickerOptions = byId("picker-options");
const pickerEffort = byId("picker-effort");
const pickerExtras = byId("picker-extras");
const projectSheet = byId("project-sheet");
const projectBackdrop = byId("project-backdrop");
const projectList = byId("project-list");
const infoSheetEl = byId("info-sheet");
const infoBackdrop = byId("info-backdrop");
const infoBody = byId("info-body");
const mediaViewer = byId("media-viewer");
const mediaViewerTitle = byId("media-viewer-title");
const mediaViewerNote = byId("media-viewer-note");
const mediaViewerZoom = byId("media-viewer-zoom");
const mediaViewerFit = byId("media-viewer-fit");
const mediaViewerStage = byId("media-viewer-stage");
const mediaViewerClose = byId("media-viewer-close");
const skyEl = byId("sky");
const filterBtn = byId("filter-btn");
const searchBtn = byId("search-btn");
const noteRetry = byId("note-retry");

const picked = new Map();
const typed = new Map();
const unfolded = new Set();
const openJobReports = new Set();
const foldedTools = new Set();
const promotedGroups = new Set();
const sending = new Set();
const KEY_TEXT = /-----BEGIN [^\n-]*PRIVATE KEY(?: BLOCK)?-----(?=[\s\S]*?[A-Za-z0-9+/=]{16})[\s\S]*?(?:-----END [^\n]*?-----|$)|(^|[^\w-])(?:sk-|sk_live_|rk_live_|gh[oprsu]_|github_pat_|xox[abprs]-|AIza|AKIA)[\w-]{16,}/g;

class SavedDrafts extends Map {
  set(key, text) {
    super.delete(key);
    super.set(key, text);
    this.save();
    return this;
  }

  delete(key) {
    const had = super.delete(key);
    this.save();
    return had;
  }

  save() {
    const kept = [...this].filter(([key, text]) => text && !key.startsWith("name ")).slice(-200);
    store("leo-drafts", kept.map(([key, text]) => [key, text.replace(KEY_TEXT, "$1[key not saved]")]));
  }

  load() {
    const saved = recall("leo-drafts");
    for (const [key, text] of Array.isArray(saved) ? saved : []) super.set(key, text);
  }
}
const unsent = new SavedDrafts();
unsent.load();
const keptKeys = new Map();
const heldAnswers = new Map();
let heldKeys = null;
const built = new Map();
const scrolled = new Map();
const pendingFiles = new Map();
const pendingChipNodes = new Map();
const newChoices = new Map();
const projectIcons = new Map();
const mediaCache = new Map();
const MEDIA_CACHE_CAP = 64;
const MOCKUP_CSP = '<meta http-equiv="Content-Security-Policy" content="default-src \'none\'; script-src \'none\'; style-src \'unsafe-inline\'; img-src data:; font-src data:;">';
let mediaViewerOpen = false;
let mediaCloseTimer = 0;
let mediaViewState = { scale: 1, x: 0, y: 0, img: null, lastTap: 0 };
const seenItemIds = new Set();
const pendingModelQueue = new Map();
const optimisticModels = new Map();
const viewCache = new Map();
const rowPreview = new Map();
const pendingOutbound = new Map();
const ruleOfferStates = new Map();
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
  { key: "needs", heading: "Needs you", muted: false, icon: "warning" },
  { key: "working", heading: "Working", muted: false, icon: "working" },
  { key: "failed", heading: "Failed", muted: false, icon: "xcircle" },
  { key: "stopping", heading: "Stopping", muted: false, icon: "stopcircle" },
  { key: "finished", heading: "Finished", muted: true, icon: "checkcircle" },
  { key: "cancelled", heading: "Cancelled", muted: true, icon: "stop" },
  { key: "idle", heading: "Idle", muted: true, icon: "circle" },
];
const TAB_INDEX = { home: 0, agents: 1, history: 1, usage: 2, settings: 3, setting: 3 };
const THEMES = [["system", "Auto"], ["light", "Light"], ["dark", "Dark"]];
const ACCENTS = [
  ["default", "Default", "#e8e8e8", "#2e2e2e"],
  ["blue", "Blue", "#93a8ff", "#1d5fa8"],
  ["green", "Green", "#7fd1a0", "#1f6e43"],
  ["violet", "Violet", "#b79cff", "#6643b5"],
  ["amber", "Amber", "#e8b45a", "#8a5400"],
  ["rose", "Rose", "#f09ab0", "#a83858"],
];
const THEME_PRESETS = [
  ["night", "Night sky", "constellation", "default"],
  ["bamboo", "Bamboo", "bamboo", "green"],
  ["moonrise", "Moonrise", "moonrise", "blue"],
  ["galaxy", "Galaxy", "galaxy", "violet"],
  ["peaks", "Mountain lake", "peaks", "default"],
  ["planet", "Ringed planet", "planet", "violet"],
  ["lighthouse", "Lighthouse", "lighthouse", "amber"],
  ["reef", "Deep sea", "reef", "blue"],
  ["plain", "Plain", "none", "default"],
];
const STRENGTHS = [["subtle", "Subtle"], ["normal", "Normal"], ["bright", "Bright"]];
const CODE_SIZES = [["s", "Small", 12], ["m", "Medium", 13], ["l", "Large", 15]];
const SORTS = [["recent", "Recent"], ["newest", "Newest"], ["az", "A to Z"], ["status", "Status"]];
const SWIPES = [["settle", "Settle"], ["archive", "Archive"], ["stop", "Stop"], ["off", "Off"]];
const OFFLINE = "Offline. Showing the last synced settings. Edits pause until your Mac reconnects.";
const SVG = "http://www.w3.org/2000/svg";
const PATHS = {
  compact: ["M4 14h6v6", "M20 10h-6V4", "M14 10l7-7", "M3 21l7-7"],
  folder: ["M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"],
  folderPlus: ["M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z", "M12 10.5v5", "M9.5 13h5"],
  chevron: ["M9 5l7 7-7 7"],
  chevronDown: ["M6 9l6 6 6-6"],
  check: ["M5 12.5l4.5 4.5L19 7.5"],
  minus: ["M5 12h14"],
  minuscircle: ["M8.5 12h7"],
  arrowUp: ["M12 19V5", "M6 11l6-6 6 6"],
  alertCircle: ["M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z", "M12 7.5v5.5", "M12 16.5h.01"],
  shuffle: ["M3 7h12M12 4l3 3-3 3M21 17H9M12 14l-3 3 3 3"],
  star: ["M12 2.8l2.8 5.7 6.3.9-4.55 4.4 1.07 6.26L12 17.1l-5.62 2.96 1.07-6.26L2.9 9.4l6.3-.9z"],
  wrench: ["M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z"],
  warning: ["M12 9v4", "M12 17h.01", "M10.3 3.9L1.8 18.2A2 2 0 0 0 3.5 21h17a2 2 0 0 0 1.7-2.8L13.7 3.9a2 2 0 0 0-3.4 0z"],
  working: ["M21 12a9 9 0 1 1-6.2-8.55"],
  xcircle: ["M15 9l-6 6", "M9 9l6 6"],
  stopcircle: ["M9 9h6v6H9z"],
  checkcircle: ["M8.5 12.5l2.5 2.5 4.5-5"],
  stop: ["M7 7h10v10H7z"],
  play: ["M8 5l11 7-11 7z"],
  bolt: ["M13 3L5 14h6l-1 7 8-11h-6l1-7z"],
  refresh: ["M21 12a9 9 0 1 1-2.64-6.36", "M21 3v6h-6"],
  gauge: ["M12 14l4-4", "M3.34 19a10 10 0 1 1 17.32 0"],
  lock: ["M7 11V8a5 5 0 0 1 10 0v3", "M5 11h14v10H5z"],
  cube: ["M12 3l8 4.5v9L12 21l-8-4.5v-9L12 3z", "M12 12l8-4.5", "M12 12v9", "M12 12L4 7.5"],
  diff: ["M12 5v10", "M7 10h10", "M7 19h10"],
  okCircle: ["M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z", "M8.5 12.5l2.5 2.5 4.5-5"],
  badCircle: ["M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z", "M15 9l-6 6", "M9 9l6 6"],
  clockCircle: ["M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z", "M12 7v5l3 2"],
  plug: ["M9 3v5", "M15 3v5", "M6.5 8h11v3a5.5 5.5 0 0 1-11 0z", "M12 16.5V21"],
  palette: ["M12 3.5a8.5 8.5 0 1 0 0 17c1.4 0 1.9-1 1.5-2-.6-1.5.3-2.7 1.8-2.7h2.2c1.8 0 3-1.3 3-3.3 0-5-3.8-9-8.5-9z", "M8 11h.01", "M11 7.8h.01", "M15.5 8.8h.01"],
  chat: ["M21 15a2 2 0 0 1-2 2H8l-4 4V5a2 2 0 0 1 2-2h13a2 2 0 0 1 2 2z"],
  rows: ["M4 6h16", "M4 12h11", "M4 18h7"],
  bell: ["M6 16.5V11a6 6 0 1 1 12 0v5.5l1.5 1.5h-15z", "M10 20.8h4"],
  sliders: ["M4 7h9", "M19 7h1", "M4 17h1", "M11 17h9", "M16 4.5a2.5 2.5 0 1 0 0 5 2.5 2.5 0 0 0 0-5z", "M8 14.5a2.5 2.5 0 1 0 0 5 2.5 2.5 0 0 0 0-5z"],
  file: ["M6 3.5h8l4.5 4.5v12.5H6z", "M14 3.5V8h4.5", "M9 13h6", "M9 16.5h6"],
  shield: ["M12 3.2l7.5 2.6v5.7c0 4.5-3.1 7.7-7.5 9.3-4.4-1.6-7.5-4.8-7.5-9.3V5.8z", "M8.8 12l2.3 2.3 4.2-4.4"],
  disk: ["M5.5 5.5h13L21 13v4.5a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 17.5V13z", "M3 13h18", "M7 16.2h.01", "M10 16.2h.01"],
  unsettle: ["M9 14L4 9l5-5", "M4 9h10a6 6 0 010 12h-3"],
  alarm: ["M12 6a7 7 0 1 0 0 14 7 7 0 0 0 0-14z", "M12 9.5V13l2.5 1.5", "M4.5 6.5L7 4", "M19.5 6.5L17 4"],
  archive: ["M3.5 4.5h17V9h-17z", "M5 9v9a1.8 1.8 0 0 0 1.8 1.8h10.4A1.8 1.8 0 0 0 19 18V9", "M10 13h4"],
  info: ["M12 3.5a8.5 8.5 0 1 0 0 17 8.5 8.5 0 0 0 0-17z", "M12 11v5", "M12 8h.01"],
  copy: ["M8.5 8.5h11v11h-11z", "M15.5 8.5v-2a2 2 0 0 0-2-2h-7a2 2 0 0 0-2 2v7a2 2 0 0 0 2 2h2"],
  branch: ["M7 3.3a2.2 2.2 0 1 0 0 4.4 2.2 2.2 0 0 0 0-4.4z", "M7 16.3a2.2 2.2 0 1 0 0 4.4 2.2 2.2 0 0 0 0-4.4z", "M17 6.3a2.2 2.2 0 1 0 0 4.4 2.2 2.2 0 0 0 0-4.4z", "M7 7.7v8.6", "M17 10.7c0 3.3-4 3.3-10 3.8"],
  pr: ["M6.5 3.8a2.2 2.2 0 1 0 0 4.4 2.2 2.2 0 0 0 0-4.4z", "M6.5 15.8a2.2 2.2 0 1 0 0 4.4 2.2 2.2 0 0 0 0-4.4z", "M17.5 15.8a2.2 2.2 0 1 0 0 4.4 2.2 2.2 0 0 0 0-4.4z", "M6.5 8.2v7.6", "M17.5 15.8V9.5a3 3 0 0 0-3-3H12", "M14 4l-2.5 2.5L14 9"],
  prClosed: ["M6.5 3.8a2.2 2.2 0 1 0 0 4.4 2.2 2.2 0 0 0 0-4.4z", "M6.5 15.8a2.2 2.2 0 1 0 0 4.4 2.2 2.2 0 0 0 0-4.4z", "M17.5 15.8a2.2 2.2 0 1 0 0 4.4 2.2 2.2 0 0 0 0-4.4z", "M6.5 8.2v7.6", "M17.5 15.8v-4", "M15.3 3.8l4.4 4.4", "M19.7 3.8l-4.4 4.4"],
  prDraft: ["M6.5 3.8a2.2 2.2 0 1 0 0 4.4 2.2 2.2 0 0 0 0-4.4z", "M6.5 15.8a2.2 2.2 0 1 0 0 4.4 2.2 2.2 0 0 0 0-4.4z", "M17.5 15.8a2.2 2.2 0 1 0 0 4.4 2.2 2.2 0 0 0 0-4.4z", "M6.5 8.2v7.6", "M17.5 11.5h.01", "M17.5 6h.01"],
  qr: ["M3 3h6v6H3z", "M15 3h6v6h-6z", "M3 15h6v6H3z", "M15 15h3v3h3v3h-6v-6", "M21 14v1"],
  phone: ["M7 2.8h10a2.4 2.4 0 0 1 2.4 2.4v13.6a2.4 2.4 0 0 1-2.4 2.4H7a2.4 2.4 0 0 1-2.4-2.4V5.2A2.4 2.4 0 0 1 7 2.8z", "M10.8 18.2h2.4"],
  dots: ["M6 12h.01", "M12 12h.01", "M18 12h.01"],
  laptop: ["M5 5h14a1.8 1.8 0 0 1 1.8 1.8v6.4A1.8 1.8 0 0 1 19 15H5a1.8 1.8 0 0 1-1.8-1.8V6.8A1.8 1.8 0 0 1 5 5z", "M2.5 19h19"],
  studio: ["M3.5 7h17a2.6 2.6 0 0 1 2.6 2.6v4.8a2.6 2.6 0 0 1-2.6 2.6h-17a2.6 2.6 0 0 1-2.6-2.6V9.6A2.6 2.6 0 0 1 3.5 7z", "M7 13.5h3", "M16.8 13.5h.01"],
  mini: ["M3.5 9h17a2.2 2.2 0 0 1 2.2 2.2v2.1a2.2 2.2 0 0 1-2.2 2.2h-17a2.2 2.2 0 0 1-2.2-2.2v-2.1A2.2 2.2 0 0 1 3.5 9z", "M16.8 12.3h.01"],
  devices: ["M2.8 5h13v9.5h-13z", "M6.5 18.5h5", "M15.5 10h5.7v9.5h-5.7z"],
  globe: ["M12 3.5a8.5 8.5 0 1 0 0 17 8.5 8.5 0 0 0 0-17z", "M3.5 12h17", "M12 3.5c5 5.5 5 11.5 0 17-5-5.5-5-11.5 0-17z"],
  trash: ["M4.5 7h15", "M9.5 7V4.5h5V7", "M6.5 7l1 13h9l1-13", "M10 11v5.5", "M14 11v5.5"],
  plus: ["M12 5v14", "M5 12h14"],
  book: ["M4 5.5A2.5 2.5 0 0 1 6.5 3H12v17H6.5A2.5 2.5 0 0 0 4 21z", "M20 5.5A2.5 2.5 0 0 0 17.5 3H12v17h5.5a2.5 2.5 0 0 1 2.5 1z"],
  search: ["M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14z", "M20 20l-4-4"],
  pencil: ["M12 20h9", "M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z"],
  term: ["M5 7l5 5-5 5", "M13 17h6"],
  x: ["M6 6l12 12", "M18 6L6 18"],
  compose: ["M11 5H6a2 2 0 0 0-2 2v11a2 2 0 0 0 2 2h11a2 2 0 0 0 2-2v-5", "M17.5 3.5a2.1 2.1 0 0 1 3 3L12 15l-4 1 1-4z"],
  esc: ["M9 4.5a8 8 0 1 1-4.5 4.5", "M11 11L4 4", "M4 9V4h5"],
  ctrl: ["M6 14l6-6 6 6"],
  alt: ["M3 7h5l7 10h6", "M15 7h6"],
  shift: ["M12 4l8 8h-4v7H8v-7H4z"],
  tab: ["M3 12h14", "M12 7l5 5-5 5", "M21 6v12"],
  del: ["M9 6h11v12H9l-6-6z", "M12 9.5l5 5", "M17 9.5l-5 5"],
  paste: ["M5 16V5a2 2 0 0 1 2-2h8"],
  pad: ["M10 7l2-2 2 2", "M10 17l2 2 2-2", "M7 10l-2 2 2 2", "M17 10l2 2-2 2"],
  hideKb: ["M7 8h.01", "M11 8h.01", "M15 8h.01", "M8 11.5h8", "M9 19l3 2 3-2"],
};
const MAX_FILES = 4;
const MAX_FILE_BYTES = 5 * 1024 * 1024;
const DESKTOP_MOCKUP_WIDTH = 980;
const MAX_TOTAL_BYTES = 10 * 1024 * 1024;
const LOW_PLAN_PERCENT = 10;
const LEO_ONLY = "Commands starting with /leo: only work on your Mac.";
const OFF = "That provider is turned off in Settings on your Mac.";
const WALLED_FILE = "Walled threads cannot read non-image attachments.";
const darkMedia = window.matchMedia ? window.matchMedia("(prefers-color-scheme: dark)") : null;
const motionMedia = window.matchMedia ? window.matchMedia("(prefers-reduced-motion: reduce)") : null;
const reducedMotion = () => Boolean(motionMedia?.matches) || Boolean(look().motion);

let token = stored();
let pairing = false;
let pairedMac = "";
let pairingReq = 0;
let view = { name: "home", arg: "" };
let current = "";
let rev = "";
let shown = "";
let art = null;
let items = [];
const planReviewers = new Map();
let workers = 0;
let round = 0;
let failures = 0;
let timer = 0;
let draft = null;
let held = false;
let reveal = "";
let catalog = { providers: [], favorites: [], defaultProvider: "", defaultModel: "", defaultEffort: "" };
let projectsCache = [];
const NO_PROJECT = { id: "-", name: "No project", worktree: false };
const placeName = (names, thread) => names.get(thread.project) || (!thread.project && !thread.walled ? NO_PROJECT.name : undefined);
let activeThread = null;
let currentSky = "";
let skyScene = "";
let skyBlobUrl = "";
let pickerOpen = false;
let projectSheetOpen = false;
let actionSheetOpen = false;
let changesData = null;
let changesThread = "";
let changesChecksOpen = false;
let changesScope = "thread";
let changesChecksToggled = false;
let changesFixing = false;
let changesFixingThread = "";
let changesErrorShown = false;
const changesOpenFiles = new Map();
const changesSpacing = new Set();
let changesRun = "";
const changesCheckLogs = new Map();
const checkStepsOpen = new Set();
const checkStepsRead = new Map();
const STEPS_AGAIN = 15000;
let filesData = null;
let filesThread = "";
let filesDir = "";
let filesQuery = "";
let filesSearchTimer = 0;
let filesReqSeq = 0;
let filesSearchEl = null;
let filesResultsEl = null;
let fileData = null;
let fileThread = "";
let filePath = "";
let pullsData = null;
let pullsThread = "";
let prData = null;
let prThread = "";
let prNumber = 0;
let prQuestion = "";
let prFinding = null;
let prProviderChoice = null;
let prOpenFiles = new Map();
let prOpenNotes = new Map();
let prOpenFixed = new Set();
let prLastActive = false;
let reviewThread = "";
let reviewItem = "";
let reviewData = null;
let reviewOpenFiles = new Map();
let reviewNotesOpen = false;
let reviewSent = new Set();
let reviewLastRunning = false;
let keepWorkingData = { mode: "off", at: null, time: "23:00", count: 0, running: 0 };
let keepPick = "time";
let keepTime = "23:00";
let prDraft = { title: "", body: "" };
let mergeSettle = true;
const commitDrafts = new Map();
let committed = null;
let actionSheetToken = 0;
const actionInFlight = new Set();
let infoSheetOpen = false;
let pickerTab = "";
let pickerQuery = "";
let lastPickerSig = "";
let catalogLoaded = false;
let seededThread = "";
let pendingKey = "";
let usageCache = null;
let usageMetaEl = null;
let ptrState = { active: false, pulling: false, refreshing: false, startX: 0, startY: 0, pull: 0, runId: 0 };
const PTR_THRESHOLD = 60;
const PTR_MAX = 88;
const PTR_CIRC = 50.27;
const PTR_USAGE_TIMEOUT_MS = 12000;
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
let myChat = recall("leo-chat");
let myRows = recall("leo-rows");
let myEnvs = recall("leo-envs");
let envsData = null;
const envListings = new Map();
let macFilter = "all";
let openOfflineMac = "";
let envsLastPoll = 0;
let envPollBusy = false;
let addMacHost = "";
let addMacName = "";
let addMacErr = "";
const envRowPreviews = new Map();
const saving = new Map();
let flushingSettings = false;
let lastAlert = null;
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
  const validAccent = (id) => (ACCENTS.some(([k]) => k === id) ? id : "");
  const validScene = (id) => (THEME_PRESETS.some(([, , scene]) => scene === id) ? id : "");
  return {
    theme: myLook.theme || macLook.theme || "system",
    accent: validAccent(myLook.accent) || validAccent(macLook.accent) || "default",
    background: validScene(myLook.background) || validScene(macLook.background) || "constellation",
    strength: myLook.strength || macLook.strength || "normal",
    textSize: Number(myLook.textSize) || 16,
    codeSize: myLook.codeSize || "m",
    codeWrap: Boolean(myLook.codeWrap),
    tools: myLook.tools || "folded",
    clock: myLook.clock || "12",
    motion: myLook.motion ?? macLook.motion ?? false,
  };
}

function chatPrefs() {
  return {
    run: myChat.run === "queue" || myChat.run === "steer"
      ? myChat.run
      : macLook.steerMidTurn ? "steer" : "queue",
    openAtLast: myChat.openAtLast !== false,
    shrinkPhotos: myChat.shrinkPhotos !== false,
  };
}

function rowPrefs() {
  return {
    mac: myRows.mac !== false,
    model: myRows.model !== false,
    branch: myRows.branch !== false,
    plan: Boolean(myRows.plan),
    height: myRows.height === "same" ? "same" : "fit",
    sort: SORTS.some(([k]) => k === myRows.sort) ? myRows.sort : "recent",
    swipe: SWIPES.some(([k]) => k === myRows.swipe) ? myRows.swipe : "archive",
  };
}

function envPrefs() {
  return {
    show: myEnvs.show && typeof myEnvs.show === "object" ? myEnvs.show : {},
    start: typeof myEnvs.start === "string" ? myEnvs.start : "last",
    lastMac: typeof myEnvs.lastMac === "string" ? myEnvs.lastMac : "home",
  };
}

function setEnvPrefs(patch) {
  const cur = envPrefs();
  myEnvs = {
    show: patch.show ? { ...cur.show, ...patch.show } : cur.show,
    start: patch.start ?? cur.start,
    lastMac: patch.lastMac ?? cur.lastMac,
  };
  store("leo-envs", myEnvs);
}

const isRemoteMac = (macId) => Boolean(macId && macId !== "home");
const activeMac = () => (view.name === "thread" || view.name === "new" ? view.mac || "home" : "home");
const apiBaseForMac = (macId) => (isRemoteMac(macId) ? `/api/envs/${encodeURIComponent(macId)}` : "/api");
const threadHash = (id, macId) => (isRemoteMac(macId) ? `m=${encodeURIComponent(macId)}&t=${encodeURIComponent(id)}` : `t=${encodeURIComponent(id)}`);
const newHash = (projectId, macId) => (isRemoteMac(macId) ? `m=${encodeURIComponent(macId)}&new=${encodeURIComponent(projectId)}` : `new=${encodeURIComponent(projectId)}`);
const previewKey = (id, macId) => (isRemoteMac(macId) ? `${macId}:${id}` : id);

function allMacs() {
  const home = envsData?.home;
  const macs = Array.isArray(envsData?.macs) ? envsData.macs : [];
  return home ? [home, ...macs] : macs;
}

function macInfo(macId) {
  if (!isRemoteMac(macId)) return envsData?.home || { id: "home", here: true, name: "This Mac", host: "", version: "", online: true, level, effectiveLevel: level, busy: 0, projects: [] };
  return (envsData?.macs || []).find((m) => m.id === macId) || null;
}

function macShortName(name) {
  const s = String(name || "").trim();
  const clean = s.replace(/^.*['’]s\s+/i, "");
  if (/macbook[\s-]+pro/i.test(clean)) return "MacBook";
  if (/macbook[\s-]+air/i.test(clean)) return "Air";
  if (/mac[\s-]+studio/i.test(clean)) return "Studio";
  if (/mac[\s-]+mini/i.test(clean)) return "Mini";
  if (/imac/i.test(clean)) return "iMac";
  if (clean.length <= 12) return clean;
  return clean.split(/\s+/)[0] || clean;
}

function macIconName(name) {
  const s = String(name || "").toLowerCase();
  if (s.includes("studio")) return "studio";
  if (s.includes("mini")) return "mini";
  return "laptop";
}

function effectiveLevelForMac(macId) {
  if (!isRemoteMac(macId)) return level;
  const mac = macInfo(macId);
  if (!mac) return "look";
  return levelMin(level, mac.effectiveLevel || mac.level || "look");
}

function mayOn(need, macId) {
  return LEVELS.indexOf(effectiveLevelForMac(macId)) >= LEVELS.indexOf(need);
}

function seenAgo(unixSecs) {
  if (!unixSecs) return "never";
  const diff = Math.max(0, Math.floor(Date.now() / 1000) - unixSecs);
  if (diff < 60) return "just now";
  if (diff < 3600) return `${Math.floor(diff / 60)} m ago`;
  if (diff < 86400) return `${Math.floor(diff / 3600)} h ago`;
  return `${Math.floor(diff / 86400)} d ago`;
}

function linkedMacCount() {
  return Array.isArray(envsData?.macs) ? envsData.macs.length : 0;
}

function onlineMacCount() {
  return allMacs().filter((m) => m.online).length;
}

function isMacShown(macId) {
  if (!isRemoteMac(macId)) return true;
  return envPrefs().show[macId] !== false;
}

function showEnvSummary() {
  if (!envsData) return "";
  const total = allMacs().length;
  if (total <= 1) return "This Mac";
  return `${onlineMacCount()} of ${total} online`;
}

async function fetchEnvsAndListings(forceRefresh) {
  if (!token || envPollBusy) return;
  envPollBusy = true;
  try {
    const data = await api(forceRefresh ? "/api/envs/refresh" : "/api/envs", forceRefresh ? {} : undefined);
    envsData = data;
    envsLastPoll = Date.now();
    const ids = new Set((data.macs || []).map((m) => m.id));
    for (const id of [...envListings.keys()]) {
      if (!ids.has(id)) envListings.delete(id);
    }
    if (macFilter !== "all" && macFilter !== "home" && !ids.has(macFilter)) macFilter = "all";
    const macs = (data.macs || []).filter((m) => isMacShown(m.id));
    await Promise.allSettled(macs.map(async (mac) => {
      try {
        const res = await authed(`${apiBaseForMac(mac.id)}/threads`, { signal: AbortSignal.timeout(6000) });
        if (res.status === 401) return;
        const payload = await res.json().catch(() => null);
        if (res.ok && payload && Array.isArray(payload.threads)) {
          envListings.set(mac.id, { data: payload, offline: false, error: "", cachedAt: Math.floor(Date.now() / 1000) });
          rememberThreads(payload.threads, mac.id);
        } else if (payload?.offline) {
          if (payload.cached && Array.isArray(payload.cached.threads)) {
            envListings.set(mac.id, { data: payload.cached, offline: true, error: payload.error || "Offline", cachedAt: payload.cachedAt || mac.seen || 0 });
            rememberThreads(payload.cached.threads, mac.id);
          } else {
            envListings.set(mac.id, { data: envListings.get(mac.id)?.data || null, offline: true, error: payload.error || "Offline", cachedAt: mac.seen || 0 });
          }
        }
      } catch {
        const prev = envListings.get(mac.id);
        envListings.set(mac.id, { data: prev?.data || null, offline: true, error: "Not answering", cachedAt: prev?.cachedAt || mac.seen || 0 });
      }
    }));
  } catch {
  } finally {
    envPollBusy = false;
  }
}

function remoteCatalog(macId) {
  const cached = envListings.get(macId)?.data;
  if (!cached || !Array.isArray(cached.providers)) return null;
  return {
    providers: cached.providers,
    favorites: Array.isArray(cached.favorites) ? cached.favorites : [],
    defaultProvider: cached.defaultProvider || cached.provider || "",
    defaultModel: cached.defaultModel || "",
    defaultEffort: cached.defaultEffort || "",
    projects: Array.isArray(cached.projects) ? cached.projects : [],
  };
}

function currentCatalog() {
  const macId = activeMac();
  if (isRemoteMac(macId)) return remoteCatalog(macId) || catalog;
  return catalog;
}

function currentPresetId() {
  const mine = look();
  const found = THEME_PRESETS.find(([, , bg, acc]) => bg === mine.background && acc === mine.accent);
  return found ? found[0] : "";
}

const isDark = () => look().theme === "dark" || (look().theme === "system" && Boolean(darkMedia?.matches));

function accentColor(id) {
  const found = ACCENTS.find(([k]) => k === id) || ACCENTS[0];
  return isDark() ? found[2] : found[3];
}

function skyOpacityFor(strength) {
  if (isDark()) return { subtle: "0.28", normal: "0.6", bright: "1" }[strength] || "0.6";
  return { subtle: "0.1", normal: "0.2", bright: "0.36" }[strength] || "0.2";
}

function applyLook() {
  const { theme, accent, strength, textSize, codeSize, codeWrap, motion } = look();
  const scheme = theme === "dark" ? "all" : theme === "light" ? "not all" : "(prefers-color-scheme: dark)";
  for (const rule of themeRules) if (rule.media.mediaText !== scheme) rule.media.mediaText = scheme;
  const still = motion ? "all" : "(prefers-reduced-motion: reduce)";
  for (const rule of motionRules) if (rule.media.mediaText !== still) rule.media.mediaText = still;
  const root = document.documentElement;
  root.style.colorScheme = isDark() ? "dark" : "light";
  if (accent && accent !== "default") root.dataset.accent = accent;
  else delete root.dataset.accent;
  root.dataset.codeWrap = codeWrap ? "on" : "off";
  root.dataset.diff = macLook.diffBlue ? "blue" : "green";
  root.style.setProperty("--text-size", `${Math.min(22, Math.max(13, textSize))}px`);
  const cs = CODE_SIZES.find(([k]) => k === codeSize)?.[2] || 13;
  root.style.setProperty("--code-size", `${cs}px`);
  root.style.setProperty("--sky-opacity", skyOpacityFor(strength));
  for (const meta of document.querySelectorAll('meta[name="theme-color"]')) meta.content = isDark() ? "#0e0e0e" : "#fafafa";
  if (skyScene && token) syncSky(skyScene);
  for (const box of document.querySelectorAll(".diagram")) drawDiagram(box);
}

function followMac(data) {
  if (!data.theme && typeof data.steerMidTurn !== "boolean") return;
  const next = {
    theme: data.theme || macLook.theme || "system",
    background: data.background || macLook.background || "constellation",
    strength: data.backgroundStrength || macLook.strength || "normal",
    accent: data.accent || macLook.accent || "default",
    motion: data.theme ? Boolean(data.reduceMotion) : Boolean(macLook.motion),
    diffBlue: data.theme ? Boolean(data.diffBlue) : Boolean(macLook.diffBlue),
    steerMidTurn: typeof data.steerMidTurn === "boolean" ? data.steerMidTurn : Boolean(macLook.steerMidTurn),
  };
  if (JSON.stringify(next) === JSON.stringify(macLook)) return;
  macLook = next;
  store("leo-look-mac", next);
  applyLook();
}

function setLook(patch) {
  myLook = patch ? { ...myLook, ...patch } : {};
  store("leo-look", myLook);
  applyLook();
}

function setChat(patch) {
  myChat = patch ? { ...myChat, ...patch } : {};
  store("leo-chat", myChat);
}

function setRows(patch) {
  myRows = patch ? { ...myRows, ...patch } : {};
  store("leo-rows", myRows);
}

function savedBytes() {
  let bytes = 0;
  for (const key of ["leo-look", "leo-chat", "leo-rows"]) {
    try {
      const raw = localStorage.getItem(key);
      if (raw) bytes += new TextEncoder().encode(raw).length;
    } catch {}
  }
  return bytes;
}

function formatSavedSize(bytes) {
  if (bytes <= 0) return "0 B";
  if (bytes < 1024) return `${bytes} B`;
  return `${Math.max(1, Math.round(bytes / 1024))} KB`;
}

function formatClock(unixSecs) {
  const d = new Date(unixSecs * 1000);
  const h = d.getHours();
  const m = String(d.getMinutes()).padStart(2, "0");
  if (look().clock === "24") return `${String(h).padStart(2, "0")}:${m}`;
  const hr = h % 12 || 12;
  return `${hr}:${m} ${h < 12 ? "AM" : "PM"}`;
}

function isStandalone() {
  return Boolean(window.matchMedia?.("(display-mode: standalone)")?.matches || window.navigator?.standalone);
}

function isIOS() {
  return /iPad|iPhone|iPod/.test(navigator.userAgent || "") || (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1);
}

function handoff(method, key) {
  const query = location.protocol === "https:" ? "?secure=1" : "";
  return fetch("/api/handoff" + query, { method, headers: key ? { Authorization: "Bearer " + key } : {} });
}

function stored() {
  try {
    const saved = localStorage.getItem("leo-token") || "";
    if (saved) {
      handToInstalledApp(saved);
      return saved;
    }
  } catch {}
  return "";
}

function keep(value) {
  try {
    localStorage.setItem("leo-token", value);
  } catch {}
  if (value) handToInstalledApp(value);
  else handoff("DELETE").catch(() => {});
}

// iOS copies cookies, and nothing else, into the app made by Add to Home Screen.
function handToInstalledApp(value) {
  if (isIOS() && !isStandalone() && location.protocol === "https:") handoff("POST", value).catch(() => {});
}

async function takeHandoff() {
  pairing = true;
  route();
  try {
    const response = await handoff("PUT");
    const key = response.ok ? (await response.json()).key : "";
    if (key && !token) {
      token = key;
      keep(key);
    }
  } catch {}
  pairing = false;
  route();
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

const threadOpen = (id) => view.name === "thread" && decodeURIComponent(current) === id;

function dismissBanner() {
  clearTimeout(bannerTimer);
  bannerTimer = 0;
  if (!bannerCurrent) return;
  bannerCurrent = null;
  notifyBanner.classList.remove("is-visible");
  bannerTimer = setTimeout(() => {
    bannerTimer = 0;
    nextBanner();
  }, reducedMotion() ? 10 : 340);
}

function nextBanner() {
  if (bannerCurrent || bannerTimer) return;
  let alert = bannerQueue.shift();
  while (alert && threadOpen(alert.thread)) alert = bannerQueue.shift();
  if (!alert) return;
  bannerCurrent = alert;
  notifyBanner.dataset.kind = alert.kind;
  const face = mark(alert.face, alert.face.status);
  face.querySelector(".dot")?.remove();
  notifyFace.replaceChildren(face);
  notifyKind.textContent = ALERT_LABELS[alert.kind];
  notifyTitle.textContent = alert.title;
  notifyDetail.textContent = alert.detail;
  notifyDetail.hidden = !alert.detail;
  notifyDetail.classList.toggle("is-command", alert.command);
  notifyLive.textContent = [ALERT_LABELS[alert.kind], alert.title, alert.detail].filter(Boolean).join(". ");
  notifyBanner.classList.add("is-visible");
  const expire = () => {
    if (notifyBanner.contains(document.activeElement)) bannerTimer = setTimeout(expire, 3000);
    else dismissBanner();
  };
  bannerTimer = setTimeout(expire, 7000);
}

function enqueueBanner(alert) {
  const pushed = pushState.subscribed && window.Notification?.permission === "granted";
  if (pushed || !pushPrefs[alert.kind] || threadOpen(alert.thread)) return;
  bannerQueue = bannerQueue.filter((queued) => queued.thread !== alert.thread).slice(-2);
  bannerQueue.push(alert);
  nextBanner();
}

function observeAlerts(data) {
  const first = lastAlert === null;
  for (const alert of data?.alerts || []) {
    if (alert.seq <= (lastAlert || 0)) continue;
    lastAlert = alert.seq;
    const face = data.threads.find((t) => t.id === alert.thread);
    if (first || !face) continue;
    const over = alert.kind === "approval" ? face.status !== "WaitingApproval" : isBusyStatus(face.status);
    if (!over) enqueueBanner({ ...alert, face });
  }
  lastAlert ||= 0;
}

function ensureSW() {
  if (!("serviceWorker" in navigator)) return null;
  swReadyPromise ||= navigator.serviceWorker.register("/sw.js").catch(() => null);
  return swReadyPromise;
}

function notifyState() {
  if (!pushState.loaded) return "loading";
  if (!window.isSecureContext) return "insecure";
  if (isIOS() && !isStandalone()) return "home-screen";
  if (!("Notification" in window && "serviceWorker" in navigator && "PushManager" in window)) return "unsupported";
  if (Notification.permission === "denied") return "denied";
  if (pushState.subscribed && Notification.permission === "granted") return "subscribed";
  return pushState.publicKey ? "ready" : "no-key";
}

async function refreshPushState() {
  if (!token) return;
  try {
    const info = await api("/api/push");
    handToInstalledApp(token);
    pushState.httpsHost = info.httpsHost;
    pushState.publicKey = info.publicKey;
    await ensureSW();
    const registration = await navigator.serviceWorker?.getRegistration();
    const subscription = await registration?.pushManager?.getSubscription().catch(() => null);
    pushState.endpoint = subscription?.endpoint || "";
    pushState.subscribed = false;
    if (pushState.endpoint) {
      const status = await api("/api/push/status", { endpoint: pushState.endpoint });
      pushState.subscribed = status.subscribed;
      if (status.subscribed) {
        pushPrefs = status.prefs;
        store("leo-push-prefs", pushPrefs);
      }
    }
    pushState.loaded = true;
  } catch (error) {
    if (error === 401) return signedOut();
  }
  paintSettings();
}

async function changePush(failure, change) {
  if (pushState.busy) return;
  pushState.busy = true;
  pushState.error = "";
  paintSettings();
  try {
    await change();
  } catch (error) {
    if (error === 401) return signedOut();
    pushState.error = error === 409 ? "Too many phones are subscribed. Remove old devices on your Mac." : failure;
  }
  pushState.busy = false;
  paintSettings();
}

function enablePush() {
  changePush("Could not turn on notifications. Try again.", async () => {
    if ((await Notification.requestPermission()) !== "granted") return;
    await ensureSW();
    const registration = await navigator.serviceWorker.ready;
    await (await registration.pushManager.getSubscription())?.unsubscribe();
    const subscription = await registration.pushManager.subscribe({
      userVisibleOnly: true,
      applicationServerKey: urlBase64ToUint8Array(pushState.publicKey),
    });
    const { endpoint, keys } = subscription.toJSON();
    await api("/api/push/subscribe", { endpoint, keys, prefs: pushPrefs });
    pushState.endpoint = endpoint;
    pushState.subscribed = true;
  });
}

function disablePush() {
  changePush("Could not turn off notifications. Try again.", async () => {
    const registration = await navigator.serviceWorker.getRegistration();
    await (await registration?.pushManager.getSubscription())?.unsubscribe();
    await api("/api/push/unsubscribe", { endpoint: pushState.endpoint });
    pushState.endpoint = "";
    pushState.subscribed = false;
  });
}

async function togglePushPref(key) {
  const before = pushPrefs;
  pushPrefs = { ...pushPrefs, [key]: !pushPrefs[key] };
  store("leo-push-prefs", pushPrefs);
  paintSettings();
  if (!pushState.subscribed) return;
  try {
    await api("/api/push/prefs", { endpoint: pushState.endpoint, prefs: pushPrefs }, "PATCH");
  } catch (error) {
    if (error === 401) return signedOut();
    pushPrefs = before;
    store("leo-push-prefs", pushPrefs);
    pushState.error = "Could not save that. Try again.";
    paintSettings();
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

const NOTIFY_HINT = "On iPhone, add Leo to your Home Screen first: Share, then Add to Home Screen.";

function notifyCopy(mode) {
  const standard = {
    heading: "Get told when an agent needs you",
    copy: "Alerts on your lock screen, even with this page closed.",
    hint: NOTIFY_HINT,
    action: ["Turn on notifications", enablePush],
  };
  if (mode === "ready") return standard;
  if (mode === "loading") return { ...standard, action: ["Turn on notifications", null] };
  if (mode === "subscribed") {
    return { ...standard, heading: "Notifications are on", hint: "", action: ["Turn off notifications", disablePush] };
  }
  if (mode === "insecure" && pushState.httpsHost) {
    return {
      heading: "Open the secure address",
      copy: "Notifications need HTTPS. Open Leo on its https address, then add it to your Home Screen there.",
      hint: NOTIFY_HINT,
      action: ["Open secure address", () => {
        location.href = `https://${pushState.httpsHost}/#token=${encodeURIComponent(token)}`;
      }],
    };
  }
  if (mode === "insecure") {
    return {
      heading: "Turn on HTTPS in Tailscale",
      copy: "In the Tailscale admin console, open DNS and enable MagicDNS and HTTPS Certificates. Then pair again with the https link on your Mac.",
      hint: "",
    };
  }
  if (mode === "home-screen") {
    return {
      heading: "Add Leo to your Home Screen",
      copy: "On iPhone, notifications only work in the Home Screen app.",
      hint: "Tap Share, then Add to Home Screen. Open Leo from its icon. If it asks to pair, choose Pair a device on your Mac again.",
    };
  }
  if (mode === "denied") {
    return {
      heading: "Notifications are blocked",
      copy: "Allow notifications for Leo in your phone or browser settings, then come back.",
      hint: "On iPhone: Settings, Notifications, Leo.",
    };
  }
  if (mode === "no-key") {
    return { heading: "Getting ready", copy: "Leo on your Mac is still setting up notifications. This takes a moment.", hint: "" };
  }
  return {
    heading: "Not supported here",
    copy: "This browser has no web notifications. On iPhone, use iOS 16.4 or later from the Home Screen.",
    hint: "",
  };
}

function notifySignature() {
  return JSON.stringify([notifyState(), pushState.httpsHost, pushState.busy, pushState.error]);
}

function notifyBlocks() {
  const mode = notifyState();
  const { heading, copy, hint, action } = notifyCopy(mode);
  const hero = el("section", "group notify-hero");
  const bell = el("span", "notify-bell");
  bell.append(bellIcon());
  hero.append(bell, el("h3", "", heading), el("p", "", copy));
  if (action) {
    const [label, run] = action;
    const act = button(pushState.busy ? "Working…" : label, run === disablePush ? "notify-cta is-secondary" : "notify-cta", run);
    act.disabled = pushState.busy || !run;
    hero.append(act);
  }
  if (pushState.error) {
    const error = el("p", "notify-error", pushState.error);
    error.setAttribute("role", "alert");
    hero.append(error);
  }

  const list = el("div", "group");
  for (const [key, label, note] of [
    ["approval", "Needs approval", "Commands and questions"],
    ["finished", "Finished", "An agent is done"],
    ["failed", "Failed", "A run stopped with an error"],
  ]) {
    const row = button("", "notify-toggle", () => togglePushPref(key));
    row.dataset.pref = key;
    row.setAttribute("role", "switch");
    const text = el("span", "notify-toggle-text");
    text.append(el("span", "notify-toggle-label", label), el("span", "notify-toggle-note", note));
    row.append(text, el("span", "notify-switch"));
    list.append(row);
  }
  const section = el("section", "block");
  section.append(sectionLabel("Tell me about"), list);
  return hint ? [hero, section, el("p", "hint notify-hint", hint)] : [hero, section];
}

function syncPushSwitches() {
  for (const row of content.querySelectorAll(".notify-toggle")) {
    row.setAttribute("aria-checked", String(Boolean(pushPrefs[row.dataset.pref])));
  }
}

async function exchangePair(candidate) {
  const response = await fetch("/api/pair", {
    method: "POST",
    headers: { Authorization: "Bearer " + candidate },
    signal: AbortSignal.timeout(10000),
  });
  if (!response.ok) throw response.status;
  const data = await response.json();
  if (!data || typeof data.key !== "string" || !data.key) throw 500;
  return data;
}

async function pairFromHash(candidate) {
  const req = ++pairingReq;
  pairing = true;
  try {
    const paired = await exchangePair(candidate);
    if (req !== pairingReq) return;
    pairing = false;
    const changed = paired.key !== token;
    token = paired.key;
    keep(token);
    setLevel(paired.level);
    if (changed) {
      pairedMac = paired.name || "your Mac";
      pushState.loaded = false;
      pushState.subscribed = false;
      revokeAllMedia();
    }
    note("");
    route();
  } catch (error) {
    if (req !== pairingReq) return;
    pairing = false;
    route();
    note(pairFailure(error), "error");
  }
}

function pairFailure(error) {
  return error === 401
    ? "That pairing link is no longer valid. On your Mac, choose Pair a device."
    : "Could not finish pairing. Check that your Mac is reachable, then pair again.";
}

function pairCard(title, message) {
  const card = el("section", "pair-screen");
  const logo = el("img", "pair-logo");
  logo.src = "/icon-180.png";
  logo.alt = "";
  card.append(logo, el("h2", "", title), el("p", "", message));
  const actions = el("div", "pair-actions");
  const scanText = el("p", "", isStandalone()
    ? "Open Camera to scan the QR code. To pair in this app, choose Copy link on your Mac and paste it here."
    : "Open your phone’s Camera, point it at the QR code on your Mac, then tap the link.");
  scanText.hidden = true;
  const scan = button("", "primary", () => {
    scanText.hidden = !scanText.hidden;
    scan.setAttribute("aria-expanded", String(!scanText.hidden));
  });
  scan.setAttribute("aria-expanded", "false");
  scan.append(icon("qr"), document.createTextNode("Scan the code"));
  const form = el("form", "pair-form");
  form.hidden = true;
  const input = el("input", "pair-input");
  input.type = "text";
  input.placeholder = "Pairing code or link";
  input.autocomplete = "off";
  input.autocapitalize = "none";
  input.spellcheck = false;
  input.setAttribute("aria-label", "Pairing code or link");
  const manual = button("Type the code instead", "", () => {
    form.hidden = !form.hidden;
    manual.setAttribute("aria-expanded", String(!form.hidden));
    if (!form.hidden) input.focus();
  });
  manual.setAttribute("aria-expanded", "false");
  const submitBtn = el("button", "primary", "Connect");
  submitBtn.type = "submit";
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    const candidate = extractToken(input.value);
    if (!candidate) return note("Enter the full pairing code or link from Leo on your Mac.", "error");
    submitBtn.disabled = true;
    try {
      const paired = await exchangePair(candidate);
      pairedMac = paired.name || "your Mac";
      pushState.loaded = false;
      token = paired.key;
      keep(token);
      setLevel(paired.level);
      note("");
      route();
    } catch (error) {
      note(pairFailure(error), "error");
    }
    submitBtn.disabled = false;
  });
  form.append(input, submitBtn);
  actions.append(scan, scanText, manual, form);
  card.append(actions);
  return card;
}

function showPaired() {
  const screen = el("section", "pair-screen");
  screen.append(icon("okCircle", "paired-check"), el("h2", "", `Connected to ${pairedMac}`), el("p", "", "Set up alerts or add Leo to your Home Screen."));
  const mode = notifyState();
  const alerts = el("div", "pair-option");
  const alertAction = mode === "ready" ? enablePush : mode === "subscribed" ? null : () => openActionSheet("Alerts", notifyBlocks());
  const alertButton = button(mode === "subscribed" ? "On" : mode === "ready" ? "Turn on" : "How", "", alertAction || (() => {}));
  alertButton.disabled = pushState.busy || mode === "loading" || !alertAction;
  alerts.append(icon("bell"), sLabel("Alerts", "When a thread needs you"), alertButton);
  const install = el("div", "pair-option");
  install.append(icon("phone"), sLabel("Add to Home Screen", "Opens like an app"), button("How", "", () => {
    openActionSheet("Add to Home Screen", [el("p", "", isIOS() ? NOTIFY_HINT : "Open your browser’s menu and choose Install app or Add to Home Screen.")]);
  }));
  const rows = el("div", "pair-options");
  rows.append(alerts);
  if (pushState.error) rows.append(el("p", "notify-error", pushState.error));
  if (!isStandalone()) rows.append(install);
  screen.append(rows, button("Open threads", "primary pair-finish", () => {
    pairedMac = "";
    replace("");
  }));
  content.replaceChildren(screen);
}

const tooLong = (text) => new TextEncoder().encode(text).length > 32000;

function viewKey(v) {
  if (v.name === "thread") return isRemoteMac(v.mac) ? `thread:${v.mac}:${v.arg}` : "thread:" + v.arg;
  if (v.name === "new") return isRemoteMac(v.mac) ? `new:${v.mac}:${v.arg}` : "new:" + v.arg;
  if (v.name === "add") return "add:" + v.arg;
  if (v.name === "files") return "files:" + v.arg + ":" + (v.dir || "");
  if (v.name === "file") return "file:" + v.arg + ":" + (v.path || "");
  if (v.name === "pulls") return "pulls:" + v.arg;
  if (v.name === "pr") return "pr:" + v.arg + ":" + (v.number || "");
  if (v.name === "review") return "review:" + v.arg + ":" + (v.item || "");
  if (v.name === "run") return "run:" + v.arg;
  if (v.name === "terminal") return "terminal:" + v.arg;
  if (v.name === "setting") return "setting:" + v.arg;
  return v.name;
}

function draftKey() {
  if (view.name === "thread" && current) return isRemoteMac(view.mac) ? `${view.mac}:${current}` : current;
  if (view.name === "new") return isRemoteMac(view.mac) ? `new:${view.mac}:${view.arg}` : "new:" + view.arg;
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
  if (name === "xcircle" || name === "stopcircle" || name === "checkcircle" || name === "minuscircle" || name === "circle") {
    svg.append(shape("circle", { cx: 12, cy: 12, r: 9 }));
  } else if (name === "paste") {
    svg.append(shape("rect", { x: 8, y: 7, width: 11, height: 14, rx: 2 }));
  } else if (name === "pad") {
    svg.append(shape("circle", { cx: 12, cy: 12, r: 9.5 }), shape("circle", { cx: 12, cy: 12, r: 2.8, fill: "currentColor" }));
  } else if (name === "hideKb") {
    svg.append(shape("rect", { x: 3, y: 4, width: 18, height: 11, rx: 2 }));
  }
  for (const d of PATHS[name] || []) svg.append(shape("path", { d }));
  return svg;
}

function loadingBlock(...children) {
  const box = el("div", "loading-preview");
  box.setAttribute("role", "status");
  box.setAttribute("aria-label", "Loading");
  const preview = el("div", "loading-content");
  preview.inert = true;
  preview.setAttribute("aria-hidden", "true");
  preview.append(...children);
  box.append(preview);
  return box;
}

function loadingMark(width, className = "") {
  const mark = el("span", `loading-bar ${className}`);
  mark.style.width = width;
  return mark;
}

function loadingLine(width, className = "") {
  const line = el("span", `loading-line ${className}`);
  line.append(loadingMark(width));
  return line;
}

function loadingLabel(title, meta) {
  const label = el("span", "label");
  label.append(loadingLine(title, "name"));
  if (meta) label.append(loadingLine(meta, "meta"));
  return label;
}

function loadingRows(kind) {
  return ["72%", "56%", "64%"].map((width) => {
    const agent = kind === "thread";
    const files = kind === "file" || kind === "file-search" || kind === "changed";
    const cls = files && kind !== "changed" ? "file-entry" : kind === "setting" ? "s-row" : kind;
    const row = el("div", `row ${cls}${agent && rowPrefs().height === "same" ? " is-same" : ""}`);
    const details = agent || kind === "pr-list-row" || kind === "script" || kind === "file-search" || kind === "setting";
    const label = loadingLabel(width, details && "46%");
    if (kind === "pr-list-row") {
      const cells = el("span", "pr-row-meta");
      cells.append(loadingMark("45px"), loadingMark("39px", "pr-chip"), loadingMark("41px", "diff-counts"));
      label.replaceChildren(label.firstChild, cells);
    }
    if (kind === "changed") {
      const trailing = el("span", "row-trailing");
      trailing.append(loadingMark("45px"), loadingMark("16px", "row-chevron"));
      row.append(loadingMark("20px", "glyph"), label, trailing);
    } else {
      row.append(loadingMark(agent ? "38px" : "20px", agent ? "agent" : "glyph"), label);
      if (kind !== "file-search" && !files) row.append(loadingMark("16px", "row-chevron"));
    }
    return row;
  });
}

function loadingGroup(rows, heading) {
  const block = el("section", "block");
  if (heading) block.append(sectionLabel(heading));
  const group = el("div", "group");
  group.append(...rows);
  block.append(group);
  return block;
}

function loadingTranscript() {
  const turn = el("div", "user-turn");
  const bubble = el("div", "user");
  bubble.append(loadingLine("19ch"));
  turn.append(bubble);
  const reply = el("div", "assistant");
  const paragraph = el("p");
  paragraph.append(...["94%", "81%", "57%"].map((width) => loadingLine(width)));
  reply.append(paragraph);
  const tool = el("details", "tool-item");
  const wrap = el("summary");
  wrap.append(loadingMark("18px", "tool-ico"), loadingMark("58%", "tool-label"), loadingMark("14px", "tool-chevron"));
  tool.append(wrap);
  return loadingBlock(turn, reply, tool);
}

function loadingUsage() {
  const card = el("section", "usage-card");
  const head = el("div", "usage-head");
  head.append(loadingMark("18px", "logo"), loadingLine("95px"));
  card.append(head);
  for (const width of ["52%", "71%"]) {
    const window = el("div", "usage-window");
    const row = el("div", "usage-row");
    row.append(loadingMark("72px"), loadingMark("63px"));
    const track = el("div", "usage-track");
    track.append(loadingMark(width, "usage-fill"));
    const meta = el("div", "usage-meta");
    meta.append(loadingMark("86px"), loadingMark("51px"));
    window.append(row, track, meta);
    card.append(window);
  }
  return loadingBlock(card);
}

function loadingPair() {
  const screen = el("section", "pair-screen");
  const options = el("div", "pair-options");
  for (const width of ["55%", "68%"]) {
    const row = el("div", "pair-option");
    row.append(loadingMark("24px", "glyph"), loadingLabel(width, "65%"), loadingMark("38px"));
    options.append(row);
  }
  const finish = el("div", "sheet-btn pair-finish");
  finish.append(loadingMark("105px"));
  screen.append(loadingMark("64px", "paired-check"), loadingLine("69%"), loadingLine("87%"), options, finish);
  return loadingBlock(screen);
}

function loadingPage(page) {
  switch (page) {
    case "thread":
      return loadingTranscript();
    case "usage":
      return loadingUsage();
    case "home":
    case "agents":
      return loadingBlock(loadingGroup(loadingRows("thread")));
    case "history": {
      const { root, list } = historyParts();
      list.replaceChildren(loadingBlock(loadingGroup(loadingRows("thread"))));
      return root;
    }
    case "pulls":
      return loadingBlock(loadingGroup(loadingRows("pr-list-row"), "Open"), loadingGroup(loadingRows("pr-list-row").slice(0, 2), "Merged and closed"));
    case "pr": {
      const card = el("div", "group pr-head-card");
      const meta = el("div", "pr-row-meta");
      meta.append(loadingMark("20px", "glyph"), loadingMark("48px", "pr-chip"), loadingMark("72px"), loadingMark("50px", "diff-counts"));
      const actions = el("div", "pr-head-links");
      actions.append(loadingMark("44%", "pull-branch"), loadingMark("58px", "pr-pill-btn"), loadingMark("71px", "pr-pill-btn"));
      card.append(loadingLine("82%", "pr-title"), meta, actions);
      const block = el("section", "block");
      block.append(card);
      const commands = el("div", "pr-action-bar");
      commands.append(...["Explain", "Review", "Describe"].map((name) => {
        const control = el("button", "pr-action-btn", name);
        control.disabled = true;
        return control;
      }));
      return loadingBlock(block, loadingGroup(loadingRows("script").slice(0, 2), "Checks"), commands);
    }
    case "review": {
      const section = el("section", "block");
      const verdict = el("div", "rv-flat-verdict");
      verdict.append(loadingMark("23px", "glyph"), loadingLine("38%"));
      section.append(verdict, ...["86%", "69%"].map((width) => loadingLine(width)));
      return loadingBlock(section);
    }
    case "run": {
      const box = el("section", "block run-view");
      const live = el("div", "run-live");
      live.append(loadingMark("8px", "run-dot"), loadingMark("56px"));
      const output = el("div", "run-output");
      output.append(...["47%", "74%", "62%", "39%"].map((width) => loadingLine(width)));
      box.append(live, output);
      return loadingBlock(box);
    }
    case "new":
      return loadingBlock(landing());
    case "add":
      return loadingBlock(loadingGroup(loadingRows("folder"), "Folders"));
    case "settings":
    case "setting":
      return loadingBlock(loadingGroup(loadingRows("setting")));
  }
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
  const loose = project === NO_PROJECT.name && !captain;
  const box = el("div", "landing");
  const blot = shape("svg", { class: "blot", viewBox: "0 0 100 100", "aria-hidden": "true" });
  blot.append(shape("path", { d: BLOT }), shape("circle", { cx: 80, cy: 84, r: 4 }), shape("circle", { cx: 88, cy: 74, r: 2.4 }));
  box.append(blot, el("h3", "", captain ? `What should ${captain.name} do?` : loose ? "What do you want to know?" : "What should we build?"));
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

const COPILOT_LOGO = [
  "M7.998 15.035c-4.562 0-7.873-2.914-7.998-3.749V9.338c.085-.628.677-1.686 1.588-2.065.013-.07.024-.143.036-.218.029-.183.06-.384.126-.612-.201-.508-.254-1.084-.254-1.656 0-.87.128-1.769.693-2.484.579-.733 1.494-1.124 2.724-1.261 1.206-.134 2.262.034 2.944.765.05.053.096.108.139.165.044-.057.094-.112.143-.165.682-.731 1.738-.899 2.944-.765 1.23.137 2.145.528 2.724 1.261.566.715.693 1.614.693 2.484 0 .572-.053 1.148-.254 1.656.066.228.098.429.126.612.012.076.024.148.037.218.924.385 1.522 1.471 1.591 2.095v1.872c0 .766-3.351 3.795-8.002 3.795Zm0-1.485c2.28 0 4.584-1.11 5.002-1.433V7.862l-.023-.116c-.49.21-1.075.291-1.727.291-1.146 0-2.059-.327-2.71-.991A3.222 3.222 0 0 1 8 6.303a3.24 3.24 0 0 1-.544.743c-.65.664-1.563.991-2.71.991-.652 0-1.236-.081-1.727-.291l-.023.116v4.255c.419.323 2.722 1.433 5.002 1.433ZM6.762 2.83c-.193-.206-.637-.413-1.682-.297-1.019.113-1.479.404-1.713.7-.247.312-.369.789-.369 1.554 0 .793.129 1.171.308 1.371.162.181.519.379 1.442.379.853 0 1.339-.235 1.638-.54.315-.322.527-.827.617-1.553.117-.935-.037-1.395-.241-1.614Zm4.155-.297c-1.044-.116-1.488.091-1.681.297-.204.219-.359.679-.242 1.614.091.726.303 1.231.618 1.553.299.305.784.54 1.638.54.922 0 1.28-.198 1.442-.379.179-.2.308-.578.308-1.371 0-.765-.123-1.242-.37-1.554-.233-.296-.693-.587-1.713-.7Z",
  "M6.25 9.037a.75.75 0 0 1 .75.75v1.501a.75.75 0 0 1-1.5 0V9.787a.75.75 0 0 1 .75-.75Zm4.25.75v1.501a.75.75 0 0 1-1.5 0V9.787a.75.75 0 0 1 1.5 0Z",
];

function logo(engine) {
  const node = el("span", "logo " + engine);
  if (engine === "copilot") {
    const svg = shape("svg", { viewBox: "0 0 16 16", "aria-hidden": "true" });
    svg.append(...COPILOT_LOGO.map((d) => shape("path", { d })));
    node.append(svg);
  }
  return node;
}

const providerDisplayName = (prov) => (prov?.id === "agy" ? "Antigravity" : prov?.short || prov?.label || prov?.id || "");

function mark(thread, status, group, noDot) {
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
  if (!noDot) {
    const dot = el("span", "dot");
    if (group) dot.dataset.group = group;
    else dot.dataset.status = status;
    node.append(dot);
  }
  return node;
}

function subtitle(text, tone) {
  const sub = byId("subtitle");
  sub.textContent = text;
  if (tone) sub.dataset.tone = tone;
  else delete sub.dataset.tone;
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
  content.classList.toggle("tabbed", show);
}

function setJumpVisible(show) {
  const active = Boolean(show && view.name === "thread" && current && !pinnedToBottom);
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
  new ResizeObserver(() => {
    const height = changesBar.offsetHeight;
    if (height) document.documentElement.style.setProperty("--bar-h", `${height}px`);
    else document.documentElement.style.removeProperty("--bar-h");
  }).observe(changesBar);
}

function tile({ name, letters, tint }) {
  let hash = 2166136261;
  for (const byte of new TextEncoder().encode(name)) hash = Math.imul(hash ^ byte, 16777619) >>> 0;
  const color = Number.isInteger(tint) && tint >= 0 && tint < 5 ? tint : hash % 5;
  const mark = el("span", "tile tile" + color, letters || (name.match(/[\p{L}\p{N}]/u)?.[0] || "?").toUpperCase());
  mark.setAttribute("aria-hidden", "true");
  return mark;
}

function projectMark(project) {
  if (project === NO_PROJECT) return icon("folder", "glyph dashed");
  const version = project.icon || "";
  let cached = projectIcons.get(project.id);
  if (cached && cached.version !== version) {
    if (cached.url) URL.revokeObjectURL(cached.url);
    projectIcons.delete(project.id);
    cached = undefined;
  }
  if (cached?.state === "ready" && cached.url) {
    const img = el("img", "project-icon");
    img.src = cached.url;
    img.alt = "";
    img.dataset.projectIcon = project.id;
    return img;
  }
  const fallback = tile(project);
  if (version === "tile") return fallback;
  fallback.dataset.projectIcon = project.id;
  if (!cached) loadProjectIcon(project.id, version);
  return fallback;
}

async function loadProjectIcon(projectId, version) {
  const slot = { state: "loading", url: "", version };
  projectIcons.set(projectId, slot);
  try {
    const response = await authed(`/api/projects/${encodeURIComponent(projectId)}/icon`, {
      signal: AbortSignal.timeout(10000),
    });
    if (response.status === 401) return signedOut();
    if (!response.ok) {
      slot.state = "missing";
      return;
    }
    const blob = await response.blob();
    if (!token || projectIcons.get(projectId) !== slot) return;
    const url = URL.createObjectURL(blob);
    Object.assign(slot, { state: "ready", url });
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
    if (projectIcons.get(projectId) === slot) projectIcons.delete(projectId);
  }
}

async function syncSky(scene) {
  if (!scene || !token) return;
  skyScene = scene;
  const chosen = myLook.background ? look().background : scene;
  const tone = isDark() ? "dark" : "light";
  const key = `${chosen}:${tone}`;
  if (key === currentSky) return;
  currentSky = key;
  if (chosen === "none") {
    skyEl.hidden = true;
    skyEl.removeAttribute("src");
    return;
  }
  try {
    const response = await authed(`/api/sky/${encodeURIComponent(chosen)}?tone=${tone}`, {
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

function rememberThreads(threads, macId) {
  if (!Array.isArray(threads)) return;
  for (const t of threads) {
    if (isRemoteMac(macId)) envRowPreviews.set(previewKey(t.id, macId), t);
    else rowPreview.set(t.id, t);
  }
  clearHandledAlerts(threads, isRemoteMac(macId) ? macId : "");
}

async function clearHandledAlerts(threads, macId) {
  if (document.visibilityState !== "visible" || window.Notification?.permission !== "granted") return;
  try {
    const registration = await navigator.serviceWorker?.getRegistration();
    for (const shown of (await registration?.getNotifications()) || []) {
      const { thread, mac, kind } = shown.data || {};
      const row = (mac || "") === macId && threads.find((t) => t.id === thread);
      if (row && (kind === "approval" ? row.status !== "WaitingApproval" : row.read === true)) shown.close();
    }
  } catch {}
}

function providerInfo(id) {
  return currentCatalog().providers.find((p) => p.id === id) || null;
}

function allowedProviders() {
  return currentCatalog().providers;
}

function forModel(prov, modelId) {
  const model = prov?.models.find((m) => m.id === modelId);
  return model?.efforts ? { ...prov, efforts: model.efforts, defaultEffort: model.defaultEffort } : prov;
}

function offeredOptions(providerId, modelId) {
  return providerInfo(providerId)?.models.find((m) => m.id === modelId)?.options || [];
}

function pickedOptions(providerId, modelId, picks) {
  const offered = offeredOptions(providerId, modelId);
  if (!offered.length) return undefined;
  const valid = (option, value) => (option.choices.length ? option.choices.some((c) => c.id === value) : value === "on" || value === "");
  return Object.fromEntries(offered.map((option) => [option.id, valid(option, picks?.[option.id]) ? picks[option.id] : picks ? option.default : option.value]));
}

function ultracodeOn(choice) {
  return choice.model !== "auto" && pickedOptions(choice.provider, choice.model, choice.options)?.ultracode === "on";
}

function levelWord(choice) {
  if (choice.model === "auto") return "";
  return ultracodeOn(choice) ? "Ultracode" : labelForEffort(choice.provider, choice.effort, choice.effortLabel, choice.model);
}

function optionWords(choice) {
  if (choice.model === "auto") return "";
  const picks = pickedOptions(choice.provider, choice.model, choice.options) || {};
  const changed = offeredOptions(choice.provider, choice.model).filter((option) => option.id !== "ultracode" && picks[option.id] !== option.default);
  return changed.map((option) => option.choices.find((c) => c.id === picks[option.id])?.label || option.label).join(" · ");
}

function defaultChoiceFor(projectId) {
  const cat = currentCatalog();
  const saved = newChoices.get(isRemoteMac(activeMac()) ? `${activeMac()}:${projectId}` : projectId);
  const offered = saved && cat.providers.find((p) => p.id === saved.provider);
  if (offered && (saved.model === "auto" || !offered.models.length || offered.models.some((m) => m.id === saved.model))) return saved;
  const prov = cat.providers.find((p) => p.id === cat.defaultProvider) || cat.providers[0];
  if (!prov) return { provider: "", model: "", effort: "" };
  const offers = (id) => prov.models.some((m) => m.id === id);
  const fallback = prov.defaultModel === "auto" || offers(prov.defaultModel) ? prov.defaultModel : prov.models[0]?.id || prov.defaultModel || "default";
  const model = offers(cat.defaultModel) ? cat.defaultModel : fallback;
  const own = forModel(prov, model);
  const effort = own.efforts.some((e) => e.id === cat.defaultEffort)
    ? cat.defaultEffort
    : own.defaultEffort || (own.efforts.some((e) => e.id === "high") ? "high" : own.efforts[0]?.id || "");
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
      model: activeThread.auto ? "auto" : activeThread.model,
      effort: activeThread.effort || "",
      options: activeThread.options || {},
      modelLabel: activeThread.modelLabel,
      effortLabel: activeThread.effortLabel,
    };
  }
  return { provider: "", model: "", effort: "" };
}

function labelForModel(providerId, modelId, fallback) {
  if (modelId === "auto") return "Auto";
  if (fallback) return fallback;
  const prov = providerInfo(providerId);
  const found = prov?.models.find((m) => m.id === modelId);
  if (found) return found.label;
  return modelId === "default" ? "Default" : modelId || (catalogLoaded ? "Model" : "Loading models");
}

function labelForEffort(providerId, effortId, fallback, modelId) {
  if (fallback) return fallback;
  const prov = forModel(providerInfo(providerId), modelId);
  const found = prov?.efforts.find((e) => e.id === effortId);
  if (found) return found.label;
  if (!effortId) return prov?.efforts.some((e) => e.id === "high") ? "High" : prov?.efforts[0]?.label || "";
  return effortId[0].toUpperCase() + effortId.slice(1);
}

function syncComposerLayout(animate) {
  const wasVisible = composer.classList.contains("is-visible");
  const canAnimate = Boolean(animate && wasVisible && !reducedMotion());
  const prevH = canAnimate ? composerBox.getBoundingClientRect().height : 0;
  clearTimeout(boxAnimTimer);
  composerBox.style.height = "";

  message.style.height = "auto";
  message.style.height = Math.max(44, Math.min(message.scrollHeight, 174)) + "px";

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
  const macId = activeMac();
  const remote = isRemoteMac(macId);
  const opened = view.name === "thread" && current ? activeThread || (remote ? envRowPreviews.get(previewKey(decodeURIComponent(current), macId)) : rowPreview.get(decodeURIComponent(current))) : null;
  const locked = Boolean(opened?.archived || opened?.closed);
  const canSendHere = mayOn("send", macId);
  const visible = Boolean(key) && !locked && canSendHere;
  setComposerVisible(visible, locked || Boolean(opened && !canSendHere));
  syncReadonly(opened);
  if (!visible) return;
  const busy = Boolean(activeThread?.busy);
  const inThread = view.name === "thread";
  newWhere.hidden = inThread;
  const project = !inThread && selectedProject();
  if (!inThread) {
    const separate = folderChoice();
    const label = remote && typeof project?.worktree !== "boolean" ? "Mac default" : separate ? "Separate copy" : "This folder";
    newProject.replaceChildren(!project ? icon("folder") : remote ? tile(project) : projectMark(project), el("span", "", project?.name || "Project"), icon("chevronDown"));
    newFolder.hidden = project === NO_PROJECT;
    newFolder.replaceChildren(icon(separate ? "branch" : "folder"), el("span", "", label), icon("chevronDown"));
    newProject.disabled = sending.has("send" + key);
    newFolder.disabled = newProject.disabled || (remote && typeof project?.worktree !== "boolean");
  }
  modelChip.hidden = false;
  {
    const choice = currentChoice();
    const prov = providerInfo(choice.provider);
    const modelText = labelForModel(choice.provider, choice.model, choice.modelLabel);
    const effortText = levelWord(choice);
    const extraText = optionWords(choice);
    const chipLabel = `Model: ${prov?.short || choice.provider} ${modelText} ${effortText} ${extraText}`.trim();
    const chipSig = `${macId}|${choice.provider}|${modelText}|${effortText}|${extraText}|${Boolean(current && busy)}|${pickerOpen}`;
    if (modelChip.dataset.sig !== chipSig) {
      modelChip.dataset.sig = chipSig;
      modelChip.replaceChildren();
      if (choice.provider) modelChip.append(choice.model === "auto" ? icon("shuffle") : logo(choice.provider));
      modelChip.append(el("span", "chip-model", modelText));
      if (effortText && choice.provider) modelChip.append(el("span", "chip-effort", effortText));
      if (extraText) modelChip.append(icon("bolt"));
      modelChip.append(el("span", "caret"));
      modelChip.disabled = (inThread && busy) || (!catalogLoaded && !choice.provider);
      modelChip.setAttribute("aria-label", chipLabel);
      modelChip.setAttribute("aria-expanded", String(pickerOpen));
    }
  }
  const list = pendingFiles.get(key) || [];
  const uploading = list.some((f) => f.uploading);
  const hint = uploading ? "Uploading attachment…" : "";
  composerHint.textContent = hint;
  composerHint.hidden = !hint;
  sendBtn.classList.remove("is-sending");
  if (heldKeys && heldKeys.key !== key) holdKeys(null);
  sendBtn.disabled = uploading || Boolean(heldKeys) || (!inThread && sending.has("send" + key));
  attachBtn.hidden = remote;
  attachBtn.disabled = remote || list.length >= MAX_FILES;
  renderPendingFiles(key);
  syncComposerLayout(Boolean(animateLayout));
}

async function keysIn(slot, text) {
  if (text.search(KEY_TEXT) < 0) return [];
  const found = (await api("/api/secrets", { text })).secrets || [];
  return found.filter((secret) => !keptKeys.get(slot)?.has(secret.text));
}

function keepKeys(slot, found) {
  keptKeys.set(slot, new Set([...(keptKeys.get(slot) || []), ...found.map((secret) => secret.text)]));
}

function withoutKeys(text, found) {
  return found.reduce((left, secret) => left.split(secret.text).join("[key removed]"), text);
}

function keyQuestion(found, remove, keep) {
  const words = el("p", "key-words");
  words.append(icon("warning"), el("span", "", found.length > 1 ? `${found.length} things look like secret keys` : "This looks like a secret key"));
  if (found.length === 1) words.append(el("code", "", found[0].label));
  const row = el("div", "actions approval-actions");
  row.append(button("Remove", "primary", remove), button("Keep", "", keep));
  return [words, row];
}

function holdKeys(held) {
  heldKeys = held;
  keyRowEl.hidden = !held;
  if (!held) return keyRowEl.replaceChildren();
  const { key, found, when } = held;
  const sendLater = () => {
    if (when && message.value.trim() && activeThread?.laterTimes) openLaterSheet(activeThread);
  };
  keyRowEl.replaceChildren(...keyQuestion(found, () => {
    message.value = withoutKeys(message.value, found);
    unsent.set(key, message.value);
    holdKeys(null);
    updateComposerControls(true);
    message.focus();
    sendLater();
  }, () => {
    keepKeys(key, found);
    holdKeys(null);
    updateComposerControls(true);
    sendLater();
  }));
}

async function sendAnswers(item, control) {
  const slots = item.questions.map((_, index) => item.id + index);
  const chosen = picked.get(`${activeMac()}:${current}:${item.id}`);
  const answers = slots.map((slot, index) => {
    const own = (typed.get(slot) || "").trim();
    return own ? [...chosen[index], own] : chosen[index];
  });
  if (answers.some((a) => !a.length)) return note("Answer every question first.", "error");
  const thread = current;
  const macId = activeMac();
  const written = () => slots.map((slot) => typed.get(slot) || "").join("\n\n");
  const text = written();
  if (text.search(KEY_TEXT) >= 0) {
    control.disabled = true;
    try {
      const found = await keysIn(item.id, text);
      if (written() !== text || current !== thread || activeMac() !== macId) return;
      if (found.length) {
        heldAnswers.set(item.id, found);
        return redrawThread();
      }
    } catch (error) {
      return error === 401 ? signedOut() : note("That did not go through. Try again.", "error");
    } finally {
      control.disabled = false;
    }
  }
  reply(item, { answers }, control, thread, macId);
}

function redrawThread() {
  if (!activeThread) return;
  shown = "";
  showThread({ thread: activeThread, items, rev });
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

async function shrinkImage(file) {
  try {
    const bitmap = await createImageBitmap(file);
    const longest = Math.max(bitmap.width, bitmap.height);
    if (longest <= 2000 && file.size <= MAX_FILE_BYTES) {
      bitmap.close?.();
      return file;
    }
    const scale = longest > 2000 ? 2000 / longest : 1;
    const w = Math.max(1, Math.round(bitmap.width * scale));
    const h = Math.max(1, Math.round(bitmap.height * scale));
    const canvas = document.createElement("canvas");
    canvas.width = w;
    canvas.height = h;
    const ctx = canvas.getContext("2d");
    if (!ctx) {
      bitmap.close?.();
      return file;
    }
    ctx.drawImage(bitmap, 0, 0, w, h);
    bitmap.close?.();
    const outType = file.type === "image/png" && file.size <= MAX_FILE_BYTES ? "image/png" : "image/jpeg";
    const blob = await new Promise((resolve) => canvas.toBlob(resolve, outType, 0.86));
    if (!blob || (blob.size >= file.size && longest <= 2000)) return file;
    const base = (file.name || "photo").replace(/\.[^.]+$/, "");
    const ext = outType === "image/png" ? "png" : "jpg";
    return new File([blob], `${base}.${ext}`, { type: outType });
  } catch {
    return file;
  }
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
    const currentList = pendingFiles.get(key) || [];
    currentList.push(entry);
    pendingFiles.set(key, currentList);
    updateComposerControls(true);
    let payload = file;
    if (isImage && chatPrefs().shrinkPhotos && file.type !== "image/gif") {
      payload = await shrinkImage(file);
    }
    if (!(pendingFiles.get(key) || []).some((f) => f.localId === localId)) {
      continue;
    }
    if (payload.size === 0) {
      removePendingFile(key, localId);
      updateComposerControls(false);
      note(`${file.name || "That file"} is empty.`, "error");
      continue;
    }
    if (payload.size > MAX_FILE_BYTES) {
      removePendingFile(key, localId);
      updateComposerControls(false);
      note(`${file.name || "That file"} is over 5 MB.`, "error");
      continue;
    }
    if (totalBytes + payload.size > MAX_TOTAL_BYTES) {
      removePendingFile(key, localId);
      updateComposerControls(false);
      note("Attachments cannot exceed 10 MB per message.", "error");
      continue;
    }
    totalBytes += payload.size;
    if (payload !== file) {
      const oldPreview = entry.previewUrl;
      entry.name = payload.name || entry.name;
      entry.size = payload.size;
      if (isImage) entry.previewUrl = URL.createObjectURL(payload);
      if (oldPreview) URL.revokeObjectURL(oldPreview);
      updateComposerControls(false);
    }
    try {
      const headers = {
        "X-File-Name": encodeURIComponent(entry.name),
      };
      if (current) headers["X-Thread-Id"] = current;
      const response = await authed("/api/attachments", {
        method: "POST",
        headers,
        body: payload,
        signal: AbortSignal.timeout(30000),
      });
      if (response.status === 401) return signedOut();
      if (response.status === 403 && (await response.json().catch(() => null))?.needs) throw "level";
      if (!response.ok) throw response.status;
      const saved = await response.json();
      entry.id = saved.id;
      entry.name = saved.name || entry.name;
      entry.image = Boolean(saved.image);
      entry.uploading = false;
    } catch (error) {
      totalBytes -= payload.size;
      removePendingFile(key, localId);
      updateComposerControls(false);
      if (error === 413) note(`${entry.name} is over 5 MB.`, "error");
      else if (error === "level") note(NOT_ALLOWED, "error");
      else if (error === 403) note(WALLED_FILE, "error");
      else if (error === 400) note(`${entry.name} is not a supported file type.`, "error");
      else note(`Could not upload ${entry.name}. Try again.`, "error");
      continue;
    }
    updateComposerControls(false);
  }
}

function setBackgroundInert(active) {
  for (const node of [headerEl, content, tabbar, composer, jumpLatestBtn, readonlyBar, changesBar, reviewBar, fileBar, prBar]) {
    if (active) node.inert = true;
    else if (node === composer) node.inert = !composer.classList.contains("is-visible");
    else if (node === tabbar) node.inert = !tabbar.classList.contains("is-visible");
    else if (node === jumpLatestBtn) node.inert = !jumpLatestBtn.classList.contains("is-visible");
    else if (node === readonlyBar) node.inert = !readonlyBar.classList.contains("is-visible");
    else if ([changesBar, reviewBar, fileBar, prBar].includes(node)) node.inert = !node.classList.contains("is-visible");
    else node.inert = false;
  }
}

function focusInsideSheet(sheetEl) {
  const target = sheetEl.querySelector(".picker-model-pick, .chooser-row, input, textarea, .sheet-btn.primary, .sheet-close, button");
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
  setBackgroundInert(projectSheetOpen || actionSheetOpen);
  if (returnFocus) {
    const fallback = view.name === "thread" && !threadMoreBtn.hidden ? threadMoreBtn : modelChip;
    const usable = lastFocusedBeforeSheet?.isConnected && !lastFocusedBeforeSheet.closest("[aria-hidden='true']");
    const target = usable ? lastFocusedBeforeSheet : fallback;
    target.focus({ preventScroll: true });
  }
  lastFocusedBeforeSheet = null;
}

function openInfoSheet(contentNodes, label) {
  lastFocusedBeforeSheet = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  infoSheetOpen = true;
  infoSheetEl.setAttribute("aria-label", label || "Details");
  infoBody.replaceChildren(...contentNodes);
  infoBackdrop.classList.add("is-open");
  infoBackdrop.setAttribute("aria-hidden", "false");
  infoSheetEl.classList.add("is-open");
  infoSheetEl.setAttribute("aria-hidden", "false");
  setBackgroundInert(true);
  requestAnimationFrame(() => focusInsideSheet(infoSheetEl));
}

function closeInfoSheet(returnFocus = true) {
  if (!infoSheetOpen) return;
  infoSheetOpen = false;
  infoBackdrop.classList.remove("is-open");
  infoBackdrop.setAttribute("aria-hidden", "true");
  infoSheetEl.classList.remove("is-open");
  infoSheetEl.setAttribute("aria-hidden", "true");
  setBackgroundInert(pickerOpen || projectSheetOpen || actionSheetOpen);
  if (returnFocus && lastFocusedBeforeSheet?.isConnected) {
    lastFocusedBeforeSheet.focus({ preventScroll: true });
  }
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
  setBackgroundInert(pickerOpen || actionSheetOpen);
  if (returnFocus) {
    const target = lastFocusedBeforeSheet?.isConnected ? lastFocusedBeforeSheet : composeFab;
    target.focus({ preventScroll: true });
  }
  lastFocusedBeforeSheet = null;
}

function openActionSheet(title, nodes) {
  if (view.name === "terminal" && termEls.input && document.activeElement === termEls.input) termEls.input.blur();
  if (!actionSheetOpen) lastFocusedBeforeSheet = document.activeElement;
  actionSheetToken += 1;
  const mine = actionSheetToken;
  actionTitle.textContent = title;
  actionBody.replaceChildren(...nodes);
  actionSheetOpen = true;
  actionSheet.setAttribute("aria-hidden", "false");
  actionBackdrop.setAttribute("aria-hidden", "false");
  actionSheet.classList.add("is-open");
  actionBackdrop.classList.add("is-open");
  setBackgroundInert(true);
  focusInsideSheet(actionSheet);
  return mine;
}

function closeActionSheet(returnFocus = true) {
  if (!actionSheetOpen) return;
  actionSheetOpen = false;
  actionSheetToken += 1;
  actionSheet.style.transform = "";
  actionBackdrop.style.opacity = "";
  actionSheet.classList.remove("is-open", "is-dragging");
  actionBackdrop.classList.remove("is-open");
  actionSheet.setAttribute("aria-hidden", "true");
  actionBackdrop.setAttribute("aria-hidden", "true");
  setBackgroundInert(pickerOpen || projectSheetOpen);
  if (returnFocus && lastFocusedBeforeSheet?.isConnected) {
    lastFocusedBeforeSheet.focus({ preventScroll: true });
  }
  lastFocusedBeforeSheet = null;
}

function projectGroups() {
  const prefs = envPrefs();
  const preferred = prefs.start === "last" ? prefs.lastMac : prefs.start;
  return [macInfo("home"), ...(envsData?.macs || [])]
    .filter((mac) => mac.online && mayOn("send", mac.id))
    .map((mac) => ({ mac, projects: isRemoteMac(mac.id) ? envListings.get(mac.id)?.data?.projects || [] : projectsCache }))
    .filter(({ projects }) => projects.length)
    .sort((a, b) => Number(b.mac.id === preferred) - Number(a.mac.id === preferred));
}

function selectedProject() {
  const macId = activeMac();
  if (!isRemoteMac(macId) && view.arg === NO_PROJECT.id) return NO_PROJECT;
  const projects = isRemoteMac(macId) ? remoteCatalog(macId)?.projects || [] : projectsCache;
  return projects.find((p) => p.id === view.arg);
}

function folderChoice() {
  return folderChoices.get(draftKey()) ?? selectedProject()?.worktree === true;
}

function startNewThread() {
  const group = projectGroups()[0];
  if (!group) {
    if (!catalogLoaded) return note("Loading projects…");
    if (may("approve")) go("add", 1);
    else if (may("send")) go(newHash(NO_PROJECT.id, "home"));
    return;
  }
  setEnvPrefs({ lastMac: group.mac.id });
  go(newHash(group.projects[0].id, group.mac.id));
}

function openProjectSheet() {
  if (view.name !== "new") return startNewThread();
  lastFocusedBeforeSheet = document.activeElement;
  const groups = projectGroups();
  const nodes = [];
  const places = groups.map(({ mac, projects }) => [groups.length > 1 ? mac.name : "Project", mac, projects]);
  if (may("send")) places.push(["", macInfo("home"), [NO_PROJECT]]);
  for (const [heading, mac, projects] of places) {
    if (heading) nodes.push(sHeading(heading));
    const card = el("div", "group flat");
    for (const project of projects) {
      const selected = mac.id === activeMac() && project.id === view.arg;
      const row = button("", "row chooser-row", () => {
        if (selected) return closeProjectSheet();
        const key = isRemoteMac(mac.id) ? `new:${mac.id}:${project.id}` : `new:${project.id}`;
        if (message.value && !unsent.has(key)) unsent.set(key, message.value);
        setEnvPrefs({ lastMac: mac.id });
        replace(newHash(project.id, mac.id));
        newProject.focus({ preventScroll: true });
      });
      row.setAttribute("aria-pressed", String(selected));
      row.append(isRemoteMac(mac.id) ? tile(project) : projectMark(project), el("span", "name", project.name));
      if (selected) row.append(icon("check", "glyph"));
      card.append(row);
    }
    nodes.push(card);
  }
  const folders = el("div", "group flat");
  for (const [value, title, description] of [
    [false, "This folder", "Work directly in the project"],
    [true, "Separate copy", "Its own branch and worktree"],
  ]) {
    const selected = folderChoice() === value;
    const row = button("", "row chooser-row", () => {
      folderChoices.set(draftKey(), value);
      updateComposerControls(false);
      closeProjectSheet();
    });
    row.setAttribute("aria-pressed", String(selected));
    row.disabled = isRemoteMac(activeMac()) && typeof selectedProject()?.worktree !== "boolean";
    const label = el("span", "label");
    label.append(el("span", "name", title), el("span", "meta", description));
    row.append(icon(value ? "branch" : "folder", "glyph"), label);
    if (selected) row.append(icon("check", "glyph"));
    folders.append(row);
  }
  if (selectedProject() !== NO_PROJECT) nodes.push(sHeading("Folder"), folders);
  if (may("approve")) {
    nodes.push(sNavRow("folderPlus", "Add project on this Mac", "", () => {
      closeProjectSheet(false);
      go("add", 1);
    }));
  }
  projectList.replaceChildren(...nodes);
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
bindSheetDrag(infoSheetEl, infoBackdrop, () => closeInfoSheet(true));
infoBackdrop.addEventListener("click", () => closeInfoSheet(true));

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
  pickerTab = choice.model === "auto" ? "auto" : providers.some((p) => p.id === choice.provider) ? choice.provider : providers[0].id;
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
  if (next.options) body.options = next.options;
  const done = await act(threadId, "model", body, key, {
    400: "That model or effort is not available.",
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

function applyModelChoice(providerId, modelId, effortId, picks = currentChoice().options) {
  const prov = forModel(providerInfo(providerId), modelId);
  if (!prov) return;
  const effort = prov.efforts.some((e) => e.id === effortId)
    ? effortId
    : prov.defaultEffort && prov.efforts.some((e) => e.id === prov.defaultEffort)
      ? prov.defaultEffort
      : prov.efforts.some((e) => e.id === "high")
        ? "high"
        : prov.efforts[0]?.id || "";
  const options = pickedOptions(providerId, modelId, picks);
  if (view.name === "new") {
    newChoices.set(isRemoteMac(activeMac()) ? `${activeMac()}:${view.arg}` : view.arg, { provider: providerId, model: modelId, effort, options });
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
  optimisticModels.set(threadId, { provider: providerId, model: modelId, effort, options });
  pendingModelQueue.set(threadId, { provider: providerId, model: modelId, effort, options });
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
  const sig = JSON.stringify([providers, choice.provider, choice.model, choice.effort, choice.options, catalog.favorites, pickerTab, pickerQuery]);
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
  const autoTab = button("", "rail-btn", () => {
    pickAuto();
    closePicker(true);
  });
  autoTab.setAttribute("role", "tab");
  autoTab.setAttribute("aria-label", "Auto");
  autoTab.setAttribute("aria-selected", String(!searching && pickerTab === "auto"));
  autoTab.append(icon("shuffle", ""));
  railButtons.splice(1, 0, autoTab);
  pickerRail.replaceChildren(...railButtons);

  pickerHeading.replaceChildren();
  if (searching) {
    pickerHeading.append(el("span", "", "Results"));
  } else if (pickerTab === "auto") {
    pickerHeading.append(el("span", "", "Auto"));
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
      if (!match || (model.hidden && !(choice.provider === prov.id && choice.model === model.id))) continue;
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
        const pick = button("", "picker-model-pick", () => applyModelChoice(prov.id, model.id, choice.effort, selected ? choice.options : null));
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
        wrap.append(pick, ...(may("approve") && !model.hidden ? [star] : []));
        return wrap;
      }),
    );
  }

  if (pickerTab === "auto" && !searching && providers.length) {
    const selected = choice.model === "auto";
    const wrap = el("div", selected ? "picker-model-row is-selected" : "picker-model-row");
    const pick = button("", "picker-model-pick", pickAuto);
    pick.setAttribute("aria-pressed", String(selected));
    const name = el("span", "picker-model-name", "Auto");
    name.append(el("small", "", "Leo picks the model for each job"));
    pick.append(name);
    if (selected) pick.append(icon("check", "picker-check"));
    wrap.append(pick);
    pickerModels.replaceChildren(wrap);
  }

  const shown = choiceInView(providers, choice);
  const activeProv = forModel(effortProvider(providers, choice), shown.model);
  const extras = activeProv ? optionsInView(shown) : [];
  if (!activeProv?.efforts?.length && !extras.length) {
    pickerOptions.hidden = true;
    pickerEffort.replaceChildren();
    pickerExtras.replaceChildren();
    return;
  }
  pickerOptions.hidden = false;
  pickerExtras.replaceChildren(...extraRows(shown, extras.filter((option) => option.id !== "ultracode")));
  pickerEffort.closest(".option-row").hidden = !activeProv.efforts.length;
  const activeEffort = activeProv.efforts.some((e) => e.id === shown.effort)
    ? shown.effort
    : activeProv.defaultEffort && activeProv.efforts.some((e) => e.id === activeProv.defaultEffort)
      ? activeProv.defaultEffort
      : activeProv.efforts.some((e) => e.id === "high")
        ? "high"
        : activeProv.efforts[0]?.id || "";
  const opts = activeProv.efforts.map((effort) => {
    const opt = el("option", "", effort.label);
    opt.value = effort.id;
    return opt;
  });
  if (extras.some((option) => option.id === "ultracode")) {
    const opt = el("option", "", "Ultracode (Extra High)");
    opt.value = "ultracode";
    opts.push(opt);
  }
  if (shown !== choice) {
    const unset = el("option", "", "Choose");
    unset.value = "";
    unset.disabled = true;
    opts.unshift(unset);
  }
  pickerEffort.replaceChildren(...opts);
  pickerEffort.value = shown !== choice ? "" : ultracodeOn(choice) && extras.some((option) => option.id === "ultracode") ? "ultracode" : activeEffort;
}

function optionsInView(choice) {
  if (view.name === "setting" || choice.model === "auto") return [];
  const refused = (view.name !== "new" && activeThread?.refused) || [];
  return offeredOptions(choice.provider, choice.model).filter((option) => !refused.includes(option.id));
}

function extraRows(choice, offered) {
  const picks = pickedOptions(choice.provider, choice.model, choice.options) || {};
  const pick = (id, value) => applyModelChoice(choice.provider, choice.model, choice.effort, { ...picks, [id]: value });
  return offered.map((option) => {
    if (!option.choices.length) {
      const on = picks[option.id] === "on";
      const row = button("", "option-row", () => pick(option.id, on ? "" : "on"));
      row.setAttribute("role", "switch");
      row.setAttribute("aria-checked", String(on));
      row.append(el("span", "", option.label), el("span", "switch"));
      return row;
    }
    const row = el("label", "option-row");
    const wrap = el("span", "select-wrap");
    const select = el("select");
    select.setAttribute("aria-label", option.label);
    select.append(...option.choices.map((c) => {
      const opt = el("option", "", c.label);
      opt.value = c.id;
      return opt;
    }));
    select.value = picks[option.id];
    select.addEventListener("change", () => pick(option.id, select.value));
    wrap.append(select, pickerEffort.nextElementSibling.cloneNode(true));
    row.append(el("span", "", option.label), wrap);
    return row;
  });
}

function effortProvider(providers, choice) {
  const searching = Boolean(pickerQuery.trim());
  if (pickerTab === "auto" && !searching) return null;
  const tab = providers.find((p) => p.id === pickerTab);
  if (tab && !searching) return tab;
  return choice.model === "auto" ? null : providerInfo(choice.provider) || providers[0];
}

function choiceInView(providers, choice) {
  const prov = effortProvider(providers, choice);
  if (!prov || (choice.provider === prov.id && choice.model && choice.model !== "auto")) return choice;
  return { provider: prov.id, model: prov.defaultModel || prov.models[0]?.id || "default", effort: "" };
}

function pickAuto() {
  const providers = allowedProviders();
  const prov = providers.find((p) => p.id === currentCatalog().defaultProvider) || providers[0];
  if (prov) applyModelChoice(prov.id, "auto", "");
}

function safeHref(raw) {
  try {
    const parsed = new URL(raw);
    return parsed.protocol === "http:" || parsed.protocol === "https:" ? parsed.href : "";
  } catch {
    return "";
  }
}

const GITHUB_MARK = "M12 .297c-6.63 0-12 5.373-12 12 0 5.303 3.438 9.8 8.205 11.385.6.113.82-.258.82-.577 0-.285-.01-1.04-.015-2.04-3.338.724-4.042-1.61-4.042-1.61C4.422 18.07 3.633 17.7 3.633 17.7c-1.087-.744.084-.729.084-.729 1.205.084 1.838 1.236 1.838 1.236 1.07 1.835 2.809 1.305 3.495.998.108-.776.417-1.305.76-1.605-2.665-.3-5.466-1.332-5.466-5.93 0-1.31.465-2.38 1.235-3.22-.135-.303-.54-1.523.105-3.176 0 0 1.005-.322 3.3 1.23.96-.267 1.98-.399 3-.405 1.02.006 2.04.138 3 .405 2.28-1.552 3.285-1.23 3.285-1.23.645 1.653.24 2.873.12 3.176.765.84 1.23 1.91 1.23 3.22 0 4.61-2.805 5.625-5.475 5.92.42.36.81 1.096.81 2.22 0 1.606-.015 2.896-.015 3.286 0 .315.21.69.825.57C20.565 22.092 24 17.592 24 12.297c0-6.627-5.373-12-12-12";

function siteMark(href) {
  const host = new URL(href).hostname;
  if (host === "claude.ai" || host === "claude.com" || host.endsWith(".claude.com")) return el("span", "logo claude site");
  if (host !== "github.com" && !host.endsWith(".github.com")) return icon("globe", "glyph site is-web");
  const svg = shape("svg", { class: "site is-github", viewBox: "0 0 24 24", "aria-hidden": "true" });
  svg.append(shape("path", { d: GITHUB_MARK }));
  return svg;
}

const INLINE_RE = /(`[^`\n]+`|\[[^\]\n]+\]\(https?:\/\/(?:\([^\s()]*\)|[^\s)])+\)|\*\*[^*\n]+\*\*|(?<!\*)\*[^*\n*]+\*(?!\*)|(?<![\w_])_[^_\n_]+_(?![\w_])|(?<![\w"'=])https?:\/\/(?:\([^\s()<>[\]"'`*]*\)|[^\s()<>[\]"'`*])*(?:\([^\s()<>[\]"'`*]*\)|[^\s()<>[\]"'`*.,;:!?_]))/g;

function inline(node, text, plain) {
  let at = 0;
  for (const match of text.matchAll(INLINE_RE)) {
    if (match.index > at) node.append(text.slice(at, match.index));
    const token = match[0];
    if (token[0] === "`") {
      node.append(el("code", "", token.slice(1, -1)));
    } else if (token[0] === "[") {
      const cut = token.indexOf("](");
      const label = token.slice(1, cut);
      const href = !plain && safeHref(token.slice(cut + 2, -1));
      if (href) {
        const a = el("a");
        a.href = href;
        a.target = "_blank";
        a.rel = "noopener noreferrer";
        a.append(siteMark(href));
        inline(a, label, true);
        node.append(a);
      } else {
        node.append(token);
      }
    } else if (token.startsWith("http")) {
      const href = !plain && safeHref(token);
      if (href) {
        const a = el("a", "", token);
        a.href = href;
        a.target = "_blank";
        a.rel = "noopener noreferrer";
        a.prepend(siteMark(href));
        node.append(a);
      } else {
        node.append(token);
      }
    } else if (token.startsWith("**")) {
      const strong = el("strong");
      inline(strong, token.slice(2, -2), plain);
      node.append(strong);
    } else {
      const em = el("em");
      inline(em, token.slice(1, -1), plain);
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

function renderTable(lines, plain) {
  const wrap = el("div", "table-wrap");
  const table = el("table");
  const thead = el("thead");
  const headRow = el("tr");
  for (const cell of splitTableRow(lines[0])) headRow.append(inline(el("th"), cell, plain));
  thead.append(headRow);
  const tbody = el("tbody");
  for (const line of lines.slice(2)) {
    const tr = el("tr");
    for (const cell of splitTableRow(line)) tr.append(inline(el("td"), cell, plain));
    tbody.append(tr);
  }
  table.append(thead, tbody);
  wrap.append(table);
  return wrap;
}

function safeHtmlSrcdoc(raw) {
  const html = String(raw || "");
  if (/<head(\s[^>]*)?>/i.test(html)) {
    return html.replace(/<head(\s[^>]*)?>/i, (m) => m + MOCKUP_CSP);
  }
  if (/^<!doctype[^>]*>/i.test(html.trimStart())) {
    return html.replace(/<!doctype[^>]*>/i, (m) => m + MOCKUP_CSP);
  }
  return MOCKUP_CSP + html;
}

function roomForMedia() {
  if (mediaCache.size < MEDIA_CACHE_CAP) return;
  const onPage = new Set([...document.images].map((img) => img.src));
  for (const [key, slot] of mediaCache) {
    if (!slot.ready || onPage.has(slot.url)) continue;
    if (slot.url) URL.revokeObjectURL(slot.url);
    mediaCache.delete(key);
    return;
  }
}

function loadDiagram(source, light) {
  const key = `diagram:${light}:${source}`;
  const cached = mediaCache.get(key);
  if (cached) return cached;
  roomForMedia();
  const slot = { key, kind: "diagram", url: "", html: "", error: false, ready: false, promise: null };
  slot.promise = api("/api/drawing", { source, light }, "POST", 20000)
    .then(({ svg }) => {
      slot.url = URL.createObjectURL(new Blob([svg], { type: "image/svg+xml" }));
      slot.ready = true;
    })
    .catch((why) => {
      slot.error = true;
      slot.ready = true;
      if (why !== 422 && mediaCache.get(key) === slot) mediaCache.delete(key);
    });
  mediaCache.set(key, slot);
  return slot;
}

function drawDiagram(box) {
  const slot = loadDiagram(box.source, !isDark());
  box.drawn = slot;
  const apply = () => {
    if (slot.error || box.drawn !== slot) return;
    const hit = el("button");
    hit.type = "button";
    hit.setAttribute("aria-label", "Open the diagram");
    const img = el("img");
    img.alt = "Diagram";
    img.src = slot.url;
    hit.append(img);
    hit.addEventListener("click", () => openMediaViewer(slot, "Diagram"));
    box.replaceChildren(hit);
  };
  if (slot.ready) apply();
  else slot.promise.then(apply);
}

function loadMedia(threadId, itemId, entry) {
  // Pictures and mockups are not passed on from another Mac.
  if (isRemoteMac(activeMac())) {
    const why = `Stays on ${macShortName(macInfo(activeMac())?.name) || "the other Mac"}`;
    return { error: true, ready: true, why, promise: Promise.resolve() };
  }
  const key = entry.from || `${threadId}:${itemId}:${entry.index}`;
  const cached = mediaCache.get(key);
  if (cached) return cached;
  roomForMedia();
  const slot = { key, kind: entry.kind, url: "", html: "", error: false, ready: false, promise: null };
  slot.promise = authed(entry.from || `/api/threads/${encodeURIComponent(threadId)}/media/${encodeURIComponent(itemId)}/${entry.index}`, {})
    .then(async (res) => {
      if (res.status === 401) {
        signedOut();
        throw 401;
      }
      if (!res.ok) throw res.status;
      if (entry.kind === "html") {
        slot.html = safeHtmlSrcdoc(await res.text());
      } else {
        const blob = await res.blob();
        if (mediaCache.get(key) === slot) slot.url = URL.createObjectURL(blob);
      }
      slot.ready = true;
    })
    .catch(() => {
      slot.error = true;
      slot.ready = true;
      if (mediaCache.get(key) === slot) mediaCache.delete(key);
    });
  mediaCache.set(key, slot);
  return slot;
}

function sameButSpacing(lines, olds, news) {
  const bare = (at) => {
    const text = lines[at][1];
    return text.startsWith("[redacted") || text.includes("\n") ? null : text.replace(/[ \t]/g, "");
  };
  const left = olds.map(bare);
  const right = news.map(bare);
  const equal = (a, b) => left[a] !== null && left[a] === right[b];
  const found = [];
  if (left.length * right.length > 40000) {
    for (let at = 0; at < Math.min(left.length, right.length); at += 1) if (equal(at, at)) found.push([at, at]);
    return found;
  }
  const best = Array.from({ length: left.length + 1 }, () => new Array(right.length + 1).fill(0));
  for (let a = left.length - 1; a >= 0; a -= 1) {
    for (let b = right.length - 1; b >= 0; b -= 1) {
      best[a][b] = equal(a, b) ? best[a + 1][b + 1] + 1 : Math.max(best[a + 1][b], best[a][b + 1]);
    }
  }
  for (let a = 0, b = 0; a < left.length && b < right.length;) {
    if (equal(a, b)) found.push([a++, b++]);
    else if (best[a + 1][b] >= best[a][b + 1]) a += 1;
    else b += 1;
  }
  return found;
}

function withoutSpacing(lines) {
  const out = [];
  let hidden = 0;
  let hunk = { at: 0, joined: 0, changed: 0 };
  const close = () => {
    if (hunk.joined > 0 && hunk.joined * 2 === hunk.changed) out.splice(hunk.at, out.length - hunk.at, ["fold", ""]);
  };
  for (let at = 0; at < lines.length;) {
    const kind = lines[at][0];
    if (kind === "h") {
      close();
      hunk = { at: out.length, joined: 0, changed: 0 };
    }
    if (kind !== "m" && kind !== "p") {
      out.push(lines[at]);
      at += 1;
      continue;
    }
    const olds = [];
    const news = [];
    while (lines[at]?.[0] === "m") olds.push(at++);
    while (lines[at]?.[0] === "p") news.push(at++);
    let a = 0;
    let b = 0;
    const upTo = (nextOld, nextNew) => {
      while (a < nextOld) out.push(lines[olds[a++]]);
      while (b < nextNew) out.push(lines[news[b++]]);
    };
    for (const [old, fresh] of sameButSpacing(lines, olds, news)) {
      upTo(old, fresh);
      out.push(["c", lines[news[fresh]][1]]);
      a += 1;
      b += 1;
      hidden += 1;
      hunk.joined += 1;
    }
    upTo(olds.length, news.length);
    hunk.changed += olds.length + news.length;
  }
  close();
  return { lines: out, hidden };
}

function changePictures(data, index, file) {
  const wrap = el("div", "change-pictures");
  const thread = current;
  const load = () => {
    if (wrap.childElementCount) return;
    for (const [at, side] of ["before", "after"].entries()) {
      if (!file.picture[at]) continue;
      const name = at ? "After" : "Before";
      const box = el("figure", "change-picture");
      const spot = el("div", "media-placeholder is-loading");
      box.append(el("figcaption", "", name), spot);
      wrap.append(box);
      const from = `/api/threads/${thread}/picture/${data.scope}/${index}/${side}?key=${file.viewed}`;
      const slot = loadMedia(thread, "", { kind: "image", from });
      slot.promise.then(() => {
        if (!slot.url) {
          spot.classList.remove("is-loading");
          spot.textContent = slot.why || "Can't show this picture";
          return;
        }
        const img = el("img");
        img.alt = `${name}, ${file.path}`;
        img.src = slot.url;
        spot.replaceWith(img);
      });
    }
  };
  return { wrap, load };
}

function mediaZoomLabel() {
  if (!mediaViewerZoom) return;
  const pct = Math.round(mediaViewState.scale * 100);
  mediaViewerZoom.hidden = pct <= 102;
  mediaViewerZoom.textContent = `${pct}%`;
}

function clampViewerPan() {
  const img = mediaViewState.img;
  if (!img || mediaViewState.scale <= 1) {
    mediaViewState.x = 0;
    mediaViewState.y = 0;
    return;
  }
  const rect = mediaViewerStage.getBoundingClientRect();
  const maxX = Math.max(0, (img.offsetWidth * mediaViewState.scale - rect.width) / 2);
  const maxY = Math.max(0, (img.offsetHeight * mediaViewState.scale - rect.height) / 2);
  mediaViewState.x = Math.max(-maxX, Math.min(maxX, mediaViewState.x));
  mediaViewState.y = Math.max(-maxY, Math.min(maxY, mediaViewState.y));
}

function paintViewerTransform(animate) {
  const img = mediaViewState.img;
  if (!img) return;
  clampViewerPan();
  img.classList.toggle("is-settling", Boolean(animate && !reducedMotion()));
  img.style.transform = `translate(${mediaViewState.x.toFixed(1)}px, ${mediaViewState.y.toFixed(1)}px) scale(${mediaViewState.scale.toFixed(3)})`;
  mediaZoomLabel();
}

const hasViewport = (html) => /<meta\b[^>]*\bname\s*=\s*["']?viewport\b/i.test(html);

function mockupFrame(html, title) {
  const frame = el("iframe");
  frame.setAttribute("sandbox", "");
  frame.setAttribute("referrerpolicy", "no-referrer");
  frame.title = title;
  frame.srcdoc = html;
  return frame;
}

function fitMockup(box, frame, desktop) {
  if (!desktop || !box.clientWidth) {
    frame.style.width = frame.style.height = frame.style.transform = "";
    return;
  }
  const width = Math.max(box.clientWidth, DESKTOP_MOCKUP_WIDTH);
  const scale = box.clientWidth / width;
  frame.style.width = `${width}px`;
  frame.style.height = `${box.clientHeight / scale}px`;
  frame.style.transform = `scale(${scale})`;
}

function closeMediaViewer() {
  if (!mediaViewerOpen || !mediaViewer) return;
  mediaViewerOpen = false;
  mediaViewer.classList.remove("is-open");
  mediaViewer.setAttribute("aria-hidden", "true");
  mediaViewState = { scale: 1, x: 0, y: 0, img: null, lastTap: 0 };
  clearTimeout(mediaCloseTimer);
  mediaCloseTimer = setTimeout(() => {
    mediaViewerStage.replaceChildren();
    mediaViewer.hidden = true;
  }, reducedMotion() ? 0 : 180);
  if (lastFocusedBeforeSheet?.focus) lastFocusedBeforeSheet.focus();
}

function openMediaViewer(slot, name) {
  if (!mediaViewer || !slot || !slot.ready || slot.error) return;
  lastFocusedBeforeSheet = document.activeElement;
  mediaViewerTitle.textContent = name || (slot.kind === "html" ? "Mockup" : "Image");
  mediaViewerNote.hidden = slot.kind !== "html";
  mediaViewerNote.textContent = slot.kind === "html" ? "Scripts disabled" : "";
  mediaViewerZoom.hidden = true;
  mediaViewState = { scale: 1, x: 0, y: 0, img: null, lastTap: 0 };
  clearTimeout(mediaCloseTimer);
  mediaViewerStage.replaceChildren();
  mediaViewerFit.hidden = slot.kind !== "html";
  if (slot.kind === "html") {
    const box = el("div", "media-fit");
    const frame = mockupFrame(slot.html, name || "HTML mockup");
    box.append(frame);
    mediaViewerStage.append(box);
    let desktop = !hasViewport(slot.html);
    const paint = () => {
      mediaViewerFit.textContent = desktop ? "Phone width" : "Desktop width";
      fitMockup(box, frame, desktop);
    };
    mediaViewerFit.onclick = () => {
      desktop = !desktop;
      paint();
    };
    new ResizeObserver(paint).observe(box);
  } else {
    const img = el("img");
    img.src = slot.url;
    img.alt = name || "Image preview";
    img.draggable = false;
    img.classList.toggle("is-diagram", slot.kind === "diagram");
    mediaViewState.img = img;
    mediaViewerStage.append(img);
  }
  mediaViewer.hidden = false;
  mediaViewer.setAttribute("aria-hidden", "false");
  mediaViewerOpen = true;
  requestAnimationFrame(() => mediaViewer.classList.add("is-open"));
  mediaViewerClose?.focus();
}

function mediaThumbNode(threadId, itemId, entry) {
  const btn = el("button", "media-thumb");
  btn.type = "button";
  btn.setAttribute("aria-label", `View ${entry.name || "image"}`);
  const placeholder = el("div", "media-placeholder is-loading");
  btn.append(placeholder);
  const slot = loadMedia(threadId, itemId, entry);
  const apply = () => {
    if (slot.error) {
      placeholder.classList.remove("is-loading");
      placeholder.textContent = "Unavailable";
      btn.disabled = true;
      return;
    }
    const img = el("img");
    img.alt = entry.name || "Attached image";
    img.onload = () => {
      img.classList.add("is-loaded");
      placeholder.remove();
    };
    img.onerror = () => {
      placeholder.classList.remove("is-loading");
      placeholder.textContent = "Unavailable";
      btn.disabled = true;
    };
    img.src = slot.url;
    btn.append(img);
  };
  if (slot.ready) apply();
  else slot.promise.then(apply);
  btn.addEventListener("click", () => openMediaViewer(slot, entry.name));
  return btn;
}

function mediaCardNode(threadId, itemId, entry) {
  const isHtml = entry.kind === "html";
  const card = el("div", isHtml ? "media-card is-html" : "media-card");
  const frameBox = el("div", "media-card-frame");
  const placeholder = el("div", "media-placeholder is-loading");
  const hit = el("button", "media-hit");
  hit.type = "button";
  hit.setAttribute("aria-label", `Open ${entry.name || (isHtml ? "mockup" : "image")}`);
  hit.disabled = true;
  frameBox.append(placeholder, hit);
  const foot = el("div", "media-card-foot");
  foot.append(el("span", "media-card-name", entry.name || (isHtml ? "Mockup" : "Image")));
  if (isHtml) foot.append(el("span", "media-badge", "HTML"));
  card.append(frameBox, foot);

  const slot = loadMedia(threadId, itemId, entry);
  const apply = () => {
    if (slot.error) {
      placeholder.classList.remove("is-loading");
      placeholder.textContent = slot.why || "Preview unavailable";
      return;
    }
    hit.disabled = false;
    if (isHtml) {
      const iframe = mockupFrame(slot.html, entry.name || "HTML mockup");
      iframe.setAttribute("tabindex", "-1");
      placeholder.remove();
      frameBox.insertBefore(iframe, hit);
      const desktop = !hasViewport(slot.html);
      new ResizeObserver(() => fitMockup(frameBox, iframe, desktop)).observe(frameBox);
    } else {
      const img = el("img");
      img.alt = entry.name || "Image";
      img.onload = () => {
        img.classList.add("is-loaded");
        placeholder.remove();
      };
      img.onerror = () => {
        placeholder.classList.remove("is-loading");
        placeholder.textContent = slot.why || "Preview unavailable";
        hit.disabled = true;
      };
      img.src = slot.url;
      frameBox.insertBefore(img, hit);
    }
  };
  if (slot.ready) apply();
  else slot.promise.then(apply);
  hit.addEventListener("click", () => openMediaViewer(slot, entry.name));
  return card;
}

const FILE_LINE_RE = /^!?\[([^\]\n]*)\]\(([^)\n]+)\)$/;

function parseFileLine(line) {
  if (line.startsWith("    ") || line.startsWith("\t")) return null;
  const trimmed = line.trim();
  const m = trimmed.match(FILE_LINE_RE);
  if (!m) return null;
  const name = m[1];
  let target = m[2];
  if (target.startsWith("<") && target.endsWith(">")) target = target.slice(1, -1);
  if (target.startsWith("file://")) target = target.slice(7);
  if (target.includes("](") || target.includes("://")) return null;
  const dot = target.lastIndexOf(".");
  if (dot < 0) return null;
  const ext = target.slice(dot + 1).toLowerCase();
  if (!["png", "jpg", "jpeg", "gif", "webp", "html"].includes(ext)) return null;
  return { name, isHtml: ext === "html" };
}

function formulaAt(lines, first) {
  const close = { "$$": "$$", "\\[": "\\]" }[lines[first].slice(0, 2)];
  if (!close) return null;
  for (let last = first; last < lines.length && (last === first || lines[last].trim()); last += 1) {
    const line = last === first ? lines[last].slice(2) : lines[last];
    const at = line.indexOf(close);
    if (at < 0) continue;
    const source = [lines[first].slice(2), ...lines.slice(first + 1, last + 1)].join("\n").trim().slice(0, -2).trim();
    return source && !line.slice(at + 2).trim() ? { source, last } : null;
  }
  return null;
}

const CHART_UNITS = {
  k: [1e3, "n"], K: [1e3, "n"], M: [1e6, "n"], B: [1e9, "n"], T: [1e12, "n"],
  KB: [1e3, "b"], kB: [1e3, "b"], KiB: [1e3, "b"], MB: [1e6, "b"], MiB: [1e6, "b"], GB: [1e9, "b"], GiB: [1e9, "b"], TB: [1e12, "b"], TiB: [1e12, "b"],
  ms: [1e-3, "t"], s: [1, "t"], sec: [1, "t"], secs: [1, "t"], second: [1, "t"], seconds: [1, "t"],
  m: [60, "t"], min: [60, "t"], mins: [60, "t"], minute: [60, "t"], minutes: [60, "t"],
  h: [3600, "t"], hr: [3600, "t"], hrs: [3600, "t"], hour: [3600, "t"], hours: [3600, "t"], d: [86400, "t"], day: [86400, "t"], days: [86400, "t"],
};
const CHART_TYPES = { bar: "bar", bars: "bar", split: "split", stacked: "split", pie: "split", donut: "split", line: "line", lines: "line", area: "line" };

function chartNumber(text) {
  const start = text.search(/\d/);
  if (start < 0) return null;
  const before = text.slice(0, start);
  const negative = /[-−]$/.test(before.replace(/[$€£¥. ]+$/, ""));
  let rest = text.slice(start);
  let total = 0;
  let unit = null;
  while (/^\d/.test(rest)) {
    const digits = rest.match(/^[\d.,]+/)[0].replace(/[.,]+$/, "");
    if (!/^(\d+|\d{1,3}(,\d{3})+)(\.\d+)?$/.test(digits)) return null;
    const plain = digits.replace(/,/g, "");
    const value = Number(before.endsWith(".") && !unit ? "." + plain : plain);
    rest = rest.slice(digits.length).trimStart();
    const word = rest.match(/^[A-Za-z]*/)[0];
    const [times, kind] = Object.hasOwn(CHART_UNITS, word) ? CHART_UNITS[word] : [1, "n"];
    if (unit && (kind !== "t" || unit !== "t")) return null;
    total += value * times;
    unit = kind;
    if (kind !== "t") break;
    rest = rest.slice(word.length).trimStart();
  }
  if (/\d/.test(rest) || !(total <= 1e300)) return null;
  return [negative ? -total : total, unit];
}

const chartWords = (text) => text.replaceAll("**", "").replaceAll("`", "").trim();

function parseChart(code) {
  if (code.length > 16384) return null;
  const chart = { title: "", note: "", type: "bar", unit: null, series: [], rows: [] };
  for (const raw of code.split("\n")) {
    let line = raw.trim().replace(/^- /, "");
    if (!line) continue;
    const head = chart.rows.length ? null : line.match(/^(title|note|series|type)\s*:(.*)$/i);
    if (head) {
      const key = head[1].toLowerCase();
      if (key === "series") chart.series = head[2].split(",").map(chartWords).filter(Boolean);
      else if (key === "type") {
        const type = head[2].trim().toLowerCase();
        if (!Object.hasOwn(CHART_TYPES, type)) return null;
        chart.type = CHART_TYPES[type];
      } else chart[key] = chartWords(head[2]);
      continue;
    }
    const bar = line.indexOf(" | ");
    const detail = bar < 0 ? "" : chartWords(line.slice(bar + 3));
    if (bar >= 0) line = line.slice(0, bar);
    const at = line.lastIndexOf(":");
    const label = line.slice(0, Math.max(at, 0));
    const value = line.slice(at + 1);
    if (!label.trim() || !value.trim() || (/\d$/.test(label) && /^\d/.test(value))) return null;
    const count = chart.series.length;
    const cells = count < 2 ? [value] : [value.split(", "), value.split(",")].find((parts) => parts.length === count);
    if (!cells) return null;
    const shown = cells.map(chartWords);
    const values = [];
    for (const text of shown) {
      const read = chartNumber(text);
      if (!read && /\d/.test(text)) return null;
      if (read && chart.unit && chart.unit !== read[1]) return null;
      if (read) chart.unit = read[1];
      values.push(read ? read[0] : null);
    }
    chart.rows.push({ label: chartWords(label), detail, shown, values });
  }
  if (!chart.unit || chart.series.length > 8 || chart.rows.length > (chart.type === "line" ? 400 : 60)) return null;
  if (chart.type === "split") {
    const parts = chart.rows.map((row) => row.values[0]);
    if (chart.series.length > 1 || parts.some((part) => part === null || part < 0) || !parts.some((part) => part > 0)) return null;
    if (parts.length > 8) chart.type = "bar";
  }
  return chart;
}

function chartAxis(low, high) {
  if (low >= 0 && low <= high * 0.6) low = 0;
  if (high <= 0 && high >= low * 0.6) high = 0;
  const rough = (high > low ? high - low : Math.abs(high) || 1) / 3;
  const size = 10 ** Math.floor(Math.log10(rough));
  const step = [1, 2, 2.5, 5, 10].map((n) => n * size).find((n) => n >= rough * 0.999) || rough;
  const bottom = Math.floor(low / step + 1e-9) * step;
  return [bottom, Math.max(Math.ceil(high / step - 1e-9) * step, bottom + step), step];
}

function chartShort(value, step, unit, like) {
  const scales = {
    n: [[1e12, "T"], [1e9, "B"], [1e6, "M"], [1e3, "k"]],
    b: [[1e12, " TB"], [1e9, " GB"], [1e6, " MB"], [1e3, " KB"]],
    t: [[3600, " h"], [60, " min"], [1, " s"], [1e-3, " ms"]],
  }[unit];
  const [scale, mark] = scales.find(([scale]) => Math.abs(value) >= scale * 0.999) || [1, ""];
  const fine = [0, 1, 2, 3].find((places) => Math.abs((step / scale) * 10 ** places - Math.round((step / scale) * 10 ** places)) < 1e-6) ?? 4;
  const money = like.match(/[$€£¥]/)?.[0] || "";
  return `${value < 0 ? "−" : ""}${money}${Number((Math.abs(value) / scale).toFixed(fine))}${mark}${like.endsWith("%") ? "%" : ""}`;
}

function swatch(at) {
  const node = el("i", "chart-swatch");
  node.style.background = `var(--chart-${at})`;
  return node;
}

function chartBars(chart) {
  const box = el("div", "chart-bars");
  const all = chart.rows.flatMap((row) => row.values).filter((value) => value !== null);
  const low = Math.min(0, ...all);
  const span = Math.max(0, ...all) - low || 1;
  for (const row of chart.rows) {
    const item = el("div", "chart-row");
    item.append(el("span", "chart-label", row.label));
    row.values.forEach((value, at) => {
      const track = el("span", "chart-track");
      const fill = el("i", value < 0 ? "chart-fill is-below" : "chart-fill");
      fill.style.background = `var(--chart-${at})`;
      fill.style.left = `${((Math.min(value, 0) - low) / span) * 100}%`;
      fill.style.width = `${(Math.abs(value) / span) * 100}%`;
      if (value) track.append(fill);
      item.append(track, el("b", "", row.shown[at]));
    });
    if (row.detail) item.append(el("span", "chart-detail", row.detail));
    box.append(item);
  }
  return box;
}

function chartSplit(chart) {
  const box = el("div");
  const strip = el("div", "chart-split");
  strip.setAttribute("aria-hidden", "true");
  const list = el("div", "chart-parts");
  chart.rows.forEach((row, at) => {
    if (row.values[0] > 0) {
      const part = el("i");
      part.style.flexGrow = row.values[0];
      part.style.background = `var(--chart-${at})`;
      strip.append(part);
    }
    const item = el("div");
    const name = el("span", "", row.label);
    if (row.detail) name.append(el("span", "chart-muted", ` · ${row.detail}`));
    item.append(swatch(at), name, el("b", "", row.shown[0]));
    list.append(item);
  });
  box.append(strip, list);
  return box;
}

function chartLines(chart) {
  const box = el("div", "chart-lines");
  const all = chart.rows.flatMap((row) => row.values).filter((value) => value !== null);
  const [bottom, top, step] = chartAxis(Math.min(...all), Math.max(...all));
  const like = chart.rows.flatMap((row) => row.shown).find((text) => chartNumber(text)) || "";
  const last = chart.rows.length - 1;
  const x = (at) => (last ? (at / last) * 100 : 50);
  const y = (value) => 100 - ((value - bottom) / (top - bottom)) * 100;
  const scale = el("div", "chart-scale");
  const plot = el("div", "chart-plot");
  for (let n = 0; n <= Math.round((top - bottom) / step); n += 1) {
    const mark = el("span", "", chartShort(bottom + n * step, step, chart.unit, like));
    const rule = el("i", "chart-rule");
    mark.style.top = rule.style.top = `${y(bottom + n * step)}%`;
    scale.append(mark);
    plot.append(rule);
  }
  const widest = Math.max(...[...scale.children].map((mark) => mark.textContent.length));
  scale.style.width = `${widest * 7 + 8}px`;
  const svg = shape("svg", { viewBox: "0 0 100 100", preserveAspectRatio: "none", "aria-hidden": "true" });
  const cursor = el("i", "chart-cursor");
  const dots = [];
  for (let at = 0; at < Math.max(chart.series.length, 1); at += 1) {
    let path = "";
    let down = false;
    chart.rows.forEach((row, n) => {
      const value = row.values[at];
      if (value !== null) path += `${down ? "L" : "M"}${x(n)} ${y(value)}${down ? "" : "h0"}`;
      down = value !== null;
    });
    const line = shape("path", { d: path || "M0 0", fill: "none", "vector-effect": "non-scaling-stroke" });
    line.style.stroke = `var(--chart-${at})`;
    svg.append(line);
    const dot = el("i", "chart-dot");
    dot.style.background = `var(--chart-${at})`;
    dots.push(dot);
  }
  plot.append(svg, cursor, ...dots);
  const names = el("div", "chart-names");
  names.append(el("span", "", chart.rows[0].label));
  if (last && last % 2 === 0) names.append(el("span", "", chart.rows[last / 2].label));
  if (last) names.append(el("span", "", chart.rows[last].label));
  const said = el("p", "chart-said");
  const pick = (at) => {
    const row = chart.rows[at];
    cursor.style.left = `${x(at)}%`;
    dots.forEach((dot, n) => {
      dot.hidden = row.values[n] === null;
      dot.style.left = `${x(at)}%`;
      dot.style.top = `${y(row.values[n] ?? bottom)}%`;
    });
    said.replaceChildren(el("span", "", row.label), ...row.shown.map((text, n) => {
      const item = el("span");
      if (chart.series[n]) item.append(swatch(n), chart.series[n] + " ");
      item.append(el("b", "", text));
      return item;
    }));
  };
  const follow = (event) => {
    const area = plot.getBoundingClientRect();
    pick(Math.min(last, Math.max(0, Math.round(((event.clientX - area.left) / area.width) * last))));
  };
  plot.addEventListener("pointerdown", follow);
  plot.addEventListener("pointermove", follow);
  pick(last);
  box.append(said, scale, plot, names);
  return box;
}

function chartNode(code) {
  const chart = parseChart(code);
  if (!chart) return null;
  const box = el("div", "chart");
  box.setAttribute("role", "figure");
  if (chart.title) {
    box.setAttribute("aria-label", chart.title);
    box.append(el("h4", "", chart.title));
  }
  if (chart.note) box.append(el("p", "chart-muted", chart.note));
  if (chart.series.length > 1 && chart.type === "bar") {
    const legend = el("div", "chart-legend");
    chart.series.forEach((name, at) => {
      const item = el("span", "", name);
      item.prepend(swatch(at));
      legend.append(item);
    });
    box.append(legend);
  }
  box.append({ bar: chartBars, split: chartSplit, line: chartLines }[chart.type](chart));
  return box;
}

function markdown(text, mediaOpts) {
  const root = el("div", "assistant");
  const lines = text.split("\n");
  const fileEntries = mediaOpts?.entries || [];
  const plain = Boolean(mediaOpts?.plainLinks);
  let fileIdx = 0;
  let list = null;
  let paragraph = [];
  let fence = null;
  const flush = () => {
    if (paragraph.length) root.append(inline(el("p"), paragraph.join("\n"), plain));
    paragraph = [];
    list = null;
  };
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    if (line.trimStart().startsWith("```")) {
      if (fence) {
        const chart = fence.chart && chartNode(fence.textContent);
        if (chart) fence.parentNode.replaceWith(chart);
        if (fence.diagram) {
          const box = el("div", "diagram");
          box.source = fence.textContent;
          fence.parentNode.replaceWith(box);
          box.append(fence.parentNode);
          drawDiagram(box);
        }
        fence = null;
      } else {
        flush();
        fence = el("code");
        fence.chart = line.trim() === "```chart";
        fence.diagram = line.trim().toLowerCase() === "```mermaid";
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
    const formula = formulaAt(lines, i);
    if (formula) {
      flush();
      const block = el("pre");
      block.append(el("code", "", formula.source));
      root.append(block);
      i = formula.last;
      continue;
    }
    if (mediaOpts && fileIdx < fileEntries.length && parseFileLine(line)) {
      flush();
      root.append(mediaCardNode(mediaOpts.threadId, mediaOpts.itemId, fileEntries[fileIdx]));
      fileIdx += 1;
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
      root.append(renderTable(tableLines, plain));
      i = j - 1;
      continue;
    }
    const heading = line.match(/^#{1,6}\s+(.*)/);
    const entry = line.match(/^\s*(?:([-*])|\d+[.)])\s+(.*)/);
    if (heading) {
      flush();
      root.append(inline(el("h3"), heading[1], plain));
    } else if (entry) {
      const tag = entry[1] ? "ul" : "ol";
      if (!list || list.localName !== tag) {
        flush();
        list = el(tag);
        root.append(list);
      }
      list.append(inline(el("li"), entry[2], plain));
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

function note(text, tone, retry, actionLabel) {
  clearTimeout(noteClearTimer);
  noteRetry.hidden = !retry;
  noteRetry.textContent = actionLabel || "Retry";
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

// A 401 for a token this tab has already replaced says nothing about the current one.
async function authed(path, options = {}) {
  // An id from another Mac with dot segments would otherwise move the request to a different route.
  const route = path.split("?")[0];
  if (new URL(route, location.origin).pathname !== route) throw 400;
  const used = token;
  const response = await fetch(path, { ...options, credentials: "omit", headers: { ...options.headers, Authorization: "Bearer " + used } });
  if (response.status === 401 && used !== token) throw 0;
  return response;
}

async function api(path, body, method, timeoutMs) {
  const options = { signal: AbortSignal.timeout(timeoutMs || 10000) };
  if (body) {
    options.method = method || "POST";
    options.body = JSON.stringify(body);
  }
  const response = await authed(path, options);
  if (response.status === 403 && (await response.json().catch(() => null))?.needs) throw "level";
  if (!response.ok) throw response.status;
  const data = response.status === 202 ? null : await response.json();
  if (path === "/api/threads") {
    setLevel(data.level);
    setTerminalAllowed(data.terminal);
    observeAlerts(data);
  }
  return data;
}

async function apiAction(path, body, timeoutMs) {
  const options = { signal: AbortSignal.timeout(timeoutMs || 30000) };
  if (body !== undefined) {
    options.method = "POST";
    options.body = JSON.stringify(body);
  }
  const response = await authed(path, options);
  if (!response.ok) {
    let message = "";
    try {
      const payload = await response.json();
      if (payload && typeof payload.error === "string") message = payload.error;
    } catch (_) {}
    throw { status: response.status, message };
  }
  return response.status === 202 ? null : await response.json();
}

async function act(thread, action, body, key, refused, macId) {
  if (sending.has(key)) return false;
  const targetMac = macId ?? activeMac();
  const base = apiBaseForMac(targetMac);
  const resetView = Boolean(current && thread === current && targetMac === activeMac());
  sending.add(key);
  updateComposerControls(false);
  if (resetView) {
    shown = current;
    rev = "";
  }
  let done = true;
  try {
    await api(`${base}/threads/${thread}/${action}`, body);
    note("");
  } catch (error) {
    if (error === 401) signedOut();
    else {
      done = false;
      note(error === "level" ? NOT_ALLOWED : refused[error] || "That did not go through. Try again.", "error");
    }
  }
  sending.delete(key);
  built.delete(key);
  updateComposerControls(false);
  if (resetView && current === thread) {
    shown = current;
    rev = "";
  }
  poll();
  return done;
}

function snooze(thread, when, macId = activeMac()) {
  return act(thread, "snooze", { when }, "snooze" + thread, { 409: when ? "It needs an answer first." : "It is already awake." }, macId);
}

function moveToFolder(thread, folder, macId = activeMac()) {
  return act(thread, "folder", { folder }, "folder" + thread, { 409: "That folder is gone." }, macId);
}

async function reply(item, body, control, thread = current, macId = activeMac()) {
  const controls = [...control.parentElement.children];
  for (const other of controls) other.disabled = true;
  const applied = await act(thread, "approvals/" + encodeURIComponent(item.id), body, item.id, { 409: "That was already answered or has expired." }, macId);
  if (!applied) for (const other of controls) other.disabled = false;
}

function viewedTicks(data) {
  return Array.isArray(data.ticks) ? data.ticks : [];
}

function viewedCount(data, keys) {
  const all = keys.filter(Boolean);
  if (all.length === 0) return null;
  const seen = all.filter((key) => viewedTicks(data).includes(key)).length;
  return el("span", "viewed-count", seen === all.length ? "All viewed" : `${seen} of ${all.length} viewed`);
}

function viewedRow(row, data, key, path, redraw) {
  if (!key) return row;
  const on = viewedTicks(data).includes(key);
  const thread = current;
  const box = button("", "viewed-box", async () => {
    const before = viewedTicks(data);
    data.ticks = on ? before.filter((one) => one !== key) : [...before, key];
    redraw(!on);
    try {
      await apiAction(`/api/threads/${thread}/viewed`, { key, on: !on });
    } catch (error) {
      data.ticks = before;
      if (error?.status === 401) return signedOut();
      if (current === thread) redraw(on);
      note("Could not save the tick.", "error");
    }
  });
  box.setAttribute("role", "checkbox");
  box.setAttribute("aria-checked", String(on));
  box.setAttribute("aria-label", `Viewed ${path}`);
  box.disabled = !may("send");
  const mark = el("span", "viewed-mark");
  if (on) mark.append(icon("check", "viewed-check"));
  box.append(mark);
  const line = el("div", "viewed-row" + (on ? " is-viewed" : ""));
  line.append(row, box);
  return line;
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

function sortThreadsList(list) {
  const mode = rowPrefs().sort;
  const copy = [...list];
  if (mode === "newest") return copy;
  if (mode === "az") {
    return copy.sort((a, b) => (a.title || "").localeCompare(b.title || "", undefined, { sensitivity: "base" }));
  }
  if (mode === "status") {
    const rank = { needs: 0, working: 1, failed: 2, finished: 3, idle: 4 };
    return copy.sort((a, b) => {
      const d = (rank[a.group] ?? 4) - (rank[b.group] ?? 4);
      return d || (b.lastActive || 0) - (a.lastActive || 0);
    });
  }
  return copy.sort((a, b) => (b.lastActive || 0) - (a.lastActive || 0));
}

function rowBits(thread, macId) {
  const prefs = rowPrefs();
  const bits = [];
  if (prefs.mac && linkedMacCount() > 0 && macId) {
    const mac = macInfo(macId);
    if (mac) {
      const m = el("span", "env-chip");
      m.append(icon(macIconName(mac.name)), el("span", "", macShortName(mac.name)));
      bits.push(m);
    }
  }
  if (prefs.branch && thread.branch) {
    const b = el("span");
    b.append(icon("branch"), el("span", "", thread.branch));
    bits.push(b);
  }
  if (prefs.plan && thread.stepsTotal) {
    bits.push(el("span", "", `${thread.stepsDone || 0} of ${thread.stepsTotal}`));
  }
  if (!bits.length) return null;
  const wrap = el("span", "row-bits");
  wrap.append(...bits);
  return wrap;
}

async function runSwipeAction(thread, mode) {
  if (mode === "settle") {
    const action = (next) => act(thread.id, next, {}, next + thread.id, { 409: "This thread is still active." });
    if (await action("settle")) note("Settled thread", "good", () => action("unsettle"), "Undo");
    return;
  }
  if (mode === "stop") {
    if (thread.status !== "Running" && thread.status !== "WaitingApproval") {
      note("That thread is not running.");
      noteClearTimer = setTimeout(() => note(""), 1800);
      return;
    }
    act(thread.id, "stop", {}, "stop" + thread.id, {});
    note("Stopping agent…");
    noteClearTimer = setTimeout(() => note(""), 2000);
    return;
  }
  if (mode === "archive") {
    authed(`/api/threads/${encodeURIComponent(thread.id)}/archive`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: "{}",
    }).then((res) => {
      if (res.status === 401) return signedOut();
      if (!res.ok) return note("Could not archive that thread.", "error");
      note("Archived thread", "good", async () => {
        note("");
        try {
          const back = await authed(`/api/threads/${encodeURIComponent(thread.id)}/unarchive`, {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: "{}",
          });
          if (back.status === 401) return signedOut();
          if (!back.ok) return note("Could not undo archiving that thread.", "error");
          poll();
        } catch {
          note("Could not undo archiving that thread.", "error");
        }
      }, "Undo");
      noteClearTimer = setTimeout(() => note(""), 5000);
      poll();
    }).catch(() => note("Could not archive that thread.", "error"));
  }
}

function attachSwipe(node, thread) {
  const mode = rowPrefs().swipe;
  if (mode === "off" || !may("send") || thread.archived || thread.closed) return node;
  if (mode === "archive" && (thread.parent || thread.captain)) return node;
  if (mode === "settle" && (!thread.canSettle || thread.settled || thread.parent || thread.captain)) return node;
  if (mode === "stop" && thread.status !== "Running" && thread.status !== "WaitingApproval") return node;
  const wrap = el("div", "swipe-wrap");
  const action = el("div", mode === "stop" ? "swipe-action is-stop" : "swipe-action", SWIPES.find(([id]) => id === mode)?.[1]);
  action.setAttribute("aria-hidden", "true");
  wrap.append(action, node);
  let startX = 0;
  let startY = 0;
  let dragging = false;
  let locked = false;
  let dx = 0;
  let swiped = false;
  const stopDrag = (e) => {
    if (!dragging) return;
    dragging = false;
    wrap.classList.remove("is-swiping");
    const cancelled = e.type === "pointercancel";
    if (locked) swiped = true;
    if (!cancelled && dx <= -76) {
      node.style.transform = reducedMotion() ? "" : "translateX(-100%)";
      setTimeout(() => {
        node.style.transform = "";
        runSwipeAction(thread, mode);
      }, reducedMotion() ? 0 : 140);
    } else {
      node.style.transform = "";
    }
    dx = 0;
    locked = false;
  };
  node.addEventListener("pointerdown", (e) => {
    if (e.button !== undefined && e.button !== 0) return;
    startX = e.clientX;
    startY = e.clientY;
    dx = 0;
    dragging = true;
    locked = false;
    swiped = false;
  });
  node.addEventListener("pointermove", (e) => {
    if (!dragging) return;
    const mx = e.clientX - startX;
    const my = e.clientY - startY;
    if (!locked) {
      if (Math.abs(mx) < 8 && Math.abs(my) < 8) return;
      if (Math.abs(my) > Math.abs(mx) || mx > 0) {
        dragging = false;
        return;
      }
      locked = true;
      wrap.classList.add("is-swiping");
      node.setPointerCapture?.(e.pointerId);
    }
    dx = Math.max(-140, Math.min(0, mx));
    node.style.transform = `translateX(${dx}px)`;
  });
  node.addEventListener("pointerup", stopDrag);
  node.addEventListener("pointercancel", stopDrag);
  node.addEventListener("click", (e) => {
    if (swiped) {
      swiped = false;
      if (e.detail !== 0) {
        e.preventDefault();
        e.stopImmediatePropagation();
      }
    }
  }, true);
  return wrap;
}

function shortAge(at) {
  if (!at) return "";
  const seconds = Math.max(0, Math.floor(Date.now() / 1000) - at);
  if (seconds < 60) return "just now";
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m`;
  if (seconds < 86400) return `${Math.floor(seconds / 3600)}h`;
  const days = daysAgo(at);
  return days === 1 ? "yesterday" : `${days}d`;
}

function threadStatusMeta(thread, statusOverride) {
  const status = statusOverride || thread.status;
  if (thread.archived) return { word: "Archived", tone: "idle" };
  if (status === "WaitingApproval") return { word: "Needs you", tone: "needs" };
  if (thread.snoozed) return { word: "Snoozed", tone: "idle" };
  if (status === "Running" && thread.statusLabel === "Quiet") return { word: "Quiet", tone: "needs" };
  if (status === "Running") return { word: thread.statusLabel === "Checking goal" ? "Checking goal" : "Working", tone: "working" };
  if (status === "Stopping") return { word: "Stopping", tone: "working" };
  if (status === "Failed") return { word: "Failed", tone: "failed" };
  if (thread.settled) return { word: "Settled", tone: "idle" };
  if (status === "Cancelled" || thread.statusLabel === "Stopped") return { word: "Stopped", tone: "idle" };
  return { word: thread.statusLabel || STATUS_LABELS[status] || "Idle", tone: "idle" };
}

function agentRow(thread, depth, name, meta, status, opts) {
  const macId = opts?.mac || "home";
  const cls = ["row"];
  if (depth > 0) cls.push("depth" + Math.min(depth, 2));
  if (opts?.muted) cls.push("is-muted");
  if (opts?.dim) cls.push("is-dim");
  if (rowPrefs().height === "same") cls.push("is-same");
  const node = button("", cls.join(" "), () => go(threadHash(thread.id, macId)));
  node.dataset.status = status;
  if (opts?.group) node.dataset.group = opts.group;
  const label = el("span", "label");
  label.append(el("span", "name", name));
  if (opts?.statusLine) {
    const metaEl = el("span", "meta meta-clip");
    const wordEl = el("span", "status-word", opts.statusLine.word);
    wordEl.dataset.tone = opts.statusLine.tone;
    metaEl.append(wordEl);
    if (opts.statusLine.rest) metaEl.append((opts.statusLine.word ? " · " : "") + opts.statusLine.rest);
    label.append(metaEl);
  } else {
    const metaLine = meta.filter(Boolean).join(" · ");
    if (metaLine) label.append(el("span", "meta meta-clip", metaLine));
  }
  if (opts?.activity) label.append(el("span", "activity-line", opts.activity));
  const bits = opts?.showBits ? rowBits(thread, macId) : null;
  if (bits) label.append(bits);
  node.append(mark(thread, status, opts?.group, opts?.noDot), label);
  const trailing = el("span", "row-trailing");
  if (opts?.trailing) trailing.append(el("span", "row-status", opts.trailing));
  trailing.append(icon("chevron", "row-chevron"));
  node.append(trailing);
  return opts?.swipeable && !isRemoteMac(macId) ? attachSwipe(node, thread) : node;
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

const expandedFolds = new Set();
const closedFolders = new Set();
const projectFolds = new Map();
let agentFilter = "all";
let searchingAgents = false;
const agentsSearch = el("input", "setting-search");
agentsSearch.type = "search";
agentsSearch.placeholder = "Find an agent";
agentsSearch.setAttribute("aria-label", "Find an agent");
agentsSearch.addEventListener("input", () => {
  if (viewCache.has("agents")) showAgents(viewCache.get("agents"));
});

function homeRow(thread, depth, name, status, detailPrefix, swipeable, macId, isOff, asks) {
  let statusLine;
  if (asks) {
    statusLine = { word: "", tone: "idle", rest: asks };
  } else if (isOff) {
    statusLine = { word: "Offline", tone: "idle", rest: [detailPrefix, shortAge(thread.lastActive)].filter(Boolean).join(" · ") };
  } else if (thread.snoozed) {
    statusLine = { word: "", tone: "idle", rest: `Until ${thread.snoozed}` };
  } else {
    const { word, tone } = threadStatusMeta(thread, status);
    const detail = status === "WaitingApproval" ? (thread.activity || shortAge(thread.lastActive)) : shortAge(thread.lastActive);
    const model = rowPrefs().model && (thread.modelLabel || thread.provider);
    statusLine = { word, tone, rest: [detailPrefix, model, detail].filter(Boolean).join(" · ") };
  }
  return agentRow(thread, depth, name, [], status, {
    statusLine,
    noDot: true,
    showBits: true,
    swipeable,
    dim: isOff,
    mac: macId,
  });
}

function priorityThreads(list, group, projectNames, macId) {
  const asleep = new Set(list.filter((t) => t.snoozed).map((t) => t.id));
  const rows = sortThreadsList(list.filter((t) => t.group === group && !t.settled && !asleep.has(t.id) && !asleep.has(t.parent)));
  if (!rows.length) return null;
  const section = el("section", "block");
  section.append(sectionLabel(group === "needs" ? "Needs you" : "Working", { group }));
  const card = el("div", "flat-list");
  for (const thread of rows) {
    const row = el("div", "priority-row");
    const asks = Boolean(thread.approval) && mayOn("approve", macId);
    row.append(homeRow(thread, 0, thread.captain?.name || thread.title, thread.status, placeName(projectNames, thread), false, macId, false, asks ? "Wants to run a command" : ""));
    if (asks) {
      row.append(approval({ ...thread.approval, who: threadProviderTitle(thread) }, encodeURIComponent(thread.id), macId, true));
    }
    card.append(row);
  }
  section.append(card);
  return section;
}

function showHome(data) {
  viewCache.set("home", data);
  storeCatalog(data);
  rememberThreads(data.threads);
  syncAgentsDot(data.threads);
  if (data.background) syncSky(data.background);
  const macs = allMacs();
  const hasMany = macs.length > 1;
  subtitle(hasMany ? `${onlineMacCount()} of ${macs.length} Macs online` : "");
  const prefs = rowPrefs();
  const listingsSnap = [...envListings.entries()].map(([id, v]) => [id, v.offline, v.cachedAt, v.data?.threads?.length || 0, v.data?.threads]);
  const key = JSON.stringify([data, level, macFilter, prefs, envPrefs().show, macs.map((m) => [m.id, m.online, m.name, m.effectiveLevel]), listingsSnap]);
  draw(data, () => {
    const nodes = [];
    if (hasMany) {
      const segWrap = el("div", "env-filter");
      const opts = [["all", "All"], ...macs.filter((m) => m.here || isMacShown(m.id)).map((m) => [m.id, macShortName(m.name)])];
      const active = opts.some(([k]) => k === macFilter) ? macFilter : "all";
      segWrap.append(sSeg(opts, active, (val) => {
        macFilter = val;
        shown = "";
        showHome(data);
      }));
      nodes.push(segWrap);
    }

    function appendThreads(listEl, roots, key, mac, offline, render, children, folders = []) {
      const appendRoot = (root, inside = false) => {
        const row = el("div", root.settled || root.snoozed ? "thread-line settled" : "thread-line");
        row.classList.toggle("in-folder", inside);
        row.append(render(root));
        if (!offline && !root.captain && mayOn("send", mac)) {
          const action = (glyph, label, run) => {
            const control = button("", "project-add", run);
            control.setAttribute("aria-label", label + " “" + root.title + "”");
            control.append(icon(glyph, "glyph"));
            row.append(control);
          };
          const toggle = (mode) => act(root.id, mode, {}, mode + root.id, { 409: "This thread is still active." }, mac);
          if (root.settled) action("unsettle", "Unsettle", () => toggle("unsettle"));
          else if (root.snoozed) action("alarm", "Wake now", () => snooze(root.id, null, mac));
          else if (root.canSettle) action("check", "Settle", async () => {
            if (await toggle("settle")) note(`Settled “${root.title}”`, "good", () => toggle("unsettle"), "Undo");
          });
          if (isRemoteMac(mac)) action("archive", "Archive", () => toggle("archive"));
          else if (root.settled || root.snoozed || prefs.swipe !== "archive") action("archive", "Archive", () => runSwipeAction(root, "archive"));
        }
        listEl.append(row, ...(root.snoozed ? [] : children(root)));
      };
      const active = roots.filter((t) => !t.settled && !t.snoozed);
      const home = (t) => (!t.pinned && folders.some((f) => f.id === t.folderId) ? t.folderId : null);
      if (folders.length) active.filter((t) => t.pinned).forEach((t) => appendRoot(t));
      for (const folder of folders) {
        const rows = active.filter((t) => home(t) === folder.id);
        const open = !closedFolders.has(folder.id);
        const fold = button("", "row settled-fold folder-fold", () => {
          if (open) closedFolders.add(folder.id);
          else closedFolders.delete(folder.id);
          shown = "";
          showHome(data);
        });
        fold.setAttribute("aria-expanded", String(open));
        fold.append(icon(open ? "chevronDown" : "chevron", "row-chevron"), icon("folder", "glyph"), el("span", "name", folder.name), el("span", "meta", String(rows.length)));
        listEl.append(fold);
        if (open) rows.forEach((t) => appendRoot(t, true));
        if (open && !rows.length) listEl.append(el("p", "hint in-folder", "No threads"));
      }
      active.filter((t) => !home(t) && !(folders.length && t.pinned)).forEach((t) => appendRoot(t));
      for (const [name, rows] of [["Snoozed", roots.filter((t) => t.snoozed)], ["Settled", roots.filter((t) => t.settled)]]) {
        if (!rows.length) continue;
        const foldKey = name + key;
        const open = expandedFolds.has(foldKey);
        const fold = button("", "row settled-fold", () => {
          if (open) expandedFolds.delete(foldKey);
          else expandedFolds.add(foldKey);
          shown = "";
          showHome(data);
        });
        fold.setAttribute("aria-expanded", String(open));
        fold.append(icon(open ? "chevronDown" : "chevron", "row-chevron"), el("span", "", `${name} · ${rows.length}`));
        listEl.append(fold);
        if (open) rows.forEach((t) => appendRoot(t));
      }
    }

    const showLocal = macFilter === "all" || macFilter === "home";
    if (showLocal) {
      const { threads, projects } = data;
      const ids = new Set(threads.map((t) => t.id));
      const leadOf = (t) => [t.parent, t.home].find((id) => ids.has(id));
      const names = new Map(projects.map((p) => [p.id, p.name]));
      const under = (id, depth) => threads.filter((t) => leadOf(t) === id && (!t.parent || isBusyStatus(t.status) || t.status === "Failed")).flatMap((t) => [[t, depth], ...under(t.id, depth + 1)]);
      const worker = ([t, depth], where) =>
        homeRow(t, depth, t.title, t.status, where ? names.get(t.project) : "", true, "home", false);

      for (const group of ["needs", "working"]) {
        const priority = priorityThreads(threads, group, names, "home");
        if (priority) nodes.push(priority);
      }

      const leads = threads.filter((t) => t.captain).sort((a, b) => b.captain.chief - a.captain.chief);
      if (leads.length) {
        const captains = el("section", "block");
        captains.append(sectionLabel("Captains"));
        const listEl = el("div", "flat-list");
        for (const lead of leads) {
          const status = captainStatus(lead, threads);
          listEl.append(
            homeRow(lead, 0, lead.captain.name, status, lead.captain.role, false, "home", false),
            ...under(lead.id, 1).map((found) => worker(found, true)),
          );
        }
        captains.append(listEl);
        nodes.push(captains);
      }

      const section = el("section", "block");
      if (projects.length) section.append(sectionLabel(hasMany ? "Projects · " + (envsData?.home?.name || "This Mac") : "Projects"));
      if (!projects.length) {
        section.append(el("p", "hint", may("approve") ? "No projects yet. Tap Add project to start an agent." : "No projects yet. Add one on your Mac."));
        if (may("send")) {
          const ask = button("", "row", () => go(newHash(NO_PROJECT.id, "home")));
          ask.append(icon("chat", "glyph"), el("span", "name", "Ask without a project"), icon("chevron", "row-chevron"));
          const card = el("div", "flat-list");
          card.append(ask);
          section.append(card);
        }
      }
      const loose = threads.some((t) => !t.project && !t.walled && !leadOf(t));
      for (const [index, project] of [...projects, ...(loose ? [NO_PROJECT] : [])].entries()) {
        const listEl = el("div", "flat-list");
        listEl.dataset.project = project.id;
        const folders = (data.folders || []).filter((f) => f.project === project.id);
        const head = el("div", "project");
        const roots = sortThreadsList(threads.filter((t) => !t.captain && !leadOf(t) && (project === NO_PROJECT ? !t.project && !t.walled : t.project === project.id)));
        const start = button("", "project-add", () => {
          setEnvPrefs({ lastMac: "home" });
          go("new=" + project.id);
        });
        start.setAttribute("aria-label", project === NO_PROJECT ? "Ask without a project" : "New thread in " + project.name);
        start.append(shape("svg", { viewBox: "0 0 24 24", "aria-hidden": "true" }));
        start.lastChild.append(shape("path", { d: "M12 5v14M5 12h14" }));
        const open = reveal === project.id || (projectFolds.get(project.id) ?? index === 0);
        if (reveal === project.id) projectFolds.set(project.id, true);
        const fold = button("", "project-fold", () => {
          projectFolds.set(project.id, !open);
          shown = "";
          showHome(data);
        });
        fold.setAttribute("aria-expanded", String(open));
        const failed = roots.filter((t) => t.status === "Failed").length;
        fold.append(icon(open ? "chevronDown" : "chevron", "row-chevron"), projectMark(project), el("span", "name", project.name), el("span", failed ? "project-failed" : "meta", failed ? `${failed} failed` : String(roots.length)));
        head.append(fold);
        if (may("send")) head.append(start);
        listEl.append(head);
        if (open) {
          appendThreads(listEl, roots, project.id, "home", false, (t) => worker([t, 0], false), (t) => under(t.id, 1).map((found) => worker(found, false)), folders);
          if (!roots.length && !folders.length) listEl.append(el("p", "hint", "No threads yet."));
        }
        section.append(listEl);
      }
      nodes.push(section);
    }

    const remoteMacs = (envsData?.macs || []).filter((m) => isMacShown(m.id) && (macFilter === "all" || macFilter === m.id));
    for (const mac of remoteMacs) {
      const entry = envListings.get(mac.id);
      const rData = entry?.data;
      const isOff = !mac.online || entry?.offline;
      const section = el("section", "block");
      section.append(sectionLabel(isOff ? `${mac.name}, offline` : mac.name));
      const listEl = el("div", "flat-list");
      if (rData && Array.isArray(rData.threads) && rData.threads.length) {
        const names = new Map((rData.projects || []).map((p) => [p.id, p.name]));
        if (!isOff) {
          for (const group of ["needs", "working"]) {
            const priority = priorityThreads(rData.threads, group, names, mac.id);
            if (priority) section.append(priority);
          }
        }
        const threads = sortThreadsList(rData.threads);
        const render = (t) => homeRow(t, t.parent ? 1 : 0, t.captain?.name || t.title, t.status, placeName(names, t), false, mac.id, isOff);
        const ids = new Set(threads.map((t) => t.id));
        const children = (root) => threads.filter((t) => t.parent === root.id && (isBusyStatus(t.status) || t.status === "Failed")).flatMap((t) => [render(t), ...children(t)]);
        appendThreads(listEl, threads.filter((t) => !ids.has(t.parent)), "mac:" + mac.id, mac.id, isOff, render, children);
      } else if (isOff) {
        listEl.append(el("p", "hint", `${mac.name} did not answer.`));
      } else if (!entry) {
        listEl.append(loadingBlock(...loadingRows("thread")));
      } else {
        listEl.append(el("p", "hint", "No threads yet."));
      }
      section.append(listEl);
      if (isOff && rData?.threads?.length) {
        section.append(el("p", "env-section-foot", `Showing what ${mac.name} last sent, ${seenAgo(entry.cachedAt || mac.seen)}. You can still read these.`));
      }
      nodes.push(section);
    }
    return nodes;
  }, key);
  const card = [...content.querySelectorAll("[data-project]")].find((node) => node.dataset.project === reveal);
  if (card) content.scrollTop = Math.max(0, card.offsetTop - 108);
  reveal = "";
}

function formatClockHHMM(value) {
  const parts = String(value || "23:00").split(":");
  const h = Number(parts[0] || 0);
  const m = Number(parts[1] || 0);
  return `${h % 12 || 12}:${String(m).padStart(2, "0")} ${h < 12 ? "am" : "pm"}`;
}

function keepWorkingSummary(kw) {
  if (kw.mode === "time") return `Until ${formatClockHHMM(kw.time)}`;
  if (kw.mode === "review") return "Until review passes";
  return "Off";
}

function keepWorkingBlock(data) {
  const kw = data.keepWorking || { mode: "off", at: null, time: null, count: 0, running: 0 };
  keepWorkingData = kw;
  const active = kw.mode && kw.mode !== "off";
  const running = kw.running || 0;
  const section = el("section", "block");
  section.append(sectionLabel("While you\u2019re away", active ? { group: "working" } : {}));
  const card = el("div", "group");
  const row = button("", "row setting", () => openKeepWorkingSheet());
  row.disabled = offline || !may("send") || (!running && !active);
  const label = el("span", "label");
  label.append(
    el("span", "name", "Keep working"),
    el("span", "meta", running ? `${running} ${running === 1 ? "thread is" : "threads are"} running` : "Nothing is running"),
  );
  const val = el("span", "setting-value" + (active ? " is-agent" : ""), keepWorkingSummary(kw));
  row.append(label, val, chevron());
  card.append(row);
  section.append(card);
  return section;
}

function openKeepWorkingSheet() {
  const kw = keepWorkingData || { mode: "off", time: "23:00", running: 0, count: 0 };
  const active = kw.mode && kw.mode !== "off";
  keepPick = active ? kw.mode : "time";
  keepTime = kw.time || keepTime || "23:00";
  renderKeepWorkingSheet(active, kw.running || 0);
}

function renderKeepWorkingSheet(active, running) {
  const intro = running === 2
    ? "Both running threads carry on without waiting for you. Your approval settings don\u2019t change."
    : running === 1
      ? "The running thread carries on without waiting for you. Your approval settings don\u2019t change."
      : running > 2
        ? `All ${running} running threads carry on without waiting for you. Your approval settings don\u2019t change.`
        : "Active threads carry on without waiting for you. Your approval settings don\u2019t change.";
  const ask = el("p", "sheet-ask", intro);
  const choices = el("div", "choices");
  choices.setAttribute("role", "radiogroup");
  choices.setAttribute("aria-label", "Keep working mode");

  const makeChoice = (key, title, desc, extra) => {
    const item = el("div", "choice");
    item.setAttribute("role", "radio");
    item.setAttribute("tabindex", "0");
    item.setAttribute("aria-checked", String(keepPick === key));
    item.setAttribute("aria-pressed", String(keepPick === key));
    const select = () => {
      keepPick = key;
      for (const node of choices.children) {
        const pickedNow = node.dataset.mode === key;
        node.setAttribute("aria-checked", String(pickedNow));
        node.setAttribute("aria-pressed", String(pickedNow));
      }
    };
    item.dataset.mode = key;
    item.addEventListener("click", (event) => {
      if (event.target.tagName === "INPUT") {
        select();
        return;
      }
      select();
    });
    item.addEventListener("keydown", (event) => {
      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        select();
      }
    });
    const label = el("span", "label");
    label.append(el("span", "name", title), el("span", "meta", desc));
    item.append(label);
    if (extra) item.append(extra);
    return item;
  };

  const timeInput = el("input", "sheet-time");
  timeInput.type = "time";
  timeInput.value = keepTime;
  timeInput.setAttribute("aria-label", "Stop at");
  timeInput.addEventListener("input", () => {
    keepTime = timeInput.value || "23:00";
  });

  choices.append(
    makeChoice("time", "Until a time", "Then they stop after the current step", timeInput),
    makeChoice("review", "Until review passes", "Stops when a read-only reviewer passes the changes"),
  );

  const actions = el("div", "sheet-actions");
  let sheetToken = 0;
  const busy = actionInFlight.has("keep");
  const secondary = button(active ? "Turn off" : "Cancel", "sheet-btn", async () => {
    if (!active) return closeActionSheet(true);
    await submitKeepWorking({ mode: "off" }, "Back to normal", sheetToken);
  });
  secondary.disabled = busy;
  const primary = button(active ? "Update" : "Start", "sheet-btn primary", async () => {
    const body = keepPick === "time" ? { mode: "time", time: keepTime } : { mode: "review" };
    const msg = keepPick === "time" ? `Working until ${formatClockHHMM(keepTime)}` : "Working until review passes";
    await submitKeepWorking(body, msg, sheetToken);
  });
  primary.disabled = busy;
  actions.append(secondary, primary);
  sheetToken = openActionSheet("Keep working", [ask, choices, actions]);
}

async function submitKeepWorking(body, successText, sheetToken) {
  if (actionInFlight.has("keep")) return;
  actionInFlight.add("keep");
  for (const btn of actionBody.querySelectorAll(".sheet-btn")) btn.disabled = true;
  try {
    const updated = await apiAction("/api/keep-working", body, 15000);
    actionInFlight.delete("keep");
    keepWorkingData = updated;
    const cached = viewCache.get("agents");
    if (cached) {
      cached.keepWorking = updated;
      shown = "";
      if (view.name === "agents") showAgents(cached);
    }
    if (actionSheetOpen && actionSheetToken === sheetToken) closeActionSheet(true);
    note(successText, "good");
    poll();
  } catch (error) {
    actionInFlight.delete("keep");
    if (actionSheetOpen && actionSheetToken === sheetToken) {
      for (const btn of actionBody.querySelectorAll(".sheet-btn")) btn.disabled = false;
    }
    if (error?.status === 401) return signedOut();
    note(error?.message || "Could not update Keep working.", "error");
  }
}

function showAgents(data) {
  viewCache.set("agents", data);
  storeCatalog(data);
  rememberThreads(data.threads);
  syncAgentsDot(data.threads);
  if (data.background) syncSky(data.background);
  const itemsList = data.threads.map((t) => ({ t, macId: "home", projNames: new Map(data.projects.map((p) => [p.id, p.name])) }));
  for (const mac of (envsData?.macs || []).filter((m) => m.online && isMacShown(m.id))) {
    const entry = envListings.get(mac.id);
    if (!entry || entry.offline || !Array.isArray(entry.data?.threads)) continue;
    const pNames = new Map((entry.data.projects || []).map((p) => [p.id, p.name]));
    for (const t of entry.data.threads) itemsList.push({ t, macId: mac.id, projNames: pNames });
  }
  const active = itemsList.filter(({ t }) => t.group === "needs" || t.group === "working").length;
  subtitle(itemsList.length ? (active ? `${active} active · ${itemsList.length} total` : `${itemsList.length} total · all quiet`) : "All quiet");
  const needle = searchingAgents ? agentsSearch.value.trim().toLowerCase() : "";
  const results = needle ? itemsList.filter(({ t, projNames }) =>
    [t.title, t.captain?.name, t.activity, placeName(projNames, t)].some((value) => value?.toLowerCase().includes(needle))
  ) : itemsList;
  const key = JSON.stringify([itemsList.map(({ t, macId }) => [macId, effectiveLevelForMac(macId), t]), data.keepWorking, rowPrefs(), agentFilter, searchingAgents, needle]);
  const focused = document.activeElement === agentsSearch;
  draw(data, () => {
    const filters = [["all", "All"], ...["needs", "working", "failed"].map((group) => {
      const label = AGENT_GROUPS.find((g) => g.key === group).heading;
      const count = results.filter(({ t }) => t.group === group).length;
      return [group, count ? `${label} ${count}` : label];
    })];
    const filter = segments("agents-filter", "Filter agents", filters, agentFilter, (value) => {
      agentFilter = value;
      showAgents(data);
    });
    const blocks = [agentsSwitch("agents"), ...(searchingAgents ? [agentsSearch] : []), filter, keepWorkingBlock(data)];
    if (!itemsList.length) {
      blocks.push(stateCard("Quiet desk right now", "Agent activity across your projects will appear here.", stateIcon("cube")));
      return blocks;
    }
    let found = false;
    for (const def of AGENT_GROUPS) {
      if (agentFilter !== "all" && def.key !== agentFilter) continue;
      const rows = results
        .filter(({ t }) => (t.group || "idle") === def.key)
        .sort((a, b) => (b.t.lastActive || 0) - (a.t.lastActive || 0));
      if (!rows.length) continue;
      found = true;
      const section = el("section", "block");
      section.append(sectionLabel(def.heading, { group: def.key, iconName: def.icon, count: rows.length }));
      const card = el("div", "group");
      for (const { t, macId, projNames } of rows) {
        const prefs = rowPrefs();
        const meta = [placeName(projNames, t), prefs.model && (t.modelLabel || t.provider)];
        if (t.stepsTotal && !prefs.plan) meta.push(`${t.stepsDone || 0}/${t.stepsTotal} steps`);
        if (t.queueCount) meta.push(`${t.queueCount} queued`);
        if (t.contextPercent) meta.push(`${t.contextPercent}% context`);
        const statusWord = (t.statusLabel || STATUS_LABELS[t.status] || "").trim();
        const repeatsGroup = statusWord.toLowerCase() === def.heading.toLowerCase()
          || statusWord.toLowerCase() === (t.groupLabel || "").toLowerCase();
        const asks = Boolean(t.approval) && mayOn("approve", macId);
        const entry = el("div", "priority-row");
        entry.append(agentRow(t, 0, t.captain?.name || t.title, meta, t.status, {
          group: def.key,
          muted: def.muted,
          activity: asks ? "Wants to run a command" : t.activity || "",
          trailing: asks || repeatsGroup ? "" : statusWord,
          showBits: true,
          swipeable: !isRemoteMac(macId),
          mac: macId,
        }));
        const id = encodeURIComponent(t.id);
        if (asks) {
          entry.append(approval({ ...t.approval, who: threadProviderTitle(t) }, id, macId, true));
        } else if (mayOn("send", macId) && (t.status === "Running" || t.canRetry)) {
          const actions = el("div", "agent-actions");
          const retry = t.status !== "Running";
          const control = button(retry ? "Retry" : "Stop", "", async () => {
            if (!retry && itemsList.some(({ t: child, macId: host }) => host === macId && child.parent === t.id && isBusyStatus(child.status))
                && !confirm("Stop this agent and its working agents?")) return;
            control.disabled = true;
            const action = retry ? "messages" : "stop";
            await act(id, action, retry ? { retryTurn: t.turn } : {}, macId + action + id, { 409: "This thread has moved on or cannot be retried." }, macId);
            control.disabled = false;
          });
          actions.append(control);
          entry.append(actions);
        }
        card.append(entry);
      }
      section.append(card);
      blocks.push(section);
    }
    if (!found) blocks.push(el("p", "hint", "No agents match this filter."));
    return blocks;
  }, key);
  if (focused && agentsSearch.isConnected) agentsSearch.focus({ preventScroll: true });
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
let chatHits = { query: "", chats: null };

function historyParts() {
  if (historyPage) return historyPage;
  const root = el("div", "history");
  const search = el("div", "picker-search-wrap");
  const glass = shape("svg", { class: "search-icon", viewBox: "0 0 24 24", "aria-hidden": "true" });
  glass.append(shape("circle", { cx: 11, cy: 11, r: 7 }), shape("path", { d: "M20 20l-3.5-3.5" }));
  const input = el("input", "search-box");
  input.type = "search";
  input.placeholder = "Search titles and chats";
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

function searchChats() {
  const query = historyQuery.trim();
  if (query === chatHits.query) return;
  chatHits = { query, chats: [...query].length < 3 ? [] : null };
  if (chatHits.chats) return;
  const found = (chats) => {
    if (chatHits.query !== query) return;
    chatHits.chats = chats;
    const data = viewCache.get("history");
    if (view.name === "history" && data) showHistory(data);
  };
  apiAction("/api/search", { query }, 30000).then((data) => found(data.chats || []), () => found([]));
}

function chatNodes() {
  if (!chatHits.query) return [];
  const chats = (chatHits.chats || []).filter(({ thread }) => historyShelf === "all" || thread[historyShelf]);
  if (chatHits.chats && !chats.length) return [];
  const section = el("section", "block");
  section.append(sectionLabel("In chats", chats.length ? { count: chats.length } : {}));
  if (!chatHits.chats) {
    section.append(el("p", "hint", "Searching chats…"));
    return [section];
  }
  const card = el("div", "group");
  card.append(...chats.map(({ thread, line, count }) => {
    const row = agentRow(thread, 0, thread.captain?.name || thread.title, [thread.place], thread.status, { group: thread.group });
    row.querySelector(".dot")?.remove();
    const said = el("span", "meta meta-clip");
    said.append(line[0], el("b", "", line[1]), line[2]);
    row.querySelector(".label .meta")?.remove();
    row.querySelector(".label").append(said);
    const side = el("span", "row-trailing is-stacked");
    const notes = [thread.archived && "Archived", count > 1 && `${count} matches`].filter(Boolean).join(" · ");
    side.append(el("span", "row-status", ago(thread.lastActive)), el("span", "row-outcome", notes));
    row.lastChild.replaceWith(side);
    return row;
  }));
  section.append(card);
  return [section];
}

function historyNodes({ threads, more }) {
  const chats = chatNodes();
  if (!threads.length && chats.length) return chats;
  if (!threads.length) {
    const query = historyQuery.trim();
    const [title, body] = query
      ? ["No matching threads", `Nothing matched “${query}”. Try a different title, request or reply.`]
      : historyShelf === "archived"
        ? ["No archived threads", "Threads you archive will be kept here."]
        : historyShelf === "settled"
          ? ["No settled threads", "Threads folded under Settled will appear here."]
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
  return [...blocks, ...chats];
}

function showHistory(data) {
  viewCache.set("history", data);
  searchChats();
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
  const key = JSON.stringify([data, historyQuery.trim(), historyShelf, minute, chatHits]);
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

function syncUsagePace(node, text) {
  if (node.textContent === text) return;
  node.textContent = text;
  node.dataset.pace = text === "Ahead of pace" ? "ahead" : text === "Under pace" ? "under" : "even";
}

function limitFill(left) {
  return usageCache?.showUsed ? 100 - left : left;
}

function usageResetCopy(win, now) {
  const rem = Math.max(0, Math.min(100, Number(win.remaining) || 0));
  const used = Math.max(0, Math.round(100 - rem));
  const resetAt = typeof win.resetsAt === "number" ? win.resetsAt : null;
  if (resetAt === null) return "";
  const left = resetAt - now;
  if (left <= 0) return "";
  const dur = formatDuration(left);
  if (dur === "soon") return "Resets soon";
  if (left > 0 && left < 86400) return used > 0 ? `+${used}% in ${dur} (${formatClock(resetAt)})` : `Resets ${formatClock(resetAt)}`;
  return used > 0 ? `+${used}% in ${dur}` : `Resets in ${dur}`;
}

function usageMetaCopy(data) {
  const failed = Array.isArray(data?.failed) ? data.failed.filter(Boolean) : [];
  if (data?.refreshing) return { text: "Updating limits…", error: false };
  if (failed.length) {
    const names = failed.join(", ");
    const base = `Could not refresh ${names}.`;
    return { text: typeof data?.updatedAt === "number" ? `${base} Updated ${formatClock(data.updatedAt)}` : base, error: true };
  }
  if (typeof data?.updatedAt === "number") return { text: `Updated ${formatClock(data.updatedAt)}`, error: false };
  return { text: "", error: false };
}

function syncUsageMeta(data) {
  const meta = usageMetaCopy(data);
  if (!usageMetaEl) return;
  usageMetaEl.hidden = !meta.text;
  usageMetaEl.textContent = meta.text;
  usageMetaEl.classList.toggle("is-error", meta.error);
}

function showUsage(data) {
  usageCache = data;
  viewCache.set("usage", data);
  const providers = Array.isArray(data?.providers) ? data.providers : [];
  const hasAny = providers.some((p) => p.limits?.length);
  const now = typeof data?.now === "number" ? data.now : Math.floor(Date.now() / 1000);
  subtitle("");
  const drawKey = "usage:" + Boolean(data?.showUsed) + JSON.stringify(
    providers.map((p) => [
      p.id,
      (p.limits || []).map((w) => [w.window, w.label, w.remaining === null ? null : Math.round(Number(w.remaining) || 0), w.resetsAt, typeof w.paceLeft === "number", Boolean(usageResetCopy(w, now))]),
    ]),
  );
  const rebuilt = draw(data, () => {
    usageResetEls.clear();
    usageMetaEl = el("p", "usage-updated");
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
        ? "Plan limits appear here after Claude, Codex, Antigravity or Copilot runs on your Mac."
        : "Enable a provider in Settings on your Mac to see its plan limits.";
      return [usageMetaEl, stateCard("No limit data yet", copy, stateIcon("gauge"), pills)];
    }
    const cards = providers.map((prov) => {
      const card = el("section", "usage-card");
      const head = el("div", "usage-head");
      head.append(logo(prov.id), el("h3", "", providerDisplayName(prov)));
      card.append(head);
      if (!prov.limits?.length) {
        card.append(el("p", "usage-empty-line", "No limit data yet."));
        return card;
      }
      for (const win of prov.limits) {
        const rem = typeof win.remaining === "number" ? Math.max(0, Math.min(100, win.remaining)) : null;
        const low = rem !== null && rem <= LOW_PLAN_PERCENT;
        const wrap = el("div", "usage-window");
        const top = el("div", "usage-row");
        top.append(
          el("span", "usage-label", win.label || win.window || "Plan"),
          el("span", low ? "usage-pct is-low" : "usage-pct", rem === null ? "Unknown" : `${limitFill(Math.round(rem))}% ${data.showUsed ? "used" : "left"}`),
        );
        const track = el("div", "usage-track");
        const fill = el("div", `usage-fill ${prov.id}`);
        fill.style.width = `${rem === null ? 0 : limitFill(rem)}%`;
        track.append(fill);
        let markEl = null;
        if (typeof win.paceLeft === "number") {
          markEl = el("span", "usage-pace-mark");
          markEl.style.left = `${limitFill(Math.max(0, Math.min(100, win.paceLeft)))}%`;
          track.append(markEl);
        }
        wrap.append(top, track);
        const resetCopy = usageResetCopy(win, now);
        const pace = rem === null ? null : paceText(rem, win.paceLeft);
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
            paceEl = el("span", "usage-pace");
            syncUsagePace(paceEl, pace);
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
    return [usageMetaEl, ...cards];
  }, drawKey);
  syncUsageMeta(data);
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
          const left = `${limitFill(Math.max(0, Math.min(100, win.paceLeft)))}%`;
          if (slot.markEl.style.left !== left) slot.markEl.style.left = left;
        }
        if (slot.paceEl) {
          const pText = paceText(slot.rem, win.paceLeft);
          syncUsagePace(slot.paceEl, pText);
        }
      }
    }
  }
}

async function loadSkyPreview(img, scene) {
  try {
    const response = await authed(`/api/sky/${scene}?size=small&tone=${isDark() ? "dark" : "light"}`, {
      signal: AbortSignal.timeout(10000),
    });
    if (response.status === 401) return signedOut();
    if (!response.ok) return;
    const url = URL.createObjectURL(await response.blob());
    img.onload = img.onerror = () => URL.revokeObjectURL(url);
    img.src = url;
  } catch {}
}

function sIcon(name, cls) {
  return icon(name, cls || "s-ico");
}

function sHeading(text) {
  return el("div", "s-heading", text);
}

function sFoot(text) {
  return el("p", "s-foot", text);
}

function sChevron() {
  return icon("chevron", "s-chev");
}

function sLabel(title, noteText) {
  const wrap = el("span", "s-lbl");
  wrap.append(el("b", "", title));
  if (noteText) wrap.append(el("small", "", noteText));
  return wrap;
}

function sNavRow(iconName, title, valueText, onClick, noteText) {
  const row = button("", "s-row", onClick);
  if (iconName) row.append(sIcon(iconName));
  row.append(sLabel(title, noteText));
  if (valueText !== undefined && valueText !== "") row.append(el("span", "s-val", valueText));
  row.append(sChevron());
  return row;
}

function sToggleRow(title, noteText, checked, onChange, opts) {
  const row = button("", "s-row", () => {
    const next = row.getAttribute("aria-checked") !== "true";
    row.setAttribute("aria-checked", String(next));
    onChange(next);
  });
  row.setAttribute("role", "switch");
  row.setAttribute("aria-checked", String(Boolean(checked)));
  row.setAttribute("aria-label", title);
  if (opts?.disabled) row.disabled = true;
  if (opts?.icon) row.append(sIcon(opts.icon));
  row.append(sLabel(title, noteText));
  const sw = el("span", "s-switch");
  sw.append(el("i"));
  row.append(sw);
  return row;
}

function sSeg(options, currentValue, onChange) {
  const at = Math.max(0, options.findIndex(([k]) => k === currentValue));
  const group = el("div", "s-seg");
  group.setAttribute("role", "radiogroup");
  group.style.setProperty("--n", String(options.length));
  group.style.setProperty("--at", String(at));
  const pill = el("i");
  group.append(pill);
  const buttons = options.map(([val, label], i) => {
    const b = button(label, "", () => {
      buttons.forEach((other, idx) => other.setAttribute("aria-checked", String(idx === i)));
      group.style.setProperty("--at", String(i));
      onChange(val);
    });
    b.setAttribute("role", "radio");
    b.setAttribute("aria-checked", String(i === at));
    return b;
  });
  group.append(...buttons);
  group.addEventListener("keydown", (e) => {
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
    const idx = buttons.indexOf(document.activeElement);
    if (idx < 0) return;
    e.preventDefault();
    const next = buttons[(idx + (e.key === "ArrowRight" ? 1 : -1) + buttons.length) % buttons.length];
    next.focus();
    next.click();
  });
  return group;
}

function sStack(title, noteText, control, trailing) {
  const wrap = el("div", "s-stack");
  if (trailing) {
    const head = el("div", "s-stack-head");
    head.append(sLabel(title, noteText), trailing);
    wrap.append(head, control);
  } else {
    wrap.append(sLabel(title, noteText), control);
  }
  return wrap;
}

function sCheckIcon() {
  const tick = el("span", "s-tick");
  tick.append(icon("check"));
  return tick;
}

function miniPhone(cls) {
  const box = el("div", "s-miniphone " + cls);
  box.append(el("u"), el("s"), el("s"), el("em"));
  return box;
}

function sFact(label, valueText, locked, noteText) {
  const row = el("div", "s-row");
  row.append(sLabel(label, noteText));
  const val = el("span", "s-val");
  val.append(el("span", "", valueText));
  if (locked) val.append(icon("lock", "s-lock-ico"));
  row.append(val);
  return row;
}

function macScreenById(id) {
  if (!settingsData?.groups) return null;
  for (const group of settingsData.groups) {
    for (const screen of group.screens) {
      if (screen.id === id) return screen;
    }
  }
  return null;
}

function settingsScreens() {
  const mine = look();
  const chat = chatPrefs();
  const rows = rowPrefs();
  const enabledCount = (settingsData?.providers || []).filter((pr) => pr.enabled).length;
  const provSummary = enabledCount ? `${enabledCount} on` : macScreenById("providers")?.summary || "";
  const pushSummary = notifyState() === "subscribed" ? "On" : notifyState() === "denied" ? "Blocked" : "Off";
  const sortLabel = SORTS.find(([k]) => k === rows.sort)?.[1] || "Recent";
  const version = settingsData?.version ? `v${settingsData.version}` : macScreenById("about")?.summary || "";

  const macModel = macScreenById("defaults");
  const macReading = macScreenById("reading");
  const macPerms = macScreenById("permissions");
  const macProjects = macScreenById("projects");
  const macRows = macScreenById("rows");
  const macStorage = macScreenById("storage");
  const macNotify = macScreenById("notifications");
  const macArchived = macScreenById("archived");

  const phoneScreens = [
    {
      id: "appearance",
      title: "Display",
      summary: THEMES.find(([k]) => k === mine.theme)?.[1] || "Auto",
      editable: true,
      searchTerms: "Color scheme Auto Light Dark Themes Night sky Bamboo Moonrise Galaxy Mountain lake Ringed planet Lighthouse Deep sea Plain Accent color Background strength Text size Code size Wrap long lines Tool activity Times 12-hour 24-hour Reduce motion Match my Mac",
      custom: true,
    },
    {
      id: "chat",
      title: "Chat",
      summary: chat.run === "steer" ? "Steer" : "Queue",
      editable: true,
      searchTerms: "Queue Steer While an agent is working Hold send Open at your last message Shrink large photos 2000 px",
      custom: true,
    },
    {
      id: "phone-rows",
      title: "Thread rows",
      summary: sortLabel,
      editable: true,
      searchTerms: "Model Branch Plan progress Row height Fit each Same height Sort by Recent Newest A to Z Status Swipe left Archive Stop Off",
      custom: true,
    },
    {
      id: "phone-notifications",
      title: "Notifications",
      summary: pushSummary,
      editable: true,
      searchTerms: "Notifications alerts approval finished failed Home Screen push",
      custom: true,
    },
  ];

  const connections = [
    {
      id: "environments",
      title: "Environments",
      summary: showEnvSummary(),
      editable: false,
      searchTerms: "Environments Macs Tailscale pair add remove online offline link",
      custom: true,
    },
    {
      id: "providers",
      title: "Providers",
      summary: provSummary,
      editable: false,
      searchTerms: "Providers Claude Codex Antigravity Copilot sign in priority",
      custom: true,
    },
  ];

  const onThisMac = [macModel, macReading, macPerms, macProjects, macRows, macStorage, macNotify].filter(Boolean);
  const scheduled = macScreenById("schedules");
  const bottom = [];
  if (macArchived) bottom.push(macArchived);
  bottom.push({
    id: "about",
    title: "About",
    summary: version,
    editable: false,
    searchTerms: "About Version Reset phone settings Saved on this phone Copy diagnostics Sign out Data and privacy Open source licenses",
    custom: true,
  });

  const hidden = [
    { id: "privacy", title: "Data and privacy", summary: "", editable: false, searchTerms: "Data privacy Tailscale transcripts logs", custom: true, hidden: true },
    { id: "licenses", title: "Open source licenses", summary: "", editable: false, searchTerms: "Open source licenses crates Apache MIT", custom: true, hidden: true },
  ];

  return [
    { label: "This phone", screens: phoneScreens },
    { label: "Macs", screens: connections },
    { label: "Projects", screens: scheduled ? [scheduled] : [] },
    { label: "On this Mac", screens: onThisMac },
    { label: "", screens: bottom },
    { label: "", screens: hidden, hidden: true },
  ];
}

const allScreens = () => (settingsData ? settingsScreens().flatMap((group) => group.screens) : []);
const editable = (row) => Boolean(row.local !== undefined || (may("approve") && (row.field || row.action)));
const canChange = (screen) => (screen.editable !== undefined ? screen.editable : (screen.rows || []).some(editable));
const settingsRow = (field) => allScreens().flatMap((screen) => screen.rows || []).find((row) => row.field === field);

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
  const change = (next) => (row.field ? saveSetting(row.field, next) : setLook({ [row.local]: next }));
  const locked = () => Boolean(row.fixed || (row.field && offline) || ((row.field || row.action) && !may("approve")));
  let node;
  let update = () => {};

  if (row.action === "favorites" || row.field === "model") {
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
      value.textContent = row.action ? row.value : `${labelForModel(chosen.provider, chosen.model)} · ${labelForEffort(chosen.provider, chosen.effort, undefined, chosen.model)}`;
      node.disabled = locked();
    };
  } else if (row.options) {
    node = el("div", "row setting stacked");
    const list = el("div", "segments");
    list.setAttribute("role", "group");
    const picks = row.options.map(([option, label]) => {
      const pick = button(label, "segment", () => {
        change(option);
        paintSettings();
      });
      list.append(pick);
      return [option, pick];
    });
    node.append(text.label, list);
    update = () => {
      picks.forEach(([option, pick]) => {
        pick.setAttribute("aria-pressed", String(sameValue(option, current())));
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

const SCREEN_ICONS = {
  environments: "devices",
  providers: "plug",
  phone: "phone",
  appearance: "palette",
  chat: "chat",
  "phone-rows": "rows",
  "phone-notifications": "bell",
  defaults: "sliders",
  reading: "file",
  permissions: "shield",
  projects: "folder",
  rows: "rows",
  storage: "disk",
  notifications: "bell",
  archived: "archive",
  about: "info",
};

function renderSettingsHome() {
  const needle = searching ? query.trim().toLowerCase() : "";
  const blocks = [];
  if (searching) blocks.push(searchField);
  for (const group of settingsScreens()) {
    if (group.hidden) continue;
    const rows = [];
    if (!searching && group.label === "This phone") {
      rows.push(
        sToggleRow("Alert me when a thread needs me", "", pushPrefs.approval, () => togglePushPref("approval")),
        sToggleRow("Alert me when work finishes", "", pushPrefs.finished, () => togglePushPref("finished")),
        sStack("Appearance", "", sSeg(THEMES, look().theme, (theme) => setLook({ theme }))),
        sStack("Swipe a thread to", "", sSeg(SWIPES, rowPrefs().swipe, (swipe) => setRows({ swipe }))),
      );
    }
    if (!searching && !editableOnly && group.label === "Macs") {
      for (const mac of [macInfo("home"), ...(envsData?.macs || [])]) {
        const row = sNavRow(null, mac.name, "", () => go("s=mac:" + encodeURIComponent(mac.id)));
        const meta = el("small", "mac-settings-state");
        meta.append(el("span", mac.online ? "is-good" : "is-bad", mac.online ? "Online" : "Offline"), ` · ${LEVEL_LABELS[effectiveLevelForMac(mac.id)]}`);
        row.querySelector(".s-lbl").append(meta);
        row.prepend(sIcon(macIconName(mac.name)));
        rows.push(row);
      }
      if (may("approve")) rows.push(sNavRow("plus", "Add a Mac", "", () => openAddMacSheet()));
    }
    for (const screen of group.screens) {
      if (editableOnly && !canChange(screen)) continue;
      const haystack = `${screen.title} ${screen.searchTerms || ""} ${(screen.rows || []).map((r) => `${r.label} ${r.note || ""}`).join(" ")}`.toLowerCase();
      if (needle && !haystack.includes(needle)) continue;
      const hitNote = needle && screen.rows
        ? screen.rows.filter((r) => `${r.label} ${r.note || ""}`.toLowerCase().includes(needle)).slice(0, 3).map((r) => r.label).join(", ")
        : "";
      rows.push(sNavRow(needle ? SCREEN_ICONS[screen.id] || "info" : null, screen.title, screen.summary, () => go("s=" + screen.id), hitNote));
    }
    if (!rows.length) continue;
    const block = el("section", "s-block");
    if (group.label && !needle) block.append(sHeading(group.label));
    const card = el("div", "s-group");
    card.append(...rows);
    block.append(card);
    blocks.push(block);
  }
  if (blocks.length === (searching ? 1 : 0)) {
    const clear = button("Clear", "", () => {
      query = searchField.value = "";
      editableOnly = false;
      syncSearch();
      paintSettings();
    });
    blocks.push(stateCard("No settings match", query ? `Nothing matches “${query}”.` : "Nothing to change here.", null, clear));
  }
  return blocks;
}

function renderAppearanceScreen() {
  const mine = look();
  const forced = Boolean(motionMedia?.matches);
  const blocks = [];

  const schemeBlock = el("section", "s-block");
  schemeBlock.append(sHeading("Color scheme"));
  const schemeGrid = el("div", "s-grid3");
  schemeGrid.setAttribute("role", "radiogroup");
  schemeGrid.setAttribute("aria-label", "Color scheme");
  const schemeCards = [];
  for (const [val, label] of THEMES) {
    const card = button("", "s-pick", () => {
      setLook({ theme: val });
      schemeCards.forEach(([v, node]) => node.setAttribute("aria-checked", String(v === val)));
      paintSettings();
    });
    card.setAttribute("role", "radio");
    card.setAttribute("aria-checked", String(mine.theme === val));
    if (val === "system") {
      const split = el("div", "s-split");
      split.append(miniPhone("m-light"), miniPhone("m-dark"));
      card.append(split);
    } else {
      card.append(miniPhone(val === "light" ? "m-light" : "m-dark"));
    }
    card.append(el("span", "s-cap", label));
    schemeCards.push([val, card]);
    schemeGrid.append(card);
  }
  schemeBlock.append(schemeGrid);
  blocks.push(schemeBlock);

  const themeBlock = el("section", "s-block");
  themeBlock.append(sHeading("Themes"));
  const themeGrid = el("div", "s-grid2");
  themeGrid.setAttribute("role", "radiogroup");
  themeGrid.setAttribute("aria-label", "Themes");
  const activePreset = currentPresetId();
  const swatchButtons = [];
  const themeCards = [];
  for (const [id, label, scene, accId] of THEME_PRESETS) {
    const card = button("", "s-pick s-scene", () => {
      setLook({ background: scene, accent: accId });
      themeCards.forEach(([tid, node]) => node.setAttribute("aria-checked", String(tid === id)));
      swatchButtons.forEach(([aid, node]) => node.setAttribute("aria-checked", String(aid === accId)));
    });
    card.setAttribute("role", "radio");
    card.setAttribute("aria-checked", String(activePreset === id));
    if (scene === "none") {
      card.append(el("span", "s-plain"));
    } else {
      const preview = el("img");
      preview.alt = "";
      loadSkyPreview(preview, scene);
      card.append(preview);
    }
    const cap = el("span", "s-cap");
    const chip = el("i", "s-chip");
    chip.style.background = accentColor(accId);
    cap.append(el("span", "", label), chip);
    card.append(cap);
    themeCards.push([id, card]);
    themeGrid.append(card);
  }
  themeBlock.append(themeGrid, sFoot("A theme sets the background and accent together. Change either one below."));
  blocks.push(themeBlock);

  const detailsBlock = el("section", "s-block");
  detailsBlock.append(sHeading("Details"));
  const detailsCard = el("div", "s-group");
  const swatches = el("div", "s-swatches");
  swatches.setAttribute("role", "radiogroup");
  swatches.setAttribute("aria-label", "Accent color");
  for (const [id, label] of ACCENTS) {
    const sw = button("", "", () => {
      setLook({ accent: id });
      swatchButtons.forEach(([aid, node]) => node.setAttribute("aria-checked", String(aid === id)));
      const preset = currentPresetId();
      themeCards.forEach(([tid, node]) => node.setAttribute("aria-checked", String(tid === preset)));
    });
    sw.setAttribute("role", "radio");
    sw.setAttribute("aria-label", label);
    sw.setAttribute("aria-checked", String(mine.accent === id));
    sw.style.background = accentColor(id);
    swatchButtons.push([id, sw]);
    swatches.append(sw);
  }
  detailsCard.append(
    sStack("Accent color", "", swatches),
    sStack("Background strength", "", sSeg(STRENGTHS, mine.strength, (val) => setLook({ strength: val }))),
  );
  detailsBlock.append(detailsCard);
  blocks.push(detailsBlock);

  const textBlock = el("section", "s-block");
  textBlock.append(sHeading("Text"));
  const textCard = el("div", "s-group");
  const sample = el("div", "s-demo", "Both panel tests pass, and the saved width survives a restart.");
  sample.style.fontSize = `${mine.textSize}px`;
  const ptv = el("span", "s-val", `${mine.textSize} px`);
  const rangeWrap = el("div", "s-range");
  const slider = el("input");
  slider.type = "range";
  slider.min = "13";
  slider.max = "22";
  slider.value = String(mine.textSize);
  slider.setAttribute("aria-label", "Text size");
  slider.style.setProperty("--p", `${((mine.textSize - 13) / 9) * 100}%`);
  slider.addEventListener("input", () => {
    const sz = Number(slider.value);
    slider.style.setProperty("--p", `${((sz - 13) / 9) * 100}%`);
    ptv.textContent = `${sz} px`;
    sample.style.fontSize = `${sz}px`;
    setLook({ textSize: sz });
  });
  rangeWrap.append(el("span", "", "A"), slider, el("span", "", "A"));
  textCard.append(sample, sStack("Text size", "", rangeWrap, ptv));
  textBlock.append(textCard);
  blocks.push(textBlock);

  const codeBlock = el("section", "s-block");
  codeBlock.append(sHeading("Code and tools"));
  const codeCard = el("div", "s-group");
  const codePreview = el("div", mine.codeWrap ? "s-codebox is-wrap" : "s-codebox");
  const cs = CODE_SIZES.find(([k]) => k === mine.codeSize)?.[2] || 13;
  codePreview.style.setProperty("--cs", `${cs}px`);
  const codeLine = (num, cls, parts) => {
    const row = el("div", cls);
    row.append(el("span", "", num));
    const p = el("p");
    for (const part of parts) {
      if (typeof part === "string") p.append(document.createTextNode(part));
      else p.append(el("i", part[0], part[1]));
    }
    row.append(p);
    return row;
  };
  codePreview.append(
    codeLine("41", "", [["k", "fn"], " ", ["f", "wait"], "(tries: u32) -> Duration {"]),
    codeLine("42", "del", ["  Duration::from_secs(1 << tries)"]),
    codeLine("42", "add", ["  Duration::from_secs((1 << tries).min(30)) + jitter()"]),
    codeLine("43", "", ["}"]),
  );
  codeCard.append(
    codePreview,
    sStack("Code size", "", sSeg(CODE_SIZES.map(([k, l]) => [k, l]), mine.codeSize, (val) => {
      const next = CODE_SIZES.find(([k]) => k === val)?.[2] || 13;
      codePreview.style.setProperty("--cs", `${next}px`);
      setLook({ codeSize: val });
    })),
    sToggleRow("Wrap long lines", "", mine.codeWrap, (on) => {
      codePreview.classList.toggle("is-wrap", on);
      setLook({ codeWrap: on });
    }),
    sStack("Tool activity", "Whether commands and edits start open", sSeg([["folded", "Folded"], ["open", "Open"]], mine.tools, (val) => {
      foldedTools.clear();
      setLook({ tools: val });
    })),
  );
  codeBlock.append(codeCard);
  blocks.push(codeBlock);

  const moreBlock = el("section", "s-block");
  moreBlock.append(sHeading("More"));
  const moreCard = el("div", "s-group");
  moreCard.append(
    sStack("Times", "", sSeg([["12", "12-hour"], ["24", "24-hour"]], mine.clock, (val) => setLook({ clock: val }))),
    sToggleRow("Reduce motion", forced ? "Set by this phone's settings" : "", forced || mine.motion, (on) => setLook({ motion: on }), { disabled: forced }),
  );
  moreBlock.append(moreCard);
  blocks.push(moreBlock);

  const resetWrap = el("section", "s-block");
  resetWrap.style.marginTop = "22px";
  const resetBtn = button("Match my Mac", "s-btn is-card", () => {
    setLook(null);
    paintSettings();
    note("Following your Mac", "good");
    noteClearTimer = setTimeout(() => note(""), 1800);
  });
  resetWrap.append(resetBtn, sFoot("Changes this phone only. Your Mac stays as it is."));
  blocks.push(resetWrap);

  return blocks;
}

function renderChatScreen() {
  const prefs = chatPrefs();
  const blocks = [];

  const runBlock = el("section", "s-block");
  runBlock.append(sHeading("While an agent is working"));
  const radioCard = el("div", "s-group s-radio");
  radioCard.setAttribute("role", "radiogroup");
  radioCard.setAttribute("aria-label", "While an agent is working");
  const items = [
    ["queue", "Queue", "Your message waits and runs when the current turn ends."],
    ["steer", "Steer", "Your message reaches the agent after its current step."],
  ];
  const buttons = items.map(([val, title, desc]) => {
    const row = button("", "s-row", () => {
      setChat({ run: val });
      buttons.forEach(([v, b]) => b.setAttribute("aria-checked", String(v === val)));
    });
    row.setAttribute("role", "radio");
    row.setAttribute("aria-checked", String(prefs.run === val));
    row.append(sLabel(title, desc), sCheckIcon());
    radioCard.append(row);
    return [val, row];
  });
  runBlock.append(radioCard, sFoot("Hold the send button to use the other one for a single message."));
  blocks.push(runBlock);

  const openBlock = el("section", "s-block");
  openBlock.append(sHeading("Opening threads"));
  const openCard = el("div", "s-group");
  openCard.append(sToggleRow(
    "Open at your last message",
    "Your message sits at the top with the reply below it, instead of jumping to the end.",
    prefs.openAtLast,
    (on) => setChat({ openAtLast: on }),
  ));
  openBlock.append(openCard);
  blocks.push(openBlock);

  const mediaBlock = el("section", "s-block");
  mediaBlock.append(sHeading("Photos and files"));
  const mediaCard = el("div", "s-group");
  mediaCard.append(sToggleRow(
    "Shrink large photos",
    "Scales photos to 2000 px before sending. When off, photos over 5 MB are refused.",
    prefs.shrinkPhotos,
    (on) => setChat({ shrinkPhotos: on }),
  ));
  mediaBlock.append(mediaCard, sFoot("Saved on this phone."));
  blocks.push(mediaBlock);

  return blocks;
}

const PREVIEW_ROWS = [
  { art: "octopus", engine: "claude", title: "Cap retry backoff at 30s", project: "leo-code", model: "Opus 5.6", branch: "t3/retry-cap", status: "Working", tone: "c-agent", age: "4 m", plan: "3 of 5" },
  { art: "turtle", engine: "codex", title: "Speed up the texture bake", project: "render-farm", model: "GPT-5.6", branch: "leo/bake", status: "Needs you", tone: "c-agent", age: "now", plan: "" },
  { art: "bee", engine: "claude", title: "Compare two bench runs", project: "leo-bench", model: "Sonnet 5.6", branch: "main", status: "Finished", tone: "c-good", age: "22 m", plan: "4 of 4" },
];

function previewThreadRow(t, prefs) {
  const row = el("div", "s-t");
  const face = el("span", "face");
  const pic = sprite(t.art);
  if (pic) face.append(pic);
  const badge = el("span", "badge");
  badge.append(logo(t.engine));
  face.append(badge);
  const lbl = sLabel(t.title, prefs.model ? `${t.project} · ${t.model}` : t.project);
  const side = el("span", "s-side");
  side.append(el("span", "", t.age), el("b", t.tone, t.status));
  row.append(face, lbl, side);
  const bits = [];
  if (prefs.branch) {
    const b = el("span");
    b.append(icon("branch"), el("span", "", t.branch));
    bits.push(b);
  }
  if (prefs.plan && t.plan) {
    bits.push(el("span", "", t.plan));
  }
  if (bits.length) {
    const bitWrap = el("span", "s-bits");
    bitWrap.append(...bits);
    row.append(bitWrap);
  }
  return row;
}

function renderThreadRowsScreen() {
  const prefs = rowPrefs();
  const blocks = [];

  const previewCard = el("div", prefs.height === "same" ? "s-group s-preview is-same" : "s-group s-preview");
  previewCard.style.marginTop = "8px";
  const updatePreview = () => {
    const next = rowPrefs();
    previewCard.classList.toggle("is-same", next.height === "same");
    previewCard.replaceChildren(...PREVIEW_ROWS.map((t) => previewThreadRow(t, next)));
  };
  updatePreview();
  blocks.push(previewCard);

  const showBlock = el("section", "s-block");
  showBlock.append(sHeading("Show in each row"));
  const showCard = el("div", "s-group");
  showCard.append(
    sToggleRow("Mac name", "Hidden while you have one Mac", prefs.mac, (on) => { setRows({ mac: on }); updatePreview(); }, { icon: "devices" }),
    sToggleRow("Model", "", prefs.model, (on) => { setRows({ model: on }); updatePreview(); }, { icon: "cube" }),
    sToggleRow("Branch", "", prefs.branch, (on) => { setRows({ branch: on }); updatePreview(); }, { icon: "branch" }),
    sToggleRow("Plan progress", "", prefs.plan, (on) => { setRows({ plan: on }); updatePreview(); }, { icon: "rows" }),
  );
  showBlock.append(showCard);
  blocks.push(showBlock);

  const heightBlock = el("section", "s-block");
  heightBlock.append(sHeading("Row height"));
  const heightGrid = el("div", "s-grid2");
  heightGrid.setAttribute("role", "radiogroup");
  heightGrid.setAttribute("aria-label", "Row height");
  const heightCards = [];
  for (const [val, label, eq] of [["fit", "Fit each", false], ["same", "Same height", true]]) {
    const card = button("", "s-pick", () => {
      setRows({ height: val });
      heightCards.forEach(([v, n]) => n.setAttribute("aria-checked", String(v === val)));
      updatePreview();
    });
    card.setAttribute("role", "radio");
    card.setAttribute("aria-checked", String(prefs.height === val));
    const lines = el("div", eq ? "s-lines is-eq" : "s-lines");
    const row1 = el("div");
    for (const w of ["45%", "88%", "64%"]) { const u = el("u"); u.style.width = w; row1.append(u); }
    const row2 = el("div");
    const u2 = el("u"); u2.style.width = "80%"; row2.append(u2);
    const row3 = el("div");
    for (const w of ["45%", "80%"]) { const u = el("u"); u.style.width = w; row3.append(u); }
    lines.append(row1, row2, row3);
    const cap = el("span", "s-cap");
    cap.append(sCheckIcon(), el("span", "", label));
    card.append(lines, cap);
    heightCards.push([val, card]);
    heightGrid.append(card);
  }
  heightBlock.append(heightGrid);
  blocks.push(heightBlock);

  const gestureBlock = el("section", "s-block");
  gestureBlock.append(sHeading("Order and gestures"));
  const gestureCard = el("div", "s-group");
  gestureCard.append(
    sStack("Sort by", "", sSeg(SORTS, prefs.sort, (val) => setRows({ sort: val }))),
    sStack("Swipe left", "A full swipe runs it. Archive can be undone.", sSeg(SWIPES, prefs.swipe, (val) => setRows({ swipe: val }))),
  );
  gestureBlock.append(gestureCard, sFoot("Changes this phone only. The Mac sidebar keeps its own rows."));
  blocks.push(gestureBlock);

  return blocks;
}

function openProviderSheet(prov) {
  const head = el("div", "info-sheet-head");
  const tileBox = el("span", "s-tile");
  tileBox.append(logo(prov.id));
  const titleWrap = el("span", "s-lbl");
  titleWrap.append(el("h2", "", prov.label || prov.short || prov.id), el("small", "", "On this Mac"));
  head.append(tileBox, titleWrap);

  const card = el("div", "s-group");
  card.append(
    sFact("Used for new work", prov.enabled ? "On" : "Off", true),
    ...(prov.version ? [sFact("Version", prov.update ? `${prov.version} · Update available` : prov.version, true)] : []),
    sFact("Sign-in", "Set on the Mac", true),
    sFact("Auto-switch on limit", prov.autoSwitch ? "On" : "Off", true),
  );
  const foot = sFoot("Change these on your Mac. The default model is in Model & defaults.");
  foot.style.marginBottom = "18px";
  const done = button("Done", "s-btn", () => closeInfoSheet(true));
  openInfoSheet([head, card, foot, done], prov.label || "Provider");
}

function renderProvidersScreen() {
  const list = settingsData?.providers || [];
  const block = el("section", "s-block");
  block.append(sHeading("On this Mac"));
  const card = el("div", "s-group");
  const ord = ["First choice", "Second choice", "Third choice"];
  for (const prov of list) {
    const row = button("", "s-row", () => openProviderSheet(prov));
    const tileBox = el("span", "s-tile");
    tileBox.append(logo(prov.id));
    const lbl = el("span", "s-lbl");
    lbl.append(el("b", "", prov.label || prov.short || prov.id));
    const st = el("small", "s-st");
    st.append(el("i", prov.enabled ? "s-dot is-on" : "s-dot is-off"), el("span", "", `${prov.enabled ? "On" : "Off"} · ${ord[(prov.priority || 1) - 1] || `Priority ${prov.priority}`}${prov.enabled && prov.update ? " · Update available" : ""}`));
    lbl.append(st);
    row.append(tileBox, lbl, sIcon("dots", "s-ico is-dots"));
    card.append(row);
  }
  if (!list.length) card.append(el("p", "hint", "No providers reported."));
  block.append(card, sFoot("Change providers and sign in on your Mac."));
  return [block];
}

async function signOutPhone() {
  let pushFailed = false;
  let endpoint = pushState.endpoint;
  let shareMayStay = false;
  await api("/api/preview/stop", {}).catch((error) => {
    shareMayStay = error !== 401;
  });
  try {
    const registration = await navigator.serviceWorker?.getRegistration();
    const subscription = await registration?.pushManager?.getSubscription();
    if (subscription) {
      endpoint = endpoint || subscription.endpoint || "";
      await subscription.unsubscribe();
    }
  } catch {
    pushFailed = true;
  }
  if (endpoint) {
    try {
      await api("/api/push/unsubscribe", { endpoint });
    } catch (error) {
      if (error !== 401) pushFailed = true;
    }
  }
  signedOut("manual");
  if (shareMayStay) {
    note("Signed out, but could not reach your Mac. Remove this phone on your Mac to stop a shared app.", "error");
  } else if (pushFailed) {
    note("Signed out, but could not turn off push notifications. Remove this device on your Mac to clear them.", "error");
  }
}

function openSignOutSheet() {
  const title = el("h2", "", "Sign out this phone?");
  const sub = el("p", "info-sheet-sub", "You will need a new pairing code from your Mac to get back in.");
  const keepBtn = button("Stay signed in", "s-btn", () => closeInfoSheet(true));
  const confirmBtn = button("Sign out", "s-btn is-killmain", async () => {
    confirmBtn.disabled = true;
    keepBtn.disabled = true;
    confirmBtn.textContent = "Signing out…";
    await signOutPhone();
  });
  openInfoSheet([title, sub, confirmBtn, keepBtn], "Sign out");
}

function openResetPhoneSheet(onDone) {
  const title = el("h2", "", "Reset phone settings?");
  const sub = el("p", "info-sheet-sub", "Clears look, chat and thread-row settings saved on this phone. You will stay signed in and your Mac stays as it is.");
  const confirmBtn = button("Reset settings", "s-btn is-killmain", () => {
    closeInfoSheet(false);
    setLook(null);
    setChat(null);
    setRows(null);
    onDone();
    note("Cleared. Following your Mac again.", "good");
    noteClearTimer = setTimeout(() => note(""), 2000);
  });
  const keepBtn = button("Cancel", "s-btn", () => closeInfoSheet(true));
  openInfoSheet([title, sub, confirmBtn, keepBtn], "Reset phone settings");
}

function renderAboutScreen() {
  const version = settingsData?.version || "0.0.0";
  const blocks = [];

  const hero = el("div", "s-hero");
  const markTile = el("span", "s-tile");
  const blot = shape("svg", { viewBox: "17 14 74 74", "aria-hidden": "true" });
  blot.append(
    shape("path", { fill: "currentColor", d: BLOT }),
    shape("circle", { fill: "currentColor", cx: "80", cy: "84", r: "4" }),
    shape("circle", { fill: "currentColor", cx: "88", cy: "74", r: "2.4" }),
  );
  markTile.append(blot);
  hero.append(markTile, el("h2", "", "Leo Code"), el("span", "s-st", `Version ${version}`));
  blocks.push(hero);

  const phoneBlock = el("section", "s-block");
  phoneBlock.append(sHeading("This phone"));
  const phoneCard = el("div", "s-group");
  const savedVal = el("span", "s-val", formatSavedSize(savedBytes()));
  const savedRow = button("", "s-row", () => openResetPhoneSheet(() => {
    savedVal.textContent = "0 B";
  }));
  savedRow.append(sIcon("disk"), sLabel("Reset phone settings", "Saved on this phone · look, chat and rows"), savedVal, chevron());

  const diagRow = button("", "s-row", async () => {
    const info = [
      `Leo Code: ${version}`,
      `Phone API: ${settingsData?.api || 1}`,
      `Online: ${offline ? "no" : "yes"}`,
      `Scheme: ${isDark() ? "dark" : "light"} (${look().theme})`,
      `Accent: ${look().accent}`,
      `Background: ${look().background} (${look().strength})`,
      `Notifications: ${notifyState()}`,
      `Viewport: ${window.innerWidth}x${window.innerHeight}`,
      `Standalone: ${isStandalone() ? "yes" : "no"}`,
    ].join("\n");
    try {
      await navigator.clipboard.writeText(info);
      note("Diagnostics copied. No prompts or tokens.", "good");
    } catch {
      note("Could not copy diagnostics.", "error");
    }
    noteClearTimer = setTimeout(() => note(""), 2200);
  });
  diagRow.append(sIcon("copy"), sLabel("Copy diagnostics", "Versions and connection state, never prompts or tokens"));

  const outRow = sNavRow("lock", "Sign out this phone", "", openSignOutSheet);
  phoneCard.append(savedRow, diagRow, outRow);
  phoneBlock.append(phoneCard);
  blocks.push(phoneBlock);

  const leoBlock = el("section", "s-block");
  leoBlock.append(sHeading("Leo Code"));
  const leoCard = el("div", "s-group");
  leoCard.append(
    sNavRow("shield", "Data and privacy", "", () => go("s=privacy")),
    sNavRow("file", "Open source licenses", "", () => go("s=licenses")),
  );
  leoBlock.append(leoCard);
  blocks.push(leoBlock);

  return blocks;
}

function renderPrivacyScreen() {
  const card = el("div", "s-group");
  const prose = el("div", "s-prose");
  for (const [lead, body] of [
    ["On your Mac", "Transcripts, project metadata, settings and logs stay in Leo's data folder on your Mac."],
    ["Phone access", "Off until you turn it on. When enabled, a bundled Tailscale helper relays connections over your tailnet to loopback. No pairing token is stored in plain text on disk."],
    ["Notifications", "Optional push alerts carry the kind, thread title and at most 120 characters of detail, encrypted for this phone. Walled threads send the title only."],
    ["Saved on this phone", "Look, chat and thread-row preferences live in this browser only and never alter settings on your Mac."],
    ["Providers", "Claude Code, Codex, Antigravity and GitHub Copilot send task context to their providers using the accounts signed in on your Mac."],
  ]) {
    const p = el("p");
    p.append(el("b", "", lead + ": "), document.createTextNode(body));
    prose.append(p);
  }
  card.append(prose);
  return [card];
}

function renderLicensesScreen() {
  const card = el("div", "s-group");
  const items = [
    ["Leo Code", "Apache-2.0"],
    ["eframe / egui", "MIT OR Apache-2.0"],
    ["serde / serde_json", "MIT OR Apache-2.0"],
    ["tiny_http", "MIT OR Apache-2.0"],
    ["rquickjs", "MIT"],
    ["egui_commonmark", "MIT"],
    ["egui-phosphor", "MIT"],
    ["resvg", "MPL-2.0"],
    ["image", "MIT OR Apache-2.0"],
    ["egui_term", "MIT"],
    ["pele", "MIT"],
    ["ed25519-compact", "ISC"],
    ["qrcode", "MIT OR Apache-2.0"],
    ["tailscale.com (tsnet)", "BSD-3-Clause"],
  ];
  for (const [name, lic] of items) card.append(sFact(name, lic, false));
  return [card];
}

function sMacTile(name) {
  const tile = el("span", "s-tile");
  tile.append(icon(macIconName(name), "s-tile-ico"));
  return tile;
}

function sDot(on) {
  return el("i", on ? "s-dot is-on" : "s-dot is-off");
}

function renderEnvironmentsScreen() {
  const blocks = [];
  const home = envsData?.home || { id: "home", here: true, name: "This Mac", host: "", version: "", online: true, busy: 0, projects: [] };
  const linked = Array.isArray(envsData?.macs) ? envsData.macs : [];
  const macs = [home, ...linked];

  const listBlock = el("section", "s-block");
  listBlock.append(sHeading("Your Macs"));
  const card = el("div", "s-group");
  for (const m of macs) {
    if (m.online) {
      const row = button("", "s-row", () => go("s=mac:" + encodeURIComponent(m.id)));
      const sub = el("small", "s-st");
      sub.append(sDot(true), el("span", "", `${m.here ? "Serves this page" : "Online"} · ${m.busy ? m.busy + " working" : "idle"}`));
      const lbl = el("span", "s-lbl");
      lbl.append(el("b", "", m.name), sub);
      row.append(sMacTile(m.name), lbl, sChevron());
      card.append(row);
    } else {
      const open = openOfflineMac === m.id;
      const row = button("", "s-row", () => {
        openOfflineMac = open ? "" : m.id;
        shown = "";
        paintSettings();
      });
      row.setAttribute("aria-expanded", String(open));
      const sub = el("small", "s-st is-bad");
      sub.append(sDot(false), el("span", "", `Offline · seen ${seenAgo(m.seen)}`));
      const lbl = el("span", "s-lbl");
      lbl.append(el("b", "", m.name), sub);
      const chev = icon("chevronDown", "s-chev");
      if (open) chev.style.transform = "rotate(180deg)";
      row.append(sMacTile(m.name), lbl, chev);
      const acc = el("div", open ? "s-acc is-open" : "s-acc");
      const inner = el("div");
      const body = el("div", "s-acc-in");
      body.append(el("span", "", `${m.name} did not answer. It may be asleep, shut down, or signed out of Tailscale.`));
      const pair = el("div", "s-pair");
      const retry = button("Try again", "s-btn small", async () => {
        retry.disabled = true;
        retry.textContent = "Trying…";
        await fetchEnvsAndListings(true);
        retry.disabled = false;
        retry.textContent = "Try again";
        shown = "";
        paintSettings();
        const updated = macInfo(m.id);
        if (!updated?.online) note(`${m.name} still does not answer.`);
      });
      const details = button("Details", "s-btn small", () => go("s=mac:" + encodeURIComponent(m.id)));
      pair.append(retry, details);
      body.append(pair);
      inner.append(body);
      acc.append(inner);
      card.append(row, acc);
    }
  }
  listBlock.append(card);
  blocks.push(listBlock);

  if (linked.length) {
    const startBlock = el("section", "s-block");
    startBlock.append(sHeading("New threads"));
    const startCard = el("div", "s-group");
    const opts = [["last", "Last used"], ...macs.filter((m) => m.online).slice(0, 3).map((m) => [m.id, macShortName(m.name)])];
    const currentStart = opts.some(([k]) => k === envPrefs().start) ? envPrefs().start : "last";
    startCard.append(sStack("Start new threads on", "You can still pick another Mac for one thread.", sSeg(opts, currentStart, (val) => setEnvPrefs({ start: val }))));
    startBlock.append(startCard);
    blocks.push(startBlock);
  }

  blocks.push(sFoot(`This phone talks to ${home.name}, and that Mac passes messages to the others over Tailscale. When it sleeps, open another Mac’s own page.`));
  return blocks;
}

async function toggleMacNotify(macId, on) {
  const m = macInfo(macId);
  if (!m) return;
  const before = m.notify !== false;
  m.notify = on;
  shown = "";
  paintSettings();
  try {
    const res = await api(`/api/envs/${encodeURIComponent(macId)}/notify`, { notify: on }, "PATCH");
    m.notify = Boolean(res.notify);
  } catch (error) {
    m.notify = before;
    if (error === 401) return signedOut();
    note("Could not save that. Try again.");
  }
  shown = "";
  paintSettings();
}

function renderMacScreen(macId) {
  const m = macInfo(macId);
  if (!m) {
    replace("s=environments", "back");
    return [];
  }
  const home = envsData?.home;
  const blocks = [];

  const hero = el("div", "s-hero");
  const st = el("span", "s-st" + (m.online ? "" : " is-bad"));
  const stText = m.online
    ? (m.here ? "Serves this page" : m.latencyMs != null ? `Online · ${m.latencyMs} ms` : "Online")
    : `Offline · seen ${seenAgo(m.seen)}`;
  st.append(sDot(m.online), el("span", "", stText));
  hero.append(sMacTile(m.name), el("h2", "", m.name), st);
  blocks.push(hero);

  if (!m.online && !m.here) {
    const offBlock = el("section", "s-block");
    const offCard = el("div", "s-group");
    const retry = button("Try again", "s-btn small", async () => {
      retry.disabled = true;
      retry.textContent = "Trying…";
      await fetchEnvsAndListings(true);
      retry.disabled = false;
      retry.textContent = "Try again";
      shown = "";
      paintSettings();
      if (!macInfo(macId)?.online) note(`${m.name} still does not answer.`);
    });
    offCard.append(sStack(`${m.name} did not answer`, "It may be asleep, shut down, or signed out of Tailscale.", retry));
    offBlock.append(offCard);
    blocks.push(offBlock);
  }

  if (!m.here) {
    const phoneBlock = el("section", "s-block");
    phoneBlock.append(sHeading("On this phone"));
    const phoneCard = el("div", "s-group");
    phoneCard.append(sToggleRow("Show its threads", "", isMacShown(m.id), (on) => {
      setEnvPrefs({ show: { [m.id]: on } });
      if (on) fetchEnvsAndListings(false);
    }));
    phoneCard.append(sToggleRow("Notify me about it", "Approvals, finished and failed runs", m.notify !== false, (on) => {
      toggleMacNotify(m.id, on);
    }));
    phoneBlock.append(phoneCard);
    blocks.push(phoneBlock);
  }

  const detailBlock = el("section", "s-block");
  detailBlock.append(sHeading("Details"));
  const detailCard = el("div", "s-group");
  if (!m.here) {
    const eff = effectiveLevelForMac(m.id);
    const noteText = eff !== m.level ? `Set on ${macShortName(m.name)} · this phone: ${LEVEL_LABELS[level] || level}` : `Set on ${macShortName(m.name)}`;
    detailCard.append(sFact("Access", LEVEL_LABELS[m.level] || m.level, true, noteText));
  }
  if (m.host) detailCard.append(sFact("Tailscale name", m.host, false));
  const verVal = m.version ? (home?.version && m.version !== home.version ? `${m.version}, older` : m.version) : "Unknown";
  const verRow = sFact("Leo Code", verVal, false);
  if (home?.version && m.version && m.version !== home.version) verRow.querySelector(".s-val")?.classList.add("is-warn");
  detailCard.append(verRow);
  detailCard.append(sFact("Agents", m.online ? (m.busy ? `${m.busy} working` : "Idle") : "Unknown", false));
  detailBlock.append(detailCard);
  blocks.push(detailBlock);

  const projBlock = el("section", "s-block");
  projBlock.append(sHeading("Projects"));
  const projCard = el("div", "s-group");
  const projects = Array.isArray(m.projects) ? m.projects : [];
  if (projects.length) {
    for (const p of projects) {
      const row = el("div", "s-row");
      row.append(sIcon("folder"), sLabel(p, ""));
      projCard.append(row);
    }
  } else {
    projCard.append(el("div", "s-row", ""));
    projCard.lastChild.replaceChildren(sLabel("", "No projects yet"));
  }
  projBlock.append(projCard);
  blocks.push(projBlock);

  if (m.here) {
    blocks.push(sFoot("To stop using this Mac, remove this phone in its Settings, under Environments."));
  } else {
    if (m.online && m.host) {
      const backupBlock = el("section", "s-block");
      backupBlock.append(sHeading("Backup"));
      const backupCard = el("div", "s-group");
      const openOwn = button("", "s-row", () => {
        note(`Open http://${m.host}:47433 and pair this phone once.`);
      });
      openOwn.append(sIcon("globe"), sLabel("Open its own page", `Works while ${home?.name || "this Mac"} sleeps`), sChevron());
      backupCard.append(openOwn);
      backupBlock.append(backupCard);
      blocks.push(backupBlock);
    }
    const rmBlock = el("section", "s-block");
    const rmBtn = button(`Remove ${macShortName(m.name)}`, "s-btn is-card is-kill", () => openRemoveMacSheet(m));
    rmBtn.disabled = !may("approve");
    rmBlock.append(rmBtn);
    blocks.push(rmBlock);
  }
  return blocks;
}

function openRemoveMacSheet(m) {
  const short = macShortName(m.name);
  const homeName = envsData?.home?.name || "this Mac";
  const title = el("h2", "", `Remove ${short}?`);
  const offlineNote = m.online ? "" : ` It is offline, so also remove ${homeName} there when it is back.`;
  const sub = el("p", "info-sheet-sub", `Its threads leave this list, and ${homeName} forgets its key. Nothing on ${short} is deleted, and its agents keep running.${offlineNote}`);
  const confirmBtn = button(`Remove ${short}`, "s-btn is-killmain", async () => {
    confirmBtn.disabled = true;
    try {
      await api(`/api/envs/${encodeURIComponent(m.id)}/remove`, {});
      closeInfoSheet(false);
      envListings.delete(m.id);
      await fetchEnvsAndListings(false);
      note(`Removed ${short}.`, "good");
      noteClearTimer = setTimeout(() => note(""), 2200);
      replace("s=environments", "back");
    } catch (err) {
      confirmBtn.disabled = false;
      note(err === "level" ? NOT_ALLOWED : "Could not remove that Mac.", "error");
    }
  });
  const keepBtn = button("Keep it", "s-btn", () => closeInfoSheet(true));
  openInfoSheet([title, sub, confirmBtn, keepBtn], `Remove ${short}`);
}

async function openAddMacSheet() {
  addMacErr = "";
  const title = el("h2", "", "Add a Mac");
  const sub = el("p", "info-sheet-sub", "On the other Mac, open Leo Code, then Settings, Environments, and choose Pair a device.");
  const peersHead = sHeading("On your tailnet");
  peersHead.style.marginTop = "0";
  const peersCard = el("div", "s-group");
  const otherRow = button("", "s-row", () => openAddMacCustomHostSheet());
  otherRow.append(sMacTile("globe"), sLabel("Another address", "Type a Tailscale name"), sChevron());
  const loadPeers = async () => {
    try {
      let resp = await api("/api/envs/peers");
      for (let tries = 0; resp.loading && !resp.peers?.length && tries < 12 && peersCard.isConnected; tries++) {
        await new Promise((done) => setTimeout(done, 500));
        resp = await api("/api/envs/peers");
      }
      const list = Array.isArray(resp.peers) ? resp.peers : [];
      const rows = list.map((p) => {
        const display = p.name.split(".")[0].replace(/^leo-/, "").split("-").filter(Boolean).map((w) => w[0].toUpperCase() + w.slice(1)).join(" ") || p.name;
        const r = button("", "s-row", () => {
          addMacHost = p.name;
          addMacName = display;
          openAddMacCodeSheet();
        });
        const st = el("small", "s-st");
        st.append(sDot(p.online), el("span", "", p.online ? "Leo Code is running" : "Offline"));
        const lbl = el("span", "s-lbl");
        lbl.append(el("b", "", display), st);
        r.append(sMacTile(display), lbl, sChevron());
        return r;
      });
      peersCard.replaceChildren(...rows, otherRow);
    } catch {
      peersCard.replaceChildren(otherRow);
    }
  };
  peersCard.append(otherRow);
  openInfoSheet([title, sub, peersHead, peersCard], "Add a Mac");
  loadPeers();
}

function openAddMacCustomHostSheet() {
  const title = el("h2", "", "Tailscale name");
  const sub = el("p", "info-sheet-sub", "Enter the other Mac’s Tailscale name, such as leo-mac-studio.");
  const input = el("input", "s-hostin");
  input.placeholder = "leo-mac-studio";
  input.autocomplete = "off";
  input.autocapitalize = "none";
  input.spellcheck = false;
  input.value = addMacHost;
  const nextBtn = button("Next", "s-btn is-main", () => {
    const val = input.value.trim();
    if (!val) return;
    addMacHost = val;
    addMacName = val.replace(/^leo-/, "").split(".")[0].split("-").filter(Boolean).map((w) => w[0].toUpperCase() + w.slice(1)).join(" ") || val;
    addMacErr = "";
    openAddMacCodeSheet();
  });
  nextBtn.disabled = !input.value.trim();
  input.addEventListener("input", () => { nextBtn.disabled = !input.value.trim(); });
  nextBtn.style.marginTop = "14px";
  const backBtn = button("Back", "s-btn", () => openAddMacSheet());
  openInfoSheet([title, sub, input, nextBtn, backBtn], "Tailscale name");
  setTimeout(() => input.focus({ preventScroll: true }), 120);
}

function openAddMacCodeSheet() {
  const display = addMacName || addMacHost;
  const title = el("h2", "", `Code from ${display}`);
  const sub = el("p", "info-sheet-sub", "Type the 8 characters shown on its screen. The code works once, for 10 minutes.");
  const input = el("input", addMacErr ? "s-codein is-err" : "s-codein");
  input.maxLength = 9;
  input.placeholder = "K7QF-M3XD";
  input.autocomplete = "off";
  input.autocapitalize = "characters";
  input.spellcheck = false;
  input.setAttribute("aria-label", "Pairing code");
  const msg = el("p", addMacErr ? "s-msg is-err" : "s-msg", addMacErr || `${display} decides what your other devices may do there.`);
  const connectBtn = button("Connect", "s-btn is-main", async () => {
    const code = input.value.trim();
    if (code.replace(/[^A-Z0-9]/gi, "").length < 8) return;
    const waitWrap = el("div");
    waitWrap.style.textAlign = "center";
    const wait = el("div", "s-wait");
    wait.append(el("span", "s-spin"));
    waitWrap.append(wait, el("h2", "", "Connecting"), el("p", "info-sheet-sub", `Checking the code with ${display}`));
    openInfoSheet([waitWrap], "Connecting");
    try {
      const res = await authed("/api/envs/pair", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ host: addMacHost, name: display, code }),
        signal: AbortSignal.timeout(15000),
      });
      const payload = await res.json().catch(() => ({}));
      if (res.ok && payload.mac) {
        addMacErr = "";
        const okWrap = el("div");
        okWrap.style.textAlign = "center";
        const done = el("div", "s-done");
        done.append(icon("check"));
        const levelDesc = payload.mac.level === "approve"
          ? "You can see its threads, send work and answer approvals from here."
          : payload.mac.level === "send"
            ? `You can see its threads and send work from here. Approvals wait on ${display}.`
            : `You can read its threads from here.`;
        okWrap.append(done, el("h2", "", `${payload.mac.name} is connected`), el("p", "info-sheet-sub", levelDesc));
        const finishBtn = button("Done", "s-btn is-main", async () => {
          closeInfoSheet(false);
          await fetchEnvsAndListings(true);
          shown = "";
          paintSettings();
        });
        openInfoSheet([okWrap, finishBtn], "Connected");
      } else {
        const left = payload.triesLeft != null ? ` ${payload.triesLeft} ${payload.triesLeft === 1 ? "try" : "tries"} left.` : "";
        addMacErr = (payload.error || "Could not connect to that Mac.") + left;
        openAddMacCodeSheet();
      }
    } catch {
      addMacErr = "Could not reach that Mac. Try again.";
      openAddMacCodeSheet();
    }
  });
  connectBtn.disabled = true;
  input.addEventListener("input", () => {
    const clean = input.value.toUpperCase().replace(/[^A-Z0-9]/g, "").slice(0, 8);
    input.value = clean.length > 4 ? `${clean.slice(0, 4)}-${clean.slice(4)}` : clean;
    connectBtn.disabled = clean.length < 8;
    input.classList.remove("is-err");
    if (msg.classList.contains("is-err")) {
      msg.classList.remove("is-err");
      msg.textContent = `${display} decides what your other devices may do there.`;
    }
  });
  const backBtn = button("Back", "s-btn", () => openAddMacSheet());
  openInfoSheet([title, sub, input, msg, connectBtn, backBtn], "Pairing code");
  setTimeout(() => input.focus({ preventScroll: true }), 120);
}

function paintSettings() {
  if (pairedMac && token) {
    if (!actionSheetOpen) showPaired();
    return;
  }
  if (view.name === "setting" && view.arg.startsWith("mac:")) {
    const macId = decodeURIComponent(view.arg.slice(4));
    const m = macInfo(macId);
    byId("title").textContent = m ? macShortName(m.name) : "Mac";
    const sig = "mac:" + macId + ":" + JSON.stringify([m, isMacShown(macId), level]);
    if (sig === shown) return;
    const fresh = !shown;
    shown = sig;
    settingsViews = [];
    place(renderMacScreen(macId));
    if (fresh) content.scrollTop = scrolled.get(view.name + view.arg) || 0;
    return;
  }
  if (view.name === "setting" && view.arg === "environments") {
    byId("title").textContent = "Environments";
    const sig = "environments:" + JSON.stringify([envsData, openOfflineMac, envPrefs().start, level]);
    if (sig === shown) return;
    const fresh = !shown;
    shown = sig;
    settingsViews = [];
    place(renderEnvironmentsScreen());
    if (fresh) content.scrollTop = scrolled.get(view.name + view.arg) || 0;
    return;
  }
  if (!settingsData || (view.name !== "settings" && view.name !== "setting")) return;
  if (view.name === "settings") {
    const top = searching ? "search" : "list";
    const summaries = settingsScreens()
      .filter((g) => !g.hidden)
      .flatMap((g) => g.screens.map((s) => `${s.id}=${s.summary || ""}`));
    const sig = JSON.stringify(["settings-home", top, query, editableOnly, summaries, pushPrefs, rowPrefs().swipe, level, allMacs().map((m) => [m.id, m.name, m.online, m.effectiveLevel])]);
    if (sig === shown) return;
    const focused = document.activeElement === searchField;
    const fresh = !shown;
    shown = sig;
    settingsViews = [];
    place(renderSettingsHome());
    if (focused) searchField.focus({ preventScroll: true });
    if (fresh) content.scrollTop = scrolled.get(view.name + view.arg) || 0;
    return;
  }

  const screen = allScreens().find((found) => found.id === view.arg);
  if (!screen) return replace("tab=settings");
  byId("title").textContent = screen.title;

  if (screen.id === "phone-notifications") {
    const sig = "phone-notifications:" + notifySignature();
    if (sig === shown) {
      syncPushSwitches();
      return;
    }
    shown = sig;
    settingsViews = [];
    place(notifyBlocks());
    syncPushSwitches();
    return;
  }

  const customRenderers = {
    appearance: renderAppearanceScreen,
    chat: renderChatScreen,
    "phone-rows": renderThreadRowsScreen,
    providers: renderProvidersScreen,
    about: renderAboutScreen,
    privacy: renderPrivacyScreen,
    licenses: renderLicensesScreen,
  };

  if (customRenderers[screen.id]) {
    const extra = screen.id === "appearance"
      ? `${isDark()}:${JSON.stringify(look())}`
      : screen.id === "chat"
        ? chatPrefs().run
        : screen.id === "providers"
          ? JSON.stringify(settingsData.providers || [])
          : "";
    const sig = "custom:" + screen.id + ":" + extra;
    if (sig === shown) return;
    const fresh = !shown;
    shown = sig;
    settingsViews = [];
    place(customRenderers[screen.id]());
    if (fresh) content.scrollTop = scrolled.get(view.name + view.arg) || 0;
    return;
  }

  const sections = [{ label: "", rows: screen.rows || [], footer: screen.footer || "" }];
  const signature = "mac-settings:" + screen.id + ":" + JSON.stringify(sections.map((section) => [
    section.label,
    section.rows.map((row) => [row.screen, row.field, row.local, row.action, row.lock, Boolean(row.options), typeof row.value, row.options ? row.options : row.field ? "" : row.label]),
  ]));
  if (signature === shown) {
    let at = 0;
    for (const section of sections) {
      for (const row of section.rows) settingsViews[at++].set(row);
    }
    return;
  }
  const fresh = !shown;
  shown = signature;
  settingsViews = [];
  const blocks = sections.map((section) => {
    const block = el("section", "block");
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
  place(blocks);
  if (fresh) content.scrollTop = scrolled.get(view.name + view.arg) || 0;
}

function syncSearch() {
  const list = view.name === "settings" && Boolean(token);
  const agents = view.name === "agents" && Boolean(token);
  filterBtn.hidden = !list;
  searchBtn.hidden = !list && !agents;
  searchBtn.setAttribute("aria-label", agents ? "Search agents" : "Search settings");
  filterBtn.setAttribute("aria-pressed", String(editableOnly));
  searchBtn.setAttribute("aria-expanded", String(agents ? searchingAgents : searching));
  if (list || agents) {
    headerActions.hidden = false;
    pillDivider.hidden = !list;
  }
}

function toggleSearch() {
  if (view.name === "agents") {
    searchingAgents = !searchingAgents;
    if (!searchingAgents) agentsSearch.value = "";
    syncSearch();
    if (viewCache.has("agents")) showAgents(viewCache.get("agents"));
    if (searchingAgents) agentsSearch.focus({ preventScroll: true });
    return;
  }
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
    else if (view === at) note(error === "level" ? NOT_ALLOWED : refused[error] || "That did not go through. Try again.", "error");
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
  const macId = activeMac();
  const remote = isRemoteMac(macId);
  if (!remote) storeCatalog(data);
  else if (Array.isArray(data?.projects)) envListings.set(macId, { ...envListings.get(macId), data, offline: false });
  if (data.background && !remote) syncSky(data.background);
  const cat = remote ? { projects: data.projects || [], providers: data.providers || [] } : data;
  const project = selectedProject() === NO_PROJECT ? NO_PROJECT : cat.projects.find((p) => p.id === view.arg);
  if (!project) return replace("");
  activeThread = null;
  byId("title").textContent = "New thread";
  const mac = remote ? macInfo(macId) : null;
  subtitle([project.name, mac?.name].filter(Boolean).join(" · "));
  updateComposerControls(false);
  draw([macId, project.id, project.name, cat.providers.length], () => {
    if (!cat.providers.length) {
      return [stateCard("No providers available", `Turn on Claude Code, Codex, Antigravity or GitHub Copilot in Settings on ${mac?.name || "your Mac"}.`)];
    }
    return [landing(mac ? `${project.name} · ${mac.name}` : project.name)];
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

function threadProviderTitle(thread) {
  if (!thread) return "Agent";
  if (thread.engine === "claude") return "Claude";
  if (thread.engine === "codex") return "Codex";
  if (thread.engine === "copilot") return "Copilot";
  if (thread.engine === "agy") return "Antigravity";
  return thread.provider || "Agent";
}

function approvalTitle(text, who) {
  const raw = String(text || "").trim();
  if (!raw) return `${who} needs your approval`;
  if (raw.startsWith(who + " ")) return raw;
  const low = raw.toLowerCase().replace(/\?+$/, "");
  if (low === "run a command" || low === "run command") return `${who} wants to run a command`;
  if (low === "edit a file") return `${who} wants to edit a file`;
  if (low === "edit files") return `${who} wants to edit files`;
  if (low === "use the web") return `${who} wants to use the web`;
  if (low === "use an outside tool") return `${who} wants to use an outside tool`;
  if (/^(run|edit|write|read|use|fetch|search|delete|create|open|access)\b/i.test(raw)) {
    return `${who} wants to ${raw[0].toLowerCase()}${raw.slice(1).replace(/\?+$/, "")}`;
  }
  return `${who} asks: ${raw}`;
}

function splitApprovalDetail(detail) {
  const raw = String(detail || "");
  const nl = raw.indexOf("\n");
  if (nl > 0 && raw.startsWith("Needs approval because ")) {
    return { reason: raw.slice(0, nl), command: raw.slice(nl + 1) };
  }
  return { reason: "", command: raw };
}

function diffLines(lines, className = "") {
  const box = el("pre", `tinted ${className}`.trim());
  for (const line of lines) {
    const sign = line[0];
    box.append(el("span", sign === "+" ? "is-add" : sign === "-" ? "is-del" : "", line || " "));
  }
  return box;
}

function askedEdit(card, edit) {
  const reason = el("p", "approval-reason", edit.reason);
  if (edit.folder) reason.append(" ", el("span", "approval-folder", `Also allows more edits in ${edit.folder}`));
  card.append(reason);
  for (const file of edit.files) {
    const head = el("div", "asked-file");
    const counts = el("span", "diff-counts");
    if (file.added) counts.append(el("span", "add", `+${file.added.toLocaleString("en-US")}`));
    if (file.removed) counts.append(el("span", "del", `−${file.removed.toLocaleString("en-US")}`));
    head.append(el("span", "asked-path", file.path), counts);
    card.append(head);
    if (file.note) card.append(el("p", "approval-reason", file.note));
    if (file.lines.length) card.append(diffLines(file.lines));
  }
  if (edit.more) card.append(el("p", "approval-folder", `${edit.more.toLocaleString("en-US")} more line${edit.more === 1 ? "" : "s"} not shown`));
}

function approval(item, thread = current, macId = activeMac(), compact = false) {
  const card = el("section", item.waiting ? "card approval open" : "card approval");
  if (compact) card.classList.add("inline-approval");
  if (isRemoteMac(macId)) {
    const mac = macInfo(macId);
    const badge = el("div", "approval-mac");
    badge.append(icon(macIconName(mac?.name)), el("span", "", `On ${mac?.name || "linked Mac"}`));
    card.append(badge);
  }
  if (item.questions && !item.locked) {
    questions(card, item);
    return card;
  }
  const who = item.who || threadProviderTitle(activeThread);
  if (item.questions) {
    for (const q of item.questions) card.append(el("strong", "", q.question));
  } else if (!compact) {
    const head = el("div", "approval-head");
    const icoWrap = el("span", "approval-icon");
    icoWrap.append(icon(item.waiting ? "warning" : "shield", ""));
    head.append(icoWrap, el("span", "", approvalTitle(item.text, who)));
    card.append(head);
  }
  if (item.edit) {
    askedEdit(card, item.edit);
  } else if (item.detail) {
    const { reason, command } = splitApprovalDetail(item.detail);
    if (reason) card.append(el("p", "approval-reason", reason));
    if (command) card.append(el("pre", "", command));
  }
  if (item.locked) {
    const where = isRemoteMac(macId) ? macInfo(macId)?.name || "that Mac" : "your Mac";
    card.append(el("p", "meta", `Answer this on ${where}`));
  } else if (item.waiting) {
    const row = el("div", "actions approval-actions");
    const deny = button("Deny", "", () => reply(item, { allow: false }, deny, thread, macId));
    const allow = button("Allow", "primary", () => reply(item, { allow: true }, allow, thread, macId));
    allow.disabled = deny.disabled = sending.has(item.id);
    row.append(deny, allow);
    card.append(row);
  } else {
    const [yes, no] = item.question ? ["Answered", "Skipped"] : ["Allowed", "Denied"];
    card.append(el("p", "meta", item.answer ? yes : no));
  }
  return card;
}

function questions(card, item) {
  const draft = `${activeMac()}:${current}:${item.id}`;
  if (!picked.has(draft)) picked.set(draft, item.questions.map(() => []));
  const chosen = picked.get(draft);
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
    own.addEventListener("input", () => {
      typed.set(slot, own.value);
      if (heldAnswers.delete(item.id)) {
        card.querySelector(".key-question")?.remove();
        send.disabled = sending.has(item.id);
      }
    });
    card.append(choices, own);
  });
  const row = el("div", "actions approval-actions");
  const skip = button("Skip", "", () => reply(item, { allow: false }, skip));
  const send = button("Send answer", "primary", () => sendAnswers(item, send));
  send.disabled = skip.disabled = sending.has(item.id);
  const held = heldAnswers.get(item.id);
  if (held) {
    const ask = el("div", "key-question");
    const settle = (change) => () => {
      change();
      heldAnswers.delete(item.id);
      redrawThread();
    };
    ask.append(...keyQuestion(held, settle(() => item.questions.forEach((_, index) => {
      const slot = item.id + index;
      if (typed.has(slot)) typed.set(slot, withoutKeys(typed.get(slot), held));
    })), settle(() => keepKeys(item.id, held))));
    card.append(ask);
    send.disabled = true;
  }
  row.append(skip, send);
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
      foldedTools.delete(key);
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
      foldedTools.add(key);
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

const SLOW_COMMAND_MS = 2000;
let liveSince = new Map();

function noteLive(list) {
  const next = new Map();
  for (const item of list) {
    if (item.since) next.set(item.id, item.since);
    if (typeof item.seconds !== "number") continue;
    const at = Date.now() - item.seconds * 1000;
    const old = liveSince.get(item.id);
    item.since = old !== undefined && Math.abs(at - old) < 3000 ? old : at;
    next.set(item.id, item.since);
    delete item.seconds;
  }
  liveSince = next;
}

function tickLive(root) {
  for (const time of root.querySelectorAll("[data-since]")) {
    const ms = Date.now() - Number(time.dataset.since);
    if (ms < SLOW_COMMAND_MS) continue;
    const s = Math.floor(ms / 1000);
    time.textContent = s < 60 ? `${s}s` : `${Math.floor(s / 60)}m ${String(s % 60).padStart(2, "0")}s`;
    time.closest(".tool-stack").classList.add("is-slow");
  }
}

setInterval(() => tickLive(content), 1000);

function liveTime(item) {
  const time = el("span", "tool-time");
  time.dataset.since = item.since;
  return time;
}

function liveLines(item) {
  const lines = (item.live ? item.detail : "").split("\n").map((line) => line.replace(/\r+$/, "").split("\r").pop()).filter((line) => line.trim());
  return lines.length ? [el("pre", "tool-live", lines.slice(-3).join("\n"))] : [];
}

function liveStack(...children) {
  const stack = el("div", "tool-stack");
  stack.append(...children);
  tickLive(stack);
  return stack;
}

const thumbWatcher = new IntersectionObserver((seen) => {
  for (const { target, isIntersecting } of seen) {
    if (!isIntersecting) continue;
    thumbWatcher.unobserve(target);
    target.load();
  }
}, { rootMargin: "200px" });

function thumbNode(threadId, itemId, entry) {
  const thumb = el("button", "tool-thumb");
  thumb.type = "button";
  thumb.disabled = true;
  thumb.setAttribute("aria-label", `Open ${entry.name}`);
  thumb.load = () => {
    const slot = loadMedia(threadId, itemId, entry);
    const gone = () => {
      const strip = thumb.parentElement;
      thumb.remove();
      if (strip && !strip.children.length) strip.remove();
    };
    slot.promise.then(() => {
      if (slot.error) return gone();
      const img = el("img");
      img.alt = "";
      img.onload = () => { thumb.disabled = false; };
      img.onerror = gone;
      img.src = slot.url;
      thumb.append(img);
      thumb.addEventListener("click", () => openMediaViewer(slot, entry.name));
    });
  };
  thumbWatcher.observe(thumb);
  return thumb;
}

function thumbStrip(run) {
  if (isRemoteMac(activeMac())) return [];
  const seen = new Set();
  const strip = el("div", "tool-thumbs");
  for (const item of run) {
    for (const entry of item.media || []) {
      if (seen.has(entry.same)) continue;
      seen.add(entry.same);
      strip.append(thumbNode(current, item.id, entry));
    }
  }
  return strip.children.length ? [strip] : [];
}

function toolNode(item, insideGroup) {
  const node = toolFold(item, insideGroup);
  if (!item.since || item.done) {
    const strip = thumbStrip([item]);
    return strip.length ? liveStack(node, ...strip) : node;
  }
  if (node.tagName === "DETAILS") node.querySelector("summary .tool-chevron").before(liveTime(item));
  else {
    node.classList.add("has-time");
    node.replaceChildren(el("span", "tool-label", node.textContent), liveTime(item));
  }
  return liveStack(node, ...liveLines(item));
}

function toolFold(item, insideGroup) {
  const firstLine = (item.text || "").split("\n")[0];
  if (item.detail || item.diff) {
    const fold = el("details", item.failed ? "tool-item failed" : "tool-item");
    const head = el("summary");
    if (!insideGroup) head.append(icon("wrench", "tool-ico"));
    head.append(el("span", "tool-label", firstLine), icon("chevronDown", "tool-chevron"));
    const body = el("div", "tool-collapse");
    const inner = el("div", "tool-collapse-inner");
    inner.append(item.diff ? diffLines(item.diff.split("\n")) : el("pre", "", item.detail));
    body.append(inner);
    const startOpen = unfolded.has(item.id) || (look().tools === "open" && !foldedTools.has(item.id));
    bindDisclosure(fold, head, item.id, body, startOpen);
    fold.append(head, body);
    return fold;
  }
  return el("div", item.failed ? "tool-line failed" : "tool-line", firstLine);
}

const PEER_FOLDERS = {
  Shared: () => "Both work in the same folder, so one can overwrite the other.",
  TheirCopy: (who) => `${who} has its own copy of the code, so nothing gets overwritten.`,
  OwnCopy: () => "This thread has its own copy of the code, so nothing gets overwritten.",
};

function peerLine({ who, what }) {
  const name = el("b", "", who);
  if (what.Told !== undefined) return ["Told ", name];
  if (!what.Changed) return [name, " sent a message"];
  const { files, live } = what.Changed;
  const more = files.length > 1 ? [` and ${files.length - 1} more`] : [];
  return [name, live ? " is changing " : " changed ", el("code", "", (files[0] || "a file").split("/").pop()), ...more];
}

function peerNames(files) {
  const names = files.slice(0, 8).map((file) => "`" + file + "`");
  if (files.length > 8) names.push(`${files.length - 8} more`);
  const last = names.pop() || "";
  return names.length ? `${names.join(", ")} and ${last}` : last;
}

function peerRow(item) {
  const { who, art: face, what, thread } = item.peer;
  const other = item.other;
  const fold = el("details", "tool-item peer");
  const head = el("summary");
  const line = el("span", "tool-label");
  line.append(...peerLine(item.peer));
  const portrait = el("span", "peer-art");
  portrait.setAttribute("aria-hidden", "true");
  const drawn = sprite(String(face).split(" ")[0]);
  if (drawn) portrait.append(drawn);
  head.append(icon("chevron", "peer-chevron"), portrait, line);
  const more = el("div", "peer-more");
  if (what.Changed) {
    if (other) {
      const top = el("div", "peer-other");
      const word = el("span", "status-word", other.word);
      word.dataset.tone = other.tone;
      top.append(el("b", "", other.title), word, el("span", "", "· " + other.provider));
      more.append(top);
    }
    more.append(ticked(el("p"), `Both threads change ${peerNames(what.Changed.files)}. ${PEER_FOLDERS[what.Changed.folder](who)}`));
  } else {
    more.append(ticked(el("p"), what.Said ?? what.Told));
  }
  if (other) more.append(button("Open thread", "peer-open", () => go(threadHash(thread, activeMac()))));
  const body = el("div", "tool-collapse");
  const inner = el("div", "tool-collapse-inner");
  inner.append(more);
  body.append(inner);
  bindDisclosure(fold, head, item.id, body, unfolded.has(item.id));
  fold.append(head, body);
  return fold;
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
  const startOpen = unfolded.has(groupKey) || (look().tools === "open" && !foldedTools.has(groupKey));
  bindDisclosure(fold, head, groupKey, body, startOpen);
  fold.append(head, body);
  const now = run.findLast((item) => item.since && !item.done);
  const strip = thumbStrip(run);
  strip[0]?.classList.add("is-group");
  if (!now) return strip.length ? liveStack(fold, ...strip) : fold;
  const row = el("div", "tool-line tool-now");
  row.append(el("span", "tool-label", (now.text || "").split("\n")[0]), liveTime(now));
  return liveStack(fold, ...strip, row, ...liveLines(now));
}

const CHECK_MARKS = { good: "checkcircle", bad: "xcircle", warn: "warning", quiet: "minuscircle" };
const CHECK_LOOKS = { again: "Run again", review: "Review again", fixes: "Check the fixes" };
const CHECK_SMALL = { ...CHECK_MARKS, good: "check", bad: "x" };

function checkAction(item, action, label, cls) {
  const control = button(label, cls, async (event) => {
    event.stopPropagation();
    event.preventDefault();
    control.disabled = true;
    await act(current, "check/" + encodeURIComponent(item), { action }, "check:" + item, { 409: "That check can't run right now." });
    control.disabled = false;
  });
  return control;
}

function checkLine(item, line, n) {
  const row = el("div", "work-line");
  const note = el("span", "work-note", line.note);
  const code = line.code ? el("code", "", line.code) : "";
  const words = el("span", "work-words");
  words.append(...(line.review ? [code, note] : [note, code]));
  row.append(icon(CHECK_SMALL[line.mark] || CHECK_SMALL.quiet, "work-mark " + line.mark), el("span", "work-name", line.name), words);
  if (line.review) {
    if (item.canOpen && item.check.reviewItem) row.append(button("Open", "work-link", () => go(reviewHash(current, item.check.reviewItem))));
    return [row];
  }
  if (!line.output) return [row];
  const key = `check:${item.id}:${n}`;
  const box = el("pre", "", line.output);
  const failing = line.mark === "bad";
  const control = button("Output", "work-link", () => {
    box.hidden = !box.hidden;
    control.setAttribute("aria-expanded", String(!box.hidden));
    (box.hidden ? foldedTools : unfolded).add(key);
    (box.hidden ? unfolded : foldedTools).delete(key);
  });
  box.hidden = failing ? foldedTools.has(key) : !unfolded.has(key);
  control.setAttribute("aria-expanded", String(!box.hidden));
  row.append(control);
  return [row, box];
}

function checkRow(item) {
  const row = item.check;
  const live = row.mark === "checking" || row.mark === "fixing";
  const opens = row.lines.length > 0;
  const fold = el(opens ? "details" : "div", "work-row");
  const head = el(opens ? "summary" : "div", "work-head");
  const words = el("span", "work-words");
  words.append(el("b", "", row.title), el("span", "work-note", row.note));
  head.append(live ? el("span", "work-ring " + row.mark) : icon(CHECK_MARKS[row.mark] || CHECK_MARKS.quiet, "work-mark " + row.mark), words);
  if (item.canSend && row.act) head.append(checkAction(item.id, row.act, row.label, "work-act"));
  fold.append(head);
  if (!opens) return fold;
  head.append(icon("chevronDown", "tool-chevron"));
  const key = "check:" + item.id;
  const body = el("div", "tool-collapse");
  const inner = el("div", "tool-collapse-inner work-lines");
  inner.append(...row.lines.flatMap((line, n) => checkLine(item, line, n)));
  if (item.canSend && row.links.length) {
    const links = el("div", "work-again");
    links.append(...row.links.map((look) => checkAction(item.id, look, CHECK_LOOKS[look], "work-link")));
    inner.append(links);
  }
  body.append(inner);
  bindDisclosure(fold, head, key, body, unfolded.has(key));
  fold.append(body);
  return fold;
}

function providerShort(id) {
  return providerInfo(id)?.short || (id === "codex" ? "Codex" : id === "claude" ? "Claude" : id);
}

function planTally(concerns) {
  return ["gap", "risk", "note"]
    .map((level) => {
      const n = concerns.filter((c) => c.level === level).length;
      return n === 0 ? "" : n === 1 ? `1 ${level}` : `${n} ${level}s`;
    })
    .filter(Boolean)
    .join(" · ");
}

function planAction(body, label, key, primary) {
  const control = button(label, primary ? "primary" : "", async () => {
    control.disabled = true;
    await act(current, "plan", body, key, { 409: "That plan check is no longer available." });
    control.disabled = false;
  });
  return control;
}

function planCard(by, reviewState, running, opinion, reviewers, mayAct, itemId, canSend) {
  const steps = Array.isArray(opinion?.steps) ? opinion.steps : [];
  const concerns = Array.isArray(opinion?.concerns) ? opinion.concerns : [];
  const error = typeof opinion?.error === "string" ? opinion.error : "";
  const isReady = reviewState === null || reviewState === undefined;
  const isRunning = reviewState === "Running" && Boolean(running);
  const isStopped = reviewState === "Running" && !running;
  const isFailed = reviewState === "Failed";
  const foundCount = !isReady && typeof reviewState === "object" ? Number(reviewState.Found) || 0 : 0;
  const isApproved = !isReady && typeof reviewState === "object" && foundCount === 0;
  const isConcerns = foundCount > 0;
  const tone = isReady || isStopped ? "quiet" : isRunning ? "busy" : isApproved ? "good" : isConcerns ? "warn" : "bad";
  const status = isRunning
    ? "Asking " + providerShort(by)
    : isStopped
      ? "Stopped"
      : isApproved
        ? "No gaps"
        : isConcerns
          ? planTally(concerns)
          : isFailed
            ? "Unavailable"
            : "";

  const card = el("section", "card checks plan " + tone);
  const head = el("div", "checks-head plan-head");
  const title = el("div", "plan-title");
  if (!isReady) title.append(logo(by));
  title.append(el("h3", "", `Plan · ${steps.length} steps`));
  head.append(title, isReady ? el("span", "plan-note", "Read-only check") : el("span", "checks-chip " + tone, status));
  card.append(head);

  if (isFailed) {
    card.append(el("p", "plan-error", error));
  } else if (isConcerns) {
    const list = el("div", "plan-list");
    for (const concern of concerns) {
      const level = concern.level === "gap" || concern.level === "risk" ? concern.level : "note";
      const word = level === "gap" ? "Gap" : level === "risk" ? "Risk" : "Note";
      const row = el("div", "plan-row");
      const dot = el("span", "plan-dot " + level);
      dot.title = word;
      dot.setAttribute("aria-label", word);
      row.append(dot, el("span", "plan-text", concern.comment || ""));
      list.append(row);
    }
    card.append(list);
  } else {
    const list = el("div", "plan-list");
    for (const step of steps) {
      const row = el("div", "plan-row");
      row.append(el("span", "plan-step-mark"), el("span", "plan-text", step));
      list.append(row);
    }
    card.append(list);
  }

  if (mayAct && canSend) {
    const actionKey = itemId ? "plan:" + itemId : "plan:offer";
    if (isRunning) {
      const bar = el("div", "actions plan-actions is-single");
      bar.append(planAction({ action: "cancel", item: itemId }, "Cancel", actionKey, false));
      card.append(bar);
    } else if (isReady) {
      const bar = el("div", "actions plan-actions");
      const buildBtn = planAction({ action: "build" }, "Build now", actionKey, false);
      const askGroup = el("div", "plan-ask-group");
      let currentPick = by;
      let picker = null;
      const askBtn = button("", "primary plan-ask-btn", async () => {
        askBtn.disabled = true;
        if (picker) picker.disabled = true;
        await act(current, "plan", { action: "ask", by: currentPick }, actionKey, { 409: "That plan check is no longer available." });
        askBtn.disabled = false;
        if (picker) picker.disabled = false;
      });
      askBtn.append(logo(currentPick), el("span", "", "Ask " + providerShort(currentPick)));
      askGroup.append(askBtn);
      if (Array.isArray(reviewers) && reviewers.length > 1) {
        const wrap = el("div", "plan-ask-pick");
        wrap.append(icon("chevronDown"));
        picker = el("select");
        picker.setAttribute("aria-label", "Choose who reviews");
        for (const id of reviewers) {
          const opt = el("option", "", providerShort(id));
          opt.value = id;
          opt.selected = id === currentPick;
          picker.append(opt);
        }
        picker.addEventListener("change", () => {
          currentPick = picker.value;
          planReviewers.set(current, currentPick);
          askBtn.replaceChildren(logo(currentPick), el("span", "", "Ask " + providerShort(currentPick)));
        });
        wrap.append(picker);
        askGroup.append(wrap);
      }
      bar.append(buildBtn, askGroup);
      card.append(bar);
    } else {
      const bar = el("div", "actions plan-actions");
      const left = isApproved
        ? planAction({ action: "ask", by }, "Ask again", actionKey, false)
        : planAction({ action: "build" }, "Build anyway", actionKey, false);
      const right = isApproved
        ? planAction({ action: "build" }, "Build now", actionKey, true)
        : isConcerns
          ? planAction({ action: "revise", item: itemId }, "Revise plan", actionKey, true)
          : planAction({ action: "ask", by }, "Retry", actionKey, true);
      bar.append(left, right);
      card.append(bar);
    }
  }
  return card;
}

function planOfferCard(offer, picked, canSend) {
  return planCard(picked, null, false, { steps: offer.steps, concerns: [], error: "" }, offer.reviewers || [], true, "", canSend);
}

function planItemCard(item, canSend) {
  const by = String(item.reviewBy || "claude").toLowerCase();
  const opinion = item.opinion || { steps: [], concerns: [], error: "", running: false, act: false };
  return planCard(by, item.reviewState, opinion.running, opinion, [], Boolean(opinion.act), item.id, canSend);
}

function reviewHash(thread, itemId) {
  return "review=" + encodeURIComponent(decodeURIComponent(thread)) + "&i=" + encodeURIComponent(itemId);
}

function reviewFindingKey(f) {
  return JSON.stringify([f.path || "", Number(f.line) || 0, f.note || ""]);
}

function reviewPlural(n) {
  return n === 1 ? "" : "s";
}

const SEVERITIES = ["critical", "high", "medium", "low"];

function reviewSeverityMeta(severity) {
  const key = SEVERITIES.includes(severity) ? severity : "medium";
  return [key[0].toUpperCase() + key.slice(1), "is-" + key];
}

function reviewSeverityCounts(comments) {
  return SEVERITIES.map((key) => comments.filter((c) => c.severity === key).length);
}

function reviewChip(label, cls, pulse) {
  const chip = el("span", "rv-chip " + cls);
  if (pulse) chip.append(el("span", "rv-pulse"));
  chip.append(el("span", "", label));
  return chip;
}

function reviewSeverityChips(counts) {
  const wrap = el("div", "rv-chips");
  SEVERITIES.forEach((key, at) => {
    if (counts[at] > 0) wrap.append(reviewChip(`${counts[at]} ${key}`, "is-" + key));
  });
  return wrap;
}

function reviewCard(item) {
  const r = item.review || {};
  const by = String(r.by || item.reviewBy || "codex").toLowerCase();
  const byLabel = r.byLabel || providerShort(by);
  const state = item.reviewState;
  const isRunning = state === "Running" && Boolean(r.running);
  const isStopped = state === "Running" && !r.running;
  const isFailed = state === "Failed";
  const isFound = state && typeof state === "object" && state.Found !== undefined;
  const foundCount = isFound ? Number(state.Found) || 0 : 0;
  const counts = Array.isArray(r.severities) ? r.severities : [0, r.bugs || 0, r.risks || 0, r.notes || 0];
  const fileCount = Number(r.files) || 0;
  const added = Number(r.added) || 0;
  const removed = Number(r.removed) || 0;
  const canOpen = item.canOpen !== false;

  const card = button("", "card rv-card" + (isFailed ? " is-failed" : "") + (canOpen ? "" : " is-static"), () => {
    if (canOpen) go(reviewHash(current, item.id));
  });
  if (!canOpen) card.disabled = true;

  const head = el("div", "rv-card-head");
  const title = el("div", "rv-card-title");
  title.append(logo(by), el("span", "rv-card-name", item.text || "Review the changes"));
  let statusNode;
  if (isRunning) statusNode = reviewChip("running", "is-busy", true);
  else if (isStopped) statusNode = reviewChip("stopped", "is-quiet");
  else if (isFailed) statusNode = reviewChip("failed", "is-bad");
  else if (foundCount === 0 || !counts.some((n) => n > 0)) statusNode = reviewChip("no issues", "is-good");
  else statusNode = reviewSeverityChips(counts);
  head.append(title, statusNode);
  card.append(head);

  let summaryText = "";
  if (isRunning) {
    summaryText = fileCount > 0 ? `${byLabel} is reading ${fileCount} file${reviewPlural(fileCount)}` : `${byLabel} is reading the changes…`;
  } else if (isStopped) {
    summaryText = "Review stopped before finishing.";
  } else if (isFailed) {
    summaryText = String(r.error || "").trim();
  } else if (foundCount === 0) {
    summaryText = r.summary || "No issues found in the reviewed changes.";
  } else if (isFound) {
    if (r.summary) summaryText = r.summary;
    else if (!counts.some((n) => n > 0)) summaryText = "All flagged findings were dismissed.";
    else summaryText = r.firstTitle || r.firstNote || "";
  }
  if (summaryText) card.append(ticked(el("p", "rv-card-summary"), summaryText));

  const foot = el("div", "rv-card-foot");
  let metaText = `${byLabel} · read only`;
  if (fileCount > 0) {
    metaText += ` · ${fileCount} file${reviewPlural(fileCount)} · +${added} \u2212${removed}`;
  } else if (isFound) {
    const count = Number(r.comments) || 0;
    metaText += count === 0 ? " · no comments" : count === 1 ? " · 1 comment" : ` · ${count} comments`;
  }
  foot.append(el("span", "rv-card-meta", metaText));
  if (canOpen) {
    const open = el("span", "rv-card-open");
    open.append(el("span", "", "Open review"), icon("chevron", "rv-open-ico"));
    foot.append(open);
  }
  card.append(foot);
  return card;
}

function entry(item) {
  if (item.kind === "approval") return approval(item);
  if (item.kind === "check") return checkRow(item);
  if (item.kind === "review") return reviewCard(item);
  if (item.kind === "opinion") return planItemCard(item, item.canSend);
  if (item.kind === "tool") return toolNode(item, false);
  if (item.kind === "child") {
    if (isJobCard(item)) return jobCard(item);
    const child = button("", "child", () => go(threadHash(item.thread, activeMac())));
    const agent = item.agent;
    child.append(agent ? mark(agent, agent.status) : el("span", "status-dot"), el("span", "name", item.text));
    if (agent) child.append(el("span", "state", STATUS_LABELS[agent.status] || agent.status));
    return child;
  }
  const media = Array.isArray(item.media) ? item.media : [];
  if (item.kind === "assistant") {
    const fileEntries = media.filter((m) => !m.attachment);
    const opts = fileEntries.length ? { threadId: current, itemId: item.id, entries: fileEntries } : null;
    const pictures = item.attachments ? ` [${item.attachments} image${item.attachments > 1 ? "s" : ""}]` : "";
    return markdown(item.text + pictures, opts);
  }
  if (item.kind === "user") return userBubble(item);
  if (item.peer) return peerRow(item);
  const pictures = item.attachments ? ` [${item.attachments} image${item.attachments > 1 ? "s" : ""}]` : "";
  if (item.kind === "notice" && /^(Context compacted|Compacted the earlier conversation$|Compacted .* tokens$)/.test(item.text)) {
    const row = el("div", "compacted");
    row.append(icon("compact"), el("span", "", item.text));
    return row;
  }
  const opened = item.kind === "notice" && /^Opened #(\d+) · (.*)$/.exec(item.text);
  if (opened && /^https:\/\/[^/]+\/[^/]+\/[^/]+\/pull\/\d+$/.test(item.detail)) return openedPull(Number(opened[1]), opened[2]);
  return el("div", item.kind, item.text + pictures);
}

function openedPull(number, title) {
  const row = el("div", "work-row");
  const head = el("div", "work-head");
  const words = el("span", "work-words");
  words.append(el("b", "", "Opened #" + number), el("span", "work-note", title));
  head.append(icon("pr", "work-mark good"), words, button("Open", "work-link", () => go(prHash(current, number))));
  row.append(head);
  return row;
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
  const images = Array.isArray(item.media) ? item.media.filter((m) => m.attachment) : [];
  if (!images.length && item.attachments) files.push(item.attachments + (item.attachments > 1 ? " images" : " image"));
  const bubble = el("div", "user");
  if (text) bubble.append(el("div", "", text));
  if (images.length) {
    const grid = el("div", images.length === 1 ? "media-grid is-single" : "media-grid");
    for (const img of images) grid.append(mediaThumbNode(current, item.id, img));
    bubble.append(grid);
  }
  if (files.length) {
    const chips = el("div", "sent-files");
    chips.append(...files.map((name) => el("span", "sent-file", name)));
    bubble.append(chips);
  }
  if (!item.dispatch) return bubble;
  const { provider, model, why } = item.dispatch;
  const name = model === "default" ? providerInfo(provider)?.short || provider : labelForModel(provider, model);
  const line = el("div", "dispatch");
  line.append(logo(provider), el("span", "", "Dispatching to " + name));
  if (why) line.append(el("span", "dispatch-why", "\u00a0· " + why));
  const turn = el("div", "user-turn");
  turn.append(bubble, line);
  return turn;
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

function diffCounts(added, removed) {
  const counts = el("span", "diff-counts");
  counts.append(el("span", "add", `+${added}`), el("span", "del", `−${removed}`));
  return counts;
}

function changesCard(thread, added, removed) {
  const card = el("div", "thread-changes");
  const review = button("", "row changes-review", () => go("changes=" + thread));
  review.append(icon("diff", "glyph"), el("span", "name", "Review changes"), diffCounts(added, removed), chevron());
  card.append(review);
  apiAction(`/api/threads/${thread}/changes`).then((data) => {
    const files = data.files || [];
    if (!files.length) return;
    const head = el("div", "changes-line changes-head");
    head.append(el("span", "name", plural(data.totals.files, "file") + " changed"), diffCounts(data.totals.added, data.totals.removed));
    const rows = files.slice(0, 4).map((file) => {
      const row = el("div", "changes-line");
      row.append(el("span", "changes-path", file.path), diffCounts(file.added, file.removed));
      return row;
    });
    if (data.totals.files > rows.length) rows.push(el("div", "changes-line hint", `${data.totals.files - rows.length} more`));
    review.querySelector(".diff-counts").remove();
    card.prepend(head, ...rows);
    if (pinnedToBottom && current === thread) content.scrollTop = content.scrollHeight;
  }).catch(() => {});
  return card;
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
  const macId = activeMac();
  const canSendHere = mayOn("send", macId);
  const locked = Boolean(thread && (thread.archived || thread.closed || !canSendHere));
  readonlyBar.classList.toggle("is-visible", locked);
  readonlyBar.setAttribute("aria-hidden", String(!locked));
  readonlyBar.inert = !locked;
  if (!locked) return;
  const mac = isRemoteMac(macId) ? macInfo(macId) : null;
  byId("readonly-text").textContent = thread.closed
    ? `This project is closed on ${mac?.name || "your Mac"}`
    : thread.archived
      ? "This thread is archived"
      : mac && may("send")
        ? `${macShortName(mac.name)} only lets this Mac look`
        : "This device can only look";
  unarchiveBtn.hidden = !canSendHere || !thread.archived || Boolean(thread.parent);
  unarchiveBtn.disabled = sending.has("unarchive" + current);
  document.documentElement.style.setProperty("--composer-h", `${readonlyBar.offsetHeight + 12}px`);
}

function headerFromThread(thread) {
  byId("title").textContent = thread.captain?.name || thread.title || "";
  const { word, tone } = threadStatusMeta(thread, thread.status);
  subtitle(word, thread.group === "finished" ? "finished" : tone);
  byId("agent").hidden = true;
}

function threadHeaderCapabilities(thread) {
  if (!thread) return {};
  const macId = activeMac();
  const remote = isRemoteMac(macId);
  const locked = Boolean(thread.archived || thread.closed);
  const canSendHere = mayOn("send", macId);
  return {
    macId,
    remote,
    locked,
    canSendHere,
    showStop: canSendHere && !locked && Boolean(thread.busy || workers),
    showFiles: !remote && Boolean(thread.hasFolder),
    showChanges: !remote && Boolean(thread.hasRepo),
    showRun: !remote && !locked && mayOn("approve", macId),
    showNew: canSendHere && !thread.closed,
    showModel: canSendHere && !locked,
    showAsk: !remote && !locked && Boolean(thread.canAsk) && mayOn("approve", macId),
  };
}

function syncThreadHeaderActions(thread) {
  const caps = threadHeaderCapabilities(thread);
  const hasMore = Boolean(thread);
  stopBtn.hidden = !caps.showStop;
  stopBtn.disabled = sending.has("stop" + current);
  threadMoreBtn.hidden = !hasMore;
  pillDivider.hidden = !(caps.showStop && hasMore);
  headerActions.hidden = !caps.showStop && !hasMore;
}

function openLaterSheet(thread) {
  const send = (when) => {
    closeActionSheet(false);
    if (current !== thread.id) return;
    sendHeld = false;
    sendWhen = when;
    composer.requestSubmit();
  };
  const card = el("div", "group flat");
  const now = button("", "row", () => send(null));
  now.append(icon("arrowUp", "glyph"), el("span", "name", "Send now"));
  card.append(now);
  for (const time of thread.laterTimes) {
    const row = button("", "row", () => send(time.name));
    row.append(icon("clockCircle", "glyph"), el("span", "name", time.name), el("span", "row-status", time.at));
    card.append(row);
  }
  const pick = el("div", "row later-pick");
  const input = el("input");
  input.type = "datetime-local";
  input.setAttribute("aria-label", "Pick a time");
  const set = button("Set", "job-btn is-small", () => send(Math.floor(new Date(input.value).getTime() / 1000)));
  set.disabled = true;
  input.addEventListener("input", () => (set.disabled = !(new Date(input.value).getTime() > Date.now())));
  pick.append(input, set);
  card.append(pick);
  openActionSheet("Send later", [card]);
}

function laterBubble(thread, waiting, canSend) {
  const node = el("div", "user", waiting.text || "Image");
  const line = el("div", waiting.held ? "later-line is-held" : "later-line");
  line.append(icon("clockCircle", "glyph"), el("span", "", waiting.when));
  if (canSend) {
    const ask = (action) => act(thread, `later/${waiting.id}`, { action }, "later" + waiting.id, { 409: "It was already sent or removed." });
    line.append(
      button("Send now", "job-btn is-small", () => ask("send")),
      button("Remove", "job-btn is-small", () => confirm("Remove this message?") && ask("remove")),
    );
  }
  node.append(line);
  return node;
}

function openSnoozeSheet(thread, macId) {
  const card = el("div", "group flat");
  for (const time of thread.snoozeTimes) {
    const row = button("", "row", async () => {
      closeActionSheet(false);
      if (!(await snooze(thread.id, time.name, macId))) return;
      note(`Snoozed until ${time.until}`, "good", async () => {
        if ((await snooze(thread.id, null, macId)) && thread.settled) act(thread.id, "settle", {}, "settle" + thread.id, {}, macId);
      }, "Undo");
    });
    row.append(icon("clockCircle", "glyph"), el("span", "name", time.name), el("span", "row-status", time.at));
    card.append(row);
  }
  openActionSheet("Snooze", [card]);
}

function openFolderSheet(thread, macId) {
  const card = el("div", "group flat");
  const own = thread.folderId || null;
  for (const folder of [...thread.folders, { id: null, name: "No folder" }]) {
    const on = folder.id === own;
    const row = button("", "row", async () => {
      closeActionSheet(false);
      if (on || !(await moveToFolder(thread.id, folder.id, macId))) return;
      const text = !folder.id ? "Took out of the folder" : thread.pinned ? `Goes to ${folder.name} when unpinned` : `Added to ${folder.name}`;
      note(text, "good", () => moveToFolder(thread.id, own, macId), "Undo");
    });
    row.setAttribute("aria-pressed", String(on));
    row.append(icon(folder.id ? "folder" : "minus", "glyph"), el("span", "name", folder.name), ...(on ? [icon("check", "glyph")] : []));
    card.append(row);
  }
  openActionSheet("Move to folder", [card]);
}

function openThreadActionsSheet() {
  const thread = activeThread;
  if (!thread || view.name !== "thread") return;
  const caps = threadHeaderCapabilities(thread);
  const card = el("div", "group flat");

  if (caps.showChanges) {
    const row = button("", "row", () => {
      closeActionSheet(false);
      go("changes=" + decodeURIComponent(current));
    });
    const added = thread.changes?.added || 0;
    const removed = thread.changes?.removed || 0;
    const trailing = el("span", "row-trailing");
    if (added > 0 || removed > 0) {
      const counts = el("span", "diff-counts");
      counts.append(el("span", "add", `+${added}`), el("span", "del", `−${removed}`));
      trailing.append(counts);
    }
    trailing.append(icon("chevron", "row-chevron"));
    row.append(icon("diff", "glyph"), el("span", "name", "Changes"), trailing);
    card.append(row);
  }

  if (caps.showFiles) {
    const row = button("", "row", () => {
      closeActionSheet(false);
      go(filesHash(current, ""));
    });
    row.append(icon("folder", "glyph"), el("span", "name", "Files"), icon("chevron", "row-chevron"));
    card.append(row);
  }

  if (caps.showChanges) {
    const row = button("", "row", () => {
      closeActionSheet(false);
      go(pullsHash(current));
    });
    row.append(icon("pr", "glyph"), el("span", "name", "Pull request"), chevron());
    card.append(row);
  }

  if (caps.showRun && terminalAllowed) {
    const row = button("", "row", () => {
      closeActionSheet(false);
      go("terminal=" + current);
    });
    row.append(icon("term", "glyph"), el("span", "name", "Terminal"), chevron());
    card.append(row);
  }

  if (caps.showRun) {
    const row = button("", "row", () => {
      if (thread.scriptRunning && !terminalAllowed) {
        closeActionSheet(false);
        go("run=" + current);
      } else openRunSheet();
    });
    const label = el("span", "label");
    label.append(el("span", "name", "Run"), el("span", "meta", thread.scriptRunning ? "Running script" : "Terminal and scripts"));
    row.append(icon("play", "glyph"), label, icon("chevron", "row-chevron"));
    card.append(row);
  }

  if (caps.showModel) {
    const choice = currentChoice();
    const prov = providerInfo(choice.provider);
    const modelText = labelForModel(choice.provider, choice.model, choice.modelLabel);
    const effortText = levelWord(choice);
    const modelSummary = [prov ? providerDisplayName(prov) : "", modelText, effortText, optionWords(choice)].filter(Boolean).join(" · ");
    const busy = Boolean(thread.busy);
    const row = button("", "row", () => {
      closeActionSheet(false);
      openPicker();
    });
    row.disabled = busy || (!catalogLoaded && !choice.provider);
    const ico = choice.provider ? (choice.model === "auto" ? icon("shuffle", "glyph") : logo(choice.provider)) : icon("cube", "glyph");
    const label = el("span", "label");
    label.append(
      el("span", "name", "Change model"),
      el("span", "meta meta-clip", busy ? (modelSummary ? `Available after this turn · ${modelSummary}` : "Available after this turn") : modelSummary),
    );
    row.append(ico, label, icon("chevron", "row-chevron"));
    card.append(row);
  }

  if (caps.showAsk) {
    const asks = thread.approvals === "Asks first";
    const row = button("", "row", () => {
      closeActionSheet(false);
      act(current, "approvals", { mode: "ask" }, "approvals" + current, {});
    });
    row.disabled = asks || sending.has("approvals" + current);
    const label = el("span", "label");
    label.append(
      el("span", "name", asks ? "Asks first" : "Ask first in this thread"),
      el("span", "meta", asks ? "Change it on your Mac" : thread.approvals === "Runs freely" ? "Runs freely now" : "Risky commands wait for you"),
    );
    row.append(icon("shield", "glyph"), label);
    card.append(row);
  }

  if (caps.showModel && thread.folders?.length) {
    const row = button("", "row", () => openFolderSheet(thread, caps.macId));
    row.append(icon("folder", "glyph"), el("span", "name", "Move to folder"), chevron());
    card.append(row);
  }

  if (caps.showModel && thread.snoozed) {
    const row = button("", "row", () => {
      closeActionSheet(false);
      snooze(thread.id, null, caps.macId);
    });
    row.append(icon("alarm", "glyph"), el("span", "name", "Wake now"));
    card.append(row);
  } else if (caps.showModel && thread.snoozeTimes?.length) {
    const row = button("", "row", () => openSnoozeSheet(thread, caps.macId));
    row.disabled = Boolean(thread.snoozeWaits);
    row.append(icon("clockCircle", "glyph"), el("span", "name", "Snooze"), thread.snoozeWaits ? el("span", "row-status", "Answer it first") : chevron());
    card.append(row);
  }

  if (caps.showNew) {
    const row = button("", "row", () => {
      closeActionSheet(false);
      if (thread.project) go(newHash(thread.project, caps.macId));
      else if (!thread.captain && !thread.walled && !caps.remote) go(newHash(NO_PROJECT.id, "home"));
      else openProjectSheet();
    });
    row.append(icon("compose", "glyph"), el("span", "name", "New thread"), icon("chevron", "row-chevron"));
    card.append(row);
  }

  const projects = caps.remote ? (envListings.get(caps.macId)?.data?.projects || []) : projectsCache;
  const about = [
    placeName(new Map(projects.map((p) => [p.id, p.name])), thread),
    caps.remote ? macInfo(caps.macId)?.name : "",
    caps.showModel ? "" : [threadProviderTitle(thread), thread.modelLabel].filter(Boolean).join(" · "),
  ].filter(Boolean).join(" · ");
  const used = Array.isArray(thread.used) ? thread.used : [];
  openActionSheet("More", [...[about, ...used].filter(Boolean).map((line) => el("p", "hint", line)), card]);
}

function localSyncWarning(data) {
  const pr = data?.pr;
  if (!pr || pr.state !== "OPEN") return "";
  const headDiff = Boolean(data.localHead && pr.head && data.localHead !== pr.head);
  const dirty = Boolean(data.dirty);
  if (headDiff && dirty) return "Local commits and uncommitted changes aren\u2019t in this PR yet. Merging won\u2019t include them.";
  if (headDiff) return "Local commits aren\u2019t on this PR yet. Merging only merges what\u2019s pushed.";
  if (dirty) return "Uncommitted local changes aren\u2019t in this PR yet. Merging won\u2019t include them.";
  return "";
}

function splitFilePath(path) {
  const raw = String(path || "");
  const slash = raw.lastIndexOf("/");
  if (slash === -1) return ["", raw];
  return [raw.slice(0, slash), raw.slice(slash + 1)];
}

function hideChangesBar() {
  changesBar.classList.remove("is-visible");
  changesBar.setAttribute("aria-hidden", "true");
  changesBar.inert = true;
}

function prAction(data) {
  if (!data.hasRepo || data.prError) return null;
  const pr = data.pr;
  const openPr = pr && pr.state === "OPEN" ? pr : null;
  const hasFiles = (data.threadFiles ?? data.files?.length ?? 0) > 0;
  if (!openPr && !hasFiles) return null;
  if (!openPr) {
    if (data.walled) return { text: "Walled thread", label: "Create PR" };
    if (data.onDefaultBranch) return { text: data.branch ? `On ${data.branch}` : "On default branch", label: "Create PR" };
    return { text: pr ? "Ready for a new pull request" : "No pull request yet", label: "Create PR", run: () => openCreatePrSheet(data) };
  }
  const failed = openPr.checks.filter((c) => c.state === "failed").length;
  if (failed > 0) {
    const fixing = Boolean(data.fixing) || (changesFixing && changesFixingThread === current);
    return {
      text: fixing ? `${data.provider || "Agent"} is fixing it` : `${failed} ${failed === 1 ? "check" : "checks"} failed`,
      label: fixing ? "Fixing\u2026" : "Fix failing checks",
      run: fixing ? null : () => runPrFix(openPr),
      merge: openPr.mergeable && !fixing && !data.walled ? () => openMergeSheet(openPr, data) : null,
    };
  }
  if (openPr.checks.some((c) => c.state === "pending")) {
    return { text: "Checks running", label: "Merge", run: openPr.mergeable && !data.walled ? () => openMergeSheet(openPr, data) : null };
  }
  if (openPr.draft) return { text: "Draft pull request", label: "Merge" };
  if (openPr.conflicting) return { text: "Merge conflicts", label: "Merge" };
  if (data.walled) return { text: "Walled thread", label: "Merge" };
  return { text: "Ready to merge", label: "Merge", run: () => openMergeSheet(openPr, data) };
}

function plural(n, word) {
  return `${n} ${word}${n === 1 ? "" : "s"}`;
}

function gitStep(data) {
  if (!may("approve") || data.gitBlocked || !data.hasRepo) return null;
  if (data.toCommit > 0) return "commit";
  if (data.unpushed > 0 && data.branch && data.localHead) return "push";
  return null;
}

function syncChangesBar(data) {
  const live = Boolean(view.name === "changes" && data && !data.readonly && may("send"));
  const offered = live && may("approve") ? data.undo : null;
  undoBtn.hidden = !offered;
  undoBtn.onclick = offered ? () => openUndoSheet(offered) : null;
  if (view.name === "changes") headerActions.hidden = !offered;
  if (!live) return hideChangesBar();
  const busy = actionInFlight.has(`git:${current}`);
  const step = gitStep(data);
  let action = prAction(data);
  if (action?.run && action.label !== "Fix failing checks" && !may("approve")) {
    action = { text: action.label === "Create PR" ? "Create it on your Mac" : data.pr?.unfinished ? action.text : "Merge on your Mac", label: action.label };
  }
  if (!step && data.toCommit > 0 && data.gitBlocked && data.pr?.state !== "OPEN" && !data.walled) {
    action = { text: "Commit once it stops", label: "Commit" };
  }
  if (!step && !action) return hideChangesBar();
  changesBar.classList.toggle("is-form", Boolean(step));
  changesBarText.hidden = Boolean(step);
  changesBarBtn.hidden = false;
  commitMessage.hidden = step !== "commit";
  changesBarAlt.hidden = !(step && action?.run);
  changesBarAlt.textContent = step ? action?.label || "" : "";
  changesBarAlt.onclick = step ? action?.run || null : null;
  changesBarAlt.disabled = busy;
  if (step === "commit") {
    if (commitMessage.dataset.thread !== current || document.activeElement !== commitMessage) {
      commitMessage.value = commitDrafts.get(current) ?? (data.title || "").slice(0, 200);
    }
    commitMessage.dataset.thread = current;
    commitMessage.oninput = () => {
      commitDrafts.set(current, commitMessage.value);
      changesBarBtn.disabled = changesBarAlt.disabled = busy || !commitMessage.value.trim();
    };
    changesBarBtn.textContent = busy ? "Committing…" : "Commit";
    if (may("approve") && !data.onDefaultBranch && !data.prError && data.pr?.state !== "OPEN") {
      changesBarAlt.hidden = false;
      changesBarAlt.textContent = "Commit, push & PR";
      changesBarAlt.disabled = busy || !commitMessage.value.trim();
      changesBarAlt.onclick = () => runCommit(data, true);
    }
    changesBarBtn.disabled = busy || !commitMessage.value.trim();
    changesBarBtn.onclick = () => runCommit(data);
  } else if (step === "push") {
    changesBarBtn.textContent = busy ? "Pushing\u2026" : `Push ${plural(data.unpushed, "commit")} to origin/${data.branch}`;
    changesBarBtn.disabled = busy;
    changesBarBtn.onclick = () => runPush(data);
  } else {
    changesBarText.textContent = action.text;
    changesBarBtn.textContent = action.label;
    changesBarBtn.disabled = !action.run;
    changesBarBtn.onclick = action.run || null;
    if (action.merge && may("approve")) {
      changesBarBtn.textContent = "Fix";
      changesBarAlt.hidden = false;
      changesBarAlt.textContent = "Merge";
      changesBarAlt.onclick = action.merge;
    }
  }
  showChangesBar();
}

function showChangesBar() {
  changesBar.classList.add("is-visible");
  changesBar.setAttribute("aria-hidden", "false");
  changesBar.inert = false;
}

async function runGit(action, body) {
  const thread = current;
  const key = `git:${thread}`;
  if (actionInFlight.has(key)) return null;
  actionInFlight.add(key);
  if (changesData) syncChangesBar(changesData);
  let made = null;
  try {
    made = await apiAction(`/api/threads/${thread}/${action}`, body, 125000);
  } catch (error) {
    if (error?.status === 401) signedOut();
    else note(error?.message || "That did not go through. Try again.", "error");
  }
  if (current === thread) await poll();
  actionInFlight.delete(key);
  if (current === thread && changesData) syncChangesBar(changesData);
  return made;
}

const UNHOOKED = "Git hooks were skipped, because a fix nobody has read or a fork could have changed them";

async function runCommit(data, openPr = false) {
  const thread = current;
  const message = commitMessage.value.trim();
  if (!message) return;
  commitMessage.blur();
  const files = data.toCommit;
  const made = await runGit("commit", { message, version: data.version });
  if (!made) return;
  commitDrafts.delete(thread);
  const [sha, ...subject] = String(made.commit || "").split(" ");
  committed = { thread, sha, subject: subject.join(" "), files };
  if (made.unhooked) note(UNHOOKED);
  if (current === thread && view.name === "changes" && changesData) {
    showChanges(changesData);
    if (openPr) openCreatePrSheet(changesData);
  }
}

async function runPush(data) {
  const made = await runGit("push", { head: data.localHead, branch: data.branch });
  if (!made) return;
  committed = null;
  note(`Pushed to origin/${made.branch}${made.unhooked ? `. ${UNHOOKED}` : ""}`, "good");
  if (view.name === "changes" && changesData) showChanges(changesData);
}

function confirmSheet(title, ask, yes, no, run) {
  const go = button(yes, "sheet-btn danger", () => {
    closeActionSheet(true);
    run();
  });
  const keep = button(no, "sheet-btn", () => closeActionSheet(true));
  openActionSheet(title, [el("p", "sheet-ask", ask), go, keep]);
}

function openUndoSheet(undo) {
  const one = undo.files === 1;
  const said = String(undo.message || "").replace(/[.!?\s]+$/, "");
  const before = said ? `before "${said}"` : "before the last turn";
  confirmSheet(
    "Undo the last turn?",
    `${plural(undo.files, "file")} ${one ? "goes back to how it was" : "go back to how they were"} ${before}. Edits you made to ${one ? "it" : "them"} since are lost too.`,
    `Undo ${plural(undo.files, "file")}`,
    one ? "Keep it" : "Keep them",
    async () => {
      const made = await runGit("undo", { item: undo.item, files: undo.files });
      if (made) note(`Undid ${plural(made.files, "file")}`, "good");
    },
  );
}

function openDiscardSheet(file) {
  confirmSheet(
    "Discard this file\u2019s changes?",
    `${file.path} goes back to the last commit, and a new file is deleted. The thread notes how to get it back.`,
    "Discard changes",
    "Keep it",
    async () => {
      const made = await runGit("discard", { path: file.path, seen: file.seen });
      if (made) note(`Discarded ${splitFilePath(made.path)[1]}`, "good");
    },
  );
}

function committedCard(data, done) {
  const section = el("section", "block");
  section.append(el("div", "commit-ok", `Committed ${done.sha}`));
  const card = el("div", "group");
  const row = el("div", "row");
  const label = el("span", "label");
  label.append(
    el("span", "name", done.subject),
    el("span", "meta", `${plural(done.files, "file")}, just now${data.unpushed > 0 ? ", not pushed" : ""}`),
  );
  row.append(label);
  card.append(row);
  section.append(card);
  return section;
}

function clock(seconds) {
  const s = Math.max(0, Math.floor(seconds || 0));
  const tail = `${String(Math.floor(s / 60) % 60)}:${String(s % 60).padStart(2, "0")}`;
  return s < 3600 ? tail : `${Math.floor(s / 3600)}:${tail.padStart(5, "0")}`;
}

function runState(run) {
  if (run.running) return `Running for ${clock(run.seconds)}`;
  const how = run.ended === "finished" ? "Finished" : run.ended === "stopped" ? "Stopped" : `Failed, ${run.ended},`;
  return `${how} after ${clock(run.seconds)}`;
}

async function startScript(script) {
  const thread = current;
  const key = `run:${thread}`;
  if (actionInFlight.has(key)) return;
  actionInFlight.add(key);
  try {
    await apiAction(`/api/threads/${thread}/run`, { script });
    viewCache.delete("run:" + thread);
    if (current === thread) {
      if (view.name === "run") await poll();
      else go("run=" + thread);
    }
  } catch (error) {
    if (error?.status === 401) signedOut();
    else note(error?.message || "Could not run the script.", "error");
  } finally {
    actionInFlight.delete(key);
  }
}

function portRow(port) {
  const form = el("form", "port-row");
  const input = el("input", "port-field");
  input.type = "text";
  input.inputMode = "numeric";
  input.pattern = "[0-9]*";
  input.maxLength = 5;
  input.placeholder = "Port, such as 3000";
  input.setAttribute("aria-label", "Port of a running app");
  input.value = port || "";
  const go = el("button", "sheet-btn primary", "Open");
  go.type = "submit";
  form.append(input, go);
  form.onsubmit = (event) => {
    event.preventDefault();
    if (input.value) openPreview(Number(input.value));
  };
  return form;
}

function openPortSheet() {
  openActionSheet("Open a running app", [
    el("p", "sheet-ask", "Type the port your app is running on."),
    portRow(),
  ]);
}

async function openPreview(port) {
  const thread = current;
  const copy = el("p", "sheet-ask");
  copy.append(loadingLine("96%"), loadingLine("78%"), loadingLine("42%"));
  const controls = ["Open app", "Stop sharing"].map((text, i) => {
    const control = el("button", i ? "sheet-btn danger" : "sheet-btn primary", text);
    control.disabled = true;
    return control;
  });
  const loading = openActionSheet("Open a running app", [loadingBlock(copy, ...controls)]);
  let data;
  try {
    data = await apiAction(`/api/threads/${thread}/preview`, { port });
  } catch (error) {
    if (error?.status === 401) return signedOut();
    if (!actionSheetOpen || actionSheetToken !== loading) return;
    openActionSheet("Open a running app", [el("p", "sheet-warn", error?.message || "Could not open the app."), portRow(port)]);
    return;
  }
  if (!actionSheetOpen || actionSheetToken !== loading) return;
  const secure = location.protocol === "https:";
  const link = el("a", "sheet-btn primary sheet-link", "Open app");
  link.href = `${location.protocol}//${location.hostname}:${secure ? data.tlsPort : data.port}/__leo/open?ticket=${data.ticket}${secure ? "&secure=1" : ""}`;
  link.target = "_blank";
  link.rel = "noopener";
  link.onclick = () => setTimeout(() => closeActionSheet(true), 300);
  const stop = button("Stop sharing", "sheet-btn danger", () => stopPreview(thread));
  openActionSheet(`Port ${port} is ready`, [
    el("p", "sheet-ask", "Opens in your browser. Only this phone can see it, until you stop sharing, 12 hours pass or Leo quits."),
    link,
    stop,
  ]);
}

async function stopPreview(thread) {
  closeActionSheet(true);
  try {
    await apiAction(`/api/threads/${thread}/preview/stop`, {});
    note("Stopped sharing the app", "good");
    if (current === thread && view.name === "run") await poll();
  } catch (error) {
    if (error?.status === 401) return signedOut();
    note(error?.message || "Could not stop sharing.", "error");
  }
}

function isJobCard(item) {
  return typeof item?.detail === "string" && item.detail.startsWith("job · ");
}

function fmtJobElapsed(startedAt) {
  const secs = Math.max(0, Math.floor(Date.now() / 1000) - Number(startedAt || 0));
  if (secs < 60) return `${secs}s`;
  if (secs < 3600) return `${Math.floor(secs / 60)} min`;
  const hours = Math.floor(secs / 3600);
  const mins = Math.floor((secs % 3600) / 60);
  return mins === 0 ? `${hours} hr` : `${hours} hr ${mins} min`;
}

function refreshButton() {
  const refresh = button("", "pr-pill-btn", async () => {
    refresh.classList.add("is-turning");
    refresh.disabled = true;
    await Promise.all([poll(), new Promise((done) => setTimeout(done, 800))]);
    refresh.classList.remove("is-turning");
    refresh.disabled = false;
  });
  refresh.append(icon("refresh", "glyph"), el("span", "", "Refresh"));
  return refresh;
}
function refreshJobClocks() {
  if (view.name !== "thread") return;
  for (const node of content.querySelectorAll(".job-elapsed[data-started]")) {
    node.textContent = fmtJobElapsed(node.dataset.started);
  }
}

setInterval(refreshJobClocks, 15000);

function jobDot(tone, pulse) {
  const dot = el("span", "job-dot");
  if (tone) dot.classList.add(tone);
  if (pulse) dot.classList.add("is-pulse");
  dot.setAttribute("aria-hidden", "true");
  return dot;
}

function prefillJobFix(text) {
  if (!text) return;
  const key = draftKey();
  const next = message.value.trim() ? `${message.value}\n\n${text}` : text;
  message.value = next;
  unsent.set(key, next);
  updateComposerControls(true);
  message.focus();
}

async function stopCaptainJob(captainId, workerId) {
  const key = "jobstop" + workerId;
  if (sending.has(key)) return;
  sending.add(key);
  if (viewCache.has(viewKey(view))) showThread(viewCache.get(viewKey(view)));
  try {
    await apiAction(`/api/threads/${encodeURIComponent(captainId)}/jobs/${encodeURIComponent(workerId)}/stop`, {});
    shown = "";
    poll();
  } catch (error) {
    if (error?.status === 401) return signedOut();
    note(error?.message || "Could not stop that job.", "error");
  } finally {
    sending.delete(key);
    if (viewCache.has(viewKey(view))) showThread(viewCache.get(viewKey(view)));
  }
}

function jobCard(item) {
  const project = item.detail.slice("job · ".length).trim();
  const job = item.job;
  const openWorker = () => go(threadHash(item.thread, activeMac()));
  if (!job || !item.isLatestJob) {
    const card = el("div", "job-card is-compact");
    const top = el("div", "job-top");
    top.append(jobDot("muted", false), el("span", "job-title is-clip is-muted", item.text));
    if (project) top.append(el("span", "job-chip", project));
    const open = button("Open", "job-btn is-small", openWorker);
    top.append(open);
    card.append(top);
    return card;
  }
  const waiting = job.status === "waiting";
  const running = job.status === "running";
  const stopping = job.status === "stopping" || Boolean(item.stopping);
  const dotTone = job.busy ? "agent" : job.status === "failed" ? "bad" : job.status === "done" ? "good" : "muted";
  const card = el("div", waiting ? "job-card is-waiting" : "job-card");
  const top = el("div", "job-top");
  top.append(jobDot(dotTone, running), el("span", "job-title", item.text));
  if (project) top.append(el("span", "job-chip", project));
  card.append(top);
  if (waiting) card.append(el("div", "job-needs", "Needs you"));
  if (job.busy) {
    const meta = el("div", "job-meta");
    const parts = [];
    if (job.model) parts.push(job.model);
    if (job.tier) parts.push(job.tier);
    meta.textContent = parts.join(" · ");
    if (job.startedAt) {
      if (parts.length) meta.append(" · ");
      const clock = el("span", "job-elapsed", fmtJobElapsed(job.startedAt));
      clock.dataset.started = String(job.startedAt);
      meta.append(clock);
    }
    if (meta.textContent) card.append(meta);
    if (Array.isArray(job.helpers) && job.helpers.length) {
      const tree = el("div", "job-tree");
      for (const helper of job.helpers) {
        const row = el("div", "job-helper");
        const hTone = helper.status === "running" ? "agent" : helper.status === "done" ? "good" : helper.status === "failed" ? "bad" : "muted";
        row.append(jobDot(hTone, helper.status === "running"), el("span", "job-helper-name", helper.name));
        if (helper.model) row.append(el("span", "job-helper-model", helper.model));
        tree.append(row);
      }
      card.append(tree);
    }
    const btns = el("div", "job-btns");
    btns.append(button("Open", "job-btn", openWorker));
    if (item.canSend) {
      const stop = button(stopping ? "Stopping…" : "Stop", "job-btn is-stop", () => stopCaptainJob(current, item.thread));
      stop.disabled = stopping;
      btns.append(stop);
    }
    card.append(btns);
    return card;
  }
  if (job.report) {
    const v = el("div", `job-verdict is-${job.verdictTone || "neutral"}`, job.verdict);
    card.append(v);
    if (job.verdictDetail) card.append(el("div", "job-meta", job.verdictDetail));
    if (item.jobOpen) {
      const box = el("div", "job-report");
      box.append(markdown(job.report, null));
      const linkRow = el("div", "job-report-foot");
      linkRow.append(button("Open thread", "job-open-link", openWorker));
      box.append(linkRow);
      card.append(box);
    }
    const btns = el("div", "job-btns");
    btns.append(button(item.jobOpen ? "Hide report" : "Read report", "job-btn", () => {
      if (openJobReports.has(item.id)) openJobReports.delete(item.id);
      else openJobReports.add(item.id);
      if (viewCache.has(viewKey(view))) showThread(viewCache.get(viewKey(view)));
    }));
    if (job.hasProblems && item.canSend && job.fixPrompt) {
      btns.append(button("Fix these", "job-btn", () => prefillJobFix(job.fixPrompt)));
    }
    card.append(btns);
    return card;
  }
  const stateLabel = job.status === "failed" ? "Failed" : job.status === "cancelled" ? "Cancelled" : job.status === "stopped" ? "Stopped" : "Done";
  card.append(el("div", job.status === "failed" ? "job-meta is-bad" : "job-meta", [job.model, stateLabel].filter(Boolean).join(" · ")));
  const btns = el("div", "job-btns");
  btns.append(button("Open", "job-btn", openWorker));
  card.append(btns);
  return card;
}

async function openRunSheet() {
  const thread = current;
  const showTerm = terminalAllowed;
  const canFetchRun = mayOn("approve", activeMac()) && Boolean(activeThread?.canRun);
  const loading = openActionSheet("Run on your Mac", [loadingBlock(loadingGroup(loadingRows("script").slice(0, canFetchRun ? 3 : 1)))]);
  const [runRes, termRes] = await Promise.allSettled([
    canFetchRun ? apiAction(`/api/threads/${thread}/run`) : Promise.resolve(null),
    showTerm ? apiAction("/api/terminals") : Promise.resolve(null),
  ]);
  if (runRes.status === "rejected" && runRes.reason?.status === 401) return signedOut();
  if (termRes.status === "rejected" && termRes.reason?.status === 401) return signedOut();
  if (!actionSheetOpen || actionSheetToken !== loading) return;
  const data = runRes.status === "fulfilled" ? runRes.value : null;
  const termList = termRes.status === "fulfilled" && Array.isArray(termRes.value?.terminals) ? termRes.value.terminals : null;
  const termAllowedNow = showTerm && !(termRes.status === "rejected" && termRes.reason?.status === 403);
  const card = el("div", "group flat");
  if (termAllowedNow) {
    const count = termList ? termList.length : 0;
    const row = button("", "row", () => {
      closeActionSheet(false);
      go("terminal=" + thread);
    });
    const label = el("span", "label");
    label.append(el("span", "name", "Terminal"), el("span", "meta", count ? `${count} open` : "Open a shell"));
    row.append(icon("term", "glyph term-run-ico"), label, icon("chevron", "row-chevron"));
    card.append(row);
  } else {
    const row = button("", "row term-disabled", () => {});
    row.disabled = true;
    const label = el("span", "label");
    label.append(
      el("span", "name", "Terminal"),
      el("span", "meta", "Off for this phone. On your Mac: Settings, Environments, this phone, Terminal."),
    );
    row.append(icon("term", "glyph"), label);
    card.append(row);
  }
  if (data) {
    if (data.run?.running) {
      const row = button("", "row", () => {
        closeActionSheet(false);
        go("run=" + thread);
      });
      const label = el("span", "label");
      label.append(el("span", "name", "Running script"), el("span", "meta meta-clip", `${data.run.script} \u00b7 ${runState(data.run)}`));
      row.append(icon("play", "glyph"), label, icon("chevron", "row-chevron"));
      card.append(row);
    }
    for (const script of data.scripts) {
      if (data.run?.running && data.run.script === script) continue;
      const row = button("", "row", () => {
        closeActionSheet(true);
        startScript(script);
      });
      row.disabled = Boolean(data.blocked);
      const label = el("span", "label");
      label.append(el("span", "name script-name", script), el("span", "meta", "Saved script"));
      row.append(icon("play", "glyph"), label);
      card.append(row);
    }
    if (data.run && !data.run.running) {
      const row = button("", "row", () => {
        closeActionSheet(false);
        go("run=" + thread);
      });
      const label = el("span", "label");
      label.append(el("span", "name", "Last output"), el("span", "meta meta-clip", `${data.run.script} \u00b7 ${runState(data.run)}`));
      row.append(icon("file", "glyph"), label, icon("chevron", "row-chevron"));
      card.append(row);
    }
    if (data.sharing) {
      const row = button("", "row", () => stopPreview(thread));
      const label = el("span", "label");
      label.append(el("span", "name", `Stop sharing port ${data.sharing}`), el("span", "meta", "Your app is open to this phone"));
      row.append(icon("stop", "glyph"), label);
      card.append(row);
    }
  }
  const runWarn = data?.blocked || (canFetchRun && runRes.status === "rejected" ? runRes.reason?.message || "Could not load the scripts." : "");
  const nodes = runWarn ? [el("p", "sheet-warn", runWarn)] : [];
  if (card.childElementCount) nodes.push(card);
  if (data) {
    nodes.push(el("p", "setting-footer", data.scripts.length ? "Add or change scripts on your Mac." : "No saved scripts yet. Add them on your Mac."));
    if (!data.blocked) nodes.push(el("h3", "port-title", "Open a running app"), portRow());
  }
  openActionSheet("Run on your Mac", nodes);
}

function showRun(data) {
  viewCache.set("run:" + current, data);
  const run = data.run;
  const thread = current;
  runStop.hidden = !run?.running || !may("approve");
  headerActions.hidden = runStop.hidden;
  runStop.onclick = async () => {
    runStop.disabled = true;
    try {
      await apiAction(`/api/threads/${thread}/run/stop`, {});
    } catch (error) {
      if (error?.status === 401) return signedOut();
      note(error?.message || "Could not stop the script.", "error");
    }
    if (current === thread) await poll();
    runStop.disabled = false;
  };
  byId("title").textContent = run?.script || "Run";
  if (!run) {
    hideChangesBar();
    draw(data, () => [stateCard("Nothing has run yet", "Choose a script with the Run button in the thread.", stateIcon("play"))], "run:none:" + thread);
    return;
  }
  let box = content.querySelector(".run-view");
  if (!box || box.dataset.thread !== thread) {
    box = el("section", "block run-view");
    box.dataset.thread = thread;
    const live = el("div", "run-live");
    live.append(el("span", "run-dot"), el("span", "run-state"));
    box.append(live, el("p", "file-note"), el("pre", "run-output"));
    content.replaceChildren(box);
    shown = "run:" + thread;
  }
  const [live, hint, output] = box.children;
  live.dataset.state = run.running ? "running" : run.ended === "finished" || run.ended === "stopped" ? "done" : "failed";
  live.lastChild.textContent = runState(run);
  hint.textContent = run.redacted ? "Lines that looked like secrets were hidden." : "";
  hint.hidden = !run.redacted;
  const text = run.output || (run.running ? "Waiting for output\u2026" : "It printed nothing.");
  if (output.textContent !== text) {
    const follow = content.scrollHeight - content.scrollTop - content.clientHeight < 80;
    output.textContent = text;
    if (follow) content.scrollTop = content.scrollHeight;
  }
  const offered = !data.blocked && (run.running || data.scripts.includes(run.script));
  if (!may("approve") || (!offered && !data.sharing)) return hideChangesBar();
  const port = run.running ? Number(run.output.match(/(?:localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1?\]):(\d{4,5})/)?.[1]) || 0 : 0;
  changesBar.classList.toggle("is-form", !run.running || Boolean(data.sharing));
  changesBarText.hidden = !run.running || Boolean(data.sharing);
  commitMessage.hidden = true;
  changesBarBtn.hidden = !offered;
  changesBarAlt.hidden = !data.sharing;
  changesBarAlt.textContent = `Stop sharing port ${data.sharing}`;
  changesBarAlt.onclick = data.sharing ? () => stopPreview(thread) : null;
  changesBarText.textContent = port ? `Running on port ${port}` : "Running an app?";
  changesBarBtn.textContent = run.running ? (port ? "Open app" : "Open a port") : "Run again";
  changesBarBtn.disabled = false;
  changesBarBtn.onclick = !run.running ? () => startScript(run.script) : port ? () => openPreview(port) : openPortSheet;
  showChangesBar();
}

const TERM_SENTINEL = "\u200b";
const HEX_COLOR_RE = /^#[0-9a-fA-F]{6}$/;
const PORT_MATCH_RE = /(?:localhost|127\.0\.0\.1):(\d{2,5})\b/g;
const utf8Encoder = new TextEncoder();

let terminalAllowed = false;
const termState = {
  epoch: 0,
  id: 0,
  thread: "",
  list: [],
  rev: "",
  lines: [],
  cursor: null,
  appCursor: false,
  bracketed: false,
  cols: 46,
  rows: 24,
  port: 0,
  pinned: true,
  timer: 0,
  fetching: false,
  starting: false,
  disabled: false,
  kbWanted: false,
  kbOpen: false,
  mods: { ctrl: false, alt: false, shift: false },
  inputQueue: "",
  inputSending: false,
  composing: false,
  composed: "",
  skipInputUntil: 0,
  skipKind: "",
  emptied: false,
  creating: false,
  failed: 0,
  stale: false,
  resizeObserver: null,
  vvBound: false,
  padOrigin: null,
  padPointerId: null,
  padWay: null,
  padPull: 0,
  padTimer: 0,
};
const termEls = {
  screen: null,
  lines: null,
  probe: null,
  input: null,
  slot: null,
  openBtn: null,
  openPort: null,
  tools: null,
  scroll: null,
  kbBtn: null,
  modBtns: {},
};

function setTerminalAllowed(value) {
  if (typeof value !== "boolean" || value === terminalAllowed) return;
  terminalAllowed = value;
  if (view.name === "thread" && activeThread && !isRemoteMac(activeMac())) {
    syncThreadHeaderActions(activeThread);
  }
}

function sliceUtf8(text, maxBytes) {
  let bytes = 0;
  let out = "";
  for (const ch of text) {
    const len = utf8Encoder.encode(ch).length;
    if (bytes + len > maxBytes) break;
    out += ch;
    bytes += len;
  }
  return out || text.slice(0, 1);
}

function threadTerminal(list) {
  return list.find((t) => t.here) || null;
}

function fetchTerminals() {
  return apiAction("/api/terminals?thread=" + current);
}

function termHeaderFromInfo(info) {
  if (view.name !== "terminal") return;
  const titleEl = byId("title");
  const subEl = byId("subtitle");
  if (!info) {
    titleEl.textContent = "Terminal";
    subEl.textContent = "";
    return;
  }
  titleEl.textContent = "Terminal";
  subEl.textContent = info.folder || info.path || "";
  byId("agent").hidden = true;
}

function syncTerminalTabs() {
  const tabs = content.querySelector(".term-tabs");
  if (!tabs) return;
  const names = new Map();
  const selected = tabs.querySelector('[aria-pressed="true"]');
  const focused = tabs.contains(document.activeElement);
  tabs.replaceChildren(...termState.list.map((term) => {
    const label = term.here ? term.shell || "Shell" : term.folder || term.shell || "Shell";
    const count = (names.get(label) || 0) + 1;
    names.set(label, count);
    const tab = button(count > 1 ? `${label} ${count}` : label, "segment", () => {
      if (term.id !== termState.id) selectTerminal(term.id);
    });
    tab.setAttribute("aria-pressed", String(term.id === termState.id));
    tab.title = term.path || label;
    return tab;
  }));
  const active = tabs.querySelector('[aria-pressed="true"]');
  if (active) {
    if (focused && selected) active.focus({ preventScroll: true });
    if (active.offsetLeft < tabs.scrollLeft || active.offsetLeft + active.offsetWidth > tabs.scrollLeft + tabs.clientWidth) {
      tabs.scrollLeft = active.offsetLeft - tabs.offsetLeft;
    }
  }
}

function renderTermLoading() {
  const screen = el("div", "term-screen");
  const lines = el("div", "term-lines");
  lines.append(...["35%", "72%", "61%", "48%", "28%", "38%"].map((width) => loadingLine(width, "term-line")));
  screen.append(loadingBlock(lines));
  content.replaceChildren(screen);
  termEls.screen = null;
  termEls.lines = null;
  termEls.probe = null;
  termEls.input = null;
  termEls.slot = null;
  termEls.openBtn = null;
  termEls.openPort = null;
  termEls.tools = null;
  termEls.scroll = null;
  termEls.kbBtn = null;
  termEls.modBtns = {};
}

function showTermOff() {
  stopTermTimers();
  termState.disabled = true;
  termState.id = 0;
  termState.rev = "";
  termState.lines = [];
  termMoreBtn.hidden = true;
  headerActions.hidden = true;
  termHeaderFromInfo(null);
  const wrap = el("div", "term-empty-wrap");
  wrap.append(stateCard("Terminal is off for this phone", "Turn it on at your Mac, in Settings, Environments.", stateIcon("term")));
  content.replaceChildren(wrap);
  termEls.screen = null;
  termEls.lines = null;
  termEls.input = null;
}

function showTermEmpty() {
  stopTermTimers();
  termState.emptied = true;
  termState.id = 0;
  termState.rev = "";
  termState.lines = [];
  termState.cursor = null;
  termState.port = 0;
  termMoreBtn.hidden = false;
  headerActions.hidden = false;
  termHeaderFromInfo(null);
  const wrap = el("div", "term-empty-wrap");
  const createBtn = button("New terminal", "sheet-btn primary term-empty-btn", () => createTerminalForThread());
  wrap.append(stateCard("No terminal open", "Start a shell in this thread\u2019s folder.", stateIcon("term"), createBtn));
  content.replaceChildren(wrap);
  termEls.screen = null;
  termEls.lines = null;
  termEls.input = null;
}

function stopTermPad() {
  clearTimeout(termState.padTimer);
  termState.padTimer = 0;
  termState.padOrigin = null;
  termState.padPointerId = null;
  termState.padWay = null;
  termState.padPull = 0;
}

function stopTermTimers() {
  clearTimeout(termState.timer);
  termState.timer = 0;
  termState.fetching = false;
  stopTermPad();
}

function bindTermViewport() {
  if (termState.vvBound || !window.visualViewport) return;
  termState.vvBound = true;
  window.visualViewport.addEventListener("resize", applyTermViewport);
  window.visualViewport.addEventListener("scroll", applyTermViewport);
}

function unbindTermViewport() {
  if (!termState.vvBound || !window.visualViewport) return;
  termState.vvBound = false;
  window.visualViewport.removeEventListener("resize", applyTermViewport);
  window.visualViewport.removeEventListener("scroll", applyTermViewport);
}

function stopTermView() {
  termState.epoch += 1;
  termState.starting = false;
  termState.disabled = false;
  termState.emptied = false;
  termState.id = 0;
  termState.thread = "";
  termState.rev = "";
  termState.lines = [];
  termState.cursor = null;
  termState.port = 0;
  termState.inputQueue = "";
  termState.inputSending = false;
  termState.mods = { ctrl: false, alt: false, shift: false };
  termState.kbWanted = false;
  stopTermTimers();
  if (termState.resizeObserver) {
    termState.resizeObserver.disconnect();
    termState.resizeObserver = null;
  }
  unbindTermViewport();
  headerEl.style.transform = "";
  content.classList.remove("is-kb");
  document.documentElement.style.removeProperty("--vv-top");
  document.documentElement.style.removeProperty("--vv-h");
  termEls.screen = null;
  termEls.lines = null;
  termEls.probe = null;
  termEls.input = null;
  termEls.slot = null;
  termEls.openBtn = null;
  termEls.openPort = null;
  termEls.tools = null;
  termEls.scroll = null;
  termEls.kbBtn = null;
  termEls.modBtns = {};
}

function applyTermViewport() {
  if (view.name !== "terminal") return;
  const vv = window.visualViewport;
  const top = vv ? Math.max(0, Math.round(vv.offsetTop)) : 0;
  const height = vv ? Math.round(vv.height) : window.innerHeight;
  const kbOpen = height < window.innerHeight - 100;
  termState.kbOpen = kbOpen;
  document.documentElement.style.setProperty("--vv-top", `${top}px`);
  document.documentElement.style.setProperty("--vv-h", `${height}px`);
  headerEl.style.transform = top ? `translateY(${top}px)` : "";
  content.classList.toggle("is-kb", kbOpen);
  if (termEls.kbBtn) {
    termEls.kbBtn.setAttribute("aria-label", kbOpen ? "Hide keyboard" : "Show keyboard");
    termEls.kbBtn.classList.toggle("is-on", kbOpen);
  }
  measureTermGrid();
  if (termState.pinned && termEls.screen) {
    termEls.screen.scrollTop = termEls.screen.scrollHeight;
  }
}

function measureTermGrid(skipSchedule) {
  const screen = termEls.screen;
  const probe = termEls.probe;
  if (!screen || !probe) return false;
  const style = getComputedStyle(screen);
  const padX = (parseFloat(style.paddingLeft) || 0) + (parseFloat(style.paddingRight) || 0);
  const padY = (parseFloat(style.paddingTop) || 0) + (parseFloat(style.paddingBottom) || 0);
  const rect = probe.getBoundingClientRect();
  const charW = rect.width > 0 ? rect.width / 10 : 7.22;
  const lineH = parseFloat(style.lineHeight) || (rect.height > 0 ? rect.height : 20.4);
  const availW = Math.max(0, screen.clientWidth - padX);
  const availH = Math.max(0, screen.clientHeight - padY);
  const cols = Math.max(20, Math.min(200, Math.floor(availW / charW)));
  const rows = Math.max(6, Math.min(100, Math.floor(availH / lineH)));
  const changed = cols !== termState.cols || rows !== termState.rows;
  termState.cols = cols;
  termState.rows = rows;
  if (changed && !skipSchedule && termState.id && !termState.disabled) {
    scheduleTermPoll(60);
  }
  return changed;
}

function syncTermModBtns() {
  for (const mod of ["ctrl", "alt", "shift"]) {
    const btn = termEls.modBtns[mod];
    if (!btn) continue;
    const on = Boolean(termState.mods[mod]);
    btn.classList.toggle("is-on", on);
    btn.setAttribute("aria-pressed", String(on));
  }
}

function clearTermMods() {
  if (!termState.mods.ctrl && !termState.mods.alt && !termState.mods.shift) return;
  termState.mods.ctrl = false;
  termState.mods.alt = false;
  termState.mods.shift = false;
  syncTermModBtns();
}

function toCtrlChar(ch) {
  const code = ch.toUpperCase().charCodeAt(0);
  if (code >= 64 && code <= 95) return String.fromCharCode(code - 64);
  if (ch === " ") return "\x00";
  if (ch === "/") return "\x1f";
  return ch;
}

function applyTermMods(data, clearAfter = true) {
  const { ctrl, alt, shift } = termState.mods;
  if (!ctrl && !alt && !shift) return data;
  let out = data;
  if (shift && out.length === 1) out = out.toUpperCase();
  if (ctrl && out.length === 1) out = toCtrlChar(out);
  if (alt && out.length > 0) out = "\x1b" + out;
  if (clearAfter) clearTermMods();
  return out;
}

function sendComposed(text) {
  const sent = termState.composed;
  let same = 0;
  while (same < sent.length && sent[same] === text[same]) same += 1;
  const erase = "\x7f".repeat(Array.from(sent.slice(same)).length);
  const added = text.slice(same);
  termState.composed = text;
  if (erase || added) queueTermInput(erase + (added ? applyTermMods(added) : ""));
}

function resetTermInputField() {
  const ta = termEls.input;
  if (!ta) return;
  ta.value = TERM_SENTINEL;
  try {
    ta.setSelectionRange(ta.value.length, ta.value.length);
  } catch {}
}

function focusTermInput() {
  const ta = termEls.input;
  if (!ta) return;
  termState.kbWanted = true;
  resetTermInputField();
  ta.focus({ preventScroll: true });
}

function blurTermInput() {
  const ta = termEls.input;
  if (!ta) return;
  termState.kbWanted = false;
  ta.blur();
}

function updateTermScrollMask() {
  const scroll = termEls.scroll;
  if (!scroll) return;
  const max = scroll.scrollWidth - scroll.clientWidth;
  if (max <= 2) {
    scroll.classList.add("is-fit");
    scroll.classList.remove("is-mid", "is-end");
  } else if (scroll.scrollLeft >= max - 4) {
    scroll.classList.add("is-end");
    scroll.classList.remove("is-fit", "is-mid");
  } else if (scroll.scrollLeft > 4) {
    scroll.classList.add("is-mid");
    scroll.classList.remove("is-fit", "is-end");
  } else {
    scroll.classList.remove("is-fit", "is-mid", "is-end");
  }
}

function syncTermOpenPill() {
  if (!termEls.slot || !termEls.openBtn || !termEls.openPort) return;
  const here = termState.list.some((t) => t.id === termState.id && t.here);
  if (termState.port > 0 && here) {
    termEls.openPort.textContent = String(termState.port);
    termEls.openBtn.hidden = false;
    termEls.slot.classList.add("has-open");
  } else {
    termEls.openBtn.hidden = true;
    termEls.slot.classList.remove("has-open");
  }
}

function makeTermKey(label, contentNode, onPress, extraCls) {
  const btn = el("button", "term-key" + (extraCls ? " " + extraCls : ""));
  btn.type = "button";
  btn.setAttribute("aria-label", label);
  if (typeof contentNode === "string") btn.textContent = contentNode;
  else btn.append(contentNode);
  btn.addEventListener("pointerdown", (event) => {
    event.preventDefault();
  });
  if (onPress) btn.addEventListener("click", onPress);
  return btn;
}

function sendTermArrow(way) {
  const { ctrl, alt, shift } = termState.mods;
  const held = 1 + (shift ? 1 : 0) + (alt ? 2 : 0) + (ctrl ? 4 : 0);
  const prefix = held > 1 ? `\x1b[1;${held}` : termState.appCursor ? "\x1bO" : "\x1b[";
  queueTermInput(prefix + way);
  clearTermMods();
}

function skipEcho(kind) {
  termState.skipKind = kind;
  termState.skipInputUntil = performance.now() + 25;
}

function isEcho(kind) {
  return termState.skipKind === kind && performance.now() < termState.skipInputUntil;
}

function repeatTermPad() {
  if (!termState.padWay || view.name !== "terminal" || document.visibilityState !== "visible") return;
  sendTermArrow(termState.padWay);
  const slow = termState.padWay === "A" || termState.padWay === "B" ? 2.5 : 1;
  const delay = Math.max(45, 220 - termState.padPull * 4) * slow;
  termState.padTimer = setTimeout(repeatTermPad, delay);
}

function aimTermPad(next) {
  if (next === termState.padWay) return;
  termState.padWay = next;
  clearTimeout(termState.padTimer);
  termState.padTimer = 0;
  if (next) repeatTermPad();
}

function ensureTermShell() {
  if (termEls.screen && termEls.screen.isConnected) return;
  const screen = el("div", "term-screen");
  const probe = el("span", "term-probe", "0000000000");
  probe.setAttribute("aria-hidden", "true");
  const lines = el("div", "term-lines");
  screen.append(probe, lines);

  termState.composing = false;
  termState.rev = "";
  const input = el("textarea", "term-input");
  input.setAttribute("autocapitalize", "none");
  input.setAttribute("autocorrect", "off");
  input.setAttribute("autocomplete", "off");
  input.setAttribute("spellcheck", "false");
  input.setAttribute("enterkeyhint", "send");
  input.setAttribute("aria-label", "Terminal input");
  input.value = TERM_SENTINEL;

  let tapStart = null;
  screen.addEventListener("pointerdown", (event) => {
    tapStart = [event.clientX, event.clientY];
  });
  screen.addEventListener("pointerup", (event) => {
    if (!tapStart) return;
    const dist = Math.hypot(event.clientX - tapStart[0], event.clientY - tapStart[1]);
    tapStart = null;
    if (dist > 10) return;
    const sel = window.getSelection?.();
    if (sel && String(sel).length > 0) return;
    focusTermInput();
  });
  screen.addEventListener("scroll", () => {
    termState.pinned = screen.scrollHeight - screen.scrollTop - screen.clientHeight < 48;
  }, { passive: true });

  input.addEventListener("compositionstart", () => {
    termState.composing = true;
    termState.composed = "";
  });
  input.addEventListener("compositionend", () => {
    termState.composing = false;
    sendComposed(input.value.replace(/\u200b/g, ""));
    resetTermInputField();
  });
  input.addEventListener("keydown", (event) => {
    if (event.isComposing || termState.composing) return;
    if (event.key === "Enter") {
      event.preventDefault();
      skipEcho("enter");
      resetTermInputField();
      queueTermInput(termState.mods.alt ? "\x1b\r" : "\r");
      clearTermMods();
      return;
    }
    if (event.key === "Backspace") {
      event.preventDefault();
      skipEcho("delete");
      resetTermInputField();
      queueTermInput(termState.mods.alt ? "\x1b\x7f" : "\x7f");
      clearTermMods();
      return;
    }
    if (event.key === "Tab") {
      event.preventDefault();
      const seq = event.shiftKey || termState.mods.shift ? "\x1b[Z" : "\t";
      queueTermInput(termState.mods.alt ? "\x1b" + seq : seq);
      clearTermMods();
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      queueTermInput("\x1b");
      clearTermMods();
      return;
    }
    const arrows = { ArrowUp: "A", ArrowDown: "B", ArrowRight: "C", ArrowLeft: "D" };
    if (arrows[event.key]) {
      event.preventDefault();
      sendTermArrow(arrows[event.key]);
      return;
    }
    if (event.key === "Home") {
      event.preventDefault();
      queueTermInput("\x1b[H");
      return;
    }
    if (event.key === "End") {
      event.preventDefault();
      queueTermInput("\x1b[F");
      return;
    }
    if (event.key === "Delete") {
      event.preventDefault();
      queueTermInput("\x1b[3~");
      return;
    }
    if (event.metaKey) return;
    if (event.ctrlKey && event.key.length === 1) {
      event.preventDefault();
      skipEcho("text");
      const ch = toCtrlChar(event.key);
      queueTermInput(event.altKey || termState.mods.alt ? "\x1b" + ch : ch);
      clearTermMods();
      return;
    }
    if (event.altKey && event.key.length === 1 && !/[@|{}\[\]\\~`#]/.test(event.key)) {
      event.preventDefault();
      skipEcho("text");
      queueTermInput("\x1b" + event.key);
      clearTermMods();
    }
  });
  input.addEventListener("beforeinput", (event) => {
    if (event.isComposing || termState.composing || !event.cancelable) return;
    if (event.inputType === "deleteContentBackward") {
      event.preventDefault();
      if (isEcho("delete")) return;
      skipEcho("delete");
      resetTermInputField();
      queueTermInput(termState.mods.alt ? "\x1b\x7f" : "\x7f");
      clearTermMods();
      return;
    }
    if (event.inputType === "insertLineBreak" || event.inputType === "insertParagraph") {
      event.preventDefault();
      if (isEcho("enter")) return;
      skipEcho("enter");
      resetTermInputField();
      queueTermInput(termState.mods.alt ? "\x1b\r" : "\r");
      clearTermMods();
      return;
    }
    if ((event.inputType === "insertText" || event.inputType === "insertFromPaste") && event.data) {
      event.preventDefault();
      if (isEcho("text")) return;
      resetTermInputField();
      queueTermInput(applyTermMods(event.data));
    }
  });
  input.addEventListener("input", (event) => {
    const raw = input.value;
    if (termState.composing) {
      const typed = raw.replace(/\u200b/g, "");
      if (/^[\x20-\x7e]*$/.test(typed)) sendComposed(typed);
      return;
    }
    const stripped = raw.replace(/\u200b/g, "");
    resetTermInputField();
    const erased = event.inputType === "deleteContentBackward" || raw.length === 0;
    if (isEcho(erased ? "delete" : /^insert(LineBreak|Paragraph)$/.test(event.inputType) ? "enter" : "text")) return;
    if (erased) {
      queueTermInput(termState.mods.alt ? "\x1b\x7f" : "\x7f");
      clearTermMods();
      return;
    }
    if (stripped) {
      queueTermInput(applyTermMods(stripped));
    }
  });
  input.addEventListener("paste", (event) => {
    const text = event.clipboardData?.getData("text");
    if (!text) return;
    event.preventDefault();
    skipEcho("text");
    resetTermInputField();
    queueTermInput(asPaste(text));
  });
  input.addEventListener("focus", () => {
    termState.kbWanted = true;
    applyTermViewport();
  });
  input.addEventListener("blur", () => {
    applyTermViewport();
  });

  const slot = el("div", "term-slot");
  const plusBtn = el("button", "term-plus");
  plusBtn.type = "button";
  plusBtn.setAttribute("aria-label", "New terminal");
  plusBtn.append(icon("plus", ""));
  plusBtn.addEventListener("pointerdown", (event) => event.preventDefault());
  plusBtn.addEventListener("click", () => createTerminalForThread());
  const openBtn = el("button", "term-open");
  openBtn.type = "button";
  openBtn.hidden = true;
  const openPort = el("em", "", "");
  openBtn.append(document.createTextNode("Open app "), openPort);
  openBtn.addEventListener("pointerdown", (event) => event.preventDefault());
  openBtn.addEventListener("click", () => {
    if (termState.port > 0) openPreview(termState.port);
  });
  slot.append(plusBtn, openBtn);

  const tools = el("div", "term-tools");
  const leftPill = el("div", "term-pill");
  leftPill.append(
    makeTermKey("Compose", icon("compose", ""), () => openTermComposeSheet(false)),
  );

  const scrollPill = el("div", "term-pill term-scroll");
  scrollPill.addEventListener("scroll", updateTermScrollMask, { passive: true });
  const ctrlBtn = makeTermKey("Control", icon("ctrl", ""), () => {
    termState.mods.ctrl = !termState.mods.ctrl;
    syncTermModBtns();
  });
  const altBtn = makeTermKey("Alt", icon("alt", ""), () => {
    termState.mods.alt = !termState.mods.alt;
    syncTermModBtns();
  });
  const shiftBtn = makeTermKey("Shift", icon("shift", ""), () => {
    termState.mods.shift = !termState.mods.shift;
    syncTermModBtns();
  });
  termEls.modBtns = { ctrl: ctrlBtn, alt: altBtn, shift: shiftBtn };
  scrollPill.append(
    makeTermKey("Escape", icon("esc", ""), () => {
      queueTermInput("\x1b");
      clearTermMods();
    }),
    ctrlBtn,
    altBtn,
    shiftBtn,
    makeTermKey("Tab", icon("tab", ""), () => {
      const seq = termState.mods.shift ? "\x1b[Z" : "\t";
      queueTermInput(termState.mods.alt ? "\x1b" + seq : seq);
      clearTermMods();
    }),
    makeTermKey("Pipe", "|", () => queueTermInput(applyTermMods("|"))),
    makeTermKey("Slash", "/", () => queueTermInput(applyTermMods("/"))),
    makeTermKey("Dash", "-", () => queueTermInput(applyTermMods("-"))),
    makeTermKey("Tilde", "~", () => queueTermInput(applyTermMods("~"))),
    makeTermKey("Backspace", icon("del", ""), () => {
      queueTermInput(termState.mods.alt ? "\x1b\x7f" : "\x7f");
      clearTermMods();
    }),
    makeTermKey("Paste", icon("paste", ""), () => pasteToTerminal()),
  );

  const padBtn = makeTermKey("Arrow pad", icon("pad", ""), null, "term-pad");
  padBtn.addEventListener("pointerdown", (event) => {
    event.preventDefault();
    try {
      padBtn.setPointerCapture(event.pointerId);
    } catch {}
    termState.padPointerId = event.pointerId;
    termState.padOrigin = [event.clientX, event.clientY];
    termState.padPull = 0;
    termState.padWay = null;
  });
  padBtn.addEventListener("pointermove", (event) => {
    if (!termState.padOrigin || event.pointerId !== termState.padPointerId) return;
    const dx = event.clientX - termState.padOrigin[0];
    const dy = event.clientY - termState.padOrigin[1];
    const far = Math.hypot(dx, dy);
    termState.padPull = Math.min(45, far);
    const next = far < 14 ? null : Math.abs(dx) > Math.abs(dy) ? (dx < 0 ? "D" : "C") : (dy < 0 ? "A" : "B");
    aimTermPad(next);
  });
  for (const name of ["pointerup", "pointercancel", "lostpointercapture"]) {
    padBtn.addEventListener(name, (event) => {
      if (termState.padPointerId !== null && event.pointerId !== undefined && event.pointerId !== termState.padPointerId) return;
      stopTermPad();
    });
  }

  const kbBtn = makeTermKey("Show keyboard", icon("hideKb", ""), () => {
    if (document.activeElement === termEls.input || termState.kbOpen) blurTermInput();
    else focusTermInput();
  });
  const rightPill = el("div", "term-pill");
  rightPill.append(padBtn, kbBtn);

  tools.append(leftPill, scrollPill, rightPill);
  const tabs = el("div", "segments term-tabs");
  tabs.setAttribute("role", "group");
  tabs.setAttribute("aria-label", "Open terminals");
  content.replaceChildren(tabs, screen, slot, tools, input);

  termEls.screen = screen;
  termEls.lines = lines;
  termEls.probe = probe;
  termEls.input = input;
  termEls.slot = slot;
  termEls.openBtn = openBtn;
  termEls.openPort = openPort;
  termEls.tools = tools;
  termEls.scroll = scrollPill;
  termEls.kbBtn = kbBtn;

  syncTermModBtns();
  syncTermOpenPill();
  bindTermViewport();
  if (termState.resizeObserver) termState.resizeObserver.disconnect();
  if (window.ResizeObserver) {
    termState.resizeObserver = new ResizeObserver(() => {
      measureTermGrid();
      updateTermScrollMask();
    });
    termState.resizeObserver.observe(screen);
    termState.resizeObserver.observe(scrollPill);
  }
  applyTermViewport();
  updateTermScrollMask();
}

function applyRunColor(style, prop, color) {
  if (color === null || color === undefined) return;
  if (typeof color === "number" && Number.isInteger(color) && color >= 0 && color <= 15) {
    style[prop] = `var(--ansi-${color})`;
  } else if (color === "fg" || color === "bg") {
    style[prop] = color === "fg" ? "var(--text)" : "var(--page)";
  } else if (typeof color === "string" && HEX_COLOR_RE.test(color)) {
    style[prop] = color;
  }
}

function appendTermRun(parent, text, fg, bg, bold, isCursor) {
  if (!text) return;
  if (!isCursor && fg == null && bg == null && !bold) {
    parent.append(document.createTextNode(text));
    return;
  }
  const span = document.createElement("span");
  if (isCursor) {
    span.className = bold ? "term-cur term-b" : "term-cur";
  } else {
    if (bold) span.className = "term-b";
    applyRunColor(span.style, "color", fg);
    applyRunColor(span.style, "backgroundColor", bg);
  }
  span.textContent = text;
  parent.append(span);
}

function detectTermPort(lines, rows) {
  if (!Array.isArray(lines) || !lines.length) return 0;
  const slice = rows > 0 ? lines.slice(-rows) : lines;
  let found = 0;
  for (const row of slice) {
    if (!Array.isArray(row)) continue;
    let text = "";
    for (const run of row) text += run?.[0] || "";
    PORT_MATCH_RE.lastIndex = 0;
    let match;
    while ((match = PORT_MATCH_RE.exec(text)) !== null) {
      const p = Number(match[1]);
      if (p >= 1 && p <= 65535) found = p;
    }
  }
  return found;
}

function renderTermLines(lines, cursor) {
  const host = termEls.lines;
  const screen = termEls.screen;
  if (!host || !screen) return;
  const selection = window.getSelection();
  termState.stale = Boolean(selection && !selection.isCollapsed && host.contains(selection.anchorNode));
  if (termState.stale) return;
  const frag = document.createDocumentFragment();
  const curRow = Array.isArray(cursor) ? cursor[0] : -1;
  const curCol = Array.isArray(cursor) ? cursor[1] : -1;
  for (let i = 0; i < lines.length; i += 1) {
    const lineDiv = document.createElement("div");
    lineDiv.className = "term-line";
    const runs = Array.isArray(lines[i]) ? lines[i] : [];
    if (i !== curRow || curCol < 0) {
      for (const run of runs) {
        appendTermRun(lineDiv, String(run?.[0] || ""), run?.[1], run?.[2], run?.[3] === 1, false);
      }
    } else {
      let col = 0;
      let drewCursor = false;
      for (const run of runs) {
        const text = String(run?.[0] || "");
        const fg = run?.[1];
        const bg = run?.[2];
        const bold = run?.[3] === 1;
        const chars = Array.from(text);
        if (!drewCursor && curCol >= col && curCol < col + chars.length) {
          const offset = curCol - col;
          if (offset > 0) appendTermRun(lineDiv, chars.slice(0, offset).join(""), fg, bg, bold, false);
          appendTermRun(lineDiv, chars[offset], fg, bg, bold, true);
          if (offset + 1 < chars.length) appendTermRun(lineDiv, chars.slice(offset + 1).join(""), fg, bg, bold, false);
          drewCursor = true;
        } else {
          appendTermRun(lineDiv, text, fg, bg, bold, false);
        }
        col += chars.length;
      }
      if (!drewCursor) {
        if (curCol > col) appendTermRun(lineDiv, " ".repeat(curCol - col), null, null, false, false);
        appendTermRun(lineDiv, " ", null, null, false, true);
      }
    }
    frag.append(lineDiv);
  }
  host.replaceChildren(frag);
  if (termState.pinned) screen.scrollTop = screen.scrollHeight;
}

function scheduleTermPoll(delay) {
  clearTimeout(termState.timer);
  termState.timer = 0;
  if (view.name !== "terminal" || document.visibilityState !== "visible" || !termState.id || termState.disabled) return;
  termState.timer = setTimeout(fetchTermScreen, Math.max(0, delay));
}

async function fetchTermScreen() {
  if (view.name !== "terminal" || document.visibilityState !== "visible" || !termState.id || termState.disabled || termState.fetching) return;
  const epoch = termState.epoch;
  const id = termState.id;
  termState.fetching = true;
  measureTermGrid(true);
  try {
    const data = await apiAction(`/api/terminals/${id}/screen`, {
      cols: termState.cols,
      rows: termState.rows,
      rev: termState.rev,
    }, 10000);
    if (epoch !== termState.epoch || view.name !== "terminal" || termState.id !== id) return;
    termState.appCursor = Boolean(data.appCursor);
    termState.bracketed = Boolean(data.bracketedPaste);
    const prevCursor = termState.cursor;
    termState.cursor = data.cursor || null;
    if (typeof data.rev === "string") termState.rev = data.rev;
    if (termState.failed) note("");
    termState.failed = 0;
    if (Array.isArray(data.lines)) {
      termState.lines = data.lines;
      renderTermLines(termState.lines, termState.cursor);
      termState.port = detectTermPort(termState.lines, termState.rows);
      syncTermOpenPill();
    } else if (termState.stale || JSON.stringify(prevCursor) !== JSON.stringify(termState.cursor)) {
      renderTermLines(termState.lines, termState.cursor);
    }
  } catch (error) {
    if (epoch !== termState.epoch || view.name !== "terminal" || termState.id !== id) return;
    if (error?.status === 401) return signedOut();
    if (error?.status === 403) return showTermOff();
    if (error?.status === 404) {
      termState.fetching = false;
      await handleTermGone();
      return;
    }
    termState.failed += 1;
    note(error?.message || "Cannot reach your Mac. Retrying\u2026", "error");
  } finally {
    if (epoch === termState.epoch) termState.fetching = false;
  }
  if (epoch === termState.epoch && view.name === "terminal" && document.visibilityState === "visible" && termState.id && !termState.disabled) {
    scheduleTermPoll(Math.min(500 * 2 ** termState.failed, 5000));
  }
}

async function queueTermInput(data) {
  if (!data || !termState.id || termState.disabled) return;
  termState.inputQueue += data;
  flushTermInput();
}

async function flushTermInput() {
  if (termState.inputSending || !termState.inputQueue || !termState.id || termState.disabled) return;
  const epoch = termState.epoch;
  const id = termState.id;
  const chunk = sliceUtf8(termState.inputQueue, 8000);
  termState.inputQueue = termState.inputQueue.slice(chunk.length);
  termState.inputSending = true;
  try {
    await apiAction(`/api/terminals/${id}/input`, { data: chunk }, 10000);
    if (epoch !== termState.epoch || termState.id !== id) return;
    termState.inputSending = false;
    if (view.name === "terminal") {
      if (termState.inputQueue) flushTermInput();
      else scheduleTermPoll(60);
    }
  } catch (error) {
    if (epoch !== termState.epoch || termState.id !== id) return;
    termState.inputSending = false;
    termState.inputQueue = "";
    if (error?.status === 401) return signedOut();
    if (error?.status === 403) return showTermOff();
    if (error?.status === 404) {
      await handleTermGone();
      return;
    }
    note(error?.message || "Not sent. Check the terminal before typing again.", "error");
  }
}

function selectTerminal(id, list) {
  if (Array.isArray(list)) termState.list = list;
  const info = termState.list.find((t) => t.id === id) || null;
  stopTermTimers();
  termState.disabled = false;
  termState.emptied = false;
  termState.failed = 0;
  termState.stale = false;
  termState.id = id;
  termState.rev = "";
  termState.lines = [];
  termState.cursor = null;
  termState.appCursor = false;
  termState.bracketed = false;
  termState.port = 0;
  termState.pinned = true;
  termState.inputQueue = "";
  termState.inputSending = false;
  termMoreBtn.hidden = false;
  headerActions.hidden = false;
  termHeaderFromInfo(info);
  ensureTermShell();
  syncTerminalTabs();
  if (termEls.lines) termEls.lines.replaceChildren();
  syncTermOpenPill();
  scheduleTermPoll(0);
}

async function handleTermGone() {
  const epoch = termState.epoch;
  try {
    const data = await fetchTerminals();
    if (epoch !== termState.epoch || view.name !== "terminal") return;
    termState.list = Array.isArray(data?.terminals) ? data.terminals : [];
    showTermEmpty();
  } catch (error) {
    if (epoch !== termState.epoch || view.name !== "terminal") return;
    if (error?.status === 401) return signedOut();
    if (error?.status === 403) return showTermOff();
    showTermEmpty();
  }
}

async function createTerminalForThread(existingList) {
  if (termState.creating) return;
  termState.creating = true;
  const epoch = termState.epoch;
  const shown = termState.id;
  const threadId = decodeURIComponent(current);
  try {
    const created = await apiAction("/api/terminals", { thread: threadId });
    if (epoch !== termState.epoch || view.name !== "terminal") return;
    const id = created?.id;
    let list = Array.isArray(existingList) ? existingList : termState.list;
    try {
      const refreshed = await fetchTerminals();
      if (epoch !== termState.epoch || view.name !== "terminal") return;
      if (Array.isArray(refreshed?.terminals)) list = refreshed.terminals;
    } catch {}
    if (termState.id !== shown) return;
    if (id) selectTerminal(id, list);
    else showTermEmpty();
  } catch (error) {
    if (epoch !== termState.epoch || view.name !== "terminal") return;
    if (error?.status === 401) return signedOut();
    if (error?.status === 403) return showTermOff();
    if (error?.status === 409) {
      note(error?.message || "Too many terminals open.", "error");
      const fallback = threadTerminal(existingList || termState.list);
      if (fallback && !termState.id) selectTerminal(fallback.id, existingList || termState.list);
      else if (!termState.id) showTermEmpty();
      return;
    }
    note(error?.message || "Could not start a terminal.", "error");
    if (!termState.id) showTermEmpty();
  } finally {
    termState.creating = false;
  }
}

async function startTermView() {
  if (view.name !== "terminal" || termState.starting) return;
  if (termState.emptied && termState.thread === current) return;
  if (termState.id && termState.thread === current && !termState.disabled) {
    if (!termEls.screen?.isConnected) {
      ensureTermShell();
      syncTerminalTabs();
    }
    scheduleTermPoll(0);
    return;
  }
  const epoch = termState.epoch;
  termState.starting = true;
  termState.thread = current;
  termState.disabled = false;
  try {
    const data = await fetchTerminals();
    if (epoch !== termState.epoch || view.name !== "terminal") return;
    const list = Array.isArray(data?.terminals) ? data.terminals : [];
    termState.list = list;
    const match = threadTerminal(list);
    if (match) {
      selectTerminal(match.id, list);
    } else {
      await createTerminalForThread(list);
    }
  } catch (error) {
    if (epoch !== termState.epoch || view.name !== "terminal") return;
    if (error?.status === 401) return signedOut();
    if (error?.status === 403) return showTermOff();
    note(error?.message || "Could not load terminals.", "error");
    showTermEmpty();
    termState.emptied = false;
  } finally {
    if (epoch === termState.epoch) termState.starting = false;
  }
}

async function closeTerminalById(id) {
  const epoch = termState.epoch;
  try {
    await apiAction(`/api/terminals/${id}/close`, {});
  } catch (error) {
    if (error?.status === 401) return signedOut();
    if (error?.status === 403) return showTermOff();
    if (error?.status !== 404) {
      note(error?.message || "Could not close terminal.", "error");
      return;
    }
  }
  if (epoch !== termState.epoch || view.name !== "terminal") return;
  termState.list = termState.list.filter((t) => t.id !== id);
  if (termState.id === id) {
    const next = threadTerminal(termState.list);
    if (next) selectTerminal(next.id, termState.list);
    else showTermEmpty();
  } else syncTerminalTabs();
}

async function openTerminalsSheet() {
  const rows = ["65%", "49%"].map((width) => {
    const row = el("div", "term-sheet-row");
    const pick = el("div", "term-sheet-pick");
    const meta = el("div", "term-sheet-meta");
    meta.append(loadingLine(width, "name"), loadingLine("74%", "meta"));
    pick.append(loadingMark("18px", "term-sheet-ico"), meta);
    const close = el("div", "term-row-close");
    close.append(loadingMark("16px"));
    row.append(pick, close);
    return row;
  });
  const loading = openActionSheet("Terminals", [loadingBlock(loadingLine("72px"), loadingGroup(rows))]);
  let list = termState.list;
  try {
    const data = await fetchTerminals();
    if (!actionSheetOpen || actionSheetToken !== loading) return;
    if (Array.isArray(data?.terminals)) {
      list = data.terminals;
      termState.list = list;
      const active = list.find((t) => t.id === termState.id);
      if (active) termHeaderFromInfo(active);
      syncTerminalTabs();
    }
  } catch (error) {
    if (error?.status === 401) return signedOut();
    if (error?.status === 403) {
      closeActionSheet(false);
      return showTermOff();
    }
    if (!actionSheetOpen || actionSheetToken !== loading) return;
    closeActionSheet(true);
    return note(error?.message || "Could not load terminals.", "error");
  }
  const nodes = [];
  const groups = new Map();
  for (const term of list) {
    const folder = term.folder || "Other";
    if (!groups.has(folder)) groups.set(folder, []);
    groups.get(folder).push(term);
  }
  for (const [folder, terms] of groups.entries()) {
    nodes.push(sHeading(folder));
    const card = el("div", "group flat");
    for (const [index, term] of terms.entries()) {
      const label = terms.length > 1 ? `${term.shell || "Terminal"} ${index + 1}` : term.shell || "Terminal";
      const row = el("div", "term-sheet-row" + (term.id === termState.id ? " is-selected" : ""));
      const pick = el("button", "term-sheet-pick");
      pick.type = "button";
      const meta = el("span", "term-sheet-meta");
      meta.append(el("span", "name", label), el("span", "meta", term.path || folder));
      pick.append(icon("term", "term-sheet-ico"), meta);
      pick.addEventListener("click", () => {
        closeActionSheet(false);
        selectTerminal(term.id, list);
      });
      const closeBtn = el("button", "term-row-close");
      closeBtn.type = "button";
      closeBtn.setAttribute("aria-label", `Close ${label}`);
      closeBtn.append(icon("x", ""));
      closeBtn.addEventListener("click", (event) => {
        event.stopPropagation();
        confirmSheet(
          "Close terminal?",
          `${label} in ${term.path || folder} will close.`,
          "Close",
          "Keep open",
          () => closeTerminalById(term.id),
        );
      });
      row.append(pick, closeBtn);
      card.append(row);
    }
    nodes.push(card);
  }
  const actionsCard = el("div", "group flat");
  const newRow = button("", "row chooser-row", () => {
    closeActionSheet(false);
    createTerminalForThread(list);
  });
  newRow.append(icon("plus", "glyph"), el("span", "name", "New terminal"));
  actionsCard.append(newRow);
  nodes.push(actionsCard);
  openActionSheet("Terminals", nodes);
}

function asPaste(text) {
  const plain = text.replace(/\r?\n/g, "\r");
  return termState.bracketed ? `\x1b[200~${plain.replaceAll("\x1b", "")}\x1b[201~` : plain;
}

function sendToTerminal(id, data) {
  if (termState.id === id) queueTermInput(data);
  else note("That terminal closed. Nothing was sent.", "error");
}

function openTermComposeSheet(forPaste, id = termState.id) {
  const restoreKb = termState.kbWanted;
  const wrap = el("label", "sheet-field");
  wrap.append(el("span", "", forPaste ? "Paste your text below" : "Command or text"));
  const field = el("textarea", "term-compose-input");
  field.setAttribute("autocapitalize", "none");
  field.setAttribute("autocorrect", "off");
  field.setAttribute("autocomplete", "off");
  field.setAttribute("spellcheck", "false");
  field.placeholder = forPaste ? "Paste text here" : "Type a command or paste text";
  wrap.append(field);
  const actions = el("div", "sheet-actions");
  const cancel = button("Cancel", "sheet-btn", () => {
    closeActionSheet(false);
    if (restoreKb) focusTermInput();
  });
  const send = button(forPaste ? "Paste" : "Send", "sheet-btn primary", () => {
    const text = field.value;
    closeActionSheet(false);
    if (text) sendToTerminal(id, forPaste ? asPaste(text) : asPaste(text) + "\r");
    if (restoreKb) focusTermInput();
  });
  actions.append(cancel, send);
  openActionSheet(forPaste ? "Paste" : "Compose", [wrap, actions]);
  setTimeout(() => field.focus(), 60);
}

async function pasteToTerminal() {
  const id = termState.id;
  if (navigator.clipboard && typeof navigator.clipboard.readText === "function" && window.isSecureContext) {
    try {
      const text = await navigator.clipboard.readText();
      if (text) sendToTerminal(id, asPaste(text));
      return;
    } catch {}
  }
  openTermComposeSheet(true, id);
}

function checkVisual(state) {
  if (state === "failed") return ["badCircle", "is-bad"];
  if (state === "pending") return ["clockCircle", "is-warn"];
  return ["okCircle", "is-good"];
}

function makeFold(startOpen, innerNode) {
  const fold = el("div", "disclosure-fold" + (startOpen ? " is-open" : ""));
  const inner = el("div", "disclosure-inner");
  inner.append(innerNode);
  fold.append(inner);
  return fold;
}

function toggleFold(btn, fold, chevronNode, open) {
  btn.setAttribute("aria-expanded", String(open));
  fold.classList.toggle("is-open", open);
  chevronNode.classList.toggle("is-open", open);
}

function filesHash(thread, dir) {
  const base = "files=" + encodeURIComponent(decodeURIComponent(thread));
  return dir ? base + "&dir=" + encodeURIComponent(dir) : base;
}

function fileHash(thread, path, line) {
  const base = "file=" + encodeURIComponent(decodeURIComponent(thread)) + "&path=" + encodeURIComponent(path);
  return line ? base + "&line=" + line : base;
}

function syncFileBar(data) {
  const show = Boolean(view.name === "file" && data && !data.readonly && may("send") && !data.error && data.path);
  if (!show) {
    fileBar.classList.remove("is-visible");
    fileBar.setAttribute("aria-hidden", "true");
    fileBar.inert = true;
    fileAskBtn.onclick = null;
    return;
  }
  fileAskBtn.textContent = "Ask about this file";
  fileAskBtn.disabled = false;
  fileAskBtn.onclick = () => {
    const key = encodeURIComponent(decodeURIComponent(fileThread));
    const existing = (unsent.get(key) || "").trimEnd();
    const insertion = data.path + " ";
    unsent.set(key, existing ? `${existing}\n${insertion}` : insertion);
    replace("t=" + encodeURIComponent(decodeURIComponent(fileThread)), "back");
    requestAnimationFrame(() => message.focus());
  };
  fileBar.classList.add("is-visible");
  fileBar.setAttribute("aria-hidden", "false");
  fileBar.inert = false;
}

function renderFilesList(entries, query, more, depth = 0) {
  const frag = document.createDocumentFragment();
  if (!entries.length) {
    frag.append(
      stateCard(
        query ? "No matches" : "No files here",
        query ? "Try a different search. Ignored and secret files are hidden." : "Ignored and secret files are hidden.",
        stateIcon("file"),
      ),
    );
    return frag;
  }
  const card = el("div", "files-list");
  for (const entry of entries) {
    const row = button("", "row file-entry", () => {
      if (entry.isDir) go(filesHash(current, entry.path));
      else go(fileHash(current, entry.path));
    });
    const label = el("span", "label");
    label.append(el("span", "name", entry.name));
    if (query && entry.dir) label.append(el("span", "meta meta-clip", entry.dir));
    row.append(icon(entry.isDir ? "folder" : "file", "glyph"), label);
    if (entry.changed) row.append(el("span", "file-changed", "Changed"));
    const line = el("div", "file-list-line");
    line.append(row);
    if (!entry.isDir || query || depth >= 4) {
      if (entry.isDir) row.append(chevron());
      card.append(line);
      continue;
    }
    const children = el("div", "file-children");
    children.hidden = true;
    const expand = button("", "file-fold", async () => {
      children.hidden = !children.hidden;
      expand.setAttribute("aria-expanded", String(!children.hidden));
      if (children.hidden || children.childElementCount) return;
      children.append(filesLoading(false));
      try {
        const data = await apiAction(`/api/threads/${current}/files?dir=${encodeURIComponent(entry.path)}`);
        children.replaceChildren(renderFilesList(data.entries || [], "", Boolean(data.more), depth + 1));
      } catch (error) {
        if (error?.status === 401) return signedOut();
        children.replaceChildren(el("p", "hint", error?.message || "Could not load this folder. Open it to try again."));
      }
    });
    expand.setAttribute("aria-label", `Expand ${entry.name}`);
    expand.setAttribute("aria-expanded", "false");
    expand.append(icon("chevron", "row-chevron"));
    line.prepend(expand);
    card.append(line, children);
  }
  frag.append(card);
  if (more) {
    frag.append(el("p", "files-footnote", "Showing the first 300 entries. Narrow your search to see more."));
  }
  if (!depth) frag.append(el("p", "files-footnote", "Read only. Ignored and secret files are hidden."));
  return frag;
}

function withWord(text, word) {
  const code = el("span", "found-text");
  const lower = text.toLowerCase();
  const at = lower.length === text.length ? lower.indexOf(word.toLowerCase()) : -1;
  if (at < 0) {
    code.textContent = text;
    return code;
  }
  code.append(text.slice(0, at), el("mark", "", text.slice(at, at + word.length)), text.slice(at + word.length));
  return code;
}

function foundLines(lines, query, more) {
  const block = el("div", "found-lines");
  block.append(sectionLabel("In files"));
  const card = el("div", "files-list");
  let shownPath = "";
  for (const hit of lines) {
    if (hit.path !== shownPath) {
      shownPath = hit.path;
      const head = el("div", "found-file");
      head.append(icon("file", "glyph"), el("span", "name", hit.name));
      if (hit.dir) head.append(el("span", "meta meta-clip", hit.dir));
      card.append(head);
    }
    const row = button("", "found-line", () => go(fileHash(current, hit.path, hit.line)));
    row.setAttribute("aria-label", `${hit.path}, line ${hit.line}: ${hit.text}`);
    row.append(el("span", "file-ln", String(hit.line)), withWord(hit.text, query));
    card.append(row);
  }
  block.append(card);
  if (more) block.append(el("p", "files-footnote", "More matches. Type more to narrow."));
  return block;
}

function filesNodes(data) {
  const entries = Array.isArray(data.entries) ? data.entries : [];
  const lines = Array.isArray(data.lines) ? data.lines : [];
  const nodes = entries.length || !lines.length ? [renderFilesList(entries, data.query || "", Boolean(data.more))] : [];
  if (lines.length) nodes.push(foundLines(lines, data.query || "", Boolean(data.linesMore)));
  return nodes;
}

function filesLoading(searching) {
  const rows = loadingRows(searching ? "file-search" : "file");
  if (!searching) {
    const first = el("div", "file-list-line");
    first.append(loadingMark("36px", "file-fold"), rows[0]);
    rows[0] = first;
  }
  return loadingBlock(loadingGroup(rows));
}

function showFilesSkeleton() {
  const search = el("div", "files-search");
  if (filesQuery) search.append(loadingMark("50%"));
  content.replaceChildren(...(filesQuery ? [search] : []), filesLoading(Boolean(filesQuery)));
}

function showFileSkeleton() {
  const viewer = el("div", "file-view");
  for (const [indent, width] of [[0, "66%"], [0, "45%"], [2, "69%"], [4, "53%"], [2, "37%"], [0, "25%"]]) {
    const row = el("div", "file-line");
    const body = loadingLine(width, "file-code");
    body.style.paddingInlineStart = `${indent}ch`;
    row.append(loadingLine("2ch", "file-ln"), body);
    viewer.append(row);
  }
  content.replaceChildren(loadingBlock(viewer));
}

async function fetchFilesResults(q) {
  const seq = ++filesReqSeq;
  const thread = current;
  const dir = filesDir;
  if (filesResultsEl) filesResultsEl.replaceChildren(filesLoading(Boolean(q)));
  try {
    const params = new URLSearchParams();
    if (!q && dir) params.set("dir", dir);
    if (q) params.set("q", q);
    const qs = params.toString();
    const data = await apiAction(`/api/threads/${thread}/files${qs ? "?" + qs : ""}`, undefined, 15000);
    if (seq !== filesReqSeq || view.name !== "files" || current !== thread || filesDir !== dir) return;
    filesData = data;
    if (filesResultsEl) {
      filesResultsEl.replaceChildren(...filesNodes(data));
    }
  } catch (error) {
    if (seq !== filesReqSeq || view.name !== "files" || current !== thread || filesDir !== dir) return;
    if (error?.status === 401) return signedOut();
    if (filesResultsEl) {
      const retry = error?.status === 403 || error?.status === 404 ? null : button("Retry", "plain-action", () => fetchFilesResults(q));
      filesResultsEl.replaceChildren(
        stateCard("Could not load files", error?.message || "Try again in a moment.", stateIcon("folder"), retry),
      );
    }
  }
}

function showFiles(data) {
  filesData = data;
  subtitle(data.dir ? data.dir : data.title || "");
  if (!filesSearchEl || !filesResultsEl || !content.contains(filesSearchEl)) {
    const input = document.createElement("input");
    input.type = "search";
    input.className = "files-search";
    input.placeholder = "Find files or words…";
    input.autocomplete = "off";
    input.autocapitalize = "none";
    input.setAttribute("aria-label", "Find files or words");
    input.value = filesQuery;
    input.hidden = !filesQuery;
    filesSearchBtn.setAttribute("aria-expanded", String(!input.hidden));
    input.addEventListener("input", () => {
      filesQuery = input.value;
      clearTimeout(filesSearchTimer);
      filesSearchTimer = setTimeout(() => fetchFilesResults(filesQuery.trim()), 200);
    });
    const results = el("section", "block");
    filesSearchEl = input;
    filesResultsEl = results;
    content.replaceChildren(input, results);
  }
  filesSearchBtn.hidden = false;
  headerActions.hidden = false;
  filesResultsEl.replaceChildren(...filesNodes(data));
}

function showFile(data) {
  fileData = data;
  byId("title").textContent = data.name || "File";
  const subParts = [];
  if (data.dir) subParts.push(data.dir);
  subParts.push("read only");
  subtitle(subParts.join(" · "));
  const drawKey = "file:" + JSON.stringify([current, data.path, data.size, data.binary, data.cut, data.redacted, data.readonly, view.line]);
  const drawn = draw(data, () => {
    const nodes = [];
    if (data.binary) {
      nodes.push(stateCard("Binary file", "This file cannot be shown as text on your phone.", stateIcon("file")));
      return nodes;
    }
    if (data.cut) {
      nodes.push(el("p", "file-note", "Cut off to fit your phone. Showing the first part of the file."));
    }
    if (data.redacted) {
      nodes.push(el("p", "file-note", "Lines that looked like secrets were hidden."));
    }
    const lines = Array.isArray(data.lines) ? data.lines : [];
    if (!lines.length) {
      nodes.push(stateCard("Empty file", "This file has no text.", stateIcon("file")));
      return nodes;
    }
    const viewer = el("div", "file-view");
    viewer.setAttribute("role", "region");
    viewer.setAttribute("aria-label", data.name || "File contents");
    for (let i = 0; i < lines.length; i += 1) {
      const row = el("div", i + 1 === view.line ? "file-line is-found" : "file-line");
      row.append(el("span", "file-ln", String(i + 1)), el("span", "file-code", lines[i]));
      viewer.append(row);
    }
    nodes.push(viewer);
    return nodes;
  }, drawKey);
  if (drawn) content.querySelector(".file-line.is-found")?.scrollIntoView({ block: "center" });
  syncFileBar(data);
}

function renderCheckLogContent(box, name) {
  box.replaceChildren();
  const state = changesCheckLogs.get(name);
  if (!state || state.status === "loading") {
    const text = el("div", "check-log-text");
    text.append(...["90%", "65%", "78%", "51%"].map((width) => loadingLine(width)));
    box.append(loadingBlock(loadingLine("71px", "check-log-note"), text));
    return;
  }
  if (state.status === "error") {
    box.append(el("p", "check-log-error", state.error || "Could not load this check log."));
    box.append(button("Retry", "check-log-retry", () => ensureCheckLog(name, box, true)));
    return;
  }
  const data = state.data || {};
  box.append(el("p", "check-log-note", "From GitHub"));
  if (data.cut) box.append(el("p", "check-log-cut", "Earlier lines were cut to fit your phone."));
  const text = typeof data.log === "string" ? data.log : "";
  if (!text.trim()) {
    box.append(el("p", "check-log-empty", "No log output was returned for this check."));
    return;
  }
  const pre = el("pre", "check-log-text", text);
  box.append(pre);
}

async function ensureCheckLog(name, box, force) {
  const existing = changesCheckLogs.get(name);
  if (!force && existing && (existing.status === "loading" || existing.status === "ok")) {
    renderCheckLogContent(box, name);
    return;
  }
  const thread = current;
  changesCheckLogs.set(name, { status: "loading" });
  renderCheckLogContent(box, name);
  try {
    const data = await apiAction(`/api/threads/${thread}/pr/check-log?name=${encodeURIComponent(name)}`, undefined, 35000);
    if (changesThread !== thread) return;
    changesCheckLogs.set(name, { status: "ok", data });
  } catch (error) {
    if (changesThread !== thread) return;
    if (error?.status === 401) return signedOut();
    changesCheckLogs.set(name, { status: "error", error: error?.message || "Could not load this check log." });
  }
  if (changesThread === thread && view.name === "changes") {
    for (const node of content.querySelectorAll(".check-log")) {
      if (node.dataset.checkLog === name) renderCheckLogContent(node, name);
    }
  }
}

function took(seconds) {
  return seconds < 60 ? `${seconds}s` : `${Math.floor(seconds / 60)}m ${seconds % 60}s`;
}

function stepNodes(data, checkState) {
  const looks = {
    failed: ["badCircle", "is-bad", "Failed"],
    running: ["clockCircle", "is-warn", "Running"],
    passed: ["okCircle", "is-good", "Passed"],
    waiting: ["clockCircle", "", "Waiting"],
    skipped: ["minus", "", "Skipped"],
  };
  const line = (url, ic, cls, text, side) => {
    const href = safeHref(url);
    const node = el(href ? "a" : "div", "check-step");
    if (href) {
      node.href = href;
      node.target = "_blank";
      node.rel = "noopener noreferrer";
    }
    node.append(icon(ic, "glyph " + cls), el("span", "check-step-name", text));
    if (side) node.append(el("span", "check-state", side));
    return node;
  };
  const steps = Array.isArray(data.steps) ? data.steps : [];
  const nodes = steps.map((step) => {
    const [ic, cls, word] = looks[step.state] || looks.waiting;
    const timed = (step.state === "failed" || step.state === "passed") && Number.isFinite(step.seconds);
    return line(step.url, ic, cls, step.name, timed ? took(step.seconds) : word);
  });
  if (!steps.length) nodes.push(el("p", "check-words", data.summary || (checkState === "pending" ? "No steps yet" : "No details")));
  if (safeHref(data.url)) nodes.push(line(data.url, "globe", "", data.onGithub ? "Open on GitHub" : "Open check", ""));
  return nodes;
}

function checkSteps(check, at, pr) {
  const thread = current;
  const number = pr.number;
  const key = [thread, number, pr.head, check.link, at, check.name, check.state].join("\n");
  const place = [thread, number, at, check.name].join("\n");
  const box = el("div", "check-steps");
  let timer = 0;
  const fill = () => {
    const state = checkStepsRead.get(key);
    if (state?.data) return box.replaceChildren(...stepNodes(state.data, check.state));
    if (state?.error) return box.replaceChildren(el("p", "check-words", state.error), button("Retry", "check-log-retry", () => load(true)));
    return box.replaceChildren(loadingBlock(...["82%", "64%", "73%"].map((width) => loadingLine(width))));
  };
  const load = async (retry) => {
    const old = checkStepsRead.get(key);
    const due = !old || retry || (old.data && check.state === "pending" && Date.now() - old.at >= STEPS_AGAIN);
    if (due && !old?.loading) {
      const reading = { ...old, error: "", loading: true };
      if (checkStepsRead.size >= 200) checkStepsRead.clear();
      checkStepsRead.set(key, reading);
      fill();
      try {
        const query = `number=${number}&name=${encodeURIComponent(check.name)}&state=${check.state}&at=${at}&head=${encodeURIComponent(pr.head || "")}&link=${encodeURIComponent(check.link || "")}`;
        reading.data = await apiAction(`/api/threads/${thread}/pr/check-steps?${query}`, undefined, 60000);
      } catch (error) {
        if (error?.status === 401) return signedOut();
        if (!reading.data) reading.error = error?.message || "Could not read the steps.";
      }
      reading.loading = false;
      reading.at = Date.now();
      for (const node of content.querySelectorAll(".check-steps")) {
        if (node.dataset.key === key) node.refill();
      }
    }
    clearTimeout(timer);
    if (check.state === "pending") timer = setTimeout(() => box.isConnected && checkStepsOpen.has(place) && load(false), STEPS_AGAIN);
  };
  box.dataset.key = key;
  box.refill = fill;
  fill();
  if (checkStepsOpen.has(place)) load(false);
  return { box, open: checkStepsOpen.has(place), set: (next) => {
    if (!next) return checkStepsOpen.delete(place);
    checkStepsOpen.add(place);
    return load(false);
  } };
}

function checkFold(check, at, pr, cls, parts) {
  const steps = checkSteps(check, at, pr);
  const turn = icon("chevronDown", "row-chevron fold-turn" + (steps.open ? " is-open" : ""));
  const fold = makeFold(steps.open, steps.box);
  const row = button("", cls, () => {
    const next = row.getAttribute("aria-expanded") !== "true";
    toggleFold(row, fold, turn, next);
    steps.set(next);
  });
  row.setAttribute("aria-expanded", String(steps.open));
  row.append(...parts, turn);
  return [row, fold];
}

function showChanges(data) {
  changesData = data;
  viewCache.set("changes:" + current, data);
  subtitle(data.title || "");
  if (data.fixing && changesFixingThread === current) changesFixing = false;
  if (data.prError) {
    changesErrorShown = true;
    note(data.prError, "error", () => poll());
  } else if (data.diffError) {
    changesErrorShown = true;
    note(data.diffError, "error", () => poll());
  } else if (changesErrorShown) {
    changesErrorShown = false;
    note("");
  }
  const files = Array.isArray(data.files) ? data.files : [];
  const filesMore = Math.max(0, Number(data.filesMore) || 0);
  const pr = data.pr;
  const syncWarn = localSyncWarning(data);
  const done = committed && committed.thread === current ? committed : null;
  const canDiscard = may("approve") && !data.gitBlocked;
  const scope = data.scope || "thread";
  const drawKey = "changes:" + JSON.stringify([current, data, done, canDiscard, recall("leo-spacing").hide, [...changesSpacing]]);
  draw(data, () => {
    const browse = el("section", "block");
    const all = el("div", "group");
    const open = button("", "row", () => go(filesHash(current, "")));
    open.append(icon("folder", "glyph"), el("span", "name", "All files"), icon("chevron", "row-chevron"));
    all.append(open);
    if (data.hasRepo) {
      const pullsBtn = button("", "row", () => go(pullsHash(current)));
      pullsBtn.append(icon("pr", "glyph"), el("span", "name", "Pull requests"), icon("chevron", "row-chevron"));
      all.append(pullsBtn);
    }
    browse.append(all);
    const blocks = done ? [committedCard(data, done)] : [];
    if (data.hasRepo) {
      blocks.push(segments("change-scope", "File changes", [
        ["thread", `This thread ${data.threadFiles ?? files.length}`],
        ["all", `All ${data.allFiles ?? files.length}`],
      ], scope, (next) => {
        if (next === changesScope) return;
        changesScope = next;
        poll();
      }));
    }
    if (!pr && !files.length && !data.prError && !data.diffError) {
      if (!done) blocks.push(stateCard("No changes here", "Changed files will appear here.", stateIcon("file")));
      return [...blocks, browse];
    }
    if (pr || data.prError) {
      const prSection = el("section", "block changes-pull");
      prSection.append(sectionLabel("Pull request"));
      const card = el("div", "group");
      if (pr) {
        const iconCls = pr.state === "MERGED" ? "is-merged" : pr.state === "CLOSED" ? "is-bad" : pr.draft ? "" : "is-link";
        const prIcon = pr.state === "CLOSED" ? "prClosed" : pr.state === "OPEN" && pr.draft ? "prDraft" : "pr";
        const meta = pr.state === "MERGED"
          ? (pr.base ? `Merged into ${pr.base}` : "Merged")
          : pr.state === "CLOSED"
            ? "Closed"
            : pr.draft
              ? (pr.base ? `Draft, into ${pr.base}` : "Draft")
              : (pr.base ? `Open, into ${pr.base}` : "Open");
        const href = safeHref(pr.url);
        const prRow = href ? el("a", "row row-link") : el("div", "row");
        if (href) {
          prRow.href = href;
          prRow.target = "_blank";
          prRow.rel = "noopener noreferrer";
        }
        const label = el("span", "label");
        label.append(
          el("span", "name", `#${pr.number} ${pr.title || "Pull request"}`),
          el("span", "meta", meta),
        );
        prRow.append(icon(prIcon, "glyph " + iconCls), label);
        if (href) prRow.append(chevron());
        card.append(prRow);
        const helperRow = button("", "row", () => go(prHash(current, pr.number)));
        helperRow.append(icon("book", "glyph is-link"), el("span", "name", "Helper"), chevron());
        card.append(helperRow);

        if (pr.state === "OPEN" && pr.checks.length > 0) {
          const failed = pr.checks.filter((c) => c.state === "failed").length;
          const pending = pr.checks.filter((c) => c.state === "pending").length;
          const passed = pr.checks.length - failed - pending;
          const total = pr.checks.length;
          const run = JSON.stringify([current, pr.head, pr.checks.map((c) => c.link)]);
          if (run !== changesRun) changesCheckLogs.clear();
          changesRun = run;
          if (!changesChecksToggled && failed > 0) changesChecksOpen = true;
          const summaryText = failed
            ? `${failed} of ${total} checks failed`
            : pending
              ? `${passed} of ${total} checks passing`
              : allPassed(total);
          const [icName, icCls] = checkVisual(failed ? "failed" : pending ? "pending" : "passed");
          const ckRow = button("", "row");
          ckRow.setAttribute("aria-expanded", String(changesChecksOpen));
          const ckLabel = el("span", "label");
          ckLabel.append(el("span", "name", summaryText));
          const ckTurn = icon("chevronDown", "row-chevron fold-turn" + (changesChecksOpen ? " is-open" : ""));
          ckRow.append(icon(icName, "glyph " + icCls), ckLabel, ckTurn);

          const list = el("div", "checks-list");
          for (const [at, check] of pr.checks.entries()) {
            const [ci, cc] = checkVisual(check.state);
            if (check.state === "failed") {
              const steps = checkSteps(check, at, pr);
              const isLogOpen = steps.open;
              const wrap = el("div", "check-item-wrap");
              const btn = button("", "check-item check-btn is-failed", () => {
                const next = btn.getAttribute("aria-expanded") !== "true";
                toggleFold(btn, logFold, logTurn, next);
                steps.set(next);
                if (next) ensureCheckLog(check.name, logBox, false);
              });
              btn.setAttribute("aria-expanded", String(isLogOpen));
              const textWrap = el("span", "check-label-wrap");
              textWrap.append(el("span", "check-name", check.name), el("span", "check-state", "Failed · tap for steps and log"));
              const logTurn = icon("chevronDown", "row-chevron fold-turn" + (isLogOpen ? " is-open" : ""));
              btn.append(icon(ci, "glyph " + cc), textWrap, logTurn);
              const logBox = el("div", "check-log");
              logBox.dataset.checkLog = check.name;
              if (isLogOpen && changesCheckLogs.has(check.name)) renderCheckLogContent(logBox, check.name);
              else if (isLogOpen) ensureCheckLog(check.name, logBox, false);
              const inside = el("div", "check-inside");
              inside.append(steps.box, logBox);
              const logFold = makeFold(isLogOpen, inside);
              wrap.append(btn, logFold);
              list.append(wrap);
            } else {
              const textWrap = el("span", "check-label-wrap");
              textWrap.append(el("span", "check-name", check.name), el("span", "check-state", check.state === "pending" ? "Pending" : "Passed"));
              const wrap = el("div", "check-item-wrap");
              wrap.append(...checkFold(check, at, pr, "check-item check-open", [icon(ci, "glyph " + cc), textWrap]));
              list.append(wrap);
            }
          }
          const ckFold = makeFold(changesChecksOpen, list);
          ckRow.addEventListener("click", () => {
            changesChecksToggled = true;
            changesChecksOpen = !changesChecksOpen;
            toggleFold(ckRow, ckFold, ckTurn, changesChecksOpen);
          });
          card.append(ckRow, ckFold);
        }

        if (syncWarn) {
          const warnRow = el("div", "row changes-warn-row");
          const warnLabel = el("span", "label");
          warnLabel.append(el("span", "meta", syncWarn));
          warnRow.append(icon("clockCircle", "glyph is-warn"), warnLabel);
          card.append(warnRow);
        }
      } else if (data.prError) {
        const errRow = el("div", "row pr-error-row");
        const label = el("span", "label");
        label.append(el("span", "name", "Could not load pull request"), el("span", "meta", data.prError));
        errRow.append(icon("badCircle", "glyph is-bad"), label);
        card.append(errRow);
      }
      prSection.append(card);
      blocks.push(prSection);
    }

    if (files.length > 0) {
      const fileSection = el("section", "block");
      const quiet = Boolean(recall("leo-spacing").hide);
      const calm = files.map((file) => withoutSpacing(Array.isArray(file.lines) ? file.lines : []));
      const side = el("span", "files-tools");
      if (quiet || calm.some((one) => one.hidden > 0)) {
        const toggle = button(quiet ? "Show spacing" : "Hide spacing", "files-spacing", () => {
          store("leo-spacing", { hide: !quiet });
          changesSpacing.clear();
          showChanges(data);
        });
        toggle.setAttribute("aria-label", quiet ? "Show spacing changes" : "Hide spacing changes");
        side.append(toggle);
      }
      const seen = viewedCount(data, files.map((f) => f.viewed));
      if (seen) side.append(seen);
      fileSection.append(sectionLabel("Files", { count: files.length + filesMore, right: side.childElementCount ? side : null }));
      const card = el("div", "group");
      for (const [index, file] of files.entries()) {
        const fileKey = (file.staged ? "s:" : "u:") + file.path;
        const isOpen = changesOpenFiles.get(fileKey) ?? (index === 0 && !viewedTicks(data).includes(file.viewed));
        const row = button("", "row");
        row.setAttribute("aria-expanded", String(isOpen));
        const [, name] = splitFilePath(file.path);
        const label = el("span", "label change-path");
        label.append(el("span", "name", file.path));
        const trailing = el("span", "row-trailing");
        const counts = el("span", "diff-counts");
        counts.append(el("span", "add", `+${file.added}`), el("span", "del", `\u2212${file.removed}`));
        const turn = icon("chevronDown", "row-chevron fold-turn" + (isOpen ? " is-open" : ""));
        trailing.append(counts, turn);
        row.append(icon("file", "glyph"), label, trailing);

        const diff = el("div", "diff-view");
        if (Array.isArray(file.lines) && file.lines.length > 0) {
          const real = !quiet || changesSpacing.has(fileKey);
          if (!real && /(^|\/)makefile$|\.(py|ya?ml|mk)$/i.test(file.path)) diff.append(el("div", "diff-note is-warn", "Spacing matters in this file"));
          for (const [kind, text] of real ? file.lines : calm[index].lines) {
            if (kind === "fold") {
              diff.append(button("Only spacing changed \u00b7 Show", "diff-fold", () => {
                changesSpacing.add(fileKey);
                showChanges(data);
              }));
              continue;
            }
            const cls = kind === "p" ? "diff-line is-add" : kind === "m" ? "diff-line is-del" : kind === "h" ? "diff-line is-hunk" : "diff-line";
            diff.append(el("div", cls, text || " "));
          }
        }
        const pictures = file.picture && file.viewed ? changePictures(data, index, file) : null;
        if (isOpen) pictures?.load();
        if (file.note && !(pictures && file.note === "Binary file changed")) diff.append(el("div", "diff-note", file.note));
        if (!file.lines?.length && !file.note && !pictures) diff.append(el("div", "diff-note", "No textual diff."));
        const body = el("div", "change-file-body");
        if (diff.childElementCount) body.append(diff);
        if (pictures) body.append(pictures.wrap);
        const actions = el("div", "actions change-file-actions");
        if (may("send") && !data.readonly) actions.append(button("Comment", "", () => {
          const existing = (unsent.get(current) || "").trimEnd();
          unsent.set(current, [existing, file.path + " "].filter(Boolean).join("\n"));
          go(threadHash(decodeURIComponent(current), "home"));
          requestAnimationFrame(() => message.focus());
        }));
        if (canDiscard && file.discard) actions.append(button("Undo file", "", () => openDiscardSheet(file)));
        if (actions.childElementCount) body.append(actions);
        const fold = makeFold(isOpen, body);
        row.addEventListener("click", () => {
          const next = row.getAttribute("aria-expanded") !== "true";
          if (next) pictures?.load();
          changesOpenFiles.set(fileKey, next);
          toggleFold(row, fold, turn, next);
        });
        card.append(viewedRow(row, data, file.viewed, file.path, (viewed) => {
          changesOpenFiles.set(fileKey, !viewed);
          if (view.name === "changes" && changesData === data) showChanges(data);
        }), fold);
      }
      if (filesMore > 0) {
        card.append(el("div", "diff-note files-more", `Showing first ${files.length} files (${filesMore} more not shown).`));
      }
      fileSection.append(card);
      const pullAt = blocks.findIndex((node) => node.classList.contains("changes-pull"));
      if (pullAt >= 0) blocks.splice(pullAt, 0, fileSection);
      else blocks.push(fileSection);
    }
    blocks.push(browse);
    return blocks;
  }, drawKey);
  syncChangesBar(data);
}

function showChangesSkeleton() {
  const files = loadingRows("changed");
  const body = el("div", "change-file-body");
  const diff = el("div", "diff-view");
  diff.append(...["43%", "71%", "54%", "64%"].map((width, i) => loadingLine(width, i === 0 ? "diff-line is-hunk" : "diff-line")));
  body.append(diff);
  files.splice(1, 0, body);
  const scope = segments("change-scope", "File changes", [["thread", "This thread"], ["all", "All"]], changesScope, () => {});
  scope.inert = true;
  content.replaceChildren(loadingBlock(
    scope,
    loadingGroup(files, "Files"),
    loadingGroup(loadingRows("script").slice(0, 2), "Pull request"),
    loadingGroup(loadingRows("folder").slice(0, 2)),
  ));
}

function openCreatePrSheet(data) {
  const threadTitle = data.title || "";
  if (!prDraft.title) prDraft.title = threadTitle;
  const branchText = data.branch
    ? data.onDefaultBranch
      ? `Branch: ${data.branch}. Switch off the default branch before creating a pull request.`
      : `Pushes branch ${data.branch} to GitHub.`
    : "";
  const intro = branchText ? el("p", data.onDefaultBranch ? "sheet-warn" : "sheet-ask", branchText) : null;

  const titleWrap = el("label", "sheet-field");
  titleWrap.append(el("span", "", "Title"));
  const titleInput = el("input");
  titleInput.value = prDraft.title;
  titleInput.setAttribute("aria-label", "Title");
  titleInput.addEventListener("input", () => {
    prDraft.title = titleInput.value;
  });
  titleWrap.append(titleInput);

  const bodyWrap = el("label", "sheet-field");
  bodyWrap.append(el("span", "", "Description"));
  const bodyInput = el("textarea");
  bodyInput.rows = 4;
  bodyInput.value = prDraft.body;
  bodyInput.setAttribute("aria-label", "Description");
  bodyInput.addEventListener("input", () => {
    prDraft.body = bodyInput.value;
  });
  bodyWrap.append(bodyInput);

  const footer = el("p", "setting-footer", "Goes to GitHub when you create it. Leave the title blank to fill from commits.");
  const thread = current;
  const busyKey = `create:${thread}`;
  const busy = actionInFlight.has(busyKey);
  let sheetToken = 0;
  const submit = button(busy ? "Creating\u2026" : "Create PR", "sheet-btn primary", async () => {
    if (actionInFlight.has(busyKey) || data.onDefaultBranch) return;
    actionInFlight.add(busyKey);
    submit.disabled = true;
    submit.textContent = "Creating\u2026";
    try {
      const made = await apiAction(`/api/threads/${thread}/pr/create`, { title: prDraft.title.trim(), body: prDraft.body.trim() }, 125000);
      actionInFlight.delete(busyKey);
      prDraft = { title: "", body: "" };
      if (actionSheetOpen && actionSheetToken === sheetToken) closeActionSheet(true);
      const label = made?.pr?.number ? `Opened #${made.pr.number}` : "Pull request opened";
      note(label, "good");
      poll();
    } catch (error) {
      actionInFlight.delete(busyKey);
      if (actionSheetOpen && actionSheetToken === sheetToken) {
        submit.disabled = Boolean(data.onDefaultBranch);
        submit.textContent = "Create PR";
      }
      if (error?.status === 401) return signedOut();
      note(error?.message || "Could not create pull request.", "error");
    }
  });
  submit.disabled = busy || Boolean(data.onDefaultBranch);
  const nodes = intro ? [intro, titleWrap, bodyWrap, footer, submit] : [titleWrap, bodyWrap, footer, submit];
  sheetToken = openActionSheet("New pull request", nodes);
}

function allPassed(total) {
  return total === 1 ? "1 check passed" : `All ${total} checks passed`;
}

function openMergeSheet(pr, data) {
  const total = pr.checks.length;
  const checkNote = total ? `${allPassed(total)}.` : "No checks reported.";
  const target = pr.base ? `${pr.title || "This pull request"} goes into ${pr.base}.` : `${pr.title || "This pull request"} goes into its base branch.`;
  const ask = el("p", "sheet-ask", pr.unfinished ? target : `${target} ${checkNote}`);
  const told = pr.unfinished ? pr.checks.filter((c) => c.state === "failed").map((c) => c.name) : undefined;
  const warnings = [pr.unfinished && `${pr.unfinished}.`, localSyncWarning(data)].filter(Boolean).map((text) => el("p", "sheet-warn", text));

  const card = el("div", "group flat");
  const sw = button("", "row setting", () => {
    mergeSettle = !mergeSettle;
    sw.setAttribute("aria-checked", String(mergeSettle));
  });
  sw.setAttribute("role", "switch");
  sw.setAttribute("aria-checked", String(mergeSettle));
  const label = el("span", "label");
  label.append(el("span", "name", "Settle the thread"), el("span", "meta", "It folds under Settled in the sidebar"));
  sw.append(label, el("span", "switch"));
  card.append(sw);

  const thread = current;
  const busyKey = `merge:${thread}:${pr.number}`;
  const busy = actionInFlight.has(busyKey);
  let sheetToken = 0;
  const actions = el("div", "sheet-actions");
  const cancel = button("Cancel", "sheet-btn", () => closeActionSheet(true));
  cancel.disabled = busy;
  const mergeBtn = button(busy ? "Merging\u2026" : "Merge", "sheet-btn primary", async () => {
    if (actionInFlight.has(busyKey)) return;
    actionInFlight.add(busyKey);
    cancel.disabled = true;
    mergeBtn.disabled = true;
    mergeBtn.textContent = "Merging\u2026";
    const settle = mergeSettle;
    try {
      const res = await apiAction(
        `/api/threads/${thread}/pr/merge`,
        { number: pr.number, head: pr.head, base: pr.base, confirm: true, settle, told },
        125000,
      );
      actionInFlight.delete(busyKey);
      if (actionSheetOpen && actionSheetToken === sheetToken) closeActionSheet(true);
      note(
        res?.settled
          ? `Merged #${pr.number}. Thread settled.`
          : settle
            ? `Merged #${pr.number}. Thread left open.`
            : `Merged #${pr.number}`,
        "good",
      );
      poll();
    } catch (error) {
      actionInFlight.delete(busyKey);
      if (actionSheetOpen && actionSheetToken === sheetToken) {
        cancel.disabled = false;
        mergeBtn.disabled = false;
        mergeBtn.textContent = "Merge";
      }
      if (error?.status === 401) return signedOut();
      note(error?.message || "Could not merge pull request. Nothing was merged.", "error", () => {
        if (actionSheetOpen && actionSheetToken === sheetToken) closeActionSheet(false);
        poll();
      });
    }
  });
  mergeBtn.disabled = busy;
  actions.append(cancel, mergeBtn);
  sheetToken = openActionSheet(`${pr.mergeAs || "Merge"} #${pr.number}?`, [ask, ...warnings, card, actions]);
}

async function runPrFix(pr) {
  if (changesFixing) return;
  const thread = current;
  changesFixing = true;
  changesFixingThread = thread;
  if (changesData) syncChangesBar(changesData);
  try {
    await apiAction(`/api/threads/${thread}/pr/fix`, { id: `fix-${pr.number}-${Date.now()}` }, 30000);
    note(`Sent the failing checks to ${changesData?.provider || "the agent"}`, "good");
    await poll();
  } catch (error) {
    if (error?.status === 401) return signedOut();
    note(error?.message || "Could not send failing checks to the agent.", "error");
  } finally {
    if (changesFixingThread === thread) {
      changesFixing = false;
      changesFixingThread = "";
    }
    if (changesData) syncChangesBar(changesData);
  }
}

function settledCard(id, macId, canSend, until) {
  const card = el("div", "job-card is-compact");
  const top = el("div", "job-top");
  top.append(el("span", "job-title", until ? `Snoozed until ${until}` : "Settled"));
  if (canSend) top.append(button(until ? "Wake" : "Unsettle", "job-btn is-small", () => (until ? snooze(id, null, macId) : act(id, "unsettle", {}, "unsettle" + id, {}, macId))));
  card.append(top);
  return card;
}

function showThread(data) {
  const macId = activeMac();
  const remote = isRemoteMac(macId);
  viewCache.set(viewKey(view), data.items ? data : { ...data, items, rev });
  const thread = data.thread;
  thread.peers ||= (activeThread?.id === thread.id && activeThread.peers) || [];
  activeThread = thread;
  if (remote) envRowPreviews.set(previewKey(thread.id, macId), thread);
  else rowPreview.set(thread.id, thread);
  rememberThreads(thread.crew, macId);
  const locked = Boolean(thread.archived || thread.closed);
  if (locked && pickerOpen) closePicker(false);
  if (data.background && !remote) syncSky(data.background);
  workers = thread.workers;
  const canSendHere = mayOn("send", macId);
  const canApproveHere = mayOn("approve", macId);
  headerFromThread(thread);
  syncThreadHeaderActions(thread);
  updateComposerControls(false);
  if (pickerOpen) renderPicker();
  if (data.items) {
    noteLive(data.items);
    items = data.items;
    rev = data.rev;
  }
  const offer = !remote && canSendHere && !locked ? thread.ruleOffer : null;
  const ruleState = offer ? getRuleState(macId, thread.id, offer) : null;
  const ruleKey = ruleState ? [offer.id, ruleState.mode, ruleState.editing, ruleState.ns, ruleState.existing, ruleState.busy, ruleState.error].join("|") : "";
  const planOffer = thread.planOffer || null;
  const planBy = planReviewers.get(current) || "";
  const outbound = pendingOutbound.get(current) || [];
  const jobs = thread.jobs || null;
  const openReports = [...openJobReports];
  const jobStops = [...sending].filter((k) => k.startsWith("jobstop"));
  const peers = thread.peers.map((peer) => {
    const { word, tone } = threadStatusMeta(peer);
    return { id: peer.id, title: peer.title, provider: peer.provider, word, tone };
  });
  const key = macId + ":" + current + JSON.stringify([peers, level, canSendHere, canApproveHere, locked, items, planOffer, planBy, thread.engine, thread.status, thread.queue, thread.later, thread.crew, jobs, openReports, jobStops, thread.model, thread.effort, thread.settled, thread.snoozedUntil, thread.changes, thread.hasRepo, outbound, ruleKey]);
  if (key === shown) return;
  const isInitial = seededThread !== `${macId}:${current}`;
  const atEnd = isInitial || pinnedToBottom;
  shown = key;
  const crew = new Map(thread.crew.map((agent) => [agent.id, agent]));
  const met = new Map(peers.map((peer) => [peer.id, peer]));
  const lastJobItem = new Map();
  for (const it of items) {
    if (it.kind === "child" && isJobCard(it) && it.thread) lastJobItem.set(it.thread, it.id);
  }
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
    if (item.kind === "check") {
      if (item.check.reviewItem && items[i + 1]?.id === item.check.reviewItem) {
        seenItemIds.add(item.check.reviewItem);
        i += 1;
      }
      enriched = { ...item, canSend: canSendHere && !locked, canOpen: !remote };
    } else if (item.kind === "opinion") enriched = { ...item, canSend: canSendHere && !locked };
    else if (item.kind === "review") enriched = { ...item, canOpen: !remote };
    else if (item.kind === "child") enriched = isJobCard(item)
      ? { ...item, job: jobs?.[item.thread] || null, isLatestJob: lastJobItem.get(item.thread) === item.id, jobOpen: openJobReports.has(item.id), canSend: canSendHere && !locked, stopping: sending.has("jobstop" + item.thread) }
      : { ...item, agent: crew.get(item.thread) };
    else if (item.peer) enriched = { ...item, other: met.get(item.peer.thread) };
    else if (item.kind === "approval") enriched = { ...item, who: threadProviderTitle(thread), ...((locked || !canApproveHere) && item.waiting ? { locked: true } : {}) };
    const node = cached(item.id, enriched, () => entry(enriched), isNew);
    const echo = isNew && item.kind === "user" && outbound.find((o) => o.text === stripAttachmentRefs(item.text));
    if (echo) node.style.animationDelay = `${Math.round(echo.at - performance.now())}ms`;
    nodes.push(node);
    i += 1;
  }
  seededThread = `${macId}:${current}`;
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
  if (planOffer) {
    const canSend = canSendHere && !locked;
    const picked = Array.isArray(planOffer.reviewers) && planOffer.reviewers.includes(planBy) ? planBy : planOffer.by;
    nodes.push(cached("plan-offer:" + current, { planOffer, picked, canSend }, () => planOfferCard(planOffer, picked, canSend), false));
  }
  for (const text of thread.queue) nodes.push(cached("queue:" + text, text, () => el("div", "user queued", "Queued: " + text), false));
  for (const waiting of thread.later || []) {
    const canSend = canSendHere && !locked && !remote;
    nodes.push(cached("later:" + waiting.id, { waiting, canSend }, () => laterBubble(current, waiting, canSend), false));
  }
  for (const out of keptOutbound) nodes.push(cached("out:" + out.id, out, () => pendingBubble(out), true));
  if (offer && ruleState) nodes.push(cached("rule:" + offer.id, ruleKey, () => renderRuleCard(thread.id, offer, ruleState), false));
  if ((thread.settled || thread.snoozed) && !locked) {
    const until = thread.settled ? "" : thread.snoozedUntil;
    nodes.push(cached("settled:" + current, { canSendHere, until }, () => settledCard(thread.id, macId, canSendHere, until), false));
  }
  if (!remote && thread.hasRepo && (thread.changes?.added || thread.changes?.removed)) {
    const { added, removed } = thread.changes;
    nodes.push(cached("changes:" + current, { added, removed }, () => changesCard(current, added, removed), false));
  }
  if (thread.status === "Running") {
    if (!workingNode) {
      workingNode = el("div", "working");
      workingNode.append(el("span", "pulse"), "Working…");
    }
    nodes.push(workingNode);
  }
  if (!nodes.length) {
    const pList = remote ? (envListings.get(macId)?.data?.projects || []) : projectsCache;
    nodes.push(landing(placeName(new Map(pList.map((p) => [p.id, p.name])), thread), thread.captain));
  }
  place(nodes);
  if (atEnd) {
    content.scrollTop = content.scrollHeight;
    pinnedToBottom = true;
    const question = isInitial && !locked && canApproveHere && items.findLast((item) => item.waiting && item.questions && !item.locked);
    const lastUser = isInitial && !question && chatPrefs().openAtLast && items.findLast((item) => item.kind === "user");
    const target = question || lastUser;
    const top = target && built.get(target.id) ? Math.max(0, built.get(target.id).node.offsetTop - 108) : Infinity;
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

const RULE_GROUPS = ["patterns", "decisions", "failures"];

function getRuleState(macId, threadId, offer) {
  const mapKey = `${macId}:${threadId}:${offer.id}`;
  let st = ruleOfferStates.get(mapKey);
  if (!st) {
    st = {
      mode: offer.secret ? "secret" : "offer",
      editing: false,
      ns: RULE_GROUPS.includes(offer.namespace) ? offer.namespace : "patterns",
      key: offer.key || "",
      rule: offer.rule || "",
      existing: "",
      undoId: "",
      busy: false,
      error: "",
    };
    ruleOfferStates.set(mapKey, st);
  }
  return st;
}

function redrawRuleOffer() {
  if (current) redrawThread();
}

async function savePhoneRule(threadId, st, replace) {
  if (st.busy) return;
  st.busy = true;
  st.error = "";
  redrawRuleOffer();
  try {
    const response = await authed(`/api/threads/${encodeURIComponent(threadId)}/rules`, {
      method: "POST",
      body: JSON.stringify({
        namespace: st.ns,
        key: st.key,
        rule: st.rule,
        replace: Boolean(replace),
      }),
      signal: AbortSignal.timeout(10000),
    });
    if (response.status === 401) {
      signedOut();
      return;
    }
    const payload = await response.json().catch(() => ({}));
    if (response.ok && payload.saved) {
      st.mode = "saved";
      st.editing = false;
      st.rule = payload.rule || st.rule.trim();
      st.key = payload.key || st.key.trim();
      st.ns = payload.namespace || st.ns;
      st.undoId = payload.undoId || "";
      st.existing = "";
    } else if (payload.code === "secret") {
      st.mode = "secret";
      st.editing = false;
    } else if (response.status === 409 && payload.code === "conflict") {
      st.mode = "conflict";
      st.editing = false;
      st.existing = typeof payload.existing === "string" ? payload.existing : "";
    } else {
      st.error = typeof payload.error === "string" && payload.error ? payload.error : "Could not save rule.";
    }
  } catch (_) {
    st.error = "Could not save rule. Try again.";
  } finally {
    st.busy = false;
    redrawRuleOffer();
  }
}

async function undoPhoneRule(threadId, st) {
  if (st.busy || !st.undoId) return;
  st.busy = true;
  st.error = "";
  redrawRuleOffer();
  try {
    const response = await authed(`/api/threads/${encodeURIComponent(threadId)}/rules/undo`, {
      method: "POST",
      body: JSON.stringify({ undoId: st.undoId }),
      signal: AbortSignal.timeout(10000),
    });
    if (response.status === 401) {
      signedOut();
      return;
    }
    if (response.ok) {
      st.undoId = "";
      st.mode = "offer";
    } else {
      st.error = "Could not undo.";
    }
  } catch (_) {
    st.error = "Could not undo. Try again.";
  } finally {
    st.busy = false;
    redrawRuleOffer();
  }
}

function renderRuleCard(threadId, offer, st) {
  const mode = st.mode;
  const card = el("section", `rule-card is-${mode}`);
  const head = el("div", "rule-card-head");
  const titleText =
    mode === "saved" ? "Rule saved"
      : mode === "secret" ? "Looks like a secret"
        : mode === "conflict" ? "Replaces a rule"
          : mode === "dismissed" ? "Dismissed"
            : "Remember this?";
  head.append(el("span", "rule-card-title", titleText));
  if (mode === "offer") {
    const editBtn = button(st.editing ? "Done" : "Edit", "rule-ghost", () => {
      st.editing = !st.editing;
      redrawRuleOffer();
    });
    head.append(editBtn);
  } else if (mode === "secret") {
    head.append(el("span", "rule-chip-bad", "Blocked"));
  }
  card.append(head);

  let primaryBtn = null;
  const syncPrimary = () => {
    if (!primaryBtn) return;
    primaryBtn.disabled = st.busy || !st.rule.trim() || !st.key.trim();
  };

  if (mode === "offer" && st.editing) {
    const ruleArea = el("textarea", "rule-input");
    ruleArea.rows = 2;
    ruleArea.value = st.rule;
    ruleArea.setAttribute("aria-label", "Rule");
    ruleArea.addEventListener("input", () => {
      st.rule = ruleArea.value;
      syncPrimary();
    });
    const fields = el("div", "rule-edit-fields");
    const groupRow = el("div", "rule-field-row");
    groupRow.append(el("span", "rule-field-label", "Group"));
    const seg = el("div", "segments");
    for (const ns of RULE_GROUPS) {
      const b = button(ns, "segment", () => {
        st.ns = ns;
        redrawRuleOffer();
      });
      b.setAttribute("aria-pressed", String(st.ns === ns));
      seg.append(b);
    }
    groupRow.append(seg);
    const keyRow = el("div", "rule-field-row");
    keyRow.append(el("span", "rule-field-label", "Key"));
    const keyInput = el("input", "rule-input mono");
    keyInput.type = "text";
    keyInput.value = st.key;
    keyInput.setAttribute("aria-label", "Key");
    keyInput.addEventListener("input", () => {
      st.key = keyInput.value;
      syncPrimary();
    });
    keyRow.append(keyInput);
    fields.append(groupRow, keyRow);
    card.append(ruleArea, fields);
  } else if (mode === "secret") {
    card.append(el("div", "rule-card-sub", "Remove the token before saving."));
    const secretInput = el("input", "rule-input mono is-bad");
    secretInput.type = "text";
    secretInput.value = st.rule;
    secretInput.setAttribute("aria-label", "Rule text");
    secretInput.addEventListener("input", () => {
      st.rule = secretInput.value;
      syncPrimary();
    });
    card.append(secretInput);
  } else if (mode === "conflict") {
    card.append(el("div", "rule-card-sub", st.existing ? `Saved: \u201c${st.existing}\u201d` : st.rule));
  } else if (mode === "dismissed") {
    card.append(el("div", "rule-card-sub", "Nothing saved."));
  } else {
    card.append(el("div", "rule-card-sub", st.rule));
  }

  if (st.error) {
    card.append(el("div", "rule-error", st.error));
  }

  const actions = el("div", "rule-actions");
  if (mode === "saved") {
    const undoBtn = button("Undo", "rule-btn soft", () => undoPhoneRule(threadId, st));
    undoBtn.disabled = st.busy || !st.undoId;
    actions.append(undoBtn);
  } else if (mode === "dismissed") {
    const showBtn = button("Show again", "rule-btn soft", () => {
      st.mode = offer.secret ? "secret" : "offer";
      redrawRuleOffer();
    });
    actions.append(showBtn);
  } else {
    const leftBtn = button(mode === "conflict" ? "Keep existing" : "Not now", "rule-btn soft", () => {
      st.mode = "dismissed";
      st.editing = false;
      st.error = "";
      redrawRuleOffer();
    });
    leftBtn.disabled = st.busy;
    primaryBtn = button(mode === "conflict" ? "Replace" : "Save rule", "rule-btn primary", () => {
      savePhoneRule(threadId, st, mode === "conflict");
    });
    syncPrimary();
    actions.append(leftBtn, primaryBtn);
  }
  card.append(actions);
  return card;
}

const screens = {
  home: showHome,
  agents: showAgents,
  history: showHistory,
  usage: showUsage,
  thread: showThread,
  changes: showChanges,
  files: showFiles,
  file: showFile,
  pulls: showPulls,
  pr: showPrDetail,
  review: showReview,
  run: showRun,
  terminal: startTermView,
  new: showNew,
  add: showAdd,
  settings: showSettings,
  setting: showSettings,
};

function pullsHash(thread) {
  return "pulls=" + encodeURIComponent(decodeURIComponent(thread));
}

function prHash(thread, number) {
  return "pr=" + encodeURIComponent(decodeURIComponent(thread)) + "&n=" + encodeURIComponent(String(number));
}

function reviewAskQuote(f) {
  let q = `\`${f.path}:${f.line}\``;
  if (f.title) q += ` \u2014 ${f.title}`;
  if (f.text) q += `\n\`${f.text}\``;
  if (f.note) q += `\n${f.note}`;
  return q;
}

function effectiveReviewFiles(rev) {
  const files = Array.isArray(rev?.files) ? rev.files.map((f) => ({
    path: String(f.path || ""),
    summary: String(f.summary || ""),
    added: Number(f.added) || 0,
    removed: Number(f.removed) || 0,
    lines: Array.isArray(f.lines) ? f.lines : [],
    nums: Array.isArray(f.nums) ? f.nums : [],
    viewed: String(f.viewed || ""),
  })) : [];
  const comments = Array.isArray(rev?.comments) ? rev.comments : [];
  for (const c of comments) {
    const p = String(c.path || "");
    if (!files.some((f) => f.path === p)) {
      files.push({ path: p, summary: "", added: 0, removed: 0, lines: [], nums: [] });
    }
  }
  return files;
}

function reviewFileOpenDefault(file, fileComments, isFirst, hasAnyPrimary) {
  if (fileComments.some((c) => c.severity !== "low")) return true;
  if (!hasAnyPrimary && isFirst && file.lines.length > 0) return true;
  return false;
}

function reviewLineMatches(c, pair) {
  const target = c.new_side ? (Number(pair[1]) || 0) : (Number(pair[0]) || 0);
  return target > 0 && Number(c.line) === target;
}

function ticked(node, text) {
  const parts = String(text).split("`");
  if (parts.length % 2 === 0) node.append(text);
  else node.append(...parts.map((part, n) => (n % 2 ? el("code", "", part) : part)));
  return node;
}

function flushLeft(code) {
  const lines = String(code).split("\n");
  const common = Math.min(...lines.filter((l) => l.trim()).map((l) => l.match(/^[ \t]*/)[0].length));
  return Number.isFinite(common) ? lines.map((l) => l.slice(common)) : lines;
}

function reviewSuggestionBox(beforeText, afterText) {
  const box = el("div", "rv-sugg");
  const head = el("div", "rv-sugg-head");
  head.append(el("span", "rv-sugg-label", "Suggested change"));
  const copyBtn = button("", "rv-pill is-quiet", () => {
    navigator.clipboard?.writeText(afterText)
      .then(() => note("Copied suggestion", "good"))
      .catch(() => note("Could not copy", "error"));
  });
  copyBtn.append(icon("copy", "rv-btn-ico"), el("span", "", "Copy"));
  head.append(copyBtn);
  box.append(head);

  const code = el("div", "rv-code-scroll rv-sugg-code");
  if (beforeText) {
    for (const line of flushLeft(beforeText)) {
      const row = el("div", "rv-sugg-line is-del");
      row.append(el("span", "rv-sugg-sign", "\u2212"), el("span", "rv-sugg-text", line));
      code.append(row);
    }
  }
  for (const line of flushLeft(afterText)) {
    const row = el("div", "rv-sugg-line is-add");
    row.append(el("span", "rv-sugg-sign", "+"), el("span", "rv-sugg-text", line));
    code.append(row);
  }
  box.append(code);
  return box;
}

async function runReviewAction(data, findings, actionName, control) {
  const thread = current;
  const many = findings.length > 1;
  const [finding] = findings;
  const path = `/api/threads/${thread}/review/${encodeURIComponent(reviewItem)}`;
  const named = (f) => ({ path: f.path, line: Number(f.line) || 0, note: f.note || "" });
  const body = many ? { action: actionName, findings: findings.map(named) } : { action: actionName, ...named(finding) };
  control.disabled = true;
  try {
    await apiAction(path, body, 15000);
    const threadCacheKey = "thread:" + thread;
    if (viewCache.has(threadCacheKey)) viewCache.delete(threadCacheKey);
    if (actionName === "fix") {
      for (const f of findings) reviewSent.add(reviewFindingKey(f));
      note(`Sent ${many ? "fixes" : "fix"} to ${data.providerLabel || "agent"}`, "good");
      if (view.name === "review" && current === thread) showReview({ ...reviewData, busy: true });
    } else {
      note("");
    }
    poll();
  } catch (error) {
    if (error?.status === 401) return signedOut();
    const msg = error?.status === 403
      ? (data.walled ? "Actions on walled threads stay on your Mac." : NOT_ALLOWED)
      : error?.status === 409
        ? (actionName === "fix" && data.busy ? "Wait for the agent to finish." : "That finding changed, or the agent is turned off in Settings on your Mac.")
        : "That did not go through. Try again.";
    note(msg, "error");
    control.disabled = false;
  }
}

function reviewDelta(f) {
  if (f.delta === "new") return ["New", "is-bad"];
  if (f.delta === "back") return ["Back", "is-warn"];
  return f.delta === "moved" ? ["Moved", "is-quiet"] : null;
}

function reviewFindingCard(by, f, opts) {
  const isSent = Boolean(opts.isSent);
  const [sevLabel, sevCls] = reviewSeverityMeta(f.severity);
  const card = el("div", "rv-finding " + (isSent ? "is-sent" : sevCls));

  const head = el("div", "rv-finding-head");
  const left = el("div", "rv-finding-left");
  left.append(logo(by), isSent ? reviewChip("Sent to agent", "is-good") : reviewChip(sevLabel, sevCls));
  const delta = !isSent && reviewDelta(f);
  if (delta) {
    const chip = reviewChip(delta[0], delta[1]);
    if (f.delta === "moved" && f.movedFrom) chip.title = `Moved from line ${f.movedFrom}`;
    left.append(chip);
  }
  head.append(left, el("span", "rv-line-no", `L${Number(f.line) || 0}`));
  card.append(head);
  if (f.title) card.append(el("h4", "rv-finding-title", f.title));

  if (f.note) card.append(ticked(el("p", "rv-finding-note"), f.note));
  if (f.suggestion) card.append(reviewSuggestionBox(f.new_side === false ? "" : f.text || "", f.suggestion));

  if (opts.canFix || opts.canAsk || opts.canDismiss) {
    const actions = el("div", "rv-actions");
    if (opts.canFix) {
      if (isSent) {
        const done = el("span", "rv-pill is-good");
        done.append(icon("check", "rv-btn-ico"), el("span", "", "Fixing"));
        actions.append(done);
      } else {
        const fixBtn = button("", "rv-pill is-fix", () => opts.onFix(fixBtn));
        fixBtn.disabled = Boolean(opts.fixDisabled);
        if (opts.fixTitle) fixBtn.title = opts.fixTitle;
        fixBtn.append(icon("bolt", "rv-btn-ico"), el("span", "", "Fix"));
        actions.append(fixBtn);
      }
    }
    if (opts.canAsk) {
      const askBtn = button("", "rv-pill is-quiet", () => opts.onAsk());
      askBtn.append(icon("chat", "rv-btn-ico"), el("span", "", "Ask"));
      actions.append(askBtn);
    }
    if (opts.canDismiss) {
      const dismissBtn = button("", "rv-pill is-quiet", () => opts.onDismiss(dismissBtn));
      dismissBtn.disabled = Boolean(opts.dismissDisabled);
      dismissBtn.append(icon("x", "rv-btn-ico"), el("span", "", "Dismiss"));
      actions.append(dismissBtn);
    }
    card.append(actions);
  }
  return card;
}

function reviewDiffRows(body, file, findings, isSent, renderFinding) {
  const matched = new Set();
  let scroller = null;
  const lineCount = Math.min(file.lines.length, file.nums.length);
  for (let idx = 0; idx < lineCount; idx += 1) {
    const text = String(file.lines[idx] ?? "");
    const pair = Array.isArray(file.nums[idx]) ? file.nums[idx] : [0, 0];
    const oldN = Number(pair[0]) || 0;
    const newN = Number(pair[1]) || 0;
    const isHunk = text.startsWith("@@");
    const isAdd = !isHunk && text.startsWith("+");
    const isDel = !isHunk && text.startsWith("-");
    const hits = findings.filter((c) => reviewLineMatches(c, pair));
    const stripe = hits.find((c) => !isSent(c));
    const row = el(
      "div",
      "rv-diff-line"
        + (isHunk ? " is-hunk" : isAdd ? " is-add" : isDel ? " is-del" : "")
        + (stripe ? " has-finding " + reviewSeverityMeta(stripe.severity)[1] : ""),
    );
    if (!isHunk) {
      row.append(el("span", "rv-num", oldN > 0 ? String(oldN) : ""), el("span", "rv-num", newN > 0 ? String(newN) : ""));
    }
    row.append(el("span", "rv-code", text));
    if (!scroller) {
      scroller = el("div", "rv-code-scroll");
      body.append(scroller);
    }
    scroller.append(row);

    if (hits.length > 0) {
      scroller = null;
      const inline = el("div", "rv-inline-findings");
      for (const c of hits) {
        matched.add(c);
        inline.append(renderFinding(c));
      }
      body.append(inline);
    }
  }
  return matched;
}

function reviewFileCard(by, file, fileComments, opts) {
  const primary = fileComments.filter((c) => c.severity !== "low");
  const notes = fileComments.filter((c) => c.severity === "low");
  const open = Boolean(opts.open);
  const notesOpen = Boolean(opts.notesOpen);
  const wrap = el("section", "card rv-file-card");
  wrap.dataset.rvFile = opts.fileKey || file.path;

  const head = button("", "rv-file-head", () => opts.onToggleFile(!open));
  head.setAttribute("aria-expanded", String(open));
  const left = el("div", "rv-file-head-left");
  left.append(icon("chevronDown", "rv-caret fold-turn" + (open ? " is-open" : "")), el("span", "rv-file-path", file.path));
  if (primary.length > 0) left.append(el("span", "rv-count-pill", String(primary.length)));
  const right = el("span", "diff-counts");
  if (file.added > 0 || file.removed > 0) {
    right.append(el("span", "add", `+${file.added}`), el("span", "del", `\u2212${file.removed}`));
  }
  head.append(left, right);
  wrap.append(head);

  if (!open) return wrap;

  const body = el("div", "rv-file-body");
  const matched = reviewDiffRows(body, file, primary, opts.isSent, opts.renderFinding);
  const unmatched = primary.filter((c) => !matched.has(c));
  if (unmatched.length > 0) {
    const box = el("div", "rv-inline-findings");
    for (const f of unmatched) box.append(opts.renderFinding(f));
    body.append(box);
  }

  if (notes.length > 0) {
    const toggle = button("", "rv-notes-toggle", () => opts.onToggleNotes(!notesOpen));
    toggle.setAttribute("aria-expanded", String(notesOpen));
    const nLeft = el("div", "rv-notes-left");
    nLeft.append(
      icon("chevronDown", "rv-caret fold-turn" + (notesOpen ? " is-open" : "")),
      reviewChip(String(notes.length), "is-low"),
      el("span", "rv-notes-label", `Low-priority note${reviewPlural(notes.length)}`),
    );
    toggle.append(nLeft, el("span", "rv-notes-action", notesOpen ? "Hide" : "Show"));
    body.append(toggle);
    if (notesOpen) {
      const box = el("div", "rv-inline-findings");
      for (const f of notes) box.append(opts.renderFinding(f));
      body.append(box);
    }
  }

  wrap.append(body);
  return wrap;
}

function reviewSummaryCard(opts) {
  const comments = opts.comments;
  const files = opts.files;
  const counts = reviewSeverityCounts(comments);
  const added = files.reduce((sum, f) => sum + f.added, 0);
  const removed = files.reduce((sum, f) => sum + f.removed, 0);
  const summary = el("section", "card rv-summary");
  const top = el("div", "rv-summary-head");
  const verdict = el("div", "rv-verdict");
  let badgeIcon = "okCircle";
  let badgeCls = "is-good";
  let verdictText = "No issues found";
  if (opts.verdictOverride) {
    badgeIcon = opts.verdictOverride.icon;
    badgeCls = opts.verdictOverride.cls;
    verdictText = opts.verdictOverride.text;
  } else if (opts.foundCount === 0) {
    badgeIcon = "okCircle";
    badgeCls = "is-good";
    verdictText = "No issues found";
  } else if (counts[0] + counts[1] > 0) {
    badgeIcon = "badCircle";
    badgeCls = "is-bad";
    verdictText = "Needs attention";
  } else if (counts[2] > 0) {
    badgeIcon = "warning";
    badgeCls = "is-warn";
    verdictText = "Worth a look";
  } else {
    badgeIcon = "okCircle";
    badgeCls = "is-good";
    verdictText = "Looks good";
  }
  const badge = el("span", "rv-badge " + badgeCls);
  badge.append(icon(badgeIcon, "rv-badge-ico"));
  verdict.append(badge, el("h3", "rv-verdict-title", verdictText));
  top.append(verdict);
  if (comments.length > 0) {
    top.append(reviewSeverityChips(counts));
  }
  summary.append(top);

  let metaText = `${opts.byLabel} · read only`;
  if (files.length > 0) {
    metaText += ` · ${files.length} file${reviewPlural(files.length)} · +${added} \u2212${removed}`;
  }
  const meta = el("div", "rv-summary-meta");
  meta.append(logo(opts.by), el("span", "", metaText));
  summary.append(meta);

  const bodyText = opts.summaryText
    ? String(opts.summaryText)
    : (comments.length === 0 && opts.foundCount !== 0 ? "All flagged findings are dismissed." : "");
  if (bodyText) summary.append(ticked(el("p", "rv-summary-text"), bodyText));

  if (files.length > 0) {
    const fileList = el("div", "rv-file-list");
    for (const f of files) {
      const fComments = comments.filter((c) => c.path === f.path);
      const hasCard = f.lines.length > 0 || fComments.length > 0;
      const row = hasCard
        ? button("", "rv-file-row", () => opts.onJumpFile(f.path))
        : el("div", "rv-file-row is-static");
      const main = el("div", "rv-file-row-main");
      main.append(el("span", "rv-file-path", f.path));
      if (f.summary) main.append(el("span", "rv-file-desc", f.summary));
      const side = el("div", "rv-file-row-side");
      if (f.added > 0 || f.removed > 0) {
        const counts = el("span", "diff-counts");
        counts.append(el("span", "add", `+${f.added}`), el("span", "del", `\u2212${f.removed}`));
        side.append(counts);
      }
      const dots = el("span", "rv-dots");
      if (fComments.length === 0) {
        dots.append(icon("check", "rv-check-ok"));
      } else {
        for (const c of fComments.slice(0, 4)) {
          dots.append(el("span", "rv-dot " + reviewSeverityMeta(c.severity)[1]));
        }
      }
      side.append(dots);
      row.append(main, side);
      fileList.append(row);
    }
    summary.append(fileList);
  }
  return summary;
}

function reviewFixedCard(fixed, open, onToggle) {
  const wrap = el("section", "card rv-file-card");
  const toggle = button("", "rv-notes-toggle", () => onToggle(!open));
  toggle.setAttribute("aria-expanded", String(open));
  const left = el("div", "rv-notes-left");
  left.append(
    icon("chevronDown", "rv-caret fold-turn" + (open ? " is-open" : "")),
    reviewChip(String(fixed.length), "is-good"),
    el("span", "rv-notes-label", `Fixed finding${reviewPlural(fixed.length)}`),
  );
  toggle.append(left, el("span", "rv-notes-action", open ? "Hide" : "Show"));
  wrap.append(toggle);
  if (open) {
    const body = el("div", "rv-file-body");
    const box = el("div", "rv-inline-findings");
    for (const item of fixed) {
      const card = el("div", "rv-finding is-sent");
      const head = el("div", "rv-finding-head");
      const fLeft = el("div", "rv-finding-left");
      fLeft.append(reviewChip("Fixed", "is-good"), el("span", "rv-file-path", `${item.file}:${item.line}`));
      head.append(fLeft, el("span", "rv-line-no", `L${Number(item.line) || 0}`));
      card.append(head);
      if (item.comment) card.append(ticked(el("p", "rv-finding-note"), item.comment));
      box.append(card);
    }
    body.append(box);
    wrap.append(body);
  }
  return wrap;
}

function reviewFlatFinding(f, opts) {
  const [label, sevCls] = reviewSeverityMeta(f.severity);
  const done = opts.isSent && !opts.fixing;
  const row = el("div", "rv-flat " + (done ? "is-good" : sevCls));
  const head = el("div", "rv-flat-head");
  head.append(ticked(el("h4"), f.title || f.note || ""));
  const delta = !opts.isSent && reviewDelta(f);
  if (delta) {
    const tag = el("span", "rv-tone " + delta[1], delta[0]);
    if (f.delta === "moved" && f.movedFrom) tag.title = `Moved from line ${f.movedFrom}`;
    head.append(tag);
  }
  head.append(el("span", "rv-tone " + sevCls, label));
  row.append(head);
  if (f.title && f.note) row.append(ticked(el("p"), f.note));
  row.append(el("span", "rv-flat-place", `${f.path}:${Number(f.line) || 0}`));
  if (f.suggestion) row.append(reviewSuggestionBox(f.new_side === false ? "" : f.text || "", f.suggestion));

  if (opts.isSent || opts.canFix || opts.canAsk) {
    const actions = el("div", "rv-flat-actions");
    if (opts.isSent) {
      const status = el("span", "rv-flat-status" + (opts.fixing ? " is-busy" : ""));
      status.append(
        opts.fixing ? el("span", "rv-pulse") : icon("check", "rv-btn-ico"),
        el("span", "", opts.fixing ? "Fixing" : "Sent to the agent"),
      );
      actions.append(status);
    } else if (opts.canFix) {
      const fix = button("", "", () => opts.onFix(fix));
      fix.disabled = opts.busy;
      if (opts.busy) fix.title = "Wait for the agent to finish";
      fix.append(icon("bolt", "rv-btn-ico"), el("span", "", "Fix"));
      actions.append(fix);
    }
    if (opts.canAsk) actions.append(button("Ask", "rv-flat-text", opts.onAsk));
    if (opts.canFix) {
      const dismiss = button("Dismiss", "rv-flat-text", () => opts.onDismiss(dismiss));
      actions.append(dismiss);
    }
    row.append(actions);
  }
  return row;
}

function reviewFlatFile(file, comments, opts) {
  const expandable = file.lines.length > 0;
  const open = expandable && Boolean(opts.open);
  const wrap = el("div", "rv-flat-file");
  const head = expandable ? button("", "rv-flat-file-head", () => opts.onToggle(!open)) : el("div", "rv-flat-file-head");
  if (expandable) head.setAttribute("aria-expanded", String(open));
  const name = el("span", "rv-flat-file-name");
  name.append(el("span", "", file.path));
  if (file.summary) name.append(el("small", "", file.summary));
  head.append(expandable ? icon(open ? "chevronDown" : "chevron", "rv-caret") : el("span", "rv-caret"), name);
  if (opts.isRunning) {
    head.append(el("span", "rv-pulse"));
  } else {
    const dots = el("span", "rv-dots");
    if (comments.length === 0) dots.append(icon("check", "rv-check-ok"));
    for (const c of comments.slice(0, 4)) {
      dots.append(el("span", "rv-dot " + reviewSeverityMeta(c.severity)[1]));
    }
    head.append(dots);
  }
  if (file.added > 0 || file.removed > 0) {
    const counts = el("span", "diff-counts");
    counts.append(el("span", "add", `+${file.added}`), el("span", "del", `\u2212${file.removed}`));
    head.append(counts);
  }
  wrap.append(opts.tick ? opts.tick(head) : head);
  if (open) {
    const body = el("div", "rv-flat-code");
    reviewDiffRows(body, file, comments.filter((c) => opts.notesOpen || c.severity !== "low"), opts.isSent, (c) => {
      const [label, sevCls] = reviewSeverityMeta(c.severity);
      const mark = el("div", "rv-flat rv-flat-mark " + (opts.isSent(c) ? "is-good" : sevCls));
      mark.append(ticked(el("span"), c.title || c.note || ""), el("span", "rv-tone " + sevCls, label));
      return mark;
    });
    wrap.append(body);
  }
  return wrap;
}

function syncReviewBar(data, open, fixing) {
  const show = Boolean(data) && (fixing || open.length > 0);
  reviewBar.classList.toggle("is-visible", show);
  reviewBar.setAttribute("aria-hidden", String(!show));
  reviewBar.inert = !show;
  if (view.name === "review") content.classList.toggle("barred", show);
  if (!show) {
    reviewBarBtn.onclick = null;
    return;
  }
  const label = fixing ? "Fixing\u2026" : open.length > 1 ? `Fix all ${open.length}` : "Fix it";
  reviewBarBtn.replaceChildren(...(fixing ? [] : [icon("bolt", "rv-btn-ico")]), el("span", "", label));
  reviewBarBtn.disabled = fixing || Boolean(data.busy);
  reviewBarBtn.onclick = () => runReviewAction(data, open, "fix", reviewBarBtn);
}

function showReview(data) {
  reviewData = data;
  viewCache.set(viewKey(view), data);
  const by = String(data.by || "codex").toLowerCase();
  const byName = providerDisplayName({ id: by, short: data.byLabel || providerShort(by) });
  const state = data.state;
  const isRunning = state === "Running" && Boolean(data.running);
  const isStopped = state === "Running" && !data.running;
  const isFailed = state === "Failed";
  const foundCount = Number(state?.Found) || 0;

  byId("title").textContent = "Review";
  subtitle(data.threadTitle || "");

  const revObj = data.data || {};
  const rank = (c) => SEVERITIES.indexOf(c.severity);
  const comments = (Array.isArray(revObj.comments) ? revObj.comments : []).slice().sort((a, b) => rank(a) - rank(b));
  const files = effectiveReviewFiles(revObj);
  const locked = Boolean(data.archived || data.closed);
  const canAsk = !locked && may("send");
  const canAct = canAsk && !data.walled;
  const told = new Set((revObj.comments || []).filter((_, i) => data.sent?.[i]).map(reviewFindingKey));
  const isSent = (c) => reviewSent.has(reviewFindingKey(c)) || told.has(reviewFindingKey(c));
  const open = comments.filter((c) => c.severity !== "low" && !isSent(c));
  const fixing = Boolean(data.busy) && comments.some(isSent);
  reviewLastRunning = isRunning || fixing;
  syncReviewBar(data, canAct ? open : [], canAct && fixing);

  let mark = ["okCircle", "is-good"];
  let verdict = "No issues found";
  let sentence = revObj.summary || "";
  if (isRunning) {
    mark = null;
    verdict = "Reviewing changes\u2026";
    sentence = files.length > 0 ? `${byName} is reading ${files.length} file${reviewPlural(files.length)}.` : `${byName} is reading the changes.`;
  } else if (isStopped) {
    mark = ["stopcircle", "is-quiet"];
    verdict = "Review stopped";
    sentence = "It stopped before finishing.";
  } else if (isFailed) {
    mark = ["badCircle", "is-bad"];
    verdict = "Couldn\u2019t finish review";
    sentence = String(data.detail || "").trim();
  } else if (fixing) {
    mark = ["alertCircle", "is-bad"];
    verdict = "Fixing";
    sentence = "You can close the phone. It keeps going on your Mac.";
  } else if (open.length > 0) {
    mark = ["alertCircle", open.some((c) => c.severity === "critical" || c.severity === "high") ? "is-bad" : "is-warn"];
    verdict = `${open.length} to fix`;
    sentence ||= open.length === 1 ? "Fix this before merging." : open.length === 2 ? "Fix both before merging." : "Fix these before merging.";
  } else if (data.hidden) {
    mark = ["warning", "is-warn"];
    verdict = "Some findings are hidden";
    sentence = "Open the review on your Mac to see them.";
  } else if (comments.some(isSent)) {
    verdict = "Nothing left to send";
    sentence = "Check the changes on your Mac before you push.";
  } else if (comments.length > 0) {
    verdict = "Nothing to fix";
  } else if (foundCount > 0) {
    verdict = "Nothing left to fix";
    sentence = "All flagged findings are dismissed.";
  }

  const redraw = () => {
    if (reviewData) showReview(reviewData);
  };
  const ask = (c) => {
    const key = encodeURIComponent(decodeURIComponent(current));
    const existing = (unsent.get(key) || "").trimEnd();
    const quote = reviewAskQuote(c);
    unsent.set(key, existing ? `${existing}\n\n${quote}` : quote);
    replace("t=" + encodeURIComponent(decodeURIComponent(current)), "back");
    requestAnimationFrame(() => message.focus());
  };

  const notes = comments.filter((c) => c.severity === "low");
  const finding = (c) => reviewFlatFinding(c, {
    isSent: isSent(c),
    fixing: fixing && isSent(c),
    busy: Boolean(data.busy),
    canFix: canAct,
    canAsk,
    onFix: (control) => runReviewAction(data, [c], "fix", control),
    onAsk: () => ask(c),
    onDismiss: (control) => runReviewAction(data, [c], "dismiss", control),
  });

  const customKey = JSON.stringify([current, reviewItem, data, canAct, canAsk, reviewNotesOpen, [...reviewOpenFiles.entries()], [...reviewSent.values()]]);
  draw(data, () => {
    const page = el("div", "rv-page");
    const head = el("div", "rv-flat-verdict");
    head.append(
      mark ? icon(mark[0], "rv-flat-mark-ico rv-tone " + mark[1]) : el("span", "rv-pulse"),
      el("h3", "", verdict),
      logo(by),
      el("span", "rv-flat-by", byName),
    );
    page.append(head);
    if (sentence) page.append(ticked(el("p", "rv-flat-sentence"), sentence));
    page.append(...comments.filter((c) => c.severity !== "low").map(finding));
    if (notes.length > 0) {
      const toggle = button("", "rv-flat-notes", () => {
        reviewNotesOpen = !reviewNotesOpen;
        redraw();
      });
      toggle.setAttribute("aria-expanded", String(reviewNotesOpen));
      toggle.append(
        icon(reviewNotesOpen ? "chevronDown" : "chevron", "rv-caret"),
        el("span", "", `${notes.length} low-priority note${reviewPlural(notes.length)}`),
        el("span", "", reviewNotesOpen ? "Hide" : "Show"),
      );
      page.append(toggle);
      if (reviewNotesOpen) page.append(...notes.map(finding));
    }
    if (!isFailed && files.length > 0) {
      const label = el("div", "rv-flat-label", "Files");
      const count = viewedCount(data, files.map((f) => f.viewed));
      if (count) label.append(count);
      page.append(label);
      for (const f of files) {
        page.append(reviewFlatFile(f, comments.filter((c) => c.path === f.path), {
          notesOpen: reviewNotesOpen,
          open: reviewOpenFiles.get(f.path),
          isRunning,
          isSent,
          tick: (row) => viewedRow(row, data, f.viewed, f.path, (viewed) => {
            reviewOpenFiles.set(f.path, !viewed);
            if (view.name === "review" && reviewData === data) redraw();
          }),
          onToggle: (next) => {
            reviewOpenFiles.set(f.path, next);
            redraw();
          },
        }));
      }
    }
    return [page];
  }, customKey);
}

function prStateVisual(pr) {
  if (pr.state === "MERGED") return ["pr", "is-merged", "Merged"];
  if (pr.state === "CLOSED") return ["prClosed", "is-bad", "Closed"];
  const checks = Array.isArray(pr.checks) ? pr.checks : [];
  if (checks.some((c) => c.state === "failed")) return ["badCircle", "is-bad", "Checks failed"];
  if (pr.conflicting) return ["warning", "is-warn", "Conflicts"];
  if (pr.draft) return ["prDraft", "", "Draft"];
  if (pr.canMerge) return ["okCircle", "is-good", "Ready"];
  if (checks.some((c) => c.state === "pending")) return ["clockCircle", "is-warn", "Checks running"];
  return ["pr", "is-good", "Open"];
}

function prChip(text, cls) {
  return el("span", "pr-chip" + (cls ? " " + cls : ""), text);
}

function prListRow(pull) {
  const [ic, cls, stateText] = prStateVisual(pull);
  const row = button("", "row pr-list-row", () => go(prHash(current, pull.number)));
  const label = el("span", "label");
  label.append(el("span", "name", `#${pull.number} ${pull.title || "Pull request"}`));
  const meta = el("span", "pr-row-meta");
  meta.append(
    el("span", "meta", pull.author || "ghost"),
    prChip(stateText, cls),
    el("span", "diff-counts", ""),
  );
  meta.lastChild.append(el("span", "add", `+${pull.added || 0}`), el("span", "del", `\u2212${pull.removed || 0}`));
  label.append(meta);
  const open = pull.state === "OPEN";
  row.append(icon(open ? (pull.draft ? "prDraft" : "pr") : ic, "glyph " + (open ? (pull.draft ? "" : "is-good") : cls)), label, chevron());
  return row;
}

let pullsLimit = 100;

function showPulls(data) {
  pullsData = data;
  viewCache.set("pulls:" + current, data);
  if (data.repo) subtitle(data.repo);
  const pulls = Array.isArray(data.pulls) ? data.pulls : [];
  const drawKey = "pulls:" + JSON.stringify([current, data]);
  draw(data, () => {
    const blocks = [];
    const actions = el("div", "pr-top-actions");
    actions.append(refreshButton());
    blocks.push(actions);
    const branch = data.branchUrl ? pulls.find((p) => p.url === data.branchUrl) : null;
    if (branch) {
      const sec = el("section", "block");
      sec.append(sectionLabel("This branch"));
      const card = el("div", "group");
      card.append(prListRow(branch));
      sec.append(card);
      blocks.push(sec);
    }
    const others = pulls.filter((p) => !branch || p.url !== branch.url);
    const open = others.filter((p) => p.state === "OPEN");
    const openSec = el("section", "block");
    openSec.append(sectionLabel("Open", { count: open.length }));
    const openCard = el("div", "group");
    if (open.length) {
      for (const p of open) openCard.append(prListRow(p));
    } else {
      openCard.append(el("p", "hint", "No other open pull requests."));
    }
    openSec.append(openCard);
    blocks.push(openSec);
    const closed = others.filter((p) => p.state !== "OPEN");
    if (closed.length) {
      const closedSec = el("section", "block");
      closedSec.append(sectionLabel("Merged and closed"));
      const closedCard = el("div", "group");
      for (const p of closed) closedCard.append(prListRow(p));
      closedSec.append(closedCard);
      blocks.push(closedSec);
    }
    if (data.more) {
      const more = button("Show more", "s-btn", async () => {
        more.disabled = true;
        pullsLimit = Math.min(1000, pullsLimit + 200);
        await poll();
      });
      blocks.push(more);
    }
    if (pulls.length && data.total) {
      blocks.push(el("p", "hint", `${data.total} pull request${data.total === 1 ? "" : "s"} \u00b7 ${data.open} open \u00b7 synced ${ago(data.readAt).toLowerCase()}`));
    }
    if (!pulls.length) {
      blocks.push(stateCard("No pull requests", "Pull requests in this repository appear here.", stateIcon("pr")));
    }
    return blocks;
  }, drawKey);
}

function prAnswerHeading(action) {
  if (action === "explain") return "Explanation";
  if (action === "review") return "Review";
  if (action === "describe") return "Draft";
  return "Answer";
}

function syncPrBar(data, latestReview, openCount, busy, allowed) {
  if (!data || !latestReview || view.name !== "pr") {
    prBar.classList.remove("is-visible");
    prBar.setAttribute("aria-hidden", "true");
    prBar.inert = true;
    prBarBtn.onclick = null;
    prBarAlt.onclick = null;
    if (view.name === "pr") content.classList.remove("barred");
    return;
  }
  const sess = data.session || {};
  const pull = data.pull;
  const canReReview = !busy && may("send") && Array.isArray(allowed) && allowed.length > 0;
  const postedHref = safeHref(latestReview.postedUrl);
  const canShowPost = !postedHref && !latestReview.stale && data.canPost && may("approve");
  if (latestReview.stale) {
    prBarAlt.hidden = true;
    prBarAlt.onclick = null;
    prBarBtn.hidden = false;
    prBarBtn.textContent = "Re-review";
    prBarBtn.disabled = !canReReview;
    prBarBtn.onclick = () => startPrAction("review", "");
  } else if (canShowPost) {
    prBarAlt.hidden = false;
    prBarAlt.textContent = "Re-review";
    prBarAlt.disabled = !canReReview;
    prBarAlt.onclick = () => startPrAction("review", "");
    prBarBtn.hidden = false;
    prBarBtn.textContent = "Post to GitHub";
    prBarBtn.disabled = Boolean(sess.posting || openCount === 0);
    prBarBtn.onclick = () => openPrPreviewSheet(pull.number, latestReview.index);
  } else {
    prBarAlt.hidden = true;
    prBarAlt.onclick = null;
    prBarBtn.hidden = false;
    prBarBtn.textContent = "Re-review";
    prBarBtn.disabled = !canReReview;
    prBarBtn.onclick = () => startPrAction("review", "");
  }
  prBar.classList.add("is-visible");
  prBar.setAttribute("aria-hidden", "false");
  prBar.inert = false;
  content.classList.add("barred");
}

async function runPrFindingAction(data, ans, findingIdx, actionName, control) {
  if (control) control.disabled = true;
  const thread = current;
  const num = prNumber;
  const sameView = () => thread === current && view.name === "pr" && num === prNumber;
  const path = `/api/threads/${thread}/pr/${actionName === "fix" ? "fix-finding" : "dismiss"}`;
  const issue = Array.isArray(ans.issues) ? ans.issues[findingIdx] : null;
  const body = { number: num, index: ans.index, finding: findingIdx };
  if (issue) {
    body.file = String(issue.file || "");
    body.line = Number(issue.line) || 0;
    body.deleted = Boolean(issue.deleted);
    body.comment = String(issue.comment || "");
  }
  try {
    await apiAction(path, body, 15000);
    if (actionName === "fix") {
      if (!sameView()) return;
      note("Starting the fix", "good");
      poll();
      setTimeout(() => { if (sameView()) poll(); }, 400);
    } else {
      if (!Array.isArray(ans.dismissed)) ans.dismissed = [];
      if (!ans.dismissed.includes(findingIdx)) ans.dismissed.push(findingIdx);
      if (!sameView()) return;
      note("");
      shown = "";
      if (prData) showPrDetail(prData);
      poll();
    }
  } catch (error) {
    if (error?.status === 401) return signedOut();
    if (!sameView()) return;
    note(error?.message || "That did not go through. Try again.", "error");
    if (control) control.disabled = false;
    if (error?.status === 409) poll();
  }
}

function pullChecks(pull) {
  const checks = el("section", "block");
  checks.append(sectionLabel("Checks"));
  const list = el("div", "group flat");
  for (const [at, check] of (pull.checks || []).entries()) {
    const [name, tone] = checkVisual(check.state);
    const status = check.state === "pending" ? "Running" : check.state === "failed" ? "Failed" : "Passed";
    list.append(...checkFold(check, at, pull, "row", [icon(name, "glyph " + tone), el("span", "name", check.name), el("span", "meta " + tone, status)]));
  }
  if (!list.childElementCount) list.append(el("p", "hint", "No checks reported."));
  checks.append(list);
  return checks;
}

function pullWatchControls(data) {
  const pull = data.pull;
  const watch = data.watch;
  if (!watch) return null;
  const thread = current;
  const list = el("div", "group flat pull-watch");
  const set = (action, enabled, row) => {
    row.setAttribute("aria-checked", String(watch[action]));
    const run = async () => {
      row.disabled = true;
      try {
        await apiAction(`/api/threads/${thread}/pr/watch`, { action, enabled, number: pull.number, head: pull.head, base: pull.base, confirm: true });
        row.setAttribute("aria-checked", String(enabled));
        if (view.name === "pr" && current === thread) await poll();
      } catch (error) {
        if (error?.status === 401) return signedOut();
        note(error?.message || "Could not update this pull request.", "error");
      } finally {
        row.disabled = false;
      }
    };
    if (action === "merge" && enabled) {
      confirmSheet("Merge when ready?", `${pull.mergeAs || "Merge"} #${pull.number} into ${pull.base} when its checks pass?`, "Turn on", "Cancel", run);
    } else run();
  };
  for (const [key, title, allowed] of [
    ["fix", "Fix failed checks for me", watch.canFix],
    ["merge", "Merge when ready", watch.canMerge],
  ]) {
    const row = sToggleRow(title, "", watch[key], (value) => set(key, value, row), {
      disabled: !may("approve") || (!allowed && !watch[key]),
    });
    list.append(row);
  }
  const merge = button("Merge", "primary pull-merge", () => openMergeSheet(pull, { ...data, pr: pull }));
  merge.disabled = !may("approve") || !watch.canMerge || !(pull.canMerge || pull.mergeable);
  list.append(merge);
  return list;
}

function showPrDetail(data) {
  prData = data;
  viewCache.set("pr:" + current + ":" + prNumber, data);
  const pull = data.pull;
  const sess = data.session || {};
  const busy = Boolean(sess.running || sess.posting);
  prLastActive = busy;
  byId("title").textContent = "Pull request";
  subtitle([`#${pull.number}`, pull.repo].filter(Boolean).join(" · "));
  const link = safeHref(pull.url);
  prLink.hidden = headerActions.hidden = !link;
  if (link) prLink.href = link;
  const allowed = Array.isArray(data.providers) ? data.providers : [];
  const chosenProvider = prProviderChoice !== null ? prProviderChoice : (data.selectedProvider || "");
  const answers = Array.isArray(sess.answers) ? sess.answers : [];
  let latestReview = null;
  let latestOpenCount = 0;
  for (let i = answers.length - 1; i >= 0; i -= 1) {
    if (answers[i].action === "review") {
      latestReview = answers[i];
      const dSet = new Set(Array.isArray(latestReview.dismissed) ? latestReview.dismissed : []);
      const rawIssues = Array.isArray(latestReview.issues) ? latestReview.issues : [];
      latestOpenCount = rawIssues.filter((_, idx) => !dSet.has(idx)).length;
      break;
    }
  }
  syncPrBar(data, latestReview, latestOpenCount, busy, allowed);
  const drawKey = "pr:" + JSON.stringify([
    current,
    prNumber,
    pull,
    sess,
    allowed,
    chosenProvider,
    data.walled,
    data.canPost,
    data.canFix,
    data.fixTip,
    data.watch,
    data.localHead,
    data.dirty,
    may("send"),
    may("approve"),
    [...prOpenFiles.entries()],
    [...prOpenNotes.entries()],
    [...prOpenFixed.values()],
  ]);
  draw(data, () => {
    const blocks = [];
    const [ic, cls, stateText] = prStateVisual(pull);
    const headCard = el("section", "block");
    const hc = el("div", "group pr-head-card");
    hc.append(el("h3", "pr-title", pull.title || "Pull request"));
    const meta = el("div", "pr-row-meta");
    meta.append(icon(ic, "glyph " + cls), prChip(stateText, cls), el("span", "meta", pull.author || "ghost"));
    const counts = el("span", "diff-counts");
    counts.append(el("span", "add", `+${pull.added || 0}`), el("span", "del", `\u2212${pull.removed || 0}`));
    meta.append(counts);
    hc.append(meta);
    const headActions = el("div", "pr-head-links");
    if (pull.base) headActions.append(el("span", "meta pull-branch", [pull.branch, `into ${pull.base}`].filter(Boolean).join(" ")));
    const href = safeHref(pull.url);
    if (href) {
      const gh = el("a", "pr-pill-btn", "");
      gh.href = href;
      gh.target = "_blank";
      gh.rel = "noopener noreferrer";
      gh.append(icon("globe", "glyph"), el("span", "", "GitHub"));
      headActions.append(gh);
    }
    headActions.append(refreshButton());
    hc.append(headActions);
    headCard.append(hc);
    blocks.push(headCard, pullChecks(pull));
    if (latestReview) {
      const dest = button("", "row latest-review", () => {
        content.querySelector(".pr-review-block")?.scrollIntoView({ block: "nearest" });
      });
      const text = latestOpenCount ? plural(latestOpenCount, "finding") : "No open findings";
      dest.append(icon("shield", "glyph"), sLabel("Review", text), chevron());
      blocks.push(dest);
    }
    const watch = pullWatchControls(data);
    if (watch) blocks.push(watch);

    const actSec = el("section", "block");
    const actBar = el("div", "pr-action-bar");
    for (const [act, label, icName, primary] of [
      ["explain", "Explain", "book", true],
      ["review", "Review", "search", false],
      ["describe", "Describe", "pencil", false],
    ]) {
      const btn = button("", "pr-action-btn" + (primary ? " is-primary" : ""), () => startPrAction(act, ""));
      btn.disabled = busy || !may("send") || !allowed.length;
      btn.append(icon(icName, "glyph"), el("span", "", label));
      actBar.append(btn);
    }
    const selectWrap = el("label", "pr-provider-wrap");
    const sel = document.createElement("select");
    sel.className = "pr-provider-select";
    sel.setAttribute("aria-label", "Provider");
    const autoOpt = document.createElement("option");
    autoOpt.value = "";
    autoOpt.textContent = "Auto";
    sel.append(autoOpt);
    for (const prov of allowed) {
      const opt = document.createElement("option");
      opt.value = prov.id;
      opt.textContent = prov.label;
      sel.append(opt);
    }
    sel.value = allowed.some((p) => p.id === chosenProvider) ? chosenProvider : "";
    sel.disabled = busy || !may("send") || !allowed.length;
    sel.addEventListener("change", () => {
      prProviderChoice = sel.value;
    });
    selectWrap.append(sel);
    actBar.append(selectWrap);
    actSec.append(actBar);

    const askForm = document.createElement("form");
    askForm.className = "pr-ask-form";
    const askInput = document.createElement("input");
    askInput.type = "text";
    askInput.className = "pr-ask-input";
    askInput.placeholder = "Ask about this PR";
    askInput.setAttribute("aria-label", "Ask about this PR");
    askInput.value = prQuestion;
    askInput.disabled = busy || !may("send") || !allowed.length;
    const askBtn = button("Ask", "pr-action-btn is-primary pr-ask-submit", () => {});
    askBtn.type = "submit";
    askBtn.disabled = busy || !may("send") || !allowed.length || !prQuestion.trim();
    askInput.addEventListener("input", () => {
      prQuestion = askInput.value;
      if (!prQuestion) prFinding = null;
      askBtn.disabled = busy || !may("send") || !allowed.length || !prQuestion.trim();
    });
    askForm.addEventListener("submit", (e) => {
      e.preventDefault();
      if (!prQuestion.trim() || busy || !may("send") || !allowed.length) return;
      const q = prQuestion.trim();
      const f = prFinding;
      prQuestion = "";
      prFinding = null;
      startPrAction("ask", q, f);
    });
    askForm.append(askInput, askBtn);
    actSec.append(askForm);
    if (prFinding) {
      const fChip = el("div", "pr-finding-tag");
      fChip.append(el("span", "", `About finding ${prFinding[1] + 1}`));
      const clearF = button("Clear", "pr-finding-clear", () => {
        prFinding = null;
        shown = "";
        showPrDetail(data);
      });
      fChip.append(clearF);
      actSec.append(fChip);
    }
    if (!allowed.length) {
      actSec.append(el("p", "pr-note", "No signed-in provider is available for this PR."));
    }
    blocks.push(actSec);

    if (sess.running) {
      const card = el("div", "group pr-status-card");
      card.append(icon("working", "glyph is-link"), el("span", "", `${prAnswerHeading(sess.running)} · Reading diff…`));
      blocks.push(card);
    }
    if (sess.posting) {
      const card = el("div", "group pr-status-card");
      card.append(icon("working", "glyph is-link"), el("span", "", "Sending to GitHub…"));
      blocks.push(card);
    }
    if (sess.error) {
      const card = el("div", "group pr-error-card");
      card.append(icon("badCircle", "glyph is-bad"), el("span", "", sess.error));
      blocks.push(card);
    }
    if (sess.failedPost) {
      const card = el("div", "group pr-error-card");
      const wrap = el("div", "pr-error-body");
      wrap.append(el("span", "", sess.failedPost.error || "Could not post to GitHub."));
      if (data.canPost && may("approve")) {
        wrap.append(button("Reopen preview", "pr-pill-btn", () => openPrPreviewSheet(pull.number, sess.failedPost.index)));
      }
      card.append(icon("badCircle", "glyph is-bad"), wrap);
      blocks.push(card);
    }

    if (!answers.length && !sess.running && !sess.error) {
      blocks.push(stateCard("PR helper", "Pick Explain, Review, Describe, or ask a question below.", stateIcon("book")));
    }
    const canSend = may("send");
    const canAct = canSend && !data.walled;
    for (let i = answers.length - 1; i >= 0; i -= 1) {
      const ans = answers[i];
      if (ans.action === "review") {
        if (ans.stale && ans !== latestReview) continue;
        const sec = el("section", "block pr-review-block");
        if (ans.stale) {
          const card = el("div", "card rv-summary pr-stale-card");
          const top = el("div", "rv-summary-head");
          const verdict = el("div", "rv-verdict");
          const badge = el("span", "rv-badge is-warn");
          badge.append(icon("warning", "rv-badge-ico"));
          verdict.append(badge, el("h3", "rv-verdict-title", "New commits pushed"));
          top.append(verdict, reviewChip("Outdated", "is-warn"));
          card.append(top);
          card.append(el("p", "rv-summary-text", "Re-review to update findings for the latest commit."));
          sec.append(card);
          blocks.push(sec);
          continue;
        }
        if (ans.cut || ans.skipped > 0) {
          const notes = el("div", "pr-review-notes");
          if (ans.cut) notes.append(el("p", "pr-warn-text", "Large diff cut short. This answer covers only the first part."));
          if (ans.skipped > 0) notes.append(el("p", "meta", `Findings left out: ${ans.skipped}`));
          sec.append(notes);
        }
        const by = String(ans.by || "codex").toLowerCase();
        const byLabel = ans.by || providerShort(by);
        const rawIssues = Array.isArray(ans.issues) ? ans.issues : [];
        const fixed = Array.isArray(ans.fixed) ? ans.fixed : [];
        const dismissedSet = new Set(Array.isArray(ans.dismissed) ? ans.dismissed : []);
        const sentSet = new Set(Array.isArray(ans.sentFixes) ? ans.sentFixes : []);
        const comments = [];
        for (let n = 0; n < rawIssues.length; n += 1) {
          if (dismissedSet.has(n)) continue;
          const it = rawIssues[n];
          if (it.hidden) continue;
          comments.push({
            id: n,
            path: String(it.file || ""),
            line: Number(it.line) || 0,
            new_side: !it.deleted,
            text: String(it.codeLine || ""),
            note: String(it.comment || ""),
            severity: it.severity || "medium",
            title: String(it.title || ""),
            suggestion: it.suggestion || null,
            delta: it.delta || "plain",
            movedFrom: it.movedFrom ?? null,
          });
        }
        const files = effectiveReviewFiles({ files: ans.files, comments });
        const verdictOverride = comments.length > 0 ? null
          : rawIssues.some((issue) => issue.hidden) ? { icon: "warning", cls: "is-warn", text: "Some findings are hidden" }
          : rawIssues.length > 0 ? { icon: "x", cls: "is-quiet", text: "All findings dismissed" }
          : fixed.length > 0 ? { icon: "okCircle", cls: "is-good", text: "All findings fixed" }
          : null;
        sec.append(reviewSummaryCard({
          by,
          byLabel,
          foundCount: rawIssues.length === 0 && fixed.length === 0 ? 0 : Math.max(rawIssues.length, 1),
          verdictOverride,
          summaryText: ans.summary || "",
          files,
          comments,
          onJumpFile: (path) => {
            const fKey = `${ans.index}:${path}`;
            prOpenFiles.set(fKey, true);
            showPrDetail(data);
            requestAnimationFrame(() => {
              const target = [...content.querySelectorAll(".rv-file-card")].find((node) => node.dataset.rvFile === fKey);
              target?.scrollIntoView({ behavior: reducedMotion() ? "auto" : "smooth", block: "start" });
            });
          },
        }));
        if (files.length > 0) {
          const hasAnyPrimary = comments.some((c) => c.severity !== "low");
          files.forEach((f, idx) => {
            const fComments = comments.filter((c) => c.path === f.path);
            if (f.lines.length === 0 && fComments.length === 0) return;
            const fKey = `${ans.index}:${f.path}`;
            const open = prOpenFiles.has(fKey)
              ? prOpenFiles.get(fKey)
              : reviewFileOpenDefault(f, fComments, idx === 0, hasAnyPrimary);
            const notesOpen = Boolean(prOpenNotes.get(fKey));
            sec.append(reviewFileCard(by, f, fComments, {
              fileKey: fKey,
              open,
              notesOpen,
              isSent: (c) => sentSet.has(c.id),
              onToggleFile: (next) => {
                prOpenFiles.set(fKey, next);
                if (prData) showPrDetail(prData);
              },
              onToggleNotes: (next) => {
                prOpenNotes.set(fKey, next);
                if (prData) showPrDetail(prData);
              },
              renderFinding: (c) => reviewFindingCard(by, c, {
                isSent: sentSet.has(c.id),
                canFix: canAct && may("approve"),
                fixDisabled: !data.canFix,
                fixTitle: data.fixTip || "",
                canAsk: canSend && !busy && allowed.length > 0,
                canDismiss: canAct,
                onFix: (btn) => runPrFindingAction(data, ans, c.id, "fix", btn),
                onAsk: () => {
                  prFinding = [ans.index, c.id];
                  prQuestion = `How would I fix finding ${c.id + 1} on line ${c.line}?`;
                  shown = "";
                  showPrDetail(data);
                  const input = content.querySelector(".pr-ask-input");
                  if (input) input.focus();
                },
                onDismiss: (btn) => runPrFindingAction(data, ans, c.id, "dismiss", btn),
              }),
            }));
          });
        }
        if (fixed.length > 0) {
          sec.append(reviewFixedCard(fixed, prOpenFixed.has(ans.index), (next) => {
            if (next) prOpenFixed.add(ans.index);
            else prOpenFixed.delete(ans.index);
            if (prData) showPrDetail(prData);
          }));
        }
        const postedHref = safeHref(ans.postedUrl);
        if (postedHref || ans !== latestReview) {
          const foot = el("div", "pr-review-foot");
          if (postedHref) {
            const link = el("a", "pr-pill-btn", "Posted on GitHub");
            link.href = postedHref;
            link.target = "_blank";
            link.rel = "noopener noreferrer";
            foot.append(link);
          } else if (!sess.posting && data.canPost && may("approve") && comments.length > 0) {
            foot.append(button("Post to GitHub", "pr-pill-btn is-primary", () => openPrPreviewSheet(pull.number, ans.index)));
          }
          if (ans !== latestReview) {
            const reBtn = button("Re-review", "pr-pill-btn", () => startPrAction("review", ""));
            reBtn.disabled = busy || !canSend || !allowed.length;
            foot.append(reBtn);
          }
          if (foot.children.length) sec.append(foot);
        }
        blocks.push(sec);
        continue;
      }
      const sec = el("section", "block");
      const card = el("div", "group pr-answer-card");
      const head = el("div", "pr-answer-head");
      head.append(el("strong", "", prAnswerHeading(ans.action)), el("span", "meta", ans.by || ""));
      card.append(head);
      if (ans.stale) card.append(el("p", "pr-warn-text", "New commits since this answer."));
      if (ans.cut) card.append(el("p", "pr-warn-text", "Large diff cut short. Covers only the first part."));
      if (ans.skipped > 0) card.append(el("p", "meta", `Findings left out: ${ans.skipped}`));
      if (ans.question) card.append(el("p", "pr-question-text", ans.question));
      const shaped = ans.action === "explain" || ans.action === "ask";
      card.append(shaped ? markdown(ans.text || "", { plainLinks: true }) : el("p", "pr-plain-text", ans.text || ""));
      const foot = el("div", "pr-answer-foot");
      if (ans.action === "describe") {
        foot.append(button("Copy", "pr-pill-btn", () => {
          navigator.clipboard?.writeText(ans.text || "").then(() => note("Copied draft", "good")).catch(() => note("Could not copy", "error"));
        }));
      }
      const postedHref = safeHref(ans.postedUrl);
      if (postedHref) {
        const link = el("a", "pr-pill-btn", "Posted on GitHub");
        link.href = postedHref;
        link.target = "_blank";
        link.rel = "noopener noreferrer";
        foot.append(link);
      } else if (!sess.posting && data.canPost && may("approve")) {
        foot.append(button("Preview post", "pr-pill-btn is-primary", () => openPrPreviewSheet(pull.number, ans.index)));
      }
      if (foot.children.length) card.append(foot);
      sec.append(card);
      blocks.push(sec);
    }
    return blocks;
  }, drawKey);
}

async function startPrAction(action, question, finding) {
  const thread = current;
  const num = prNumber;
  const body = { number: num, action };
  if (action === "ask") {
    body.question = question;
    if (Array.isArray(finding)) body.finding = finding;
  }
  if (prProviderChoice !== null) body.provider = prProviderChoice || "auto";
  try {
    await apiAction(`/api/threads/${thread}/pr/ask`, body, 30000);
    await poll();
  } catch (error) {
    if (error?.status === 401) return signedOut();
    note(error?.message || "Could not start pull request helper.", "error");
    if (action === "ask" && !prQuestion && current === thread && prNumber === num) {
      prQuestion = question;
      prFinding = finding || null;
    }
    if (prData) showPrDetail(prData);
  }
}

async function openPrPreviewSheet(number, index) {
  const thread = current;
  let preview;
  try {
    preview = await apiAction(`/api/threads/${thread}/pr/preview`, { number, index }, 30000);
  } catch (error) {
    if (error?.status === 401) return signedOut();
    note(error?.message || "Could not build preview.", "error");
    return;
  }
  if (thread !== current || view.name !== "pr" || number !== prNumber) return;
  renderPrPreviewSheet(thread, number, index, preview);
}

function renderPrPreviewSheet(thread, number, index, initial) {
  let server = initial;
  let localTitle = server.title ?? null;
  let localBody = server.body || "";
  let localComments = (server.comments || []).map((c) => ({ file: c.file, line: c.line, deleted: c.deleted, include: Boolean(c.include), body: c.body || "" }));
  let sendingPost = false;
  let sheetToken = 0;

  const isDirty = () => {
    if (server.replace && localTitle !== (server.title ?? "")) return true;
    if (localBody !== (server.body || "")) return true;
    const orig = server.comments || [];
    if (localComments.length !== orig.length) return true;
    return localComments.some((c, i) => c.include !== Boolean(orig[i].include) || c.body !== (orig[i].body || ""));
  };
  const canPostNow = () => {
    if (!localBody.trim()) return false;
    if (server.replace && !(localTitle || "").trim()) return false;
    if (localComments.length && (!localComments.some((c) => c.include) || localComments.some((c) => c.include && !c.body.trim()))) return false;
    return true;
  };
  const verbLabel = () => {
    if (isDirty()) return "Update preview";
    if (server.replace) return "Replace title and description";
    if (server.action === "review") return "Post review";
    return "Post comment";
  };

  const infoText = server.replace
    ? "This replaces the current title and description on GitHub."
    : server.action === "review"
      ? "Post selected comments as one GitHub review. This does not approve or request changes."
      : "Post this comment on the pull request as your GitHub account.";
  const nodes = [el("p", server.replace ? "sheet-warn" : "sheet-ask", infoText)];

  if (server.replace) {
    nodes.push(el("p", "pr-sheet-sub", "Current"));
    const cur = el("div", "group pr-current-box");
    cur.append(el("strong", "", server.currentTitle || ""), el("p", "pr-plain-text", server.currentBody || ""));
    nodes.push(cur);
    const titleWrap = el("label", "sheet-field");
    titleWrap.append(el("span", "", "New title"));
    const titleInput = document.createElement("input");
    titleInput.value = localTitle || "";
    titleInput.addEventListener("input", () => {
      localTitle = titleInput.value;
      syncBtn();
    });
    titleWrap.append(titleInput);
    nodes.push(titleWrap);
  }

  const bodyWrap = el("label", "sheet-field");
  bodyWrap.append(el("span", "", server.replace ? "New description" : "Comment"));
  const bodyInput = document.createElement("textarea");
  bodyInput.rows = 4;
  bodyInput.value = localBody;
  bodyInput.addEventListener("input", () => {
    localBody = bodyInput.value;
    syncBtn();
  });
  bodyWrap.append(bodyInput);
  nodes.push(bodyWrap);

  for (let i = 0; i < localComments.length; i += 1) {
    const c = localComments[i];
    const row = el("div", "pr-preview-comment");
    const check = el("label", "pr-check-label");
    const cb = document.createElement("input");
    cb.type = "checkbox";
    cb.checked = c.include;
    const ta = document.createElement("textarea");
    ta.rows = 2;
    ta.value = c.body;
    ta.disabled = !c.include;
    cb.addEventListener("change", () => {
      c.include = cb.checked;
      ta.disabled = !c.include;
      syncBtn();
    });
    ta.addEventListener("input", () => {
      c.body = ta.value;
      syncBtn();
    });
    check.append(cb, el("span", "", `${c.file}:${c.line} (${c.deleted ? "old" : "new"})`));
    row.append(check, ta);
    nodes.push(row);
  }

  const cleanedNote = el("p", "sheet-warn", "Text adjusted for mentions, hidden comments or length. Check the updated preview.");
  cleanedNote.hidden = !server.cleaned;
  nodes.push(cleanedNote);

  const actions = el("div", "sheet-actions");
  const cancel = button("Cancel", "sheet-btn", () => closeActionSheet(true));
  const submit = button(verbLabel(), "sheet-btn primary", async () => {
    if (sendingPost || !canPostNow()) return;
    sendingPost = true;
    cancel.disabled = true;
    submit.disabled = true;
    if (isDirty()) {
      const payload = { number, index, body: localBody };
      if (server.replace) payload.title = localTitle;
      if (localComments.length) payload.comments = localComments.map((c) => ({ include: c.include, body: c.body }));
      try {
        const updated = await apiAction(`/api/threads/${thread}/pr/preview`, payload, 30000);
        if (actionSheetOpen && actionSheetToken === sheetToken) renderPrPreviewSheet(thread, number, index, updated);
      } catch (error) {
        sendingPost = false;
        cancel.disabled = false;
        syncBtn();
        if (error?.status === 401) return signedOut();
        note(error?.message || "Could not update preview.", "error");
      }
      return;
    }
    const postPayload = { previewId: server.previewId, confirm: true, body: server.body };
    if (server.replace) postPayload.title = server.title;
    if (server.comments?.length) postPayload.comments = server.comments.map((c) => ({ include: Boolean(c.include), body: c.body }));
    try {
      await apiAction(`/api/threads/${thread}/pr/post`, postPayload, 30000);
      if (actionSheetOpen && actionSheetToken === sheetToken) closeActionSheet(true);
      note("Sending to GitHub…", "good");
      await poll();
    } catch (error) {
      sendingPost = false;
      cancel.disabled = false;
      syncBtn();
      if (error?.status === 401) return signedOut();
      note(error?.message || "Could not post to GitHub.", "error");
    }
  });
  const syncBtn = () => {
    submit.textContent = sendingPost ? (isDirty() ? "Updating…" : "Sending…") : verbLabel();
    submit.disabled = sendingPost || !canPostNow();
  };
  syncBtn();
  actions.append(cancel, submit);
  nodes.push(actions);
  sheetToken = openActionSheet(`${server.repo} #${server.number}`, nodes);
}

function fetched(at) {
  const base = apiBaseForMac(at.mac);
  if (at.name === "thread") return api(`${base}/threads/${at.arg}?rev=${rev}`);
  if (at.name === "new" && isRemoteMac(at.mac)) return api(`${base}/threads`);
  if (at.name === "changes") return apiAction(`/api/threads/${at.arg}/changes${changesScope === "all" ? "?scope=all" : ""}`, undefined, 30000);
  if (at.name === "run") return apiAction(`/api/threads/${at.arg}/run`);
  if (at.name === "files") {
    const params = new URLSearchParams();
    if (filesQuery.trim()) params.set("q", filesQuery.trim());
    else if (at.dir) params.set("dir", at.dir);
    const qs = params.toString();
    return apiAction(`/api/threads/${at.arg}/files${qs ? "?" + qs : ""}`, undefined, 15000);
  }
  if (at.name === "file") return apiAction(`/api/threads/${at.arg}/file?path=${encodeURIComponent(at.path || "")}`, undefined, 15000);
  if (at.name === "pulls") return apiAction(`/api/threads/${at.arg}/pulls?limit=${pullsLimit}`, undefined, 30000);
  if (at.name === "pr") return apiAction(`/api/threads/${at.arg}/pr/detail?number=${encodeURIComponent(String(at.number || ""))}${prLastActive ? "&cached=1" : ""}`, undefined, 30000);
  if (at.name === "review") return apiAction(`/api/threads/${at.arg}/review/${encodeURIComponent(at.item || "")}`, undefined, 15000);
  if (at.name === "add") return api("/api/folders", { path: at.arg });
  if (at.name === "history") return api("/api/history", { query: historyQuery, shelf: historyShelf });
  if (at.name === "usage") return api("/api/usage");
  if (at.name === "settings" || at.name === "setting") return api("/api/settings");
  return api("/api/threads");
}

function watchAlerts() {
  if (view.name !== "terminal") return;
  clearTimeout(timer);
  timer = setTimeout(async () => {
    if (document.visibilityState === "visible") {
      try {
        const list = await api("/api/threads");
        syncAgentsDot(list.threads || []);
        if (termState.disabled && list.terminal) startTermView();
      } catch {}
    }
    watchAlerts();
  }, 3000);
}

async function poll() {
  clearTimeout(timer);
  if (!token || pairedMac) return;
  if (view.name === "terminal") {
    round += 1;
    startTermView();
    watchAlerts();
    return;
  }
  const mine = ++round;
  const at = view;
  try {
    art ||= await api("/art.json");
    if (!envsData || (isRemoteMac(activeMac()) || ["home", "agents", "settings"].includes(at.name) || (at.name === "setting" && (at.arg === "environments" || at.arg.startsWith("mac:")))) && Date.now() - envsLastPoll > (linkedMacCount() ? 4000 : 10000)) {
      fetchEnvsAndListings(at.name === "setting" && at.arg === "environments" && !envsData).then(() => {
        if (mine !== round) return;
        if (view.name === "home" && viewCache.get("home")) showHome(viewCache.get("home"));
        else if (view.name === "agents" && viewCache.get("agents")) showAgents(viewCache.get("agents"));
        else if (view.name === "settings" || (view.name === "setting" && (view.arg === "environments" || view.arg.startsWith("mac:")))) paintSettings();
      });
    }
    if (!["home", "agents", "new"].includes(at.name) && (!catalogLoaded || (document.visibilityState === "visible" && Date.now() - lastBgPoll > 3000))) {
      lastBgPoll = Date.now();
      const unseen = !catalogLoaded;
      api("/api/threads").then((list) => {
        syncAgentsDot(list.threads || []);
        if (!unseen) return;
        storeCatalog(list);
        rememberThreads(list.threads);
        if (list.background) syncSky(list.background);
        updateComposerControls(false);
      }).catch(() => {});
    }
    if ((at.name === "settings" || (at.name === "setting" && at.arg === "phone-notifications")) && !pushState.publicKey) refreshPushState();
    const data = await fetched(at);
    if (mine !== round) return;
    if (failures) note("");
    failures = 0;
    offline = false;
    if (at.name === "review") reviewSent.clear();
    if (!held) {
      screens[at.name](data);
      if (at.name === "add" || at.name === "files" || at.name === "file") return;
    }
  } catch (error) {
    if (mine !== round) return;
    const status = typeof error === "number" ? error : error?.status;
    if (status === 401) return signedOut();
    if (at.name === "add" && error === "level") {
      content.replaceChildren(stateCard("Not allowed", NOT_ALLOWED));
      return;
    }
    if (at.name === "add" && (status === 403 || status === 404)) {
      content.replaceChildren(
        stateCard(
          "Folder unavailable",
          status === 403 ? "That folder cannot be opened from your phone." : "That folder no longer exists.",
        ),
      );
      return;
    }
    if (at.name === "files" || at.name === "file") {
      const retry = status === 400 || status === 403 || status === 404 ? null : button("Retry", "plain-action", () => poll());
      const titleText = at.name === "file" ? "File unavailable" : "Files unavailable";
      const fallback = status === 403
        ? "That path cannot be opened from your phone."
        : status === 404
          ? (at.name === "file" ? "That file no longer exists." : "That folder no longer exists.")
          : "Could not reach your Mac.";
      content.replaceChildren(stateCard(titleText, error?.message || fallback, stateIcon(at.name === "file" ? "file" : "folder"), retry));
      if (at.name === "file") syncFileBar(null);
      return;
    }
    if (at.name === "review") {
      const retry = status === 403 || status === 404 ? null : button("Retry", "plain-action", () => poll());
      const fallback = status === 403 ? "That review cannot be opened from your phone." : status === 404 ? "That review no longer exists." : "Could not reach your Mac.";
      syncReviewBar(null);
      content.replaceChildren(stateCard("Review unavailable", error?.message || fallback, stateIcon("file"), retry));
      return;
    }
    if (at.name === "thread" && isRemoteMac(at.mac)) {
      const mac = macInfo(at.mac);
      const cached = viewCache.get(viewKey(at));
      if (cached) showThread(cached);
      note(`${mac?.name || "That Mac"} is offline. Showing what it last sent.`);
      if (mine === round) timer = setTimeout(poll, 5000);
      return;
    }
    if (status === 404) return replace("");
    failures += 1;
    if (at.name === "settings" || at.name === "setting") {
      offline = true;
      paintSettings();
      note(settingsData ? OFFLINE : "Cannot reach your Mac. Retrying…");
    } else if (at.name === "changes" || at.name === "pulls" || at.name === "pr") {
      note(error?.message || "Cannot reach your Mac. Retrying…", "error", () => poll());
    } else {
      note("Cannot reach your Mac. Retrying…", "error");
    }
  }
  const pause = ((at.name === "pr" && prLastActive) || (at.name === "review" && reviewLastRunning)) && !failures
    ? 1500
    : (at.name === "history" || at.name === "changes" || at.name === "pulls" || at.name === "pr" || at.name === "review") && !failures
      ? 10000
      : failures < 10
        ? 2000
        : 30000;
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
  for (const slot of mediaCache.values()) {
    if (slot.url) URL.revokeObjectURL(slot.url);
  }
  mediaCache.clear();
  closeMediaViewer();
  for (const key of [...pendingFiles.keys()]) clearAllPendingFiles(key);
}

function signedOut(reason) {
  let saved = "";
  try {
    saved = localStorage.getItem("leo-token") || "";
  } catch {}
  pairedMac = "";
  pushState.busy = false;
  if (reason !== "manual" && saved && saved !== token) {
    token = saved;
    pushState.loaded = false;
    pushState.subscribed = false;
    revokeAllMedia();
    route();
    return;
  }
  if (reason === "manual") {
    unsent.clear();
    unsent.save();
  }
  clearTimeout(timer);
  round += 1;
  token = "";
  keep("");
  lastAlert = null;
  bannerQueue = [];
  dismissBanner();
  pushState.subscribed = false;
  pushState.endpoint = "";
  level = "approve";
  composeFab.hidden = false;
  closeInfoSheet(false);
  closePicker(false);
  closeProjectSheet(false);
  closeActionSheet(false);
  revokeAllMedia();
  const body = reason === "manual"
    ? "You signed out of this phone. On your Mac, open Settings, Environments, and choose Pair a device to get back in, then scan the code or paste the link below."
    : "This link no longer works. On your Mac, open Settings, Environments, choose Pair a device, then scan the code or paste the link below.";
  headerEl.hidden = true;
  content.classList.add("pairing-screen");
  content.replaceChildren(pairCard("Phone signed out", body));
  shown = "";
  activeThread = null;
  setComposerVisible(false);
  syncReadonly(null);
  syncChangesBar(null);
  syncFileBar(null);
  syncPrBar(null);
  syncReviewBar(null);
  changesCheckLogs.clear();
  checkStepsOpen.clear();
  checkStepsRead.clear();
  filesData = null;
  fileData = null;
  pullsData = null;
  prData = null;
  prOpenFiles.clear();
  prOpenNotes.clear();
  prOpenFixed.clear();
  prLastActive = false;
  filesSearchEl = null;
  filesResultsEl = null;
  terminalAllowed = false;
  stopTermView();
  setTabbarVisible(false);
  headerActions.hidden = true;
  settingsData = null;
  envsData = null;
  envListings.clear();
  envRowPreviews.clear();
  macFilter = "all";
  note("");
}

function parse(hash) {
  const mac = hash.get("m") || "";
  if (hash.get("changes")) return { name: "changes", arg: encodeURIComponent(hash.get("changes")), mac: "" };
  if (hash.get("run")) return { name: "run", arg: encodeURIComponent(hash.get("run")), mac: "" };
  if (hash.get("terminal")) return { name: "terminal", arg: encodeURIComponent(hash.get("terminal")), mac: "" };
  if (hash.get("files")) return { name: "files", arg: encodeURIComponent(hash.get("files")), dir: hash.get("dir") || "", mac: "" };
  if (hash.get("file")) return { name: "file", arg: encodeURIComponent(hash.get("file")), path: hash.get("path") || "", line: Number(hash.get("line")) || 0, mac: "" };
  if (hash.get("pulls")) return { name: "pulls", arg: encodeURIComponent(hash.get("pulls")), mac: "" };
  if (hash.get("pr")) return { name: "pr", arg: encodeURIComponent(hash.get("pr")), number: Number(hash.get("n")) || 0, mac: "" };
  if (hash.get("review")) return { name: "review", arg: encodeURIComponent(hash.get("review")), item: hash.get("i") || "", mac: "" };
  if (hash.get("t")) return { name: "thread", arg: encodeURIComponent(hash.get("t")), mac };
  if (hash.get("new")) return { name: "new", arg: hash.get("new"), mac };
  if (hash.has("add")) return { name: "add", arg: hash.get("add"), mac: "" };
  if (hash.get("s")) return { name: "setting", arg: hash.get("s"), mac: "" };
  const tab = hash.get("tab");
  if (tab === "agents" || tab === "history" || tab === "usage" || tab === "settings") return { name: tab, arg: "", mac: "" };
  return { name: "home", arg: "", mac: "" };
}

function syncTabs(name) {
  const show = isTabView(name) && Boolean(token);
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
  ptrState.runId += 1;
  ptrState.refreshing = false;
  ptrReset(false);
  const hash = new URLSearchParams(location.hash.slice(1));
  if (hash.has("token")) {
    const candidate = (hash.get("token") || "").trim();
    history.replaceState(null, "", "/");
    if (candidate) {
      if (!token) {
        headerEl.hidden = true;
        content.classList.add("pairing-screen");
        byId("title").textContent = "Leo Code";
        byId("back").hidden = true;
        setTabbarVisible(false);
        setComposerVisible(false);
        headerActions.hidden = true;
        content.replaceChildren(loadingPair());
      }
      pairFromHash(candidate);
      return;
    }
  }
  closeInfoSheet(false);
  closePicker(false);
  closeProjectSheet(false);
  closeActionSheet(false);
  headerEl.hidden = !token || Boolean(pairedMac);
  content.classList.toggle("pairing-screen", headerEl.hidden);
  if (pairedMac && token) {
    setTabbarVisible(false);
    setComposerVisible(false);
    showPaired();
    if (!pushState.loaded) refreshPushState();
    return;
  }
  if (shown && view.name !== "thread") scrolled.set(view.name + view.arg, content.scrollTop);
  const prevView = view;
  view = parse(new URLSearchParams(location.hash.slice(1)));
  if (view.name === "pulls" && view.arg !== prevView.arg) pullsLimit = 100;
  if (prevView.name === "terminal" && (view.name !== "terminal" || prevView.arg !== view.arg)) stopTermView();
  current = (view.name === "thread" || view.name === "changes" || view.name === "files" || view.name === "file" || view.name === "pulls" || view.name === "pr" || view.name === "review" || view.name === "run" || view.name === "terminal") ? view.arg : "";
  if (view.name === "review" && (reviewThread !== current || reviewItem !== (view.item || ""))) {
    reviewThread = current;
    reviewItem = view.item || "";
    reviewData = null;
    reviewOpenFiles.clear();
    reviewNotesOpen = false;
    reviewSent.clear();
    reviewLastRunning = false;
  }
  if (view.name === "pulls" && pullsThread !== current) {
    pullsThread = current;
    pullsData = null;
  }
  if (view.name === "pr" && (prThread !== current || prNumber !== (view.number || 0))) {
    prThread = current;
    prNumber = view.number || 0;
    prData = null;
    prQuestion = "";
    prFinding = null;
    prProviderChoice = null;
    prOpenFiles.clear();
    prOpenNotes.clear();
    prOpenFixed.clear();
    prLastActive = false;
  }
  if (view.name === "changes" && changesThread !== current) {
    changesThread = current;
    changesScope = "thread";
    changesData = null;
    changesChecksOpen = false;
    changesChecksToggled = false;
    changesFixing = false;
    changesFixingThread = "";
    changesErrorShown = false;
    changesOpenFiles.clear();
    changesSpacing.clear();
    changesCheckLogs.clear();
    prDraft = { title: "", body: "" };
    mergeSettle = true;
  }
  if (view.name === "files" && (filesThread !== current || filesDir !== (view.dir || ""))) {
    filesThread = current;
    filesDir = view.dir || "";
    filesData = null;
    filesQuery = "";
    filesSearchEl = null;
    filesResultsEl = null;
    clearTimeout(filesSearchTimer);
    filesReqSeq += 1;
  }
  if (view.name === "file" && (fileThread !== current || filePath !== (view.path || ""))) {
    fileThread = current;
    filePath = view.path || "";
    fileData = null;
  }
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
  const termView = view.name === "terminal";
  headerEl.dataset.mode = tabView ? "tab" : chatView ? "chat" : termView ? "terminal" : "sub";
  headerEl.classList.remove("is-scrolled");
  if (!termView) {
    headerEl.style.transform = "";
    headingEl.removeAttribute("role");
    headingEl.removeAttribute("tabindex");
    headingEl.removeAttribute("aria-label");
  } else {
    headingEl.setAttribute("role", "button");
    headingEl.tabIndex = 0;
    headingEl.setAttribute("aria-label", "Switch terminal");
  }
  content.dataset.screen = view.name;
  content.classList.toggle("chat", chatView);
  content.classList.toggle("terminal", termView);
  content.classList.toggle("sub", view.name === "add" || view.name === "setting" || view.name === "changes" || view.name === "files" || view.name === "file" || view.name === "pulls" || view.name === "pr" || view.name === "review" || view.name === "run");
  content.classList.toggle("barred", view.name === "changes" || view.name === "file" || view.name === "run");
  if (view.name !== "changes") syncChangesBar(null);
  if (view.name !== "file") syncFileBar(null);
  syncPrBar(null);
  syncReviewBar(null);
  applyNavAnimation(termView ? "" : navDir);
  navDir = "";

  const key = draftKey();
  message.value = unsent.get(key) || "";
  byId("back").hidden = tabView;
  byId("agent").hidden = true;
  byId("agent").dataset.face = "";
  subtitle("");
  addProjectBtn.hidden = !(view.name === "home" && token && may("approve"));
  addMacBtn.hidden = !(view.name === "setting" && view.arg === "environments" && token && may("approve"));
  undoBtn.hidden = true;
  runStop.hidden = true;
  runStop.disabled = false;
  termMoreBtn.hidden = !termView;
  threadMoreBtn.hidden = true;
  filesSearchBtn.hidden = true;
  prLink.hidden = true;
  prLink.removeAttribute("href");
  stopBtn.hidden = true;
  pillDivider.hidden = true;
  headerActions.hidden = !((view.name === "home" || (view.name === "setting" && view.arg === "environments")) && token && may("approve")) && !(termView && token);
  byId("title").textContent = {
    home: "Threads",
    agents: "Agents",
    history: "Agents",
    usage: "Usage",
    settings: "Settings",
    setting: "Settings",
    thread: "",
    changes: "Changes",
    files: "Files",
    pulls: "Pull requests",
    pr: view.number ? `#${view.number}` : "Pull request",
    review: "Review",
    run: "Run",
    terminal: "Terminal",
    file: (view.path || "").split("/").pop() || "File",
    new: "New thread",
    add: "Add project",
  }[view.name];

  if (view.name === "new") {
    const macId = activeMac();
    const remote = isRemoteMac(macId);
    const pList = remote ? (envListings.get(macId)?.data?.projects || []) : projectsCache;
    const project = selectedProject() || pList.find((p) => p.id === view.arg);
    const mac = remote ? macInfo(macId) : null;
    if (project) {
      subtitle([project.name, mac?.name].filter(Boolean).join(" · "));
    }
  } else if (view.name === "thread") {
    const macId = activeMac();
    const remote = isRemoteMac(macId);
    const preview = (remote ? envRowPreviews.get(previewKey(decodeURIComponent(current), macId)) : rowPreview.get(decodeURIComponent(current))) || viewCache.get(viewKey(view))?.thread;
    if (preview) {
      activeThread = preview;
      workers = preview.workers || 0;
      headerFromThread(preview);
      syncThreadHeaderActions(preview);
    }
  } else if (view.name === "setting" && view.arg === "environments") {
    byId("title").textContent = "Environments";
    if (envsData) paintSettings();
  } else if (view.name === "setting" && view.arg.startsWith("mac:")) {
    const mac = macInfo(decodeURIComponent(view.arg.slice(4)));
    byId("title").textContent = mac ? macShortName(mac.name) : "Mac";
    if (envsData) paintSettings();
  } else if (view.name === "changes") {
    const preview = rowPreview.get(decodeURIComponent(current)) || viewCache.get("thread:" + current)?.thread;
    if (preview) subtitle(preview.captain?.name || preview.title || "");
  } else if (view.name === "review") {
    const preview = rowPreview.get(decodeURIComponent(current)) || viewCache.get("thread:" + current)?.thread;
    if (preview) subtitle(preview.captain?.name || preview.title || "");
  } else if (view.name === "terminal") {
    const tile = el("span", "term-tile");
    tile.append(icon("term", ""));
    byId("agent").replaceChildren(tile);
    byId("agent").hidden = false;
  } else if (view.name === "run") {
    const preview = rowPreview.get(decodeURIComponent(current)) || viewCache.get("thread:" + current)?.thread;
    subtitle(preview?.captain?.name || preview?.title || "");
  } else if (view.name === "files") {
    const preview = rowPreview.get(decodeURIComponent(current)) || viewCache.get("thread:" + current)?.thread;
    subtitle(view.dir || preview?.captain?.name || preview?.title || "");
  } else if (view.name === "file") {
    const slash = (view.path || "").lastIndexOf("/");
    subtitle(slash > 0 ? view.path.slice(0, slash) + " · read only" : "read only");
  }

  if (bannerCurrent && threadOpen(bannerCurrent.thread)) dismissBanner();
  if (token) {
    note("");
    const cachedData = viewCache.get(view.name === "setting" ? "settings" : viewKey(view));
    if (view.name === "usage" && (cachedData || usageCache)) {
      showUsage(cachedData || usageCache);
    } else if (view.name === "terminal") {
      renderTermLoading();
    } else if (cachedData && screens[view.name]) {
      screens[view.name](cachedData);
    } else if (view.name === "changes") {
      showChangesSkeleton();
    } else if (view.name === "files") {
      showFilesSkeleton();
    } else if (view.name === "file") {
      showFileSkeleton();
    } else {
      const preview = loadingPage(view.name);
      content.replaceChildren(...(preview ? [preview] : []));
    }
    if (prevView.name !== view.name || prevView.arg !== view.arg) {
      if (!chatView && !view.line) content.scrollTop = scrolled.get(view.name + view.arg) || 0;
    }
  } else if (pairing) {
    byId("title").textContent = "Leo Code";
    content.replaceChildren(loadingPair());
  } else {
    byId("title").textContent = "Leo Code";
    content.replaceChildren(
      pairCard("Connect to your Mac", "On your Mac, open Settings, then Environments, and choose Pair a device."),
    );
    note("");
  }
  syncTabs(view.name);
  syncSearch();
  setJumpVisible(false);
  updateComposerControls(false);
  if (token) {
    ensureSW();
    if (!pushState.loaded || view.name === "settings" || (view.name === "setting" && view.arg === "phone-notifications")) refreshPushState();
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

function ptrEligible() {
  if (!token || pairing || ptrState.refreshing || mediaViewerOpen) return false;
  if (pickerOpen || projectSheetOpen || actionSheetOpen || infoSheetOpen) return false;
  return view.name === "home" || view.name === "usage" || view.name === "thread";
}

function ptrTopOffset() {
  const rect = headerEl.getBoundingClientRect();
  document.documentElement.style.setProperty("--ptr-top", `${Math.max(58, Math.round(rect.bottom))}px`);
}

function ptrPaintPull(pull) {
  if (!ptrEl || !ptrArc) return;
  const ratio = Math.min(1, pull / PTR_THRESHOLD);
  const y = Math.round(pull * 0.85 - 40);
  const scale = (0.75 + 0.25 * ratio).toFixed(3);
  ptrEl.style.opacity = String(Math.min(1, ratio * 1.15));
  ptrEl.style.transform = `translate(-50%, ${y}px) scale(${scale})`;
  ptrArc.style.strokeDashoffset = String((PTR_CIRC * (1 - ratio * 0.82)).toFixed(2));
  content.style.transform = pull > 0 && !reducedMotion() ? `translateY(${Math.round(pull * 0.45)}px)` : "";
}

function ptrReset(animate) {
  ptrState.active = false;
  ptrState.pulling = false;
  ptrState.pull = 0;
  if (!ptrEl) return;
  ptrEl.classList.remove("is-pulling", "is-refreshing");
  ptrEl.style.opacity = "";
  ptrEl.style.transform = "";
  if (ptrArc) ptrArc.style.strokeDashoffset = "";
  content.classList.remove("is-ptr-pulling");
  if (animate && !reducedMotion()) {
    content.classList.add("is-ptr-settling");
    content.style.transform = "";
    setTimeout(() => content.classList.remove("is-ptr-settling"), 320);
  } else {
    content.classList.remove("is-ptr-settling");
    content.style.transform = "";
  }
}

async function ptrRunRefresh() {
  if (ptrState.refreshing || !ptrEl) return;
  const at = { ...view };
  const threadId = current;
  const runId = ++ptrState.runId;
  ptrState.refreshing = true;
  ptrTopOffset();
  ptrEl.classList.remove("is-pulling");
  ptrEl.classList.add("is-refreshing");
  ptrEl.style.opacity = "";
  ptrEl.style.transform = "";
  content.classList.remove("is-ptr-pulling");
  if (!reducedMotion()) {
    content.classList.add("is-ptr-settling");
    content.style.transform = "";
    setTimeout(() => content.classList.remove("is-ptr-settling"), 320);
  } else {
    content.style.transform = "";
  }
  const done = () => {
    if (runId !== ptrState.runId) return;
    ptrState.refreshing = false;
    ptrReset(true);
  };
  try {
    if (at.name === "usage") {
      let data = await api("/api/usage?refresh=1");
      if (runId !== ptrState.runId || view.name !== "usage") return;
      showUsage(data);
      const deadline = Date.now() + PTR_USAGE_TIMEOUT_MS;
      while (data.refreshing && Date.now() < deadline && runId === ptrState.runId && view.name === "usage") {
        await new Promise((resolve) => setTimeout(resolve, 1200));
        if (runId !== ptrState.runId || view.name !== "usage") break;
        data = await api("/api/usage");
        if (runId !== ptrState.runId || view.name !== "usage") break;
        showUsage(data);
      }
      if (runId === ptrState.runId && view.name === "usage") {
        const failed = Array.isArray(data.failed) ? data.failed.filter(Boolean) : [];
        if (failed.length) note(`Could not refresh ${failed.join(", ")} limits.`, "error");
        else if (data.refreshing) note("Still updating limits on your Mac.");
      }
    } else if (at.name === "thread") {
      const data = await api(`${apiBaseForMac(at.mac)}/threads/${threadId}?rev=`);
      if (runId === ptrState.runId && view.name === "thread" && current === threadId && at.mac === activeMac()) {
        showThread(data);
      }
    } else {
      const data = await api("/api/threads");
      if (runId === ptrState.runId && view.name === "home") {
        showHome(data);
        fetchEnvsAndListings(true).then(() => view.name === "home" && showHome(viewCache.get("home")));
      }
    }
    if (failures) {
      failures = 0;
      note("");
    }
  } catch (error) {
    if (runId !== ptrState.runId) return;
    const status = typeof error === "number" ? error : error?.status;
    if (status === 401) {
      done();
      return signedOut();
    }
    note("Could not refresh. Check your Mac connection.", "error");
  } finally {
    done();
  }
}

content.addEventListener("touchstart", (e) => {
  if (!ptrEligible() || e.touches.length !== 1 || content.scrollTop > 0) return;
  const t = e.touches[0];
  ptrState.active = true;
  ptrState.pulling = false;
  ptrState.startX = t.clientX;
  ptrState.startY = t.clientY;
  ptrState.pull = 0;
}, { passive: true });

content.addEventListener("touchmove", (e) => {
  if (!ptrState.active) return;
  if (e.touches.length !== 1 || !ptrEligible()) {
    ptrReset(true);
    return;
  }
  const t = e.touches[0];
  const dx = t.clientX - ptrState.startX;
  const dy = t.clientY - ptrState.startY;
  if (!ptrState.pulling) {
    if (dy <= 0 || content.scrollTop > 0) {
      ptrState.active = false;
      return;
    }
    if (Math.abs(dx) > Math.abs(dy)) {
      ptrState.active = false;
      return;
    }
    if (dy < 8) return;
    ptrState.pulling = true;
    ptrTopOffset();
    ptrEl?.classList.add("is-pulling");
    content.classList.add("is-ptr-pulling");
  }
  if (dy <= 0) {
    ptrReset(false);
    return;
  }
  e.preventDefault();
  const pull = PTR_MAX * (1 - Math.exp(-dy / 140));
  ptrState.pull = pull;
  ptrPaintPull(pull);
}, { passive: false });

const ptrEnd = () => {
  if (!ptrState.active && !ptrState.pulling) return;
  const trigger = ptrState.pulling && ptrState.pull >= PTR_THRESHOLD;
  ptrState.active = false;
  ptrState.pulling = false;
  if (trigger) {
    ptrRunRefresh();
  } else {
    ptrReset(true);
  }
};
content.addEventListener("touchend", ptrEnd, { passive: true });
content.addEventListener("touchcancel", ptrEnd, { passive: true });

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

composeFab.addEventListener("click", () => startNewThread());
newProject.addEventListener("click", () => openProjectSheet());
newFolder.addEventListener("click", () => openProjectSheet());
addProjectBtn.addEventListener("click", () => go("add", 1));
addMacBtn.addEventListener("click", () => openAddMacSheet());

// A redraw under a finger or a held mouse button drops the tap.
window.addEventListener("pointerdown", () => (held = true), true);
for (const name of ["pointerup", "pointercancel", "blur"]) {
  window.addEventListener(name, () => setTimeout(() => (held = false)), name !== "blur");
}
window.addEventListener("keydown", (event) => {
  if (event.key === "Escape") {
    if (mediaViewerOpen) closeMediaViewer();
    else if (bannerCurrent) dismissBanner();
    else if (actionSheetOpen) closeActionSheet(true);
    else if (infoSheetOpen) closeInfoSheet(true);
    else if (pickerOpen) closePicker(true);
    else if (projectSheetOpen) closeProjectSheet(true);
    else if (view.name === "setting" || view.name === "changes" || view.name === "files" || view.name === "file" || view.name === "pulls" || view.name === "pr" || view.name === "review" || view.name === "run" || view.name === "terminal") byId("back").click();
    else if (view.name === "settings" && searching) toggleSearch();
  }
});
window.addEventListener("resize", () => {
  if (composer.classList.contains("is-visible")) syncComposerLayout(false);
});
noteClose.addEventListener("click", () => note(""));
notifyOpen.addEventListener("click", () => {
  const target = bannerCurrent?.thread;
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
      const mac = typeof event.data.mac === "string" ? event.data.mac : "";
      if (target && token) go(threadHash(target, mac));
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
  else if (view.name === "setting") replace("tab=settings", "back");
  else if (view.name === "changes" || view.name === "run" || view.name === "pulls" || view.name === "review" || view.name === "terminal") replace("t=" + decodeURIComponent(current), "back");
  else if (view.name === "pr") replace(pullsHash(current), "back");
  else if (view.name === "file") {
    const slash = (view.path || "").lastIndexOf("/");
    replace(filesHash(current, slash > 0 ? view.path.slice(0, slash) : ""), "back");
  } else if (view.name === "files") {
    if (view.dir) {
      const slash = view.dir.lastIndexOf("/");
      replace(filesHash(current, slash > 0 ? view.dir.slice(0, slash) : ""), "back");
    } else {
      replace("t=" + decodeURIComponent(current), "back");
    }
  } else {
    replace("", "back");
  }
});
mediaViewerClose?.addEventListener("click", () => closeMediaViewer());
if (mediaViewerStage) {
  let pinchStartDist = 0;
  let pinchStartScale = 1;
  let panStartX = 0;
  let panStartY = 0;
  let panOriginX = 0;
  let panOriginY = 0;
  let panning = false;
  const distOf = (a, b) => Math.hypot(b.clientX - a.clientX, b.clientY - a.clientY);
  mediaViewerStage.addEventListener("touchstart", (e) => {
    if (!mediaViewState.img) return;
    if (e.touches.length === 2) {
      panning = false;
      pinchStartDist = distOf(e.touches[0], e.touches[1]);
      pinchStartScale = mediaViewState.scale;
    } else if (e.touches.length === 1) {
      const now = Date.now();
      if (now - mediaViewState.lastTap < 280) {
        mediaViewState.scale = mediaViewState.scale > 1.05 ? 1 : 2;
        if (mediaViewState.scale === 1) {
          mediaViewState.x = 0;
          mediaViewState.y = 0;
        }
        mediaViewState.lastTap = 0;
        paintViewerTransform(true);
        return;
      }
      mediaViewState.lastTap = now;
      if (mediaViewState.scale > 1) {
        panning = true;
        panStartX = e.touches[0].clientX;
        panStartY = e.touches[0].clientY;
        panOriginX = mediaViewState.x;
        panOriginY = mediaViewState.y;
      }
    }
  }, { passive: true });
  mediaViewerStage.addEventListener("touchmove", (e) => {
    if (!mediaViewState.img) return;
    if (e.touches.length === 2 && pinchStartDist > 0) {
      e.preventDefault();
      const next = pinchStartScale * (distOf(e.touches[0], e.touches[1]) / pinchStartDist);
      mediaViewState.scale = Math.max(1, Math.min(4, next));
      paintViewerTransform(false);
    } else if (panning && e.touches.length === 1) {
      e.preventDefault();
      mediaViewState.x = panOriginX + (e.touches[0].clientX - panStartX);
      mediaViewState.y = panOriginY + (e.touches[0].clientY - panStartY);
      paintViewerTransform(false);
    }
  }, { passive: false });
  mediaViewerStage.addEventListener("touchend", (e) => {
    if (e.touches.length < 2) pinchStartDist = 0;
    if (e.touches.length === 0) {
      panning = false;
      if (mediaViewState.scale <= 1.02) {
        mediaViewState.scale = 1;
        mediaViewState.x = 0;
        mediaViewState.y = 0;
        paintViewerTransform(true);
      }
    }
  }, { passive: true });
  mediaViewerStage.addEventListener("touchcancel", () => {
    pinchStartDist = 0;
    panning = false;
  }, { passive: true });
}
termMoreBtn.addEventListener("click", () => {
  if (view.name === "terminal" && !termState.disabled) openTerminalsSheet();
});
headingEl.addEventListener("click", () => {
  if (view.name === "terminal" && !termState.disabled) openTerminalsSheet();
});
headingEl.addEventListener("keydown", (event) => {
  if (view.name === "terminal" && !termState.disabled && (event.key === "Enter" || event.key === " ")) {
    event.preventDefault();
    openTerminalsSheet();
  }
});
threadMoreBtn.addEventListener("click", () => openThreadActionsSheet());
filesSearchBtn.addEventListener("click", () => {
  if (!filesSearchEl?.isConnected) return;
  filesSearchEl.hidden = !filesSearchEl.hidden;
  filesSearchBtn.setAttribute("aria-expanded", String(!filesSearchEl.hidden));
  if (!filesSearchEl.hidden) filesSearchEl.focus();
  else if (filesQuery) {
    filesSearchEl.value = filesQuery = "";
    clearTimeout(filesSearchTimer);
    fetchFilesResults("");
  }
});
byId("action-close").addEventListener("click", () => closeActionSheet(true));
actionBackdrop.addEventListener("click", () => closeActionSheet(true));
bindSheetDrag(actionSheet, actionBackdrop, () => closeActionSheet(true));
stopBtn.addEventListener("click", () => {
  if (workers && !confirm(`Stop this agent and its ${workers} working agent${workers > 1 ? "s" : ""}?`)) return;
  stopBtn.disabled = true;
  act(current, "stop", {}, "stop" + current, {});
});
unarchiveBtn.addEventListener("click", () => {
  unarchiveBtn.disabled = true;
  act(current, "unarchive", {}, "unarchive" + current, {});
});
let sendHoldTimer = 0;
let sendAltMode = "";
let sendHeld = false;
let sendWhen = null;
sendBtn.addEventListener("pointerdown", (event) => {
  sendHeld = false;
  if (view.name !== "thread" || !activeThread || sendBtn.disabled) return;
  if (!activeThread.busy && (!activeThread.laterTimes || isRemoteMac(activeMac()))) return;
  if (event.button !== undefined && event.button !== 0) return;
  clearTimeout(sendHoldTimer);
  sendAltMode = "";
  sendHoldTimer = setTimeout(() => {
    if (!activeThread?.busy) {
      if (!activeThread?.laterTimes) return;
      sendHeld = true;
      openLaterSheet(activeThread);
      return;
    }
    const other = chatPrefs().run === "steer" ? "queue" : "steer";
    sendAltMode = other;
    sendBtn.classList.add("is-alt-mode");
    note(other === "steer" ? "Release to steer this message" : "Release to queue this message");
  }, 420);
});
for (const ev of ["pointerup", "pointercancel", "pointerleave"]) {
  sendBtn.addEventListener(ev, () => {
    clearTimeout(sendHoldTimer);
    setTimeout(() => (sendHeld = false), 300);
    sendBtn.classList.remove("is-alt-mode");
    if (ev !== "pointerup" || sendBtn.disabled) {
      const hadAlt = Boolean(sendAltMode);
      sendAltMode = "";
      if (hadAlt) note("");
    }
  });
}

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
  if (!effortProvider(providers, choice)) return;
  const shown = choiceInView(providers, choice);
  const picks = pickedOptions(shown.provider, shown.model, shown.options || null);
  const ultracode = pickerEffort.value === "ultracode";
  if (picks && "ultracode" in picks) picks.ultracode = ultracode ? "on" : "";
  applyModelChoice(shown.provider, shown.model, ultracode ? shown.effort : pickerEffort.value, picks || null);
});
function clearSentDraft(key, sent) {
  if ((unsent.get(key) || "") !== sent) return false;
  unsent.delete(key);
  keptKeys.delete(key);
  return draftKey() === key && message.value === sent;
}

composer.addEventListener("submit", async (event) => {
  event.preventDefault();
  const when = sendWhen;
  sendWhen = null;
  if (sendHeld) return;
  const altMode = sendAltMode;
  clearTimeout(sendHoldTimer);
  sendAltMode = "";
  sendBtn.classList.remove("is-alt-mode");
  const key = draftKey();
  if (!key) {
    if (altMode) note("");
    return;
  }
  const savedDraftText = message.value;
  const text = savedDraftText.trim();
  const files = pendingFiles.get(key) || [];
  if (files.some((f) => f.uploading)) {
    if (altMode) note("");
    return;
  }
  const sentLocalIds = new Set(files.map((f) => f.localId));
  const sentLabels = files.map((f) => (f.image ? "Image" : f.name));
  const attachments = files.map((f) => f.id).filter(Boolean);
  if (!text && !attachments.length) {
    if (altMode) note("");
    return;
  }
  if (tooLong(text)) return note("That message is too long to send from here.", "error");
  if (text.search(KEY_TEXT) >= 0) {
    let found;
    try {
      found = await keysIn(key, text);
    } catch (error) {
      return error === 401 ? signedOut() : note("That did not go through. Try again.", "error");
    }
    if (draftKey() !== key || message.value !== savedDraftText) return;
    if (found.length) {
      if (altMode) note("");
      holdKeys({ key, found, when });
      updateComposerControls(true);
      return;
    }
  }

  if (view.name === "new") {
    if (altMode) note("");
    const macId = activeMac();
    const remote = isRemoteMac(macId);
    const projectId = view.arg;
    const choice = defaultChoiceFor(projectId);
    if (!selectedProject()) return note("Wait for the project to load.", "error");
    if (!choice.provider) return note(OFF, "error");
    if (sending.has("send" + key)) return;
    const worktree = folderChoices.get(key);
    const body = { provider: choice.provider, model: choice.model, text, id: draftId(JSON.stringify([key, choice, worktree]), text, attachments) };
    if (worktree !== undefined) body.worktree = worktree;
    if (choice.effort) body.effort = choice.effort;
    if (choice.options) body.options = choice.options;
    if (!remote && attachments.length) body.attachments = attachments;
    sending.add("send" + key);
    updateComposerControls(false);
    try {
      const made = await api(`${apiBaseForMac(macId)}/projects/${encodeURIComponent(projectId)}/threads`, body);
      draft = null;
      const clear = clearSentDraft(key, savedDraftText);
      if (!unsent.has(key)) folderChoices.delete(key);
      clearSentFiles(key, sentLocalIds);
      sending.delete("send" + key);
      if (clear) {
        message.value = "";
        syncComposerLayout(false);
        replace(made.thread ? threadHash(made.thread, macId) : "", "forward");
      } else if (draftKey() === key) {
        updateComposerControls(false);
      }
      return;
    } catch (error) {
      sending.delete("send" + key);
      updateComposerControls(false);
      if (error === 401) return signedOut();
      if (error === 404) return note(`That project is no longer open on ${remote ? (macInfo(macId)?.name || "that Mac") : "your Mac"}.`, "error");
      if (error === 409) return note(OFF, "error");
      if (error === 413) return note("Attachments exceed the size limit.", "error");
      return note(error === 400 ? LEO_ONLY : "That did not go through. Try again.", "error");
    }
  }

  const thread = current;
  const targetMac = activeMac();
  if (when !== null) {
    const body = { text, id: draftId(key, text, attachments), when };
    if (attachments.length) body.attachments = attachments;
    const kept = await act(thread, "messages", body, "send" + body.id, {
      400: LEO_ONLY,
      403: WALLED_FILE,
      409: "That time has passed, or ten messages are already waiting.",
      413: "Attachments exceed the size limit.",
    });
    if (!kept) return;
    draft = null;
    clearSentFiles(key, sentLocalIds);
    if (clearSentDraft(key, savedDraftText)) {
      message.value = "";
      updateComposerControls(true);
    }
    return;
  }
  const reqId = draftId(draftKey(), text, isRemoteMac(targetMac) ? [] : attachments);
  const sendMode = altMode || chatPrefs().run;
  const hasImages = !isRemoteMac(targetMac) && files.some((f) => f.image);
  const effectiveMode = sendMode === "steer" && hasImages ? "queue" : sendMode;
  const body = { text, id: reqId, mode: effectiveMode };
  if (!isRemoteMac(targetMac) && attachments.length) body.attachments = attachments;
  if (altMode) {
    const msg = effectiveMode === "steer"
      ? "Sent as Steer"
      : sendMode === "steer" && hasImages
        ? "Queued (messages with images cannot steer)"
        : "Sent as Queue";
    note(msg, "good");
    noteClearTimer = setTimeout(() => note(""), 2200);
  }
  const outItem = {
    id: reqId,
    at: performance.now(),
    text,
    files: sentLabels,
    confirmed: false,
    baseCount: items.filter((i) => i.kind === "user").length + (activeThread?.queue?.length || 0),
  };
  const list = pendingOutbound.get(thread) || [];
  list.push(outItem);
  pendingOutbound.set(thread, list);

  draft = null;
  clearSentFiles(key, sentLocalIds);
  if (clearSentDraft(key, savedDraftText)) {
    message.value = "";
    pinnedToBottom = true;
    setJumpVisible(false);
    updateComposerControls(true);
    redrawThread();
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
  if (!unsent.get(key)) {
    unsent.set(key, savedDraftText);
    if (draftKey() === key && !message.value) {
      message.value = savedDraftText;
      updateComposerControls(true);
    }
  }
  if (current === thread) redrawThread();
});
message.addEventListener("input", () => {
  const key = draftKey();
  if (key) unsent.set(key, message.value);
  if (!message.value) draft = null;
  if (heldKeys) {
    holdKeys(null);
    updateComposerControls(false);
  }
  syncComposerLayout(true);
});
window.addEventListener("popstate", () => {
  const depth = history.state?.depth || 0;
  navDir = depth < lastDepth ? "back" : "forward";
  lastDepth = depth;
  route();
});
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "visible" && token && !pairing) {
    failures = 0;
    if (view.name === "terminal") {
      if (termState.id && !termState.disabled) scheduleTermPoll(0);
      else if (!termState.disabled && !termState.starting) startTermView();
    } else {
      poll();
    }
  } else if (document.visibilityState !== "visible" && view.name === "terminal") {
    clearTimeout(termState.timer);
    termState.timer = 0;
    stopTermPad();
  }
});
applyLook();
// Earlier versions left the key in a cookie that scripts could read.
document.cookie = "leo_token=; Path=/; Max-Age=0; SameSite=Strict";
if (!token && isIOS() && isStandalone() && !location.hash.includes("token=")) takeHandoff();
else route();
