// Locruss — UI logic. Talks to the Rust backend through Tauri commands and events.
const { invoke, Channel } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (sel) => document.querySelector(sel);
const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

// Dictation's state, declared first because leaving a page or a chat stops a recording.
let dictation = null;           // the recording in progress, if any: { recorder, stream, discard, timer }
let dictationStarting = false;  // between the click and the microphone being open (the question may be showing)
let dictationCancelled = false; // asked to stop during that time
let micForgotten = false;       // a block was already forgotten once, with no recording since

const ui = {
  overview: null,          // last result of `overview`
  ctx: null,               // how full the open chat is (`context_report`)
  ctxLive: null,           // while an answer is written: { base, written } (see `ctxUsed`)
  ctxSeen: {},             // chat id -> the level of the "nearly full" note the user closed (1 or 2)
  status: { phase: "stopped", message: "" },
  progress: {},            // task -> { stage, received, total }
  chatId: null,            // open chat
  chat: null,              // open chat data
  generating: false,
  pending: [],             // attachments added to the message being written
  reading: 0,              // attachments still being read (shown as placeholders)
  coding: false,           // the open chat is a coding chat (answered by the coding model)
  project: null,           // the open chat's project folder: { name, folder }
  modelFilter: "all",      // Setup: show all models, or only those best at one task
  imageMode: false,        // "🎨 Image" is on: the message describes an image to create
  editSource: null,        // image in this chat chosen with "Edit": { id, name, thumb }
  keepModel: {},           // model roles: "keep the loaded model" answers, per chat and pair of models
  asking: false,           // the "switch model?" question is open (sending waits for it)
  closeSwitch: null,       // closes that question (as dismissed)
  openBuilds: new Set(),   // Setup: engine groups whose "Other builds" list is open
};

// ------------------------------------------------------------------ helpers

function gb(bytes) {
  if (!bytes) return "0 MB";
  const g = bytes / 1024 ** 3;
  return g >= 1 ? `${g.toFixed(1)} GB` : `${Math.max(1, Math.round(bytes / 1024 ** 2))} MB`;
}

let toastTimer;
/// A message from Locruss, in the top right corner of the window (never over the conversation or the
/// message box). Errors stay until closed; other messages go away on their own after a few seconds.
function toast(text, isError = false) {
  const box = $("#notices");
  text = String(text);
  // The same message again replaces the one still showing (no piles of duplicates).
  [...box.children].filter((n) => n.dataset.text === text).forEach((n) => n.remove());
  while (box.children.length >= 4) box.firstChild.remove();
  const n = document.createElement("div");
  n.className = "notice" + (isError ? " error" : "");
  n.dataset.text = text;
  if (isError) n.setAttribute("role", "alert");
  const body = document.createElement("div");
  body.className = "text";
  body.textContent = text;
  const x = document.createElement("button");
  x.type = "button";
  x.className = "icon-btn";
  x.textContent = "✕";
  x.title = "Close";
  x.setAttribute("aria-label", "Close this message");
  x.onclick = () => n.remove();
  n.append(body, x);
  box.appendChild(n);
  if (!isError) setTimeout(() => n.remove(), 5000);
}

/// A message about the message bar itself (its buttons, attached files, sending): shown as a line right
/// above the message box, in the interface's own colours, where the user is looking. Tips go away on
/// their own; errors stay until closed or replaced. Outside the Chat tab it becomes a corner message.
let hintTimer = null;
function hint(text, isError = false) {
  const el = $("#composer-hint");
  if ($("#view-chat").classList.contains("hidden")) { toast(text, isError); return; }
  el.querySelector(".text").textContent = String(text);
  el.className = "composer-hint" + (isError ? " error" : "");
  el.setAttribute("role", isError ? "alert" : "status");
  clearTimeout(hintTimer);
  if (!isError) hintTimer = setTimeout(clearHint, 8000);
}
function clearHint() {
  clearTimeout(hintTimer);
  $("#composer-hint").classList.add("hidden");
}

function confirmBox(text, okLabel = "Delete") {
  return new Promise((resolve) => {
    $("#modal-text").textContent = text;
    $("#modal-ok").textContent = okLabel;
    $("#modal").classList.remove("hidden");
    const done = (v) => { $("#modal").classList.add("hidden"); $("#modal-ok").onclick = $("#modal-cancel").onclick = null; resolve(v); };
    $("#modal-ok").onclick = () => done(true);
    $("#modal-cancel").onclick = () => done(false);
  });
}

async function call(cmd, args) {
  try {
    return await invoke(cmd, args);
  } catch (e) {
    toast(String(e), true);
    throw e;
  }
}

function md(text) {
  // Answers can contain text from web pages: allow formatting only, never forms, buttons,
  // image maps or styling that could imitate the app (phishing).
  const html = DOMPurify.sanitize(marked.parse(text || "", { breaks: true, gfm: true }), {
    USE_PROFILES: { html: true }, // plain HTML only: no SVG or MathML
    FORBID_TAGS: ["form", "input", "button", "textarea", "select", "option", "style", "map", "area",
      "iframe", "object", "embed", "dialog", "details", "summary",
      "img", "picture", "video", "audio", "source"], // remote media could act as tracking pixels
    FORBID_ATTR: ["style", "class", "id", "target", "formaction"],
    ALLOW_DATA_ATTR: false, // data-* attributes drive the app's own buttons
    ALLOWED_URI_REGEXP: /^(?:https?:|#)/i,
  });
  const div = document.createElement("div");
  div.className = "md";
  div.innerHTML = html;
  div.querySelectorAll("pre").forEach((pre) => {
    const b = document.createElement("button");
    b.className = "btn small";
    b.textContent = "Copy";
    // The text of the block itself, read when a button is pressed (it grows while an answer arrives).
    const text = () => (pre.querySelector("code") || pre).textContent.replace(/\n$/, "");
    b.onclick = () => { navigator.clipboard.writeText(text()); b.textContent = "Copied"; setTimeout(() => (b.textContent = "Copy"), 1500); };
    // "Use as message": into the message box, for the user to read, change and send. Never sent from here:
    // what the AI writes (possibly shaped by a web page it read) only becomes a message when the user sends it.
    const use = document.createElement("button");
    use.className = "btn small use-code";
    use.textContent = "Use as message";
    use.title = "Put this text in the message box. You can change it before sending.";
    use.onclick = () => useAsMessage(text());
    // In a bar of their own above the code: over it they hid the text, and moved with it when it was scrolled.
    const bar = document.createElement("div");
    bar.className = "code-buttons";
    bar.append(use, b);
    const block = document.createElement("div");
    block.className = "code-block";
    pre.replaceWith(block);
    block.append(bar, pre);
  });
  return div;
}

/// Puts text from an answer in the message box (after what is already there), without sending it.
function useAsMessage(text) {
  const box = $("#input");
  if (box.readOnly) return; // a question about the current message is open
  box.value = box.value.trim() ? box.value.replace(/\s+$/, "") + "\n" + text : text;
  box.dispatchEvent(new Event("input")); // resize the box
  box.focus();
  box.setSelectionRange(box.value.length, box.value.length);
}

// ------------------------------------------------------------------ first run

/// Locruss always keeps its data in its own "LocrussData" folder inside the folder the user
/// picks, so it never mixes with (or deletes) other files there.
const dataFolderIn = (p) => p.replace(/[\\/]$/, "") + (/[\\/](Locruss|Lychnos)Data$/i.test(p) ? "" : (p.includes("\\") ? "\\" : "/") + "LocrussData");

async function boot() {
  const b = await invoke("bootstrap");
  if (b.preview) {
    document.title = "Locruss — first-run preview";
    document.body.insertAdjacentHTML("afterbegin",
      `<div class="preview-banner">First-run preview: behaves like a brand-new install. Settings changes last only for this window and
       deleting is disabled, but chats you send and models you download are saved in the folder you pick. Pick your existing folder
       (${esc(b.defaultRoot)}) to reuse your engine and models, or another folder to see an empty setup.</div>`);
  }
  if (!b.root) {
    let chosen = b.defaultRoot;
    $("#fr-path").textContent = chosen;
    $("#fr-change").onclick = async () => {
      const p = await call("pick_folder");
      if (p) { chosen = dataFolderIn(p); $("#fr-path").textContent = chosen; }
    };
    $("#fr-continue").onclick = async () => {
      await call("set_root", { path: chosen });
      $("#first-run").classList.add("hidden");
      startApp(true);
    };
    $("#first-run").classList.remove("hidden");
    return;
  }
  startApp(false);
}

// ---------------------------------------------------------------- the window's own buttons
// The Windows top bar is hidden; dragging and double-click-to-maximise are done by Tauri on the
// elements marked data-tauri-drag-region. These three do what the Windows buttons did.
{
  const win = window.__TAURI__.window.getCurrentWindow();
  $("#win-min").onclick = () => win.minimize();
  $("#win-max").onclick = () => win.toggleMaximize();
  $("#win-close").onclick = () => win.close();
  const showState = async () => {
    const max = await win.isMaximized().catch(() => false);
    $("#win-max").title = max ? "Restore" : "Maximise";
    $("#win-max").setAttribute("aria-label", max ? "Restore" : "Maximise");
    $("#win-max svg").innerHTML = max
      ? '<rect x=".5" y="2.5" width="7" height="7"/><path d="M2.5 2.5v-2h7v7h-2"/>'
      : '<rect x=".5" y=".5" width="9" height="9"/>';
  };
  win.onResized(showState).catch(() => {});
  showState();
}

// ---------------------------------------------------------------- carried over from Lychnos
// Nothing is changed before the user chooses; "Not now" asks again at the next start.
async function checkRebrand() {
  let info;
  try { info = await invoke("rebrand_status"); } catch { return; }
  $("#go-back-row").classList.toggle("hidden", !(info.fromLychnos || info.pending));
  if (info.pending) $("#rebrand").classList.remove("hidden");
}

function rebrandButtons(mode) {
  // "ask": the three choices. "retry": a step failed. "done": all steps worked. "left": going back.
  $("#rb-back").classList.toggle("hidden", mode !== "ask");
  $("#rb-later").classList.toggle("hidden", mode === "done" || mode === "left");
  $("#rb-later").textContent = mode === "retry" ? "Later" : "Not now";
  $("#rb-go").textContent = { ask: "Continue", retry: "Try again", done: "Done", left: "Close Locruss" }[mode];
  $("#rb-go").dataset.mode = mode;
}

async function rebrandGoBack() {
  if (!(await confirmBox("Go back to Lychnos? Your data folder is given Lychnos's name again and Locruss is removed. Nothing is lost.", "Go back"))) return;
  let message;
  try { message = await call("rebrand_go_back"); } catch { return; }
  $("#rb-title").textContent = "Back to Lychnos";
  $("#rb-text").textContent = message;
  $("#rb-sub").classList.add("hidden");
  $("#rb-steps").classList.add("hidden");
  rebrandButtons("left");
  $("#rebrand").classList.remove("hidden");
}

function initRebrand() {
  rebrandButtons("ask");
  $("#rb-later").onclick = () => $("#rebrand").classList.add("hidden");
  $("#rb-back").onclick = rebrandGoBack;
  $("#go-back").onclick = rebrandGoBack;
  $("#rb-go").onclick = async () => {
    const mode = $("#rb-go").dataset.mode;
    if (mode === "left") return invoke("rebrand_leave");
    if (mode === "done") return location.reload(); // the data folder has a new path
    $("#rb-go").disabled = $("#rb-later").disabled = $("#rb-back").disabled = true;
    $("#rb-go").textContent = "Working…";
    let steps = null;
    // At start the AI is usually still loading: wait for it (up to two minutes) instead of making
    // the user press again.
    for (let i = 0; i < 60 && !steps; i++) {
      try { steps = await invoke("rebrand_apply"); }
      catch (e) {
        if (i < 59 && /Wait until the current answer/.test(String(e))) {
          $("#rb-go").textContent = "Waiting for the AI to be ready…";
          await new Promise((r) => setTimeout(r, 2000));
          continue;
        }
        toast(String(e), true);
        break;
      }
    }
    $("#rb-go").disabled = $("#rb-later").disabled = $("#rb-back").disabled = false;
    if (!steps) return rebrandButtons("ask");
    const list = $("#rb-steps");
    list.replaceChildren(...steps.map((s) => {
      const li = document.createElement("li");
      const mark = document.createElement("span"); mark.className = "mark " + (s.ok ? "ok" : "no"); mark.textContent = s.ok ? "✓" : "✕";
      const text = document.createElement("span"); text.textContent = s.label;
      if (s.detail) { const d = document.createElement("small"); d.className = "muted"; d.textContent = s.detail; text.appendChild(d); }
      li.append(mark, text);
      return li;
    }));
    list.classList.remove("hidden");
    $("#rb-sub").classList.add("hidden");
    rebrandButtons(steps.every((s) => s.ok) ? "done" : "retry");
  };
}

async function startApp(firstRun) {
  $("#app").classList.remove("hidden");
  initRebrand();
  await refresh();
  if (ui.overview.settings.theme) applyTheme(ui.overview.settings.theme); // the saved choice wins over the window's own memory
  checkRebrand();
  setStatus(ui.overview.status);
  await loadChats();
  showChat(null);
  const ov = ui.overview;
  const engineOk = ov.engines.some((e) => e.installed && e.build.id === ov.settings.engine);
  const modelOk = ov.models.some((m) => m.installed && m.model.id === ov.settings.model);
  if (firstRun || !engineOk || !modelOk) {
    switchView("setup");
  } else if (ov.settings.autoStart && ov.status.phase === "stopped") {
    invoke("start_engine").catch(() => {});
  }
  if (ov.settings.checkUpdates) {
    invoke("check_update")
      .then((u) => { if (u.available) toast(`Locruss ${u.available} is available — Settings → Updates.`); })
      .catch(() => {}); // offline or not set up: stay quiet
  }
}

// ------------------------------------------------------------------ navigation

function switchView(name) {
  if (name !== "chat") stopDictation(true); // the microphone is never left on behind another page
  document.querySelectorAll(".tab").forEach((t) => t.classList.toggle("active", t.dataset.view === name));
  document.querySelectorAll(".view").forEach((v) => v.classList.toggle("hidden", v.id !== `view-${name}`));
  if (name === "setup") refresh();
  if (name === "settings") renderSettings();
  if (name === "chat") $("#input").focus();
}
document.querySelectorAll(".tab").forEach((t) => (t.onclick = () => switchView(t.dataset.view)));

// ------------------------------------------------------------------ engine status

function setStatus(s) {
  ui.status = s;
  renderCtxLine(); // the context size may have changed
  renderStatus();
  const power = $("#power");
  power.textContent = s.phase === "stopped" || s.phase === "error" ? "Start" : "Stop";
  renderLock();
}

/// The top bar: what is running right now. Usually the chat model; while an image is being made, the
/// image model too (both, when the chat model stays loaded beside it).
function renderStatus() {
  const s = ui.status;
  const busy = ["starting", "loading", "testing"].includes(s.phase);
  let text = s.phase === "error" ? "Error — see the chat for details" : s.message;
  let full = s.message;
  let dot = s.phase === "ready" ? "ready" : busy ? "busy" : s.phase === "error" ? "error" : "";
  const img = ui.imageBusy;
  if (img) {
    const doing = `${img.name} is ${img.editing ? "editing" : "creating"} an image`;
    if (s.phase === "ready") {
      const chat = ui.overview?.models.find((m) => m.model.id === s.model)?.model.name || "The chat model";
      text = `2 models running: ${chat} · ${img.name}`;
      full = `${chat} is loaded and ready. ${doing}.`;
    } else if (s.phase === "stopped") {
      text = full = doing;
      dot = "busy";
    } else {
      full = `${s.message} ${doing}.`;
    }
  }
  $("#status-dot").className = "dot " + dot;
  $("#status-text").textContent = text;
  $("#status-text").title = full;
}

$("#power").onclick = async () => {
  if (ui.status.phase === "stopped" || ui.status.phase === "error") {
    invoke("start_engine").catch((e) => {
      const msg = String(e);
      // Other start errors are shown by the status itself.
      if (msg.startsWith("Wait until")) toast(msg, true);
      else if (msg.includes("first")) { toast(msg, true); switchView("setup"); }
    });
  } else {
    await call("stop_engine");
  }
};

listen("engine-status", (e) => setStatus(e.payload));

/// The chat is only usable when the model is loaded and has passed the test question.
function renderLock() {
  const lock = $("#lock");
  const ov = ui.overview;
  const s = ui.status;
  // Creating images doesn't need the chat model.
  const ready = s.phase === "ready" || ui.imageMode;
  $("#input").disabled = !ready && !ui.generating;
  $("#send").disabled = !ready && !ui.generating;
  if (ready || !ov) { lock.classList.add("hidden"); return; }

  const engineOk = ov.engines.some((e) => e.installed && e.build.id === ov.settings.engine);
  const modelOk = ov.models.some((m) => m.installed && m.model.id === ov.settings.model);
  let html;
  if (!engineOk || !modelOk) {
    const what = !engineOk ? "an AI engine" : "a model";
    html = `<div class="text"><b>Almost there.</b><div class="muted small">Install ${what} in Setup before chatting.</div></div>
            <button class="btn primary" data-goto="setup">Open Setup</button>`;
  } else if (["starting", "loading", "testing"].includes(s.phase)) {
    html = `<div class="spinner"></div><div class="text"><b>Getting ready…</b><div class="muted small">${esc(s.message)}</div></div>`;
  } else if (s.phase === "error") {
    html = `<div class="text"><b>The AI could not start.</b><div class="muted small">${esc(s.message)}</div></div>
            <button class="btn" data-open="logs">Logs</button><button class="btn primary" data-start>Try again</button>`;
  } else {
    html = `<div class="text"><b>No model currently running.</b><div class="muted small">Start one to chat. A model uses memory only while it runs.</div></div>
            <button class="btn primary" data-start>Start the model</button>`;
  }
  lock.innerHTML = `<div class="card">${html}</div>`;
  lock.classList.remove("hidden");
}

document.addEventListener("click", (e) => {
  const t = e.target.closest("[data-goto],[data-start],[data-open]");
  if (!t || t.closest(".md, #messages")) return; // never from AI answers or chat content
  if (t.dataset.goto) switchView(t.dataset.goto);
  if (t.hasAttribute("data-start")) invoke("start_engine").catch(() => {});
  if (t.dataset.open) call("open_folder", { key: t.dataset.open });
});

// ------------------------------------------------------------------ setup

async function refresh() {
  ui.overview = await call("overview");
  renderSetup();
  renderLock();
  renderWebToggle();
  renderCodingLine(); // the model that answers coding chats may have changed
}

function progressBar(task) {
  const p = ui.progress[task];
  if (!p) return "";
  const pct = p.total ? Math.min(100, (p.received / p.total) * 100) : null;
  const label = p.total ? `${esc(p.stage)} — ${gb(p.received)} of ${gb(p.total)} (${pct.toFixed(0)}%)` : esc(p.stage) + "…";
  return `<div class="bar" data-bar="${esc(task)}"><div class="track"><div class="fill ${pct === null ? "indeterminate" : ""}" style="${pct === null ? "" : `width:${pct}%`}"></div></div><span>${label}</span></div>`;
}

function renderSetup() {
  const ov = ui.overview;
  if (!ov) return;
  renderImport();
  const hw = ov.hardware;
  const engineOk = ov.engines.some((e) => e.installed && e.build.id === ov.settings.engine);
  const modelOk = ov.models.some((m) => m.installed && m.model.id === ov.settings.model);
  const ready = ui.status.phase === "ready";

  // The third step is done once the first two are: setup is complete. Whether a model is running right
  // now is a different matter (it is started and stopped at will), told in words, not as "to do".
  const setUp = engineOk && modelOk;
  const steps = [
    ["AI engine", engineOk, engineOk ? "Done" : "To do"],
    ["Model", modelOk, modelOk ? "Done" : "To do"],
    ["Ready to chat", setUp, !setUp ? "After the two steps before" : ready ? "A model is running" : "Press Start (top right) to load the model"],
  ];
  $("#setup-steps").innerHTML = steps
    .map(([n, ok, note], i) => `<div class="step ${ok ? "done" : "todo"}"><b>${ok ? "✓" : i + 1}. ${n}</b><span class="muted small">${note}</span></div>`)
    .join("");

  const gpus = hw.gpus.length
    ? hw.gpus.map((g) => `<div><span>GPU (${g.integrated ? "built-in" : "graphics card"})</span>${esc(g.name)}${g.integrated ? "" : ` · ${g.vramGb} GB`}</div>`).join("")
    : `<div><span>GPU</span>None detected</div>`;
  $("#hw").innerHTML = `<div class="hw-grid">
      <div><span>Processor</span>${esc(hw.cpuName)} · ${hw.cpuCores} cores</div>
      <div><span>Memory (RAM)</span>${hw.ramGb} GB</div>${gpus}</div>`;

  // Engines
  const rec = ov.engineRecommendation;
  const recBuild = ov.engines.find((e) => e.build.id === rec.build);
  const anyInstalled = ov.engines.some((e) => e.installed);
  const recBusy = ov.engines.some((e) => e.busy);
  $("#engine-rec").innerHTML = anyInstalled ? "" : `<div class="rec"><div class="text"><b>Recommended: ${esc(recBuild.build.label)}</b>
      <div class="muted small">${esc(rec.reason)}${rec.fallbacks.length ? " If it does not work on this PC, the next best option is installed automatically." : ""}</div></div>
      <button class="btn primary" id="install-rec" ${recBusy ? "disabled" : ""}>Install recommended</button></div>`;
  const ir = $("#install-rec");
  if (ir) ir.onclick = async () => {
    ir.disabled = true;
    try { const id = await invoke("install_recommended_engine"); toast(`Engine installed: ${ov.engines.find((e) => e.build.id === id).build.label}`); }
    catch (e) { if (String(e) !== "Cancelled") toast(String(e), true); }
    refresh();
  };

  // Known once the engine has been started since Locruss was opened.
  const chatBoxed = ov.chatSandbox == null ? "" : ov.chatSandbox === "on"
    ? `<div class="muted small">🔒 The engine was last started blocked from the network by ${ov.os === "windows" ? "Windows" : "the system (in a sandbox)"}.</div>`
    : `<div class="muted small">The engine was started without ${ov.os === "windows" ? "Windows' network block" : "a sandbox"} on this PC (${esc(ov.chatSandbox)}). It still only listens on this PC, behind a key.${ov.settings.runWithoutSandbox ? ` <button class="btn small" data-sandbox-ask="1" title="Locruss asks again before it next runs an engine without the sandbox.">Ask me again</button>` : ""}</div>`;
  $("#engines").innerHTML = engineItems(ov.engines, rec, ov.settings.engine, "text") + chatBoxed;
  renderImageSetup();
  renderSpeechSetup();
  renderRoles();
  const filters = [["all", "All"], ...TASKS.map((t) => [t.key, t.label])];
  $("#model-filter").innerHTML = `<span class="muted small">Show:</span>` + filters.map(([k, l]) =>
    `<button class="chip ${ui.modelFilter === k ? "on" : ""}" data-model-filter="${k}">${esc(l)}</button>`).join("");
  renderModelList();
}

/// The builds of one engine: those installed (or being installed) are shown, the others are folded
/// under "Other builds" so the list stays short.
function engineItems(list, rec, inUseId, group) {
  const item = (e) => {
    const b = e.build, inUse = inUseId === b.id && e.installed;
    const task = `engine:${b.id}`;
    const badges = [
      b.id === rec.build ? `<span class="badge rec">Recommended</span>` : "",
      b.experimental ? `<span class="badge exp">Experimental</span>` : "",
      inUse ? `<span class="badge on">In use</span>` : e.installed ? `<span class="badge">Installed</span>` : "",
    ].join("");
    let actions;
    if (e.busy) actions = `<button class="btn small" data-cancel="${task}">Cancel</button>`;
    else if (e.installed) actions = (inUse ? "" : `<button class="btn small" data-use-engine="${b.id}">Use</button>`) + `<button class="btn small danger" data-remove-engine="${b.id}">Remove</button>`;
    else actions = `<button class="btn small" data-install-engine="${b.id}">Install</button>`;
    const up = e.installed && !e.busy ? ui.engineUpdates?.[b.id] : null;
    const newer = up && up.latest && up.latest !== e.installed.version;
    if (newer) actions = `<button class="btn small" data-update-engine="${b.id}">Update to ${esc(up.latest)}</button>` + actions;
    const upNote = !up ? "" : newer ? "" : up.latest ? " · up to date" : " · could not check for a newer version";
    const detail = e.installed ? ` · version ${esc(e.installed.version)}${upNote}${e.installed.devices.length ? " · " + esc(e.installed.devices.join(", ")) : ""}` : "";
    return `<div class="item"><div class="name">${esc(b.label)} ${badges}</div><div class="actions">${actions}</div>
      <div class="desc">${esc(b.description)}${detail}</div>${e.busy ? `<div class="bar-slot">${progressBar(task)}</div>` : ""}</div>`;
  };
  const shown = list.filter((e) => e.installed || e.busy);
  // Experimental builds are for advanced users: they stay out of the list until asked for.
  const hidden = list.filter((e) => !shown.includes(e) && e.build.experimental && !ui.showExperimental);
  const others = list.filter((e) => !shown.includes(e) && !hidden.includes(e));
  const advanced = hidden.length || (ui.showExperimental && list.some((e) => e.build.experimental))
    ? `<button class="link-btn" type="button" data-show-experimental>${ui.showExperimental ? "Hide experimental builds" : `Show advanced options (${hidden.length} experimental build${hidden.length === 1 ? "" : "s"})`}</button>`
    : "";
  const more = others.length || advanced
    ? `<details class="more-builds" data-builds="${group}" ${ui.openBuilds.has(group) ? "open" : ""}>
        <summary>${shown.length ? "Other builds" : "All builds"} (${others.length})</summary>${others.map(item).join("")}${advanced}</details>`
    : "";
  // Asked only when the user presses it: it contacts GitHub, where the engines come from.
  const check = shown.some((e) => e.installed)
    ? `<button class="link-btn" type="button" data-check-engines="1">${ui.checkingEngines ? "Checking…" : "Check for engine updates"}</button>`
    : "";
  return shown.map(item).join("") + check + more;
}

/// Setup → the image engine (in "AI engines") and the memory warning for image models.
function renderImageSetup() {
  const ov = ui.overview;
  const rec = ov.imageEngineRecommendation;
  const recBuild = ov.imageEngines.find((e) => e.build.id === rec.build);
  const anyInstalled = ov.imageEngines.some((e) => e.installed);
  const busy = ov.imageEngines.some((e) => e.busy);
  $("#image-engine-rec").innerHTML = anyInstalled || !recBuild ? "" : `<div class="rec"><div class="text"><b>Recommended: ${esc(recBuild.build.label)}</b>
      <div class="muted small">${esc(rec.reason)}</div></div>
      <button class="btn primary" id="install-rec-image" ${busy ? "disabled" : ""}>Install recommended</button></div>`;
  const ir = $("#install-rec-image");
  if (ir) ir.onclick = async () => {
    ir.disabled = true;
    try { const id = await invoke("install_recommended_engine", { image: true }); toast(`Image engine installed: ${ov.imageEngines.find((e) => e.build.id === id).build.label}`); }
    catch (e) { if (String(e) !== "Cancelled") toast(String(e), true); }
    refresh();
  };
  // Known once an image has been made since Locruss was opened.
  const boxed = ov.imageSandbox == null ? "" : ov.imageSandbox === "on"
    ? `<div class="muted small">🔒 The last image was made with the image engine blocked from the network by ${ov.os === "windows" ? "Windows" : "the system (in a sandbox)"}.</div>`
    : `<div class="muted small">The image engine ran without ${ov.os === "windows" ? "Windows' network block" : "a sandbox"} on this PC (${esc(ov.imageSandbox)}). It still opens no connection: Locruss never gives it the options for that.${ov.settings.runWithoutSandbox ? ` <button class="btn small" data-sandbox-ask="1" title="Locruss asks again before it next runs an engine without the sandbox.">Ask me again</button>` : ""}</div>`;
  $("#image-engines").innerHTML = engineItems(ov.imageEngines, rec, ov.settings.imageEngine, "image") + boxed;
  const smallest = Math.min(...ov.imageModels.map((m) => m.needGb));
  $("#image-memory-note").innerHTML = ov.recommendedImage || !["all", "image"].includes(ui.modelFilter) ? "" : `<div class="rec warn"><div class="text"><b>This PC may not have enough memory to create images.</b>
      <div class="muted small">The smallest image model needs about ${smallest} GB while it works, and this PC has ${ov.hardware.ramGb} GB in total.
      Locruss checks the free memory before each image and refuses rather than slow the PC down, so you can still try with other programs closed.</div></div></div>`;
}

/// One image model in the "Models" list.
function imageModelItem(m) {
  const ov = ui.overview;
  const x = m.model;
  const roles = m.installed ? roleNames(x.id) : [];
  const task = `image-model:${x.id}`;
  let actions;
  if (m.busy) actions = `<button class="btn small" data-cancel="${task}">Cancel</button>`;
  else if (m.installed) actions = `<button class="btn small danger" data-delete-image="${esc(x.id)}">Delete</button>`;
  else actions = `<button class="btn small primary" data-download-image="${esc(x.id)}">${m.partialBytes ? "Resume" : "Download"} · ${m.downloadGb} GB</button>`;
  return modelCard({
    tasks: x.edits ? ["image", "editing"] : ["image"], fit: m.fit, fitNote: m.fitNote, name: x.name, notes: x.notes,
    badges: [
      x.id === ov.recommendedImage ? `<span class="badge rec">Recommended</span>` : "",
      x.id === ov.recommendedEditing ? `<span class="badge rec">Recommended for editing</span>` : "",
    ],
    status: roles.length ? "Used for: " + roles.join(" · ") : m.installed ? "Downloaded" : "",
    used: roles.length > 0,
    facts: [m.editNeedGb ? `Needs ~${m.needGb} GB to create, ~${m.editNeedGb} GB to edit` : `Needs ~${m.needGb} GB while working`, x.edits ? "" : "Can only create images, not edit them", m.partialBytes && !m.busy ? `${gb(m.partialBytes)} already downloaded` : ""],
    license: x.license ? `<a href="${esc(x.licenseUrl)}">${esc(x.license)}</a>` : "",
    actions, progress: m.busy ? progressBar(task) : "",
  });
}

/// How demanding a model is on this PC (models.rs `Fit`).
const DEMAND = { low: "Low demand", medium: "Medium demand", high: "High demand", tooBig: "Not recommended" };
const comfortable = (fit) => fit === "low" || fit === "medium";

/// A model card in Setup → Models: coloured by what the model is best at, the same way as the
/// engine panels and the task tiles.
function modelCard(c) {
  const main = c.tasks[0] || "none";
  const tags = TASKS.filter((k) => c.tasks.includes(k.key)).map((k) => `<span class="task-tag ${k.key}" title="${esc(k.tip)}">${esc(k.label)}</span>`).join("");
  const facts = [...c.facts, `<span class="fit-note" title="How demanding this model is on this PC"><span class="fit ${c.fit}"></span><span class="demand ${c.fit}">${DEMAND[c.fit] || ""}</span> ${esc(c.fitNote)}</span>`].filter(Boolean);
  return `<div class="mcard task-${main} ${c.used ? "used" : ""}">
    <div class="mcard-name">${esc(c.name)}</div>
    <div class="mcard-tags">${tags}${c.badges.join("")}</div>
    <div class="mcard-notes">${esc(c.notes)}</div>
    <div class="mcard-facts">${facts.join(`<span class="sep">·</span>`)}</div>
    ${c.progress ? `<div class="mcard-progress">${c.progress}</div>` : ""}
    <div class="mcard-foot">
      <div class="mcard-status">${c.status ? `<span class="${c.used ? "status-on" : ""}">${c.used ? "✓ " : ""}${esc(c.status)}</span>` : ""}${c.license ? `<span class="muted">License: ${c.license}</span>` : ""}</div>
      <div class="mcard-actions">${c.actions}</div>
    </div></div>`;
}

function renderModelList() {
  const ov = ui.overview;
  const text = ov.models.filter((m) => ui.modelFilter === "all" || bestAt(m.model).includes(ui.modelFilter)).map((m) => {
    const x = m.model;
    const task = `model:${x.id}`;
    const roles = m.installed ? roleNames(x.id) : [];
    const loaded = ui.status.model === x.id && ui.status.phase === "ready";
    let actions;
    if (m.busy) actions = `<button class="btn small" data-cancel="${task}">Cancel</button>`;
    else if (m.installed) actions = (x.mmproj && !m.vision ? `<button class="btn small" data-download-model="${x.id}" title="Download the part that lets this model see images">Add image support · ${x.mmproj.downloadGb} GB</button>` : "")
      + (x.sha256 ? `<button class="btn small" data-verify-model="${x.id}" title="Check that the file is undamaged and unchanged since it was downloaded">Verify</button>` : "")
      + `<button class="btn small danger" data-delete-model="${x.id}">Delete</button>`;
    // A model imported from a file (no repository) whose file is gone can only be removed and imported again.
    else actions = (x.repo ? `<button class="btn small primary" data-download-model="${x.id}">${m.partialBytes ? "Resume" : "Download"} · ${Math.round((x.downloadGb + (x.mmproj ? x.mmproj.downloadGb : 0)) * 10) / 10} GB</button>` : "")
      + (x.custom ? `<button class="btn small danger" data-delete-model="${x.id}">Remove</button>` : "");
    return modelCard({
      tasks: bestAt(x), fit: m.fit, fitNote: m.fitNote, name: x.name, notes: x.notes,
      badges: [
        x.id === ov.recommendedModel ? `<span class="badge rec">Recommended</span>` : "",
        x.id === ov.recommendedCoding ? `<span class="badge rec">Recommended for coding</span>` : "",
        x.id === ov.recommendedVision ? `<span class="badge rec">Recommended for reading images</span>` : "",
        x.custom ? `<span class="badge custom">Added by you</span>` : "",
        loaded ? `<span class="badge on">Loaded</span>` : "",
      ],
      status: roles.length ? "Used for: " + roles.join(" · ") : m.installed ? "Downloaded" : "",
      used: roles.length > 0,
      facts: [`Needs ~${x.needGb} GB`, m.partialBytes && !m.busy ? `${gb(m.partialBytes)} already downloaded` : ""],
      license: !x.license ? "" : x.repo ? `<a href="https://huggingface.co/${esc(x.repo)}">${esc(x.license)}</a>` : esc(x.license),
      actions, progress: m.busy ? progressBar(task) : "",
    });
  }).join("");
  const images = ["all", "image", "editing"].includes(ui.modelFilter)
    ? ov.imageModels.filter((m) => ui.modelFilter !== "editing" || m.model.edits).map(imageModelItem).join("") : "";
  $("#models").innerHTML = text + images
    ? `<div class="mcards">${text}${images}</div>`
    : `<p class="muted small">No models for this task yet.</p>`;
}

/// What a model is best at, from the catalog: chat (recommended for chat), coding (has a coding
/// preference) and reading images (has image support). Models added by the user are only known to read
/// images when they come with image support.
const TASKS = [
  { key: "chat", label: "Chat", tip: "Everyday questions, writing, summaries, reasoning" },
  { key: "coding", label: "Coding", tip: "Writing, explaining and fixing code" },
  { key: "vision", label: "Reading images", tip: "Photos, screenshots, scanned pages, charts" },
  { key: "image", label: "Creating images", tip: "Pictures from a description, with 🎨 Image on (uses the image engine)" },
  { key: "editing", label: "Editing images", tip: "Changing a picture you give it, with 🎨 Image on (uses the image engine). Not every image model can." },
];
function bestAt(x) {
  if (x.image) return ["image"];
  const t = [];
  if (x.gpuScore > 0 || x.cpuScore > 0) t.push("chat");
  if (x.codingScore) t.push("coding");
  if (x.mmproj) t.push("vision");
  return t;
}
/// Model roles: which model is used for each kind of task.
const ROLES = [
  { key: "chat", label: "Chat", icon: "💬", setting: "model", rec: "recommendedModel", help: "Ordinary chats" },
  { key: "coding", label: "Coding", icon: "⌨️", setting: "codingModel", rec: "recommendedCoding", help: "Chats with </> Code on" },
  { key: "vision", label: "Reading images", icon: "🖼️", setting: "visionModel", rec: "recommendedVision", help: "Chats with images or screenshots" },
  { key: "image", label: "Creating images", icon: "🎨", setting: "imageModel", rec: "recommendedImage", help: "Messages with 🎨 Image on" },
  { key: "editing", label: "Editing images", icon: "✏️", setting: "editModel", rec: "recommendedEditing", help: "🎨 Image on, with a picture to change" },
];
const isImageRole = (key) => key === "image" || key === "editing";

const modelName = (id) => [...ui.overview.models, ...ui.overview.imageModels].find((m) => m.model.id === id)?.model.name || id;
const canSee = (id) => !!ui.overview.models.find((m) => m.model.id === id)?.vision;

/// The model a role actually uses (an unset role falls back to the chat model).
function roleModel(role) {
  const s = ui.overview.settings;
  const own = s[role.setting];
  if (own || role.key === "chat" || role.key === "image") return own || null;
  if (role.key === "editing") return ui.overview.editingModel || null;
  if (role.key === "vision") return s.model && canSee(s.model) ? s.model : null;
  return s.model || null;
}

function roleNames(id) {
  return ROLES.filter((r) => roleModel(r) === id).map((r) => r.label);
}

function renderRoles() {
  const ov = ui.overview;
  const installed = ov.models.filter((m) => m.installed);
  const intro = `<p class="muted small">Locruss uses the right model for each chat. Usually only one fits in memory, so when a chat
    needs a different model Locruss loads it first, which takes a few seconds to a minute. When the model already loaded could
    answer too, Locruss asks whether to switch.</p>`;
  if (!installed.length) { $("#roles").innerHTML = intro + `<p class="muted small"><b>Download a model in “Models” below first.</b></p>`; return; }
  const tiles = ROLES.map((r) => {
    const current = ov.settings[r.setting] || "";
    const choices = r.key === "image" ? ov.imageModels.filter((m) => m.installed)
      : r.key === "editing" ? ov.imageModels.filter((m) => m.installed && m.model.edits)
      : installed.filter((m) => r.key !== "vision" || m.vision);
    const chatSees = ov.settings.model && canSee(ov.settings.model);
    const same = r.key === "chat" ? ""
      : r.key === "image" ? (current ? "" : `<option value="">${choices.length ? "Choose…" : "None yet: download one in “Models” below"}</option>`)
      : r.key === "editing" ? `<option value="">${ov.editingModel ? `Automatic (${esc(modelName(ov.editingModel))})` : "None yet: download one that can edit in “Models” below"}</option>`
      : `<option value="">Same as chat model${r.key === "vision" && !chatSees ? " (it can't see images)" : ""}</option>`;
    const opts = same + choices.map((m) => `<option value="${esc(m.model.id)}" ${m.model.id === current ? "selected" : ""}>${esc(m.model.name)}</option>`).join("");
    const recId = ov[r.rec];
    let rec = `<span class="muted">${roleModel(r) ? "✓ Best choice for this PC" : ""}</span>`;
    if (recId && recId !== roleModel(r)) {
      const rm = (isImageRole(r.key) ? ov.imageModels : ov.models).find((m) => m.model.id === recId);
      const ready = rm && rm.installed && (r.key !== "vision" || rm.vision);
      const size = !rm ? 0 : isImageRole(r.key) ? rm.downloadGb : Math.round((rm.model.downloadGb + (r.key === "vision" && rm.model.mmproj ? rm.model.mmproj.downloadGb : 0)) * 10) / 10;
      const dl = isImageRole(r.key) ? "data-download-image" : "data-download-model";
      rec = `<span>Best for this PC: <b>${esc(modelName(recId))}</b></span>`
        + (ready ? `<button class="btn small" data-role="${r.key}" data-role-model="${esc(recId)}">Use</button>`
          : rm && !rm.busy ? `<button class="btn small" ${dl}="${esc(recId)}">Download · ${size} GB</button>` : "");
    } else if (!recId) rec = "";
    return `<section class="role-tile task-${r.key}">
      <header><span class="eg-icon">${r.icon}</span><div><b>${esc(r.label)}</b><div class="muted small">${esc(r.help)}</div></div></header>
      <div class="role-body"><select data-role-select="${r.key}">${r.key === "chat" && !current ? `<option value="">Choose…</option>` : ""}${opts}</select>
        ${rec ? `<div class="role-rec">${rec}</div>` : ""}</div></section>`;
  }).join("");
  $("#roles").innerHTML = intro + `<div class="role-tiles">${tiles}</div>`;
}

async function setRole(role, id) {
  if (role === "chat" || role === "image") { if (!id) return; }
  if (role === "chat") await call("select_model", { id });
  else await call("set_role_model", { role, id: id || null });
}

$("#roles").addEventListener("change", async (e) => {
  const sel = e.target.closest("[data-role-select]");
  if (!sel) return;
  try { await setRole(sel.dataset.roleSelect, sel.value); } catch { /* shown by call() */ }
  refresh();
});

// Keep "Other builds" open or closed across re-renders ("toggle" doesn't bubble, so listen while capturing).
$("#view-setup").addEventListener("toggle", (e) => {
  const d = e.target.closest?.("[data-builds]");
  if (d) d.open ? ui.openBuilds.add(d.dataset.builds) : ui.openBuilds.delete(d.dataset.builds);
}, true);

// Setup buttons (event delegation, so re-rendering keeps them working)
$("#view-setup").addEventListener("click", async (e) => {
  const t = e.target.closest("button");
  if (!t) return;
  const d = t.dataset;
  try {
    if (d.modelFilter) { ui.modelFilter = d.modelFilter; renderSetup(); return; }
    if (d.cancel) { await call("cancel_task", { task: d.cancel }); return; }
    if (d.installEngine) {
      const p = invoke("install_engine", { id: d.installEngine });
      setTimeout(refresh, 300);
      await p.catch((err) => { if (String(err) !== "Cancelled") toast(String(err), true); });
    }
    if (d.sandboxAsk) {
      try { await call("ask_sandbox_again"); toast("Locruss will ask before it next runs an engine without the sandbox."); } catch { /* shown */ }
      return refresh();
    }
    if (d.checkEngines && !ui.checkingEngines) {
      ui.checkingEngines = true;
      renderSetup();
      try {
        const list = await invoke("check_engine_updates");
        ui.engineUpdates = Object.fromEntries(list.map((u) => [u.id, u]));
      } catch (err) {
        toast(String(err), true);
      }
      ui.checkingEngines = false;
      renderSetup();
      return;
    }
    if (d.updateEngine && (await confirmBox(d.updateEngine === "whisper-cpu" ? "Update the speech engine to the newest version?" : "Update this engine to the newest version? If a model is running it is stopped first; start it again afterwards.", "Update"))) {
      const p = invoke("update_engine", { id: d.updateEngine });
      setTimeout(refresh, 300);
      // The offer stays if the update failed or was cancelled.
      await p.then(() => { if (ui.engineUpdates) delete ui.engineUpdates[d.updateEngine]; }, (err) => { if (String(err) !== "Cancelled") toast(String(err), true); });
      renderSetup();
    }
    if (d.useEngine) await call("select_engine", { id: d.useEngine });
    if (d.removeEngine && (await confirmBox("Remove this engine build? You can install it again later.", "Remove")))
      await call("remove_engine", { id: d.removeEngine });
    if (d.downloadModel) {
      const m = ui.overview.models.find((x) => x.model.id === d.downloadModel);
      if (m.fit === "tooBig" && !(await confirmBox(`${m.model.name} is not recommended for this PC (${m.fitNote}). Download anyway?`, "Download"))) return;
      await downloadModel(m.model.id, m.model.name);
    }
    if (d.useModel) await call("select_model", { id: d.useModel });
    if (d.roleModel) await setRole(d.role, d.roleModel);
    if (d.downloadImage) {
      const m = ui.overview.imageModels.find((x) => x.model.id === d.downloadImage);
      if (m.fit === "tooBig" && !(await confirmBox(`${m.model.name} is not recommended for this PC (${m.fitNote}). Download anyway?`, "Download"))) return;
      const p = invoke("download_image_model", { id: m.model.id });
      setTimeout(refresh, 300);
      await p.then(() => toast(`${m.model.name} downloaded and verified.`)).catch((err) => { if (String(err) !== "Cancelled") toast(String(err), true); });
    }
    if (d.useImage) await call("set_role_model", { role: "image", id: d.useImage });
    if (d.deleteImage && (await confirmBox("Delete this image model from the PC? You can download it again later.")))
      await call("delete_image_model", { id: d.deleteImage });
    if (d.verifyModel) await verifyModel(d.verifyModel);
    if (d.deleteModel) {
      const m = ui.overview.models.find((x) => x.model.id === d.deleteModel);
      const text = m && m.model.custom
        ? `Remove ${m.model.name} from Locruss and delete its file? ${m.model.repo ? "You can add it again from its Hugging Face link." : "Your original file is not touched: you can import it again."}`
        : "Delete this model from the PC? You can download it again later.";
      if (await confirmBox(text)) await call("delete_model", { id: d.deleteModel });
    }
    if (d.hfAdd) await addFromHuggingFace(d.hfRepo, d.hfAdd, t);
  } catch { /* shown by call() */ }
  refresh();
});

// A model file from this PC: the backend shows the file dialog, copies the file and reports progress.
$("#import-model").onclick = async () => {
  $("#import-model").disabled = true;
  try {
    const id = await invoke("import_model");
    if (id) {
      await refresh();
      const name = ui.overview?.models.find((m) => m.model.id === id)?.model.name || "The model";
      toast(`${name} was added to the list. Choose it under “Models for each task” to use it.`);
    }
  } catch (err) {
    if (String(err) !== "Cancelled") toast(String(err), true);
  } finally {
    $("#import-model").disabled = false;
    renderImport();
  }
};
$("#import-cancel").onclick = () => invoke("cancel_task", { task: "import" });
function renderImport() {
  $("#import-bar").innerHTML = progressBar("import");
  $("#import-cancel").classList.toggle("hidden", !ui.progress.import);
}

document.addEventListener("click", (e) => {
  if (!e.target.closest?.("[data-show-experimental]")) return;
  ui.showExperimental = !ui.showExperimental;
  renderSetup();
});

async function downloadModel(id, name) {
  const p = invoke("download_model", { id });
  setTimeout(refresh, 300);
  await p.then(() => toast(`${name} downloaded and verified.`))
    .catch((err) => { if (String(err) !== "Cancelled") toast(String(err), true); });
}

async function verifyModel(id) {
  const m = ui.overview.models.find((x) => x.model.id === id);
  const name = m ? m.model.name : "The model";
  const p = invoke("verify_model", { id });
  setTimeout(refresh, 300);
  let ok;
  try { ok = await p; } catch (err) { if (String(err) !== "Cancelled") toast(String(err), true); return; }
  if (ok) { toast(`✓ ${name} is intact: it matches its recorded fingerprint.`); return; }
  await refresh();
  if (await confirmBox(`${name} did not match its published fingerprint: the file was damaged or changed, so it was deleted. Download it again now?`, "Download again"))
    await downloadModel(id, name);
}

// ------------------------------------------------------------------ add a model from Hugging Face

$("#hf-form").onsubmit = async (e) => {
  e.preventDefault();
  const link = $("#hf-link").value.trim();
  if (!link) return;
  const box = $("#hf-results");
  $("#hf-go").disabled = true;
  box.innerHTML = `<div class="bar"><div class="track"><div class="fill indeterminate"></div></div><span>Looking up the model…</span></div>`;
  try {
    renderHfResults(await invoke("hf_lookup", { link }));
  } catch (err) {
    box.innerHTML = `<p class="small" style="color: var(--bad)">${esc(err)}</p>`;
  } finally {
    $("#hf-go").disabled = false;
  }
};

function renderHfResults(r) {
  const head = `<div class="hf-head"><b>${esc(r.repo)}</b> · License: <a href="https://huggingface.co/${esc(r.repo)}">${esc(r.license || "see the model page")}</a>
    <div class="muted small">Pick a size. Smaller files are faster and need less memory; larger ones are a bit smarter.
    ${r.files.some((f) => f.partCount) ? " Sizes marked “in parts” are downloaded as several files and joined into one; that needs room for one more part beside the model itself." : ""}
    ${r.splitFilesSkipped ? ` ${r.splitFilesSkipped} files of split models are not shown (a part is missing or can't be verified).` : ""}
    ${r.mmproj && r.revision ? ` This model can also see images (adds ${r.mmproj.downloadGb} GB).` : ""}</div></div>`;
  const rows = r.files.map((f) => {
    const badges = (f.recommended ? `<span class="badge rec">Recommended</span>` : "")
      + (f.partCount ? `<span class="badge">In ${f.partCount} parts</span>` : "")
      + (f.addedAs ? `<span class="badge">Already added</span>` : "");
    const action = f.addedAs
      ? `<button class="btn small" disabled>Added</button>`
      : `<button class="btn small primary" data-hf-add="${esc(f.path)}" data-hf-repo="${esc(r.repo)}" data-hf-fit="${f.fit}">Add &amp; download · ${gb(f.sizeBytes)}</button>`;
    return `<div class="item ${f.path === r.preselect ? "preselect" : ""}">
      <div class="name"><span class="fit ${f.fit}" title="${esc(f.fitNote)}"></span>${esc(f.quant)} ${badges}</div>
      <div class="actions">${action}</div>
      <div class="desc">${esc(f.path)} · needs ~${f.needGb} GB · <span class="demand ${f.fit}">${DEMAND[f.fit] || ""}</span> ${esc(f.fitNote)}</div></div>`;
  }).join("");
  $("#hf-results").innerHTML = head + rows;
  const pre = $("#hf-results .preselect");
  if (pre) pre.scrollIntoView({ block: "nearest" });
}

async function addFromHuggingFace(repo, path, button) {
  if (button.dataset.hfFit === "tooBig" &&
      !(await confirmBox("This file is not recommended for this PC: too big for its memory, or very slow. Add and download it anyway?", "Add"))) return;
  button.disabled = true;
  const id = await call("add_custom_model", { repo, path });
  $("#hf-results").innerHTML = "";
  $("#hf-link").value = "";
  await refresh();
  const m = ui.overview.models.find((x) => x.model.id === id);
  document.querySelector(`[data-download-model="${CSS.escape(id)}"]`)?.closest(".item")?.scrollIntoView({ block: "center" });
  await downloadModel(id, m ? m.model.name : "The model");
}

let progressRender = null;
listen("progress", (e) => {
  const p = e.payload;
  if (p.task === "update") {
    if (p.done) { delete ui.progress.update; $("#update-bar").innerHTML = ""; return; }
    ui.progress.update = p;
    $("#update-bar").innerHTML = progressBar("update");
    return;
  }
  if (p.done) {
    delete ui.progress[p.task];
    refresh();
    return;
  }
  ui.progress[p.task] = p;
  const bar = document.querySelector(`[data-bar="${CSS.escape(p.task)}"]`);
  if (bar) bar.outerHTML = progressBar(p.task);
  else if (!progressRender) progressRender = setTimeout(() => { progressRender = null; renderSetup(); }, 200);
});

// ------------------------------------------------------------------ settings

async function renderSettings() {
  const b = await invoke("bootstrap");
  $("#set-root").textContent = b.root;
  const ov = ui.overview || (await call("overview"));
  await renderContextOptions();
  $("#pref-auto").checked = ov.settings.autoStart;
  $("#pref-cmd-minutes").value = [5, 15, 30, 60].includes(ov.settings.commandMinutes) ? String(ov.settings.commandMinutes) : "5";
  $("#pref-updates").checked = ov.settings.checkUpdates;
  if (ov.os !== "windows") {
    // No installer of Locruss's own there: the program is removed the way it was installed.
    $("#uninstall-note").textContent = "Deletes everything Locruss stored on this PC (chats, models, AI engines, settings and logs). The program itself is then removed the way it was installed. This cannot be undone. To keep some chats, export them first (⤓ in the chat list).";
    $("#uninstall-all").textContent = "Delete all data…";
  }
  if (ov.settings.theme && ov.settings.theme !== document.documentElement.dataset.theme) applyTheme(ov.settings.theme);
  $("#app-version").textContent = b.version;
  $("#search-provider").value = ov.settings.searchProvider;
  $("#brave-key").value = ov.settings.braveApiKey;
  $("#searxng-url").value = ov.settings.searxngUrl;
  $("#search-test-result").textContent = "";
  showProviderFields();
  const folders = await call("folders");
  $("#folders").innerHTML = folders.map((f) => `<div class="folder"><div><b>${esc(f.label)}</b><div class="muted small">${esc(f.path)}</div></div>
      <span class="size">${gb(f.bytes)}</span>
      <button class="btn small" data-open="${f.key}">Open</button>
      <button class="btn small danger" data-clear="${f.key}" ${f.bytes ? "" : "disabled"}>Delete all</button></div>`).join("");
}

$("#folders").addEventListener("click", async (e) => {
  const t = e.target.closest("[data-clear]");
  if (!t) return;
  const label = t.closest(".folder").querySelector("b").textContent;
  // Windows asks for confirmation itself (a native dialog the page can't click).
  try { await invoke("clear_folder", { key: t.dataset.clear }); toast(`${label}: deleted.`); }
  catch (err) { if (String(err) !== "Cancelled") toast(String(err), true); }
  await refresh();
  if (t.dataset.clear === "chats") { await loadChats(); showChat(null); }
  renderSettings();
});

const kLabel = (n) => `${Math.round(n / 1024)}K`;

/// Context sizes with their memory estimate for the selected model. Sizes this PC can't
/// handle are disabled; demanding ones are marked. The engine double-checks free memory at start.
async function renderContextOptions() {
  const sel = $("#pref-ctx");
  let c;
  try { c = await invoke("context_options"); } catch (e) { c = null; }
  if (!c || !c.options.length) {
    sel.innerHTML = `<option value="0">Auto (recommended)</option>`;
    sel.value = "0";
    $("#ctx-note").textContent = "Download and select a model to see how much memory each size needs.";
    return;
  }
  const opt = (o) => {
    const tag = o.fit === "tooBig" ? " — too big for this PC" : o.fit === "high" ? " — ⚠ uses a lot of memory, or slower" : "";
    return `<option value="${o.value}" ${o.fit === "tooBig" ? "disabled" : ""}>${kLabel(o.value)} · ~${o.needGb} GB${tag}</option>`;
  };
  sel.innerHTML = `<option value="0">Auto (recommended) — ${kLabel(c.auto)} for this PC</option>` + c.options.map(opt).join("");
  const current = c.options.find((o) => o.value === c.selected);
  sel.value = current && current.fit !== "tooBig" ? String(c.selected) : "0";
  $("#ctx-note").textContent =
    `Estimates for ${c.modelName || "the selected model"}, including the model itself. Its maximum is ${kLabel(c.modelMax)}. ` +
    `When the AI starts, Locruss checks the memory that is actually free and lowers the context if needed, ` +
    `so the PC never runs out of memory.`;
}

const savePrefs = () => call("save_preferences", {
  ctxSize: Number($("#pref-ctx").value),
  autoStart: $("#pref-auto").checked,
  commandMinutes: Number($("#pref-cmd-minutes").value),
  checkUpdates: $("#pref-updates").checked,
}).then(() => { refresh(); toast("Saved. A new context size applies the next time the AI starts."); });
$("#pref-updates").onchange = savePrefs;

// Theme: applied at once, remembered by the window (so it is right before the page is drawn, see
// theme.js) and in settings.json.
function applyTheme(theme) {
  const t = theme === "dark" || theme === "light" ? theme : "gray";
  document.documentElement.dataset.theme = t;
  try { localStorage.setItem("theme", t); } catch { /* not remembered by the window; settings.json still has it */ }
  $("#pref-theme").value = t;
}
$("#pref-theme").value = document.documentElement.dataset.theme || "gray";
$("#pref-theme").onchange = () => {
  applyTheme($("#pref-theme").value);
  if (ui.overview) ui.overview.settings.theme = $("#pref-theme").value; // so a redraw from what is already loaded keeps it
  invoke("set_theme", { theme: $("#pref-theme").value }).catch(() => {}); // no data folder yet: kept by the window
};

// Updates
$("#update-check").onclick = async () => {
  const status = $("#update-status");
  status.textContent = "Checking…";
  $("#update-install").classList.add("hidden");
  $("#update-notes").classList.add("hidden");
  try {
    const u = await invoke("check_update");
    if (u.available) {
      status.textContent = `→ version ${u.available} is available.`;
      $("#update-install").classList.remove("hidden");
      if (u.notes) { $("#update-notes").textContent = u.notes; $("#update-notes").classList.remove("hidden"); }
    } else {
      status.textContent = "✓ You have the latest version.";
    }
  } catch (e) {
    status.textContent = "✗ " + e;
  }
};
$("#update-install").onclick = async () => {
  if (!(await confirmBox("Install the update now? The AI will stop and Locruss will restart. Your chats, models and settings are kept.", "Update"))) return;
  $("#update-install").disabled = $("#update-check").disabled = true;
  try { await invoke("install_update"); } // the app restarts when done
  catch (e) { toast(String(e), true); $("#update-install").disabled = $("#update-check").disabled = false; }
};
$("#pref-ctx").onchange = async () => {
  const o = $("#pref-ctx").selectedOptions[0];
  if (o && o.textContent.includes("⚠") &&
      !(await confirmBox("This context size leaves little memory for other programs and may slow the PC down. Use it anyway?", "Use it"))) {
    renderContextOptions();
    return;
  }
  savePrefs();
};
$("#pref-auto").onchange = savePrefs;
$("#pref-cmd-minutes").onchange = savePrefs;

$("#set-root-change").onclick = async () => {
  const picked = await call("pick_folder");
  if (!picked) return;
  const p = dataFolderIn(picked);
  if (!(await confirmBox(`Use "${p}" as the data folder? The AI will stop. Existing data is not moved.`, "Change"))) return;
  await call("set_root", { path: p });
  await refresh();
  await loadChats();
  showChat(null);
  renderSettings();
};

$("#uninstall-all").onclick = async () => {
  // Windows asks for confirmation itself (a native dialog the page can't click).
  $("#uninstall-all").disabled = true;
  try {
    const r = await invoke("uninstall_everything");
    const kept = r.folderKept ? ` The folder ${r.folderKept} was kept because it also contains files that aren't Locruss's.` : "";
    if (r.uninstallerStarted) {
      toast("All Locruss data was deleted. Windows' uninstaller is opening; Locruss will close." + kept);
    } else {
      toast("All Locruss data was deleted." + kept + (ui.overview?.os === "windows" ? " This copy wasn't installed with the installer, so there is nothing to uninstall." : " Remove the program itself the way you installed it."));
      setTimeout(() => location.reload(), 2500);
    }
  } catch (e) {
    if (String(e) !== "Cancelled") toast(String(e), true);
    $("#uninstall-all").disabled = false;
  }
};

// ------------------------------------------------------------------ chats

async function loadChats() {
  const query = $("#chat-search").value.trim();
  const list = await call(query ? "search_chats" : "list_chats", query ? { query } : {});
  if (query !== $("#chat-search").value.trim()) return; // a newer search is on its way
  $("#chats").innerHTML = list.length
    ? list.map((c) => `<div class="chat-item ${c.id === ui.chatId ? "active" : ""}" data-id="${esc(c.id)}">
        <span class="title" title="${esc(c.title)}">${esc(c.title)}</span>
        <button class="icon-btn" data-rename title="Rename">✎</button>
        <button class="icon-btn" data-export title="Export as Markdown">⤓</button>
        <button class="icon-btn" data-del title="Delete">✕</button>
        ${c.snippet ? `<div class="snippet">${esc(c.snippet)}</div>` : ""}</div>`).join("")
    : `<div class="empty">${query ? "No chats match." : "No chats yet."}</div>`;
}

let chatSearchTimer = null;
$("#chat-search").addEventListener("input", () => {
  clearTimeout(chatSearchTimer);
  chatSearchTimer = setTimeout(loadChats, 200);
});
$("#chat-search").addEventListener("keydown", (e) => {
  if (e.key === "Escape") { e.target.value = ""; loadChats(); }
});

$("#chats").addEventListener("click", async (e) => {
  const item = e.target.closest(".chat-item");
  if (!item) return;
  const id = item.dataset.id;
  if (e.target.closest("[data-del]")) {
    if (!(await confirmBox("Delete this chat permanently?"))) return;
    await call("delete_chat", { id });
    if (ui.chatId === id) showChat(null);
    loadChats();
  } else if (e.target.closest("[data-rename]")) {
    const span = item.querySelector(".title");
    span.contentEditable = "true";
    span.focus();
    document.getSelection().selectAllChildren(span);
    const finish = async (save) => {
      span.contentEditable = "false";
      span.onblur = span.onkeydown = null;
      if (save && span.textContent.trim()) await call("rename_chat", { id, title: span.textContent.trim() });
      loadChats();
    };
    span.onkeydown = (k) => { if (k.key === "Enter") { k.preventDefault(); finish(true); } if (k.key === "Escape") finish(false); };
    span.onblur = () => finish(true);
  } else if (e.target.closest("[data-export]")) {
    const path = await call("export_chat", { id });
    toast(`Exported to ${path}`);
  } else if (!ui.generating) {
    showChat(id);
  }
});

$("#new-chat").onclick = () => { if (!ui.generating) { showChat(null); switchView("chat"); } };

async function showChat(id) {
  stopDictation(true); // what was being said belonged to the chat that was open
  ui.chatId = id;
  const chat = id ? await call("get_chat", { id }) : null;
  if (ui.chatId !== id) return; // another chat was opened meanwhile
  ui.chat = chat;
  ui.coding = !!ui.chat?.coding;
  ui.project = projectOf(ui.chat);
  await loadChanges(id);
  if (ui.chatId !== id) return;
  // A folder chosen for a new chat that was never sent does not carry over to the next one.
  if (!id) invoke("clear_project", { chatId: null }).catch(() => {});
  ui.editSource = null;
  ui.closeSwitch?.(); // a switch question belongs to the chat it was asked in
  clearHint(); // so does a tip or error about the message bar
  // So does an answer given in a new chat that was never sent.
  for (const k of Object.keys(ui.keepModel)) if (k.startsWith("new|")) delete ui.keepModel[k];
  renderCodeToggle();
  renderPending();
  renderMessages(true);
  document.querySelectorAll(".chat-item").forEach((el) => el.classList.toggle("active", el.dataset.id === id));
  $("#input").focus();
}

function messageEl(m) {
  const wrap = document.createElement("div");
  wrap.className = `msg ${m.role}`;
  const bubble = document.createElement("div");
  bubble.className = "bubble";
  if (m.role === "user") {
    if (m.attachments && m.attachments.length) wrap.appendChild(attachmentsEl(m.attachments, m.chatId));
    bubble.textContent = m.content;
    if (!m.content) bubble.classList.add("hidden");
  } else {
    const looked = (m.tools || []).filter((t) => !(t.kind === "change" && t.change && ui.changes?.[t.change])); // those are cards
    if (looked.length) bubble.appendChild(toolsEl(looked));
    if (m.reasoning) {
      const det = document.createElement("details");
      det.className = "reasoning";
      det.innerHTML = `<summary>Thought process</summary>`;
      const body = document.createElement("div");
      body.className = "md";
      body.textContent = m.reasoning;
      det.appendChild(body);
      bubble.appendChild(det);
    }
    if (m.attachments && m.attachments.length) bubble.appendChild(createdImagesEl(m.attachments, m.chatId));
    const cards = changesEl(m.tools || []);
    if (cards) bubble.appendChild(cards);
    bubble.appendChild(md(m.content));
    // A local model sometimes says it changed a file when it did not: the chat says what is true.
    const inProject = (m.tools || []).some((t) => ["list", "file", "find", "change"].includes(t.kind));
    // (Not said when a command ran: what a command does to files is not known here.)
    const ran = (m.tools || []).some((t) => t.kind === "run" && !/^(not run|refused)/.test(t.detail || ""));
    if (m.created && inProject && !ran && !(m.tools || []).some((t) => t.kind === "change" && ui.changes?.[t.change]?.status === "applied")) {
      const none = document.createElement("div");
      none.className = "msg-meta";
      none.textContent = "No files were changed by this answer.";
      bubble.appendChild(none);
    }
    // (A stopped answer keeps only how full the chat is: no speed to show.)
    if (m.stats?.tokens) {
      const meta = document.createElement("div");
      meta.className = "msg-meta";
      meta.textContent = `${m.stats.tokens} tokens · ${m.stats.tokensPerSecond} tokens/s`;
      meta.title = "How fast the AI wrote this answer on this PC (thinking included)";
      bubble.appendChild(meta);
    }
  }
  wrap.appendChild(bubble);
  return wrap;
}

/// Images Locruss created, shown large. Click opens the image in the PC's own viewer.
function createdImagesEl(list, chatId) {
  const box = document.createElement("div");
  box.className = "created-images";
  for (const a of list.filter((x) => x.kind === "image")) {
    const img = document.createElement("img");
    img.alt = a.name;
    img.title = "Click to open (you can save or print it from there)";
    holdSize(img, "full:" + a.id);
    if (chatId) invoke("created_image", { chatId, id: a.id }).then((u) => { if (u.startsWith("data:image/png;base64,")) img.src = u; }).catch(() => {});
    img.onclick = () => call("open_attachment", { chatId, id: a.id }).catch(() => {});
    box.appendChild(withEditButton(img, chatId, a));
  }
  return box;
}

/// An image in the chat with an "Edit" button: the next 🎨 Image message changes this picture.
function withEditButton(img, chatId, a) {
  const wrap = document.createElement("div");
  wrap.className = "img-wrap";
  const b = document.createElement("button");
  b.type = "button";
  b.className = "edit-btn";
  b.textContent = "✏️ Edit";
  b.title = "Change this picture: describe the change in your next message";
  b.onclick = (e) => { e.stopPropagation(); startEdit(chatId, a, img.src); };
  wrap.append(img, b);
  return wrap;
}

function startEdit(chatId, a, thumb) {
  if (ui.generating || ui.asking || !chatId || chatId !== ui.chatId) return;
  if (!imageReady()) return;
  ui.editSource = { id: a.id, name: a.name, thumb };
  if (!ui.imageMode) { ui.imageMode = true; renderImageToggle(); }
  renderPending();
  $("#input").focus();
}

function attInfo(a) {
  return a.kind === "image" ? "image" : `${a.chars >= 1000 ? Math.round(a.chars / 1000) + "K" : a.chars} characters`;
}

/// Attachments shown above a sent message. Click opens the file in the PC's own viewer.
function attachmentsEl(list, chatId) {
  const box = document.createElement("div");
  box.className = "msg-atts";
  for (const a of list) {
    const el = document.createElement("div");
    el.className = "att";
    el.title = a.kind === "image" ? `${a.name} — click to open` : `${a.name} — click to see the text Locruss read from it`;
    if (a.kind === "image") {
      const img = document.createElement("img");
      img.alt = a.name;
      holdSize(img, "thumb:" + a.id);
      if (a.thumb) img.src = a.thumb;
      else if (chatId) invoke("attachment_thumb", { chatId, id: a.id }).then((u) => { if (u.startsWith("data:image/png;base64,")) img.src = u; }).catch(() => {});
      el.appendChild(chatId ? withEditButton(img, chatId, a) : img);
    } else {
      el.append("📄 ");
      const n = document.createElement("span");
      n.className = "att-name";
      n.textContent = a.selected ? `${a.name} (pages ${a.selected})` : a.name;
      const i = document.createElement("span");
      i.className = "att-info";
      i.textContent = attInfo(a);
      el.append(n, i);
    }
    if (chatId) el.onclick = () => call("open_attachment", { chatId, id: a.id });
    box.appendChild(el);
  }
  return box;
}

// ------------------------------------------------------------------ attachments being written

function renderPending() {
  const box = $("#pending");
  const any = ui.pending.length + ui.reading > 0 || !!ui.editSource;
  box.classList.toggle("hidden", !any);
  $("#pending-note").classList.toggle("hidden", ui.pending.length + ui.reading === 0);
  const placeholders = Array.from({ length: ui.reading }, () => {
    const el = document.createElement("div");
    el.className = "att reading";
    el.textContent = "⏳ Reading…";
    return el;
  });
  const editing = [];
  if (ui.editSource) {
    const el = document.createElement("div");
    el.className = "att editing";
    el.title = "The picture your message will change (🎨 Image)";
    if (ui.editSource.thumb && ui.editSource.thumb.startsWith("data:image/png;base64,")) {
      const img = document.createElement("img");
      img.src = ui.editSource.thumb;
      img.alt = ui.editSource.name;
      el.appendChild(img);
    }
    const n = document.createElement("span");
    n.className = "att-name";
    n.textContent = `Editing: ${ui.editSource.name}`;
    const x = document.createElement("button");
    x.type = "button";
    x.textContent = "✕";
    x.title = "Don't edit this picture";
    x.onclick = () => { ui.editSource = null; renderPending(); renderImageToggle(); };
    el.append(n, areaButton(ui.editSource), x);
    editing.push(el);
  }
  // A painted area belongs to the picture that changes: gone when that is another picture.
  const changes = pictureToChange();
  if (ui.painted && ui.painted.of !== changes?.id) ui.painted = null;
  box.replaceChildren(...editing, ...ui.pending.map((a) => {
    const el = document.createElement("div");
    el.className = "att";
    if (a.kind === "image" && a.thumb && a.thumb.startsWith("data:image/png;base64,")) {
      const img = document.createElement("img");
      img.src = a.thumb;
      img.alt = a.name;
      el.appendChild(img);
    } else {
      el.append("📄 ");
    }
    const n = document.createElement("span");
    n.className = "att-name";
    n.textContent = a.name;
    n.title = a.name;
    const i = document.createElement("span");
    i.className = "att-info";
    i.textContent = attInfo(a);
    const x = document.createElement("button");
    x.type = "button";
    x.textContent = "✕";
    x.title = "Remove";
    x.onclick = () => { ui.pending = ui.pending.filter((p) => p.id !== a.id); invoke("discard_attachment", { id: a.id }).catch(() => {}); renderPending(); };
    el.append(n, i);
    if (a.pages > 1) el.append(pagesChooser(a));
    // A scan's pages are images of their own: the first one carries the button that chooses which.
    if (a.scan && a.scanPages > 1 && ui.pending.find((p) => p.scan === a.scan) === a) el.append(scanChooser(a));
    if (a.pictures > 0) el.append(picturesButton(a));
    if (ui.imageMode && a === changes) el.append(areaButton(a));
    el.append(x);
    return el;
  }), ...placeholders);
  const images = ui.pending.some((a) => a.kind === "image");
  renderImageToggle(); // the hint in the message box (create or edit)
  // Said once for a set of attached pictures, not again each time the list is redrawn (switching chats).
  const blind = images && !ui.imageMode && ui.status.phase === "ready" && !ui.status.vision;
  const set = blind ? ui.pending.filter((a) => a.kind === "image").map((a) => a.id).join(",") : "";
  if (blind && set !== ui.blindTold)
    hint("The current model can't see images. In Setup, under “Models for each task”, choose one for “Reading images”.", true);
  ui.blindTold = set;
}

// For a PDF with several pages: a button showing the pages that will be sent; clicking it lets the
// user type which ones ("1-5, 8"; empty = all).
function pagesChooser(a) {
  const b = document.createElement("button");
  b.type = "button";
  b.className = "att-pages";
  b.textContent = a.selected ? `Pages ${a.selected} of ${a.pages}` : `All ${a.pages} pages`;
  b.title = "Choose which pages to send";
  b.onclick = () => {
    const box = document.createElement("input");
    box.type = "text";
    box.className = "att-pages-input";
    box.value = a.selected || "";
    box.placeholder = `1-${a.pages}`;
    box.maxLength = 200;
    box.setAttribute("aria-label", `Pages of ${a.name} to send, for example 1-5, 8. Empty for all.`);
    let done = false;
    const apply = async (save, byKey) => {
      if (done) return;
      done = true;
      if (save && box.value.trim() !== (a.selected || "")) {
        try {
          const saving = invoke("set_attachment_pages", { id: a.id, pages: box.value.trim() });
          ui.pagesSaving = saving.then(() => true, () => false);
          const updated = await saving;
          const p = ui.pending.find((p) => p.id === a.id);
          if (p) Object.assign(p, { chars: updated.chars, selected: updated.selected || "", pages: updated.pages || 0 });
          clearHint(); // an earlier "not a page" message no longer applies
        } catch (e) {
          hint(String(e), true);
        }
      }
      renderPending();
      if (byKey) $("#input").focus(); // back to the message; not when the user clicked somewhere else
    };
    box.onkeydown = (e) => {
      if (e.key === "Enter") { e.preventDefault(); e.stopPropagation(); apply(true, true); }
      if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); apply(false, true); }
    };
    box.onblur = () => apply(true, false);
    b.replaceWith(box);
    box.focus();
    box.select();
  };
  return b;
}

// With 🎨 Image on: the picture the message will change (others attached with it are only used).
function pictureToChange() {
  return ui.editSource || (ui.imageMode ? ui.pending.find((a) => a.kind === "image") : null) || null;
}

// On the picture that will change: opens the painter, to change only a part of it.
function areaButton(pic) {
  const b = document.createElement("button");
  b.type = "button";
  b.className = "att-pages";
  const on = ui.painted?.of === pic.id;
  b.textContent = on ? "🖌 Area ✓" : "🖌 Area";
  b.title = on ? "Only the painted part will change. Click to paint again, or to clear it." : "Paint the part of the picture to change (the rest stays exactly as it is)";
  b.onclick = () => paintArea(pic);
  return b;
}

// The painter: the picture with a layer to paint on. What is painted is kept as a grid of cells
// (at most 128 on the long side), which is all the image engine needs.
function paintArea(pic) {
  if (!pic.thumb || !pic.thumb.startsWith("data:image/png;base64,")) { hint("This picture can't be shown to paint on.", true); return; }
  const back = document.activeElement;
  const wrap = document.createElement("div");
  wrap.className = "modal";
  wrap.setAttribute("role", "dialog");
  wrap.setAttribute("aria-modal", "true");
  wrap.setAttribute("aria-label", "Paint the part of the picture to change");
  const card = document.createElement("div");
  card.className = "card painter";
  const title = document.createElement("p");
  title.textContent = "Paint over the part to change. The rest of the picture stays exactly as it is.";
  const stage = document.createElement("div");
  stage.className = "painter-stage";
  const img = document.createElement("img");
  img.alt = pic.name;
  const canvas = document.createElement("canvas");
  stage.append(img, canvas);
  const tools = document.createElement("div");
  tools.className = "painter-tools";
  const size = document.createElement("input");
  size.type = "range"; size.min = "2"; size.max = "24"; size.value = "8";
  size.setAttribute("aria-label", "Brush size");
  const label = document.createElement("label");
  label.append("Brush ", size);
  const button = (text, cls) => { const b = document.createElement("button"); b.type = "button"; b.textContent = text; b.className = cls; return b; };
  const erase = button("Eraser", "btn small");
  erase.setAttribute("aria-pressed", "false");
  const all = button("Clear", "btn small");
  tools.append(label, erase, all);
  const actions = document.createElement("div");
  actions.className = "actions";
  const cancel = button("Cancel", "btn");
  const whole = button("Change the whole picture", "btn");
  const use = button("Use this area", "btn primary");
  actions.append(cancel, whole, use);
  card.append(title, stage, tools, actions);
  wrap.appendChild(card);
  const close = () => { wrap.remove(); document.removeEventListener("keydown", onKey, true); back?.focus?.(); renderPending(); };
  const onKey = (e) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); close(); } };
  document.addEventListener("keydown", onKey, true);
  let ctx = null;
  img.onload = () => {
    const long = Math.max(img.naturalWidth, img.naturalHeight) || 1;
    // Shown as large as fits, in the picture's own shape (the layer to paint on covers it exactly).
    const fit = Math.min(Math.min(560, window.innerWidth * 0.8) / img.naturalWidth, window.innerHeight * 0.55 / img.naturalHeight);
    img.style.width = `${Math.round(img.naturalWidth * fit)}px`;
    img.style.height = `${Math.round(img.naturalHeight * fit)}px`;
    canvas.width = Math.max(8, Math.round(img.naturalWidth * 128 / long));
    canvas.height = Math.max(8, Math.round(img.naturalHeight * 128 / long));
    ctx = canvas.getContext("2d");
    ctx.fillStyle = "#ff2d55";
    const old = ui.painted?.of === pic.id ? ui.painted : null;
    if (old && old.w === canvas.width && old.h === canvas.height) {
      for (let i = 0; i < old.cells.length; i++) if (old.cells[i] === "1") ctx.fillRect(i % old.w, Math.floor(i / old.w), 1, 1);
    }
  };
  img.src = pic.thumb;
  let last = null;
  const at = (e) => { const r = canvas.getBoundingClientRect(); return [(e.clientX - r.left) * canvas.width / r.width, (e.clientY - r.top) * canvas.height / r.height]; };
  const dab = (x, y) => { ctx.beginPath(); ctx.arc(x, y, Number(size.value), 0, 2 * Math.PI); ctx.fill(); };
  const stroke = (e) => {
    if (!ctx) return;
    ctx.globalCompositeOperation = erase.getAttribute("aria-pressed") === "true" ? "destination-out" : "source-over";
    const [x, y] = at(e);
    // (Dabs along the way, so a fast stroke leaves no gaps.)
    const [fx, fy] = last || [x, y];
    const steps = Math.max(1, Math.ceil(Math.hypot(x - fx, y - fy) / 2));
    for (let k = 1; k <= steps; k++) dab(fx + (x - fx) * k / steps, fy + (y - fy) * k / steps);
    last = [x, y];
  };
  canvas.onpointerdown = (e) => { e.preventDefault(); canvas.setPointerCapture(e.pointerId); last = null; stroke(e); };
  canvas.onpointermove = (e) => { if (canvas.hasPointerCapture(e.pointerId)) stroke(e); };
  canvas.onpointerup = canvas.onpointercancel = () => { last = null; };
  erase.onclick = () => { const on = erase.getAttribute("aria-pressed") !== "true"; erase.setAttribute("aria-pressed", String(on)); erase.classList.toggle("on", on); };
  all.onclick = () => ctx?.clearRect(0, 0, canvas.width, canvas.height);
  cancel.onclick = close;
  whole.onclick = () => { ui.painted = null; close(); };
  use.onclick = () => {
    if (!ctx) return close();
    const data = ctx.getImageData(0, 0, canvas.width, canvas.height).data;
    let cells = "";
    for (let i = 3; i < data.length; i += 4) cells += data[i] > 127 ? "1" : "0";
    ui.painted = cells.includes("1") ? { of: pic.id, w: canvas.width, h: canvas.height, cells } : null;
    close();
  };
  document.body.appendChild(wrap);
  use.focus();
}

// "2, 5-7" for the pages [2, 5, 6, 7].
function pagesLabel(pages) {
  const parts = [];
  for (let i = 0; i < pages.length; i++) {
    let j = i;
    while (j + 1 < pages.length && pages[j + 1] === pages[j] + 1) j++;
    parts.push(j > i ? `${pages[i]}-${pages[j]}` : String(pages[i]));
    i = j;
  }
  return parts.join(", ");
}

// For a scanned PDF (its pages are attached as images): a button showing which pages are
// attached; clicking it lets the user type others ("11-20"), which replace them.
function scanChooser(a) {
  const mine = () => ui.pending.filter((p) => p.scan === a.scan);
  const now = pagesLabel(mine().map((p) => p.scanPage).sort((x, y) => x - y));
  const b = document.createElement("button");
  b.type = "button";
  b.className = "att-pages";
  b.textContent = `Pages ${now} of ${a.scanPages}`;
  b.title = "Choose which pages of this scan to add as images";
  b.onclick = () => {
    const box = document.createElement("input");
    box.type = "text";
    box.className = "att-pages-input";
    box.value = now;
    box.placeholder = `1-${Math.min(10, a.scanPages)}`;
    box.maxLength = 200;
    box.setAttribute("aria-label", `Pages of ${a.name} to add as images, for example 11-20`);
    let done = false;
    const apply = async (save, byKey) => {
      if (done) return;
      done = true;
      if (save && box.value.trim() !== now) {
        box.disabled = true;
        try {
          const room = 10 - ui.pending.length + mine().length;
          const saving = invoke("set_scan_pages", { scan: a.scan, pages: box.value.trim(), room });
          ui.pagesSaving = saving.then(() => true, () => false);
          const outcome = await saving;
          const at = ui.pending.findIndex((p) => p.scan === a.scan);
          ui.pending = ui.pending.filter((p) => p.scan !== a.scan);
          ui.pending.splice(Math.max(0, at), 0, ...outcome.added);
          clearHint();
        } catch (e) {
          hint(String(e), true);
        }
      }
      renderPending();
      if (byKey) $("#input").focus();
    };
    box.onkeydown = (e) => {
      if (e.key === "Enter") { e.preventDefault(); e.stopPropagation(); apply(true, true); }
      if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); apply(false, true); }
    };
    box.onblur = () => apply(true, false);
    b.replaceWith(box);
    box.focus();
    box.select();
  };
  return b;
}

// For a document that holds pictures: adds them as images (as many as still fit in the message).
function picturesButton(a) {
  const b = document.createElement("button");
  b.type = "button";
  b.className = "att-pages";
  b.textContent = `＋ ${a.pictures} picture${a.pictures === 1 ? "" : "s"}`;
  b.title = "Add the pictures inside this document as images (a model that can see images is needed to read them)";
  b.onclick = async () => {
    const room = 10 - ui.pending.length;
    if (room <= 0) { hint("At most 10 attachments per message.", true); return; }
    const inside = a.pictures;
    b.disabled = true;
    b.textContent = "Reading…";
    try {
      const adding = invoke("add_document_pictures", { id: a.id, room });
      ui.pagesSaving = adding.then(() => true, () => false);
      const outcome = await adding;
      const p = ui.pending.find((p) => p.id === a.id);
      if (p) p.pictures = 0; // added once
      const at = ui.pending.findIndex((p) => p.id === a.id);
      ui.pending.splice(at + 1, 0, ...outcome.added.slice(0, Math.max(0, 10 - ui.pending.length)));
      if (outcome.added.length < inside) hint(`${outcome.added.length} of the ${inside} pictures in ${a.name} were added (very small ones and drawings are left out; at most 10 attachments per message).`);
      else clearHint();
    } catch (e) {
      hint(String(e), true);
    }
    renderPending();
  };
  return b;
}

function addAttachments(outcome) {
  const room = 10 - ui.pending.length;
  const added = outcome.added.slice(0, Math.max(0, room));
  for (const extra of outcome.added.slice(added.length)) invoke("discard_attachment", { id: extra.id }).catch(() => {});
  ui.pending.push(...added);
  const errors = [...outcome.errors];
  if (added.length < outcome.added.length) errors.push("At most 10 attachments per message.");
  if (errors.length) hint(errors.join("\n"), true);
  renderPending();
}

// ------------------------------------------------------------------ dictation

const SPEECH_LANGUAGES = [["auto", "Work it out (any language)"], ["en", "English"], ["pt", "Portuguese"], ["es", "Spanish"], ["fr", "French"],
  ["de", "German"], ["it", "Italian"], ["nl", "Dutch"], ["pl", "Polish"], ["uk", "Ukrainian"], ["tr", "Turkish"], ["ar", "Arabic"],
  ["hi", "Hindi"], ["zh", "Chinese"], ["ja", "Japanese"], ["ko", "Korean"]];

/// Setup → Speech engine: one download makes the microphone button work.
function renderSpeechSetup() {
  const sp = ui.overview.speech, box = $("#speech-setup");
  // Dictation exists on Windows only so far: elsewhere the button and its setup are not shown.
  const here = ui.overview.os === "windows";
  $("#mic").classList.toggle("hidden", !here);
  box.closest(".engine-group").classList.toggle("hidden", !here);
  if (!here) return;
  const engineTask = "engine:whisper-cpu";
  // Filled by "Check for engine updates" (above), which covers the speech engine too.
  const speechUp = sp.engine ? ui.engineUpdates?.["whisper-cpu"] : null;
  const speechNewer = !!(speechUp && speechUp.latest && speechUp.latest !== sp.engine);
  const bars = progressBar(engineTask) + sp.models.map((m) => progressBar("speech-model:" + m.model.id)).join("");
  const rows = sp.models.map((m) => {
    const inUse = sp.model === m.model.id;
    const action = m.downloaded
      ? (inUse ? `<span class="badge">In use</span>` : `<button class="btn small" data-speech-use="${esc(m.model.id)}">Use</button>`)
      : `<button class="btn small ${sp.ready ? "" : "primary"}" data-speech-get="${esc(m.model.id)}" ${sp.busy ? "disabled" : ""}>${sp.engine ? "Download" : "Set up"} (${gb(m.model.size + (sp.engine ? 0 : 9.2e6))})</button>`;
    return `<div class="row"><div><b>${esc(m.model.label)}</b><div class="muted small">${esc(m.model.note)}</div></div>${action}</div>`;
  }).join("");
  const ready = !sp.ready ? `<div class="muted small">Not set up. One download, then the microphone button in the message box turns what you say into text.</div>` : `
    <div class="row"><label for="speech-language"><b>Language you speak</b></label>
      <select id="speech-language">${SPEECH_LANGUAGES.map(([code, name]) => `<option value="${code}" ${sp.language === code ? "selected" : ""}>${esc(name)}</option>`).join("")}</select></div>`;
  box.innerHTML = `<div class="speech-box">${ready}${rows}${bars}
    <div class="muted small">🔒 Your voice is turned into text on this PC, by a program Windows blocks from the network. The recording is deleted as soon as the text is there.</div>
    ${sp.engine ? `<div class="row"><span class="muted small">Engine: whisper.cpp ${esc(sp.engine)}${speechUp ? (speechNewer ? "" : speechUp.latest ? " · up to date" : " · could not check for a newer version") : ""}</span><span>
      ${speechNewer && !sp.busy ? `<button class="btn small" data-update-engine="whisper-cpu">Update to ${esc(speechUp.latest)}</button>` : ""}
      <button class="btn small" id="mic-forget" title="Locruss forgets that it was allowed to use the microphone. The next click on the microphone asks again.">Forget microphone permission</button>
      <button class="btn small danger" id="speech-remove" ${sp.busy ? "disabled" : ""}>Remove dictation</button></span></div>` : ""}</div>`;
  const forget = $("#mic-forget");
  if (forget) forget.onclick = async () => {
    stopDictation(true);
    try { await call("forget_microphone"); toast("Forgotten. The next click on the microphone asks before using the microphone."); } catch { /* shown */ }
  };
  box.querySelectorAll("[data-speech-get]").forEach((b) => (b.onclick = async () => {
    b.disabled = true;
    try { await invoke("speech_setup", { model: b.dataset.speechGet }); toast("Dictation is ready: use the microphone button in the message box."); }
    catch (e) { if (String(e) !== "Cancelled") toast(String(e), true); }
    refresh();
  }));
  box.querySelectorAll("[data-speech-use]").forEach((b) => (b.onclick = async () => {
    try { await call("set_speech", { language: sp.language, model: b.dataset.speechUse }); } catch { /* shown */ }
    refresh();
  }));
  const lang = $("#speech-language");
  if (lang) lang.onchange = async () => { try { await call("set_speech", { language: lang.value, model: null }); } catch { /* shown */ } refresh(); };
  const rm = $("#speech-remove");
  if (rm) rm.onclick = async () => {
    if (!(await confirmBox("Remove dictation? The speech engine and its models are deleted. You can set it up again at any time."))) return;
    stopDictation(true);
    try { await call("speech_remove"); await invoke("forget_microphone").catch(() => {}); } catch { /* shown */ }
    refresh();
  };
}

const DICTATION_MAX_MS = 120000;

const MIC_ICON = `<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5.5 11.5a6.5 6.5 0 0 0 13 0M12 18v3M9 21h6"/></svg>`;
const MIC_WAVE = `<span class="wave" aria-hidden="true"><i></i><i></i><i></i><i></i><i></i></span>`;

function renderMic(state) {
  const b = $("#mic");
  const label = state === "listening" ? "Listening… click when you have finished" : state === "working" ? "Writing what you said…"
    : "Speech to text\nClick, speak, then click again. Your voice is turned into text on this PC and the recording is not kept.";
  b.setAttribute("aria-pressed", String(state === "listening"));
  b.setAttribute("aria-label", state === "idle" ? "Speech to text" : label);
  b.title = label;
  b.classList.toggle("on", state === "listening");
  b.classList.toggle("busy", state === "working");
  b.disabled = state === "working";
  b.innerHTML = state === "idle" ? MIC_ICON : MIC_WAVE;
}

/// What was recorded, as the plain samples the speech engine wants: 16 kHz, one channel, 16 bit.
async function toSamples(blob) {
  const ctx = new AudioContext();
  try {
    const heard = await ctx.decodeAudioData(await blob.arrayBuffer());
    const length = Math.ceil(heard.duration * 16000);
    const off = new OfflineAudioContext(1, Math.max(1, length), 16000);
    const src = off.createBufferSource();
    src.buffer = heard;
    src.connect(off.destination);
    src.start();
    const mono = (await off.startRendering()).getChannelData(0);
    // Never more than the two minutes that are accepted (the recorder can run a moment over).
    const pcm = new Int16Array(Math.min(mono.length, 16000 * (DICTATION_MAX_MS / 1000)));
    for (let i = 0; i < pcm.length; i++) pcm[i] = Math.max(-32768, Math.min(32767, Math.round(mono[i] * 32767)));
    return pcm;
  } finally { ctx.close(); }
}

function samplesToBase64(pcm) {
  const bytes = new Uint8Array(pcm.buffer, pcm.byteOffset, pcm.byteLength);
  let text = "";
  for (let i = 0; i < bytes.length; i += 0x8000) text += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
  return btoa(text);
}

/// Puts dictated text where the cursor is in the message box (the user reads it before sending).
function insertDictated(text) {
  const input = $("#input");
  const [a, b] = [input.selectionStart ?? input.value.length, input.selectionEnd ?? input.value.length];
  const before = input.value.slice(0, a), after = input.value.slice(b);
  const lead = before && !/\s$/.test(before) ? " " : "", trail = after && !/^\s/.test(after) ? " " : "";
  input.value = before + lead + text + trail + after;
  const at = (before + lead + text).length;
  input.setSelectionRange(at, at);
  input.dispatchEvent(new Event("input", { bubbles: true }));
  input.focus();
}

/// Ends the recording. With `discard`, what was recorded is thrown away and not turned into text.
function stopDictation(discard = false) {
  if (discard && dictationStarting) dictationCancelled = true; // the question may still be showing
  const d = dictation;
  if (!d) return;
  if (discard) d.discard = true;
  clearTimeout(d.timer);
  if (d.recorder.state !== "inactive") d.recorder.stop();
}


async function startDictation() {
  if (dictationStarting || dictation || ui.asking) return;
  if (!ui.overview?.speech?.ready) {
    hint("Dictation needs a one-time download first: Setup → AI engines → Speech engine.");
    return;
  }
  dictationStarting = true;
  dictationCancelled = false;
  let stream;
  try {
    stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true } });
    if (dictationCancelled) { stream.getTracks().forEach((t) => t.stop()); return; }
    micForgotten = false;
    const chunks = [];
    const recorder = new MediaRecorder(stream);
    const mine = { recorder, stream, discard: false, timer: 0 };
    recorder.ondataavailable = (e) => { if (e.data.size) chunks.push(e.data); };
    recorder.onstop = async () => {
      stream.getTracks().forEach((t) => t.stop()); // the microphone is released at once
      if (dictation === mine) dictation = null;
      if (mine.discard) { chunks.length = 0; renderMic("idle"); return; }
      if (!chunks.length) { renderMic("idle"); hint("That was too short to hear anything. Click the microphone, speak, then click it again."); return; }
      renderMic("working");
      try {
        const pcm = await toSamples(new Blob(chunks, { type: recorder.mimeType }));
        chunks.length = 0;
        const text = await invoke("transcribe", { audio: samplesToBase64(pcm) });
        insertDictated(text);
        clearHint();
      } catch (e) { hint(String(e?.message || e), true); }
      renderMic("idle");
    };
    recorder.start();
    // Its own timer: it stops this recording and no other.
    mine.timer = setTimeout(() => { if (recorder.state !== "inactive") recorder.stop(); }, DICTATION_MAX_MS);
    dictation = mine;
    renderMic("listening");
  } catch (e) {
    stream?.getTracks().forEach((t) => t.stop());
    await explainMicrophone(e);
  } finally { dictationStarting = false; }
}

/// Says why the microphone could not be used, and what to do about it.
async function explainMicrophone(e) {
  const name = e?.name || "";
  if (name === "NotFoundError") return hint("No microphone was found on this PC.", true);
  if (name === "NotReadableError" || name === "AbortError") {
    return hint("The microphone could not be opened. Another program may be using it: close that program, or check the microphone in Windows Settings → System → Sound, then try again.", true);
  }
  if (name !== "NotAllowedError" && name !== "SecurityError") return hint(`Dictation could not start: ${e?.message || name || "unknown problem"}`, true);
  // Blocked in the window's own question: the block is forgotten at once, so the next click simply
  // asks again. Otherwise it is Windows itself that keeps desktop apps away from the microphone.
  const state = await navigator.permissions.query({ name: "microphone" }).then((p) => p.state, () => "");
  if (state === "prompt") return hint("Nothing was recorded: the question about the microphone was closed. Click the microphone again and choose Allow.", true);
  // Once only: if it is refused again with no question shown, it is Windows that is blocking.
  if (state === "denied" && !micForgotten && (await invoke("forget_microphone").then(() => true, () => false))) {
    micForgotten = true;
    return hint("The microphone was blocked for Locruss, so nothing was recorded. Locruss has removed that block: to dictate, click the microphone again and choose Allow.", true);
  }
  hint("Windows is keeping apps away from the microphone. Turn on Windows Settings → Privacy & security → Microphone → “Let desktop apps access your microphone” (Locruss is listed there as “Microsoft Edge WebView2”), then click the microphone again.", true);
}

$("#mic").onclick = () => (dictation ? stopDictation() : startDictation());
renderMic("idle");

$("#attach").onclick = async () => {
  try { addAttachments(await invoke("pick_attachments")); } catch (e) { hint(String(e), true); }
};

// Files dropped anywhere on the window (handled by the app itself, which reads them).
listen("attachments-reading", (e) => {
  ui.reading = Math.max(0, ui.reading + Number(e.payload || 0));
  renderPending();
});

listen("attachments-added", (e) => {
  switchView("chat");
  addAttachments(e.payload);
});

// Pasting an image (e.g. a screenshot) into the message box.
$("#input").addEventListener("paste", (e) => {
  const files = [...(e.clipboardData?.items || [])].filter((i) => i.kind === "file" && i.type.startsWith("image/")).map((i) => i.getAsFile());
  if (!files.length) return;
  e.preventDefault();
  ui.reading += files.length;
  renderPending();
  for (const f of files) {
    const done = () => { ui.reading = Math.max(0, ui.reading - 1); renderPending(); };
    const reader = new FileReader();
    reader.onload = async () => {
      try {
        const added = await invoke("attach_pasted", { name: f.name || "pasted image.png", data: reader.result });
        ui.reading = Math.max(0, ui.reading - 1);
        addAttachments({ added: [added], errors: [] });
      } catch (err) { done(); hint(String(err), true); }
    };
    reader.onerror = () => { done(); hint("Couldn't read the pasted image.", true); };
    reader.readAsDataURL(f);
  }
});

const host = (url) => { try { return new URL(url).hostname.replace(/^www\./, ""); } catch { return ""; } };

/// The web searches and pages the AI used, each expandable to its links.
function toolsEl(tools) {
  const box = document.createElement("div");
  box.className = "tools";
  for (const t of tools) {
    const det = document.createElement("details");
    det.className = "tool" + (t.running ? " running" : "") + (t.ok === false ? " failed" : "");
    // In the chat's project folder: a folder listed, a file read, a text looked for.
    const inProject = { list: `📂 Listed ${esc(t.input)}`, file: `📄 Read ${esc(t.input)}`, find: `🔎 Looked for “${esc(t.input)}”`, change: `✏️ Change to ${esc(t.input || "a file")}` }[t.kind];
    const label = inProject || (t.kind === "search"
      ? `🔎 Searched “${esc(t.input)}”`
      : `📄 Read ${esc(t.detail && t.detail !== t.input ? t.detail : host(t.input) || t.input)}`);
    // A command in the project folder: what ran, how it ended, and what it wrote (as text only).
    if (t.kind === "run") {
      const declined = /^not run/.test(t.detail || ""), refused = /^refused: /.test(t.detail || "");
      const notRun = declined || refused;
      det.className = "tool run" + (t.running ? " running" : "") + (!t.running && !notRun && t.ok === false ? " failed" : "");
      const sum = document.createElement("summary");
      const code = document.createElement("code");
      code.textContent = t.input;
      sum.append(t.running ? "▶ Running " : notRun ? "▶ Did not run " : "▶ Ran ", code, t.running ? "" : declined ? ": you chose not to" : refused ? ` — ${t.detail.replace(/^refused: /, "")}` : t.detail ? ` · ${t.detail}` : "");
      det.append(sum);
      if (t.output != null) {
        const out = document.createElement("pre");
        out.className = "run-output";
        out.textContent = t.output.trim() || "(the command wrote nothing)";
        det.append(out);
      }
      box.appendChild(det);
      continue;
    }
    // A search the user chose not to send is not a failure, and was not a search.
    if (t.kind === "search" && t.ok === false && /^not sent/.test(t.detail || "")) {
      det.className = "tool";
      det.innerHTML = `<summary>🔎 Did not search “${esc(t.input)}”: you chose not to</summary>`;
      box.appendChild(det);
      continue;
    }
    const extra = t.running ? "" : t.ok === false ? ` — failed: ${esc(t.detail)}` : (inProject || t.kind === "search") && t.detail ? ` · ${esc(t.detail)}` : "";
    det.innerHTML = `<summary>${label}${extra}</summary>` + (t.sources && t.sources.length
      ? `<ul>${t.sources.map((s) => `<li>${/^https?:\/\//i.test(s.url) ? `<a href="${esc(s.url)}">${esc(s.title || s.url)}</a>` : esc(s.title || s.url)}<span class="host">${esc(host(s.url))}</span></li>`).join("")}</ul>`
      : "");
    box.appendChild(det);
  }
  return box;
}

// Changes to the files of the chat's project folder (kept with the chat, by id).
async function loadChanges(id) {
  ui.changes = {};
  ui.autoChanges = false;
  if (!id) return;
  const changes = {};
  let auto = false;
  try { for (const c of await invoke("chat_changes", { id })) changes[c.id] = c; } catch { /* shown as plain lines instead of cards */ }
  try { auto = await invoke("auto_changes", { chatId: id }); } catch { /* asks first */ }
  if (ui.chatId !== id) return; // another chat was opened meanwhile
  ui.changes = changes;
  ui.autoChanges = auto;
}

/// One change as a card: the file, what was removed (red) and added (green), and what became of it.
/// Text from files is only ever put in as text.
function changeCard(c, actions) {
  const el = (tag, cls, text) => { const e = document.createElement(tag); if (cls) e.className = cls; if (text != null) e.textContent = text; return e; };
  const card = el("div", `change ${["proposed", "applied", "rejected", "stopped", "undone"].includes(c.status) ? c.status : ""}`);
  const head = el("div", "change-head");
  const name = el("span", "change-path", c.path);
  name.title = c.path;
  if (c.kind === "move") name.textContent = name.title = `${c.path} → ${c.to}`;
  head.append(el("span", "change-kind", c.kind === "delete" ? "Delete" : c.kind === "move" ? "Move" : c.created ? "New file" : "Change"), name);
  const counts = el("span", "change-counts");
  counts.append(el("span", "plus", `+${c.added}`), el("span", "minus", `−${c.removed}`));
  if (c.kind !== "move") head.append(counts);
  const state = { applied: "Applied", rejected: "Rejected", stopped: "Not applied (stopped)", undone: "Undone" }[c.status];
  if (state) head.append(el("span", "change-state", state));
  card.append(head);
  const det = el("details", "change-diff");
  det.open = c.status === "proposed" || (c.status === "applied" && c.lines.length <= 40);
  det.append(el("summary", "", `${c.lines.filter((l) => l.kind !== "~").length} lines`));
  // A move changes no line; what the file holds is shown when its new name is one that tools run.
  if (c.kind === "move") { det.hidden = !c.lines.length; det.querySelector("summary").textContent = "What this file holds"; }
  const pre = el("div", "diff");
  for (const l of c.lines) {
    if (l.kind === "~") { pre.append(el("div", "d-gap", l.text || "⋯")); continue; }
    const row = el("div", l.kind === "+" ? "d-add" : l.kind === "-" ? "d-del" : "d-same");
    row.append(el("span", "d-no", l.old ? String(l.old) : ""), el("span", "d-no", l.new ? String(l.new) : ""), el("span", "d-sign", l.kind === " " ? "" : l.kind === "-" ? "−" : "+"), el("span", "d-text", l.text));
    pre.append(row);
  }
  if (c.cut) pre.append(el("div", "d-gap", "The change is longer than this card shows."));
  det.append(pre);
  card.append(det);
  if (actions) card.append(actions);
  return card;
}

/// The change cards of one answer, with what it changed in all.
function changesEl(tools) {
  const list = tools.filter((t) => t.kind === "change" && t.change).map((t) => ui.changes?.[t.change]).filter(Boolean);
  if (!list.length) return null;
  const box = document.createElement("div");
  box.className = "changes";
  const button = (label, title, run) => { const b = document.createElement("button"); b.type = "button"; b.className = "btn small"; b.textContent = label; b.title = title; b.onclick = run; return b; };
  for (const c of list) {
    let actions = null;
    if (c.status === "applied") {
      actions = document.createElement("div");
      actions.className = "change-actions";
      actions.append(button("Undo", c.kind === "delete" ? "Put the deleted file back" : c.kind === "move" ? "Move the file back to where it was" : c.created ? "Remove the file this change created" : "Put the file back as it was before this change", () => undoChanges([c.id])));
    }
    box.append(changeCard(c, actions));
  }
  const applied = list.filter((c) => c.status === "applied");
  if (applied.length) {
    const files = (n) => `${n} file${n === 1 ? "" : "s"}`;
    const edited = new Set(applied.filter((c) => !c.created && !c.kind).map((c) => c.path)).size, created = applied.filter((c) => c.created).length;
    const deleted = applied.filter((c) => c.kind === "delete").length, moved = applied.filter((c) => c.kind === "move").length;
    const sum = document.createElement("div");
    sum.className = "changes-sum";
    const text = document.createElement("span");
    const parts = [edited ? `changed ${files(edited)}` : "", created ? `created ${files(created)}` : "", deleted ? `deleted ${files(deleted)}` : "", moved ? `moved ${files(moved)}` : ""].filter(Boolean).join(", ");
    text.textContent = parts.charAt(0).toUpperCase() + parts.slice(1);
    sum.append(text);
    // The latest first: a file changed twice goes back step by step.
    if (applied.length > 1) sum.append(button("Undo all", "Take back every change this answer made", () => undoChanges(applied.map((c) => c.id).reverse())));
    box.append(sum);
  }
  return box;
}

async function undoChanges(ids) {
  if (ui.generating) { hint("Wait for the answer to finish first."); return; }
  const chatId = ui.chatId;
  const failed = [];
  for (const changeId of ids) {
    try { const c = await invoke("undo_change", { chatId, changeId }); if (ui.chatId === chatId) ui.changes[c.id] = c; }
    catch (e) { failed.push(String(e)); } // the others are still undone
  }
  if (ui.chatId !== chatId) return;
  renderMessages();
  if (failed.length) hint(failed.length === 1 ? failed[0] : `${failed.length} changes could not be undone. The first: ${failed[0]}`, true); else clearHint();
}

/// A command the AI wants to run in the project folder, shown before anything runs. Asked every
/// time: nothing makes this automatic.
function askCommand(el, ev) {
  el.querySelector(".ask")?.remove();
  const c = ev.command;
  const mk = (tag, cls, text) => { const e = document.createElement(tag); if (cls) e.className = cls; if (text != null) e.textContent = text; return e; };
  const box = mk("div", "ask ask-command");
  box.append(mk("div", "", "▶ The AI wants to run this command in your project folder:"));
  box.append(mk("pre", "ask-cmd", c.command));
  const where = mk("div", "muted small");
  where.append("Program: ", mk("code", "", c.program), " · runs in: ", mk("code", "", c.folder ? c.folder : "the project folder"));
  box.append(where);
  for (const n of c.notes || []) box.append(mk("div", "ask-warn", "⚠ " + n));
  box.append(mk("div", "muted small", "It runs as you, with your rights on this PC, and can change or delete files. Read it before you say yes. “Run” tells pip, npm, cargo, git and tools that use proxy settings to stay offline; Locruss cannot enforce that for every program."));
  const row = mk("div", "ask-actions");
  const answer = (allow, internet) => { box.remove(); invoke("answer_search", { id: ev.id, allow, always: internet }).catch(() => {}); };
  for (const [label, cls, allow, internet] of [["Run", "btn small primary", true, false], ["Run with internet access", "btn small", true, true], ["Don't run", "btn small", false, false]]) {
    const b = mk("button", cls, label);
    b.type = "button";
    b.disabled = true; // a second click meant for the card before this one must not land here
    b.onclick = () => answer(allow, internet);
    row.appendChild(b);
  }
  setTimeout(() => row.querySelectorAll("button").forEach((b) => { b.disabled = false; }), 500);
  box.append(row);
  el.appendChild(box);
  // The command itself must be in view, not only the buttons under it.
  box.scrollIntoView({ block: box.offsetHeight > window.innerHeight * 0.6 ? "start" : "nearest" });
  // (The keyboard is not moved to it: Enter typed for something else must never run a command.)
}

/// A change the AI proposes, shown before anything is written.
function askChange(el, ev) {
  el.querySelector(".ask")?.remove();
  const box = document.createElement("div");
  box.className = "ask ask-change";
  const row = document.createElement("div");
  row.className = "ask-actions";
  const answer = (allow, always) => { box.remove(); if (always) { ui.autoChanges = true; renderCodingLine(); } invoke("answer_search", { id: ev.id, allow, always }).catch(() => {}); };
  const options = [["Apply", "btn small primary", true, false], ["Reject", "btn small", false, false]];
  // Tool settings, build files and scripts, deletions and moves are always shown first, so
  // "don't ask again" is not offered on them.
  if (!ev.alwaysAsk) options.splice(1, 0, ["Apply, and don't ask again in this chat", "btn small", true, true]);
  setTimeout(() => row.querySelectorAll("button").forEach((b) => { b.disabled = false; }), 500);
  for (const [label, cls, allow, always] of options) {
    const b = document.createElement("button");
    b.type = "button"; b.className = cls; b.textContent = label;
    b.disabled = true; // a second click meant for the card before this one must not land here
    b.onclick = () => answer(allow, always);
    row.appendChild(b);
  }
  const note = document.createElement("div");
  note.className = "muted small";
  note.textContent = ev.change.kind === "delete" ? "The AI wants to delete this file from your project folder. Nothing is deleted until you apply it, and it can be undone."
    : ev.change.kind === "move" ? "The AI wants to move (or rename) this file in your project folder. Nothing is moved until you apply it."
    : ev.change.created ? "The AI wants to create this file in your project folder. Nothing is written until you apply it." : "The AI wants to change this file in your project folder. Nothing is written until you apply it.";
  box.append(note, changeCard(ev.change, null), row);
  el.appendChild(box);
  box.scrollIntoView({ block: "nearest" });
  // (The keyboard is not moved to it: Enter typed for something else must never apply a change.)
}

// Links open in the normal web browser, never inside the app (left or middle click).
const openLink = async (e) => {
  const a = e.target.closest("a[href]");
  if (!a) return;
  e.preventDefault();
  if (e.type === "auxclick" && e.button !== 1) return;
  const url = a.getAttribute("href");
  if (!/^https?:\/\//i.test(url)) return;
  // A link the AI wrote inside its answer could have been shaped by a web page (e.g. with
  // your conversation hidden in the address): show the full address and ask first.
  // Links in the list of searched/read pages, and links in the app itself, open directly.
  if (a.closest(".md") && !(await confirmBox(`Open this link in your browser?\n\n${url}`, "Open"))) return;
  call("open_url", { url });
};
document.addEventListener("click", openLink);
document.addEventListener("auxclick", openLink);

// Scrolling: the chat follows new text only while the reader is at the bottom ("stuck"). Anywhere
// else their place is kept, whatever arrives or re-renders (answers, images loading, switching
// notes), and a ↓ button takes them to the latest message.
const scroller = { stick: true };
const nearBottom = (box) => box.scrollHeight - box.scrollTop - box.clientHeight < 60;
let lastTop = 0; // where the view was at the last scroll, to tell the reader moving up from content growing
const toBottom = () => { const box = $("#messages"); box.scrollTop = box.scrollHeight; lastTop = box.scrollTop; };
// Content that grows after it is shown (streamed text, images decoding) keeps a stuck reader at the bottom.
const grow = new ResizeObserver(() => {
  if (scroller.stick) toBottom();
  else { const box = $("#messages"); $("#to-bottom").classList.toggle("hidden", box.scrollHeight - box.scrollTop - box.clientHeight <= 4); }
});
// Opening "Thought process" or a list of sources is the reader looking at that part: the view stays
// there instead of following to the bottom.
// (Not in the answer still being written: it keeps following.)
$("#messages").addEventListener("click", (e) => {
  const s = e.target.closest("summary");
  if (s && !s.closest(".msg")?.querySelector(".typing")) scroller.stick = false;
});
// Pictures arrive a moment after their message is shown. Their size on screen is remembered, so a
// message shown again takes its final height at once and the reader's place is kept. `id` says which
// picture and how it is shown (the same picture can appear large and as a small thumbnail).
const imgSizes = new Map();
function holdSize(img, id) {
  const s = imgSizes.get(id);
  if (s) { img.style.width = s[0] + "px"; img.style.height = s[1] + "px"; }
  img.addEventListener("load", () => {
    img.style.width = img.style.height = "";
    if (img.offsetWidth) imgSizes.set(id, [img.offsetWidth, img.offsetHeight]);
  });
}
// Only the reader moving up stops following: content growing (and the browser keeping the view steady
// while it does) also fires scroll events, which must not.
const gapBelow = (box) => box.scrollHeight - box.scrollTop - box.clientHeight;
$("#messages").addEventListener("scroll", () => {
  const box = $("#messages");
  const gap = gapBelow(box);
  // Moving up, even a little, stops following (also while an answer is arriving). Following starts
  // again at the very bottom, or when the reader scrolls down to near it.
  if (box.scrollTop < lastTop - 1 && gap > 4) scroller.stick = false;
  else if (gap <= 4 || (box.scrollTop > lastTop && gap < 60)) scroller.stick = true;
  lastTop = box.scrollTop;
  $("#to-bottom").classList.toggle("hidden", scroller.stick || gap <= 4);
}, { passive: true });
// The reader's own input says it first, before the next piece of an answer can pull the view back:
// the wheel or a swipe upwards, the keys that go up, or taking hold of the scroll bar.
const stopFollowing = () => {
  const box = $("#messages");
  if (box.scrollHeight <= box.clientHeight) return; // nothing to scroll
  scroller.stick = false;
  $("#to-bottom").classList.remove("hidden");
};
$("#messages").addEventListener("wheel", (e) => { if (e.deltaY < 0) stopFollowing(); }, { passive: true });
let touchY = null;
$("#messages").addEventListener("touchstart", (e) => { touchY = e.touches[0]?.clientY ?? null; }, { passive: true });
$("#messages").addEventListener("touchmove", (e) => {
  const y = e.touches[0]?.clientY;
  if (touchY !== null && y > touchY + 4) stopFollowing(); // finger moving down = view moving up
}, { passive: true });
$("#messages").addEventListener("keydown", (e) => { if (["ArrowUp", "PageUp", "Home"].includes(e.key)) stopFollowing(); });
$("#messages").addEventListener("pointerdown", (e) => { if (e.target === e.currentTarget && e.offsetX >= e.currentTarget.clientWidth) stopFollowing(); });
$("#to-bottom").onclick = () => {
  scroller.stick = true;
  $("#to-bottom").classList.add("hidden");
  $("#messages").scrollTo({ top: $("#messages").scrollHeight, behavior: "smooth" });
};
/// Shows a message element and keeps the reader's place as it changes size.
function watchSize(el) { grow.observe(el); }

/// `latest`: go to the newest message (another chat opened, or the user just sent something).
/// How full the chat is: the button beside the message box, the note above it from three quarters
/// on, and the panel that says where the context went and offers to make room.
const mk = (tag, cls, text) => { const e = document.createElement(tag); if (cls) e.className = cls; if (text != null) e.textContent = text; return e; };
const ctxK = (n) => (n < 10240 ? (n / 1024).toFixed(1) : Math.round(n / 1024)) + "K";
// While an answer is written the figure moves with it: the engine's count at the last step, plus
// the pieces written since (the engine sends the answer a token at a time).
const ctxUsed = () => (ui.ctxLive ? ui.ctxLive.base + ui.ctxLive.written : ui.ctx?.used || 0);
const ctxShare = () => (ui.ctx?.size ? Math.min(1, ctxUsed() / ui.ctx.size) : 0);
let ctxAsked = 0;
function renderCtxLine() {
  const asked = ++ctxAsked;
  const chatId = ui.chatId;
  invoke("context_report", { chatId }).then((r) => { if (asked === ctxAsked && chatId === ui.chatId) { ui.ctx = r; renderCtx(); } }).catch(() => { if (asked === ctxAsked) { ui.ctx = null; renderCtx(); } });
}

function renderCtx() {
  const share = ctxShare();
  const pct = Math.round(share * 100);
  const level = share >= 0.9 ? 2 : share >= 0.75 ? 1 : 0;
  const btn = $("#ctx-btn");
  // (Shown once there is something to measure against: the AI has run, and the chat exists.)
  const shown = !!ui.ctx?.size && !!ui.chatId && !!ui.chat && (ui.chat.messages.length > 0 || !!ui.chat.summary);
  btn.classList.toggle("hidden", !shown);
  btn.classList.toggle("warn", level === 1);
  btn.classList.toggle("full", level === 2);
  btn.style.setProperty("--p", pct);
  btn.querySelector(".pct").textContent = pct + "%";
  const about = !shown ? ""
    : ui.ctxLive ? `The AI has ${pct}% of what it can keep in view in use right now (${ctxK(ctxUsed())} of ${ctxK(ui.ctx.size)} tokens), with what it reads and thinks while answering. That part is not kept, so the figure can drop when the answer ends.`
    : `This chat uses ${pct}% of what the AI can keep in view (${ctxK(ui.ctx.used)} of ${ctxK(ui.ctx.size)} tokens). Click to see where it went and how to make room.`;
  btn.title = about;
  btn.setAttribute("aria-label", about);
  ctxFigures(); // the panel, when it is open, moves with it

  const line = $("#ctx-line");
  const live = !!ui.ctxLive;
  const hide = !shown || level === 0 || (ui.ctxSeen[ui.chatId] || 0) >= level;
  // (Drawn again only when what it says changes: its buttons must stay still under the pointer.)
  const key = hide ? "" : `${ui.chatId}|${level}|${pct}|${live}`;
  if (line.dataset.key === key) return;
  line.dataset.key = key;
  line.classList.toggle("hidden", hide);
  line.classList.toggle("ctx-full", level === 2);
  line.replaceChildren();
  if (hide) return;
  const text = mk("div", "text");
  const acts = mk("div", "acts");
  const how = mk("button", "btn small", "How does this work?");
  how.type = "button";
  how.onclick = showCtxGuide;
  const later = mk("button", "btn small", "Not now");
  later.type = "button";
  later.title = level === 2 ? "Hide this note" : "Hide this note (it returns when the chat is almost full)";
  later.onclick = () => { ui.ctxSeen[ui.chatId] = level; renderCtx(); };
  if (live) {
    // While the answer is written: what is happening, and what can be done right now.
    text.append(mk("b", "", level === 2 ? `Almost full (${pct}%) while the AI writes. ` : `${pct}% full while the AI writes. `), level === 2
      ? "The AI can only keep a fixed amount in view, and this answer is about to reach it: it would stop there, unfinished. You can press Stop now and make room (continue in a new chat, or compact this one), then ask again."
      : "The AI can only keep a fixed amount in view (its context), and this answer is filling it. If it fills up, the answer stops there. When the answer ends you can continue in a new chat or compact this one.");
    acts.append(how, later);
  } else {
    text.append(mk("b", "", level === 2 ? `This chat is almost full (${pct}%). ` : `This chat is ${pct}% full. `), level === 2
      ? "The AI can only keep a fixed amount of a chat in view, and this one has nearly used it up. Soon it will not be able to answer here. Make room now, so nothing is lost:"
      : "The AI can only keep a fixed amount of a chat in view (its context), and everything in the chat counts: your messages, its answers, attached files. When it is full the AI can't answer here any more. You can move on without losing the thread:");
    const go = mk("button", "btn small primary", "Continue in a new chat");
    go.type = "button";
    go.title = "The AI writes a summary of this chat and a new chat starts from it. This chat stays as it is.";
    go.onclick = () => openCtx("new");
    const compact = mk("button", "btn small", "Compact this chat");
    compact.type = "button";
    compact.title = "A summary takes the place of the older messages for the AI. You still see all of them.";
    compact.onclick = () => openCtx("compact");
    acts.append(go, compact, how, later);
  }
  line.append(text, acts);
}

/// The panel's figures: the bar, the totals and where the context went. Drawn again as an answer
/// is written, with a line for what that answer has in view so far.
function ctxFigures() {
  const box = $("#ctx-figures");
  if (!box || $("#ctx-modal").classList.contains("hidden") || !ui.ctx?.size) return;
  const r = ui.ctx;
  const used = Math.min(r.size, ctxUsed());
  const share = ctxShare();
  const pct = Math.round(share * 100);
  const bar = mk("div", "ctx-bar" + (share >= 0.9 ? " full" : share >= 0.75 ? " warn" : ""));
  const fill = document.createElement("i");
  fill.style.width = Math.max(1, pct) + "%";
  bar.append(fill);
  const free = Math.max(0, r.size - used);
  const nums = mk("div", "ctx-nums");
  nums.append(mk("b", "", `${pct}% used`), ` · ${ctxK(used)} of ${ctxK(r.size)} tokens · ${ctxK(free)} free` + (ui.ctxLive ? " (the AI is writing)" : r.measured ? "" : " (estimated: the AI has not answered here since)"));
  const parts = mk("div", "ctx-parts");
  const row = (what, tokens) => parts.append(mk("span", "", what), mk("span", "", ctxK(tokens)), mk("span", "", Math.round((tokens / r.size) * 100) + "%"));
  for (const p of r.parts) row(p.what, p.tokens);
  if (ui.ctxLive) row("This answer so far, with what the AI reads and thinks for it", Math.max(0, used - Math.min(r.size, r.used)));
  row("Free", free);
  box.replaceChildren(bar, nums, mk("h4", "", "Where it went"), parts);
}

/// The panel. `start`: "new" or "compact" begins that at once (the user chose it on the note).
function openCtx(start) {
  if (!ui.ctx?.size || !ui.chatId) return;
  const body = $("#ctx-body");
  const r = ui.ctx;
  body.replaceChildren();
  const figures = mk("div", "");
  figures.id = "ctx-figures";
  body.append(figures);
  body.append(mk("p", "muted small", "The split is an estimate. Web pages and project files the AI reads while answering also use room, but only during that answer; its thinking is not kept either."));

  body.append(mk("h4", "", "Make room"));
  const ready = ui.status.phase === "ready";
  const way = (title, what, steps, label, kind, primary) => {
    const box = mk("div", "ctx-way");
    box.append(mk("b", "", title), mk("span", "", what));
    const ol = document.createElement("ol");
    for (const step of steps) ol.append(mk("li", "", step));
    const b = mk("button", "btn small" + (primary ? " primary" : ""), label);
    b.type = "button";
    b.dataset.kind = kind;
    b.onclick = () => makeRoom(kind);
    const row = mk("div", "ctx-go");
    row.append(b);
    box.append(ol, row);
    return box;
  };
  body.append(
    way("Continue in a new chat", "Best when the chat is long or moves to a new part of the work.", [
      "The AI writes a summary of this chat: what you want, what was decided, what is still open.",
      "A new chat opens that starts from that summary. This chat stays as it is, and you can come back to it.",
      "Attached files are not carried over: attach again the ones you still need.",
    ], "Continue in a new chat", "new", true),
    way("Compact this chat", "Best to keep working here.", [
      "The AI writes a summary of the earlier messages.",
      "From then on it is sent the summary in their place, and the last question and answer as they are.",
      "You still see every message. Details of older messages that the summary leaves out are no longer known to the AI.",
    ], "Compact this chat", "compact", false),
  );
  if (!ready) body.append(mk("p", "muted small", "The AI is not running: start it first (the button at the top), since it writes the summary."));
  else if (!r.canCompact) body.append(mk("p", "muted small", "This chat has no new messages to compact yet."));
  const more = mk("p", "muted small", "A third way: a larger context size in Settings (it uses more memory, and applies the next time the AI starts). ");
  const guide = mk("button", "link-btn", "How the context works");
  guide.type = "button";
  guide.onclick = () => { closeCtx(); showCtxGuide(); };
  more.append(guide);
  const failed = mk("p", "ctx-failed hidden");
  failed.id = "ctx-failed";
  body.append(more, failed);
  $("#ctx-modal").classList.remove("hidden");
  ctxFigures();
  ctxButtons();
  $("#ctx-close").focus();
  if (start && !body.querySelector(`.ctx-way button[data-kind="${start}"]`).disabled) makeRoom(start);
}

/// Whether the panel's two buttons can be used right now (also when an answer ends while it is open).
function ctxButtons() {
  const off = ui.status.phase !== "ready" || ui.generating || !ui.ctx;
  document.querySelectorAll("#ctx-body .ctx-way button").forEach((b) => { b.disabled = off || !(b.dataset.kind === "new" ? ui.ctx.canContinue : ui.ctx.canCompact); });
}

const closeCtx = () => $("#ctx-modal").classList.add("hidden");
/// The Guide's part about the context.
function showCtxGuide() {
  switchView("help");
  $("#guide-context").scrollIntoView({ block: "start" });
}
$("#ctx-btn").onclick = () => openCtx();
$("#ctx-close").onclick = closeCtx;
$("#ctx-modal").addEventListener("click", (e) => { if (e.target === e.currentTarget) closeCtx(); });
$("#ctx-modal").addEventListener("keydown", (e) => { if (e.key === "Escape") closeCtx(); });

/// Has the AI write the summary, then compacts the chat or opens the new one. What it writes is
/// not shown on the way: a spinner beside the button, and then the chat itself.
async function makeRoom(kind) {
  if (ui.generating || !ui.chatId) return;
  const chatId = ui.chatId;
  const failed = $("#ctx-failed");
  failed.classList.add("hidden");
  const row = document.querySelector(`#ctx-body .ctx-way button[data-kind="${kind}"]`).parentElement;
  const busy = mk("span", "ctx-busy");
  const stop = mk("button", "link-btn", "Stop");
  stop.type = "button";
  stop.onclick = () => invoke("stop_generation");
  busy.append(mk("span", "spinner"), mk("span", "", kind === "new" ? "Preparing the new chat… this can take up to a minute." : "Compacting… this can take up to a minute."), stop);
  row.append(busy);
  const channel = new Channel();
  channel.onmessage = () => {};
  setGenerating(true);
  try {
    const id = await invoke("make_room", { chatId, newChat: kind === "new", onEvent: channel });
    setGenerating(false);
    closeCtx();
    delete ui.ctxSeen[chatId];
    await loadChats();
    // (Another chat opened meanwhile stays open; the new or compacted one is in the list.)
    if (ui.chatId === chatId) await showChat(id);
    else toast(kind === "new" ? "The new chat that continues the earlier one is in the list." : "The chat was compacted.");
  } catch (err) {
    setGenerating(false);
    const why = String(err);
    const said = why === "stopped" ? "Stopped: nothing was changed." : "The summary could not be written: " + why;
    failed.textContent = said;
    failed.classList.remove("hidden");
    // (The panel was closed meanwhile: said where it is seen.)
    if ($("#ctx-modal").classList.contains("hidden") && why !== "stopped") hint(said, true);
  } finally {
    busy.remove();
  }
}

/// Where a summary stands for the messages before it: said in the chat, with the summary to read.
function summaryCard(summary) {
  const card = mk("div", "summary-card");
  card.append(summary.from
    ? `This chat continues “${summary.from}”. The AI starts from a summary of that chat, not from its messages.`
    : "The AI no longer sees the messages above as they are: it works from a summary of them (this chat was compacted). You still see them all.");
  const details = document.createElement("details");
  details.append(mk("summary", "", "Show the summary the AI was given"), mk("div", "sum-text", summary.text));
  card.append(details);
  return card;
}

function renderMessages(latest = false) {
  renderCtxLine();
  const box = $("#messages");
  if (latest) scroller.stick = true;
  const keep = box.scrollTop;
  grow.disconnect();
  grow.observe(box); // the chat area itself changing size (window, message box) keeps the place too
  box.innerHTML = "";
  if (!ui.chat || (!ui.chat.messages.length && !ui.chat.summary)) {
    box.innerHTML = `<div class="welcome-chat"><div><div class="logo big"></div><h2>How can I help?</h2>
      <p>Everything you write stays on this PC.</p></div></div>`;
    $("#to-bottom").classList.add("hidden");
    return;
  }
  const summary = ui.chat.summary;
  ui.chat.messages.forEach((m, i) => {
    if (summary && i === summary.upto) box.appendChild(summaryCard(summary));
    const el = messageEl({ ...m, chatId: ui.chatId });
    box.appendChild(el);
    watchSize(el);
  });
  if (summary && summary.upto >= ui.chat.messages.length) box.appendChild(summaryCard(summary));
  if (scroller.stick) toBottom(); else box.scrollTop = keep;
  $("#to-bottom").classList.toggle("hidden", scroller.stick);
}

// Composer
const input = $("#input");
const autosize = () => { input.style.height = "auto"; input.style.height = Math.min(input.scrollHeight, 220) + "px"; };
input.addEventListener("input", autosize);
input.addEventListener("keydown", (e) => {
  if (e.key !== "Enter" || e.shiftKey) return;
  e.preventDefault();
  // While an answer or image is being made, only the Stop button stops it: Enter (pressed by habit while
  // writing the next message) does nothing.
  if (!ui.generating) $("#composer").requestSubmit();
});

$("#composer").onsubmit = async (e) => {
  e.preventDefault();
  if (ui.generating) { invoke("stop_generation"); return; }
  if (ui.asking) return; // the switch question is open
  // A page choice being saved is part of what is sent; if it was refused, nothing is sent.
  if (ui.pagesSaving) {
    const saved = await ui.pagesSaving;
    ui.pagesSaving = null;
    if (!saved || ui.generating || ui.asking) return;
  }
  const text = input.value.trim();
  const files = [...ui.pending];
  if (ui.reading) { hint("Wait a moment: an attached file is still being read."); return; }
  if (ui.imageMode) { if (text) createImage(text); return; }
  if ((!text && !files.length) || ui.status.phase !== "ready") return;
  // Model roles: another model is set for this message, but the loaded one could answer too. Ask.
  const askedIn = ui.chatId;
  ui.asking = true;
  // The question is about this message: it can't be changed until it is answered.
  const locked = [$(".composer-tools"), $("#pending"), $("#coding-line")];
  input.readOnly = true;
  locked.forEach((el) => { el.inert = true; });
  let keepLoaded;
  try { keepLoaded = await askSwitch(files); }
  finally {
    ui.asking = false;
    input.readOnly = false;
    locked.forEach((el) => { el.inert = false; });
  }
  // Dismissed, or another chat was opened meanwhile: nothing is sent (the message stays in the box).
  if (keepLoaded === null || ui.chatId !== askedIn) return;
  // A file pasted or dropped while the question was open isn't part of what was asked about.
  if (ui.reading) { hint("Wait a moment: an attached file is still being read."); return; }
  if (ui.pending.length !== files.length || ui.pending.some((a, i) => a !== files[i])) {
    hint("The attached files changed. Send the message again.");
    return;
  }
  input.value = "";
  autosize();
  ui.pending = [];
  renderPending();

  if (!ui.chat) ui.chat = { id: null, title: "", messages: [] };
  const sentMsg = { role: "user", content: text, attachments: files };
  ui.chat.messages.push(sentMsg);
  renderMessages(true);
  let started = false;

  // Live assistant message
  const box = $("#messages");
  const live = { role: "assistant", content: "", reasoning: "", tools: [] };
  const el = messageEl(live);
  el.querySelector(".bubble").classList.add("typing");
  box.appendChild(el);
  watchSize(el);
  if (scroller.stick) toBottom();

  let frame = null;
  const paint = () => {
    frame = null;
    const fresh = messageEl(live);
    if (live.reasoning && !live.content) fresh.querySelector("details")?.setAttribute("open", "");
    fresh.querySelector(".bubble").classList.add("typing");
    const asking = el.querySelector(".ask"); // a question that is waiting stays where it is
    el.replaceChildren(...fresh.childNodes);
    if (asking) el.appendChild(asking);
    if (scroller.stick) toBottom();
    renderCtx(); // the meter moves with the answer
  };

  const channel = new Channel();
  channel.onmessage = (ev) => {
    if (ev.kind === "started") {
      started = true;
      if (ui.chatId !== ev.chatId) { ui.chatId = ev.chatId; loadChats(); }
    } else if (ev.kind === "token") { live.content += ev.text; if (ui.ctxLive) ui.ctxLive.written += 1; }
    else if (ev.kind === "reasoning") { live.reasoning += ev.text; if (ui.ctxLive) ui.ctxLive.written += 1; }
    else if (ev.kind === "context") {
      if (ui.ctxLive) { ui.ctxLive.base = ev.used; ui.ctxLive.written = 0; renderCtx(); }
      return;
    } else if (ev.kind === "unsaid") live.content = live.content.slice(0, Math.max(0, live.content.length - ev.units));
    else if (ev.kind === "aside") {
      // Written before looking at the project: not part of the answer.
      live.reasoning += (live.reasoning ? "\n\n" : "") + live.content.trim();
      live.content = "";
    } else if (ev.kind === "tool") {
      const t = { ...ev.tool, running: ev.running };
      const i = live.tools.findIndex((x) => x.running && x.kind === t.kind && x.input === t.input);
      if (i >= 0) live.tools[i] = t; else live.tools.push(t);
    } else if (ev.kind === "ask") {
      askSearch(el, ev);
      return;
    } else if (ev.kind === "askChange") {
      askChange(el, ev);
      return;
    } else if (ev.kind === "askCommand") {
      askCommand(el, ev);
      return;
    } else if (ev.kind === "changed") {
      ui.changes[ev.change.id] = ev.change;
    } else if (ev.kind === "switching") {
      // Another model is loading for this chat (model roles); replaced by the answer when it starts.
      const note = document.createElement("span");
      note.className = "switching";
      note.textContent = `Loading ${ev.model} ${ev.reason}… This can take up to a minute.`;
      el.querySelector(".bubble").replaceChildren(note);
      return;
    } else if (ev.kind === "error") {
      el.className = "msg assistant error";
      el.querySelector(".bubble").textContent = ev.message;
      return;
    }
    if (!frame) frame = requestAnimationFrame(paint);
  };

  ui.ctxLive = { base: (ui.ctx?.used || 0) + Math.round((text.length * 2) / 7), written: 0 };
  setGenerating(true);
  try {
    const id = await invoke("send_message", { chatId: ui.chatId, text, attachments: files.map((f) => f.id), coding: ui.coding, keepLoaded, onEvent: channel });
    if (!askedIn) {
      // A new chat got its id: the switch answer given for it still applies.
      for (const k of Object.keys(ui.keepModel)) if (k.startsWith("new|")) { ui.keepModel[id + k.slice(3)] = ui.keepModel[k]; delete ui.keepModel[k]; }
    }
    ui.chatId = id;
    ui.chat = await invoke("get_chat", { id });
    ui.project = projectOf(ui.chat);
    await loadChanges(id);
    renderCodingLine();
    renderMessages();
  } catch (err) {
    hint(String(err), true);
    // No room for an answer: the panel that makes room opens with it.
    if (!started && String(err).startsWith("This chat is full")) openCtx();
    if (!started) {
      // Refused before anything was saved (e.g. an image for a model that can't see): give the
      // message and its attachments back, so nothing is lost.
      ui.chat.messages = ui.chat.messages.filter((m) => m !== sentMsg);
      if (!ui.chat.messages.length && !ui.chatId) ui.chat = null;
      renderMessages();
      input.value = text;
      autosize();
      // (in front of anything attached meanwhile)
      ui.pending = [...files, ...ui.pending.filter((p) => !files.some((f) => f.id === p.id))];
      renderPending();
    } else if (ui.chatId) {
      // The message was saved and the failure is recorded in the chat: show the chat as it is saved.
      // If it is gone (deleted while it was being answered), go to a new chat.
      try { ui.chat = await invoke("get_chat", { id: ui.chatId }); renderMessages(); } catch { await showChat(null); hint(String(err), true); }
    }
  } finally {
    ui.ctxLive = null;
    renderCtxLine(); // back to the chat's own figure
    setGenerating(false);
    loadChats();
  }
};

/// Model roles: when the loaded model could answer but another one is set for this kind of message,
/// asks whether to switch (loading takes a moment). The answer is remembered for this chat. Returns
/// true to keep the loaded model, false to switch (or when there is nothing to ask), null if the
/// question was dismissed.
async function askSwitch(files) {
  const chat = ui.chatId;
  let offer = null;
  try { offer = await invoke("switch_offer", { chatId: chat, attachments: files.map((f) => f.id), coding: ui.coding }); }
  catch { return false; }
  if (ui.chatId !== chat) return null; // another chat was opened meanwhile
  if (!offer) return false;
  const key = `${chat || "new"}|${offer.loaded}|${offer.wanted}`;
  if (key in ui.keepModel) return ui.keepModel[key];
  const keep = await new Promise((resolve) => {
    const bar = $("#switch-ask");
    bar.querySelector(".text").textContent =
      `${offer.loaded} is loaded and can answer this. ${offer.wanted} is set ${offer.reason.replace(/^\(|\)$/g, "").replace(/^the /, "as the ")} and may answer better, but loading it takes a few seconds to a minute.`;
    $("#switch-yes").textContent = `Switch to ${offer.wanted}`;
    $("#switch-no").textContent = `Keep ${offer.loaded}`;
    bar.classList.remove("hidden");
    // The message box is locked while this is open: the keyboard goes to the question, and back after.
    $("#switch-yes").focus();
    const done = (v) => { bar.classList.add("hidden"); setTimeout(() => input.focus(), 0); $("#switch-yes").onclick = $("#switch-no").onclick = $("#switch-close").onclick = null; ui.closeSwitch = null; resolve(v); };
    ui.closeSwitch = () => done(null);
    $("#switch-yes").onclick = () => done(false);
    $("#switch-no").onclick = () => done(true);
    $("#switch-close").onclick = () => done(null);
  });
  if (keep !== null) ui.keepModel[key] = keep;
  return keep;
}

// ------------------------------------------------------------------ creating images

function renderImageToggle() {
  const b = $("#image-toggle");
  b.classList.toggle("on", ui.imageMode);
  b.setAttribute("aria-pressed", ui.imageMode);
  b.title = ui.imageMode
    ? "Creating an image: your message is the description of the picture. To edit a picture instead, attach it or use ✏️ Edit on one in the chat. Click to go back to chatting."
    : "Create or edit an image: your message is the description of the picture (or of the change). Click to turn on.";
  const editing = ui.editSource || ui.pending.some((a) => a.kind === "image");
  // An edit keeps the shape of the picture being changed, so there is no shape to choose.
  $("#image-shape").classList.toggle("hidden", !ui.imageMode || !!editing);
  $("#input").placeholder = ui.imageMode && editing
    ? "Describe the change, e.g. “make the sky a sunset”, “remove the person on the left”…"
    : ui.imageMode
    ? "Describe the image to create, e.g. “a lighthouse at dusk, watercolour”…"
    : "Ask Locruss…  (Enter to send, Shift+Enter for a new line)";
  renderLock();
}

/// The image engine and an image model are set up (otherwise says what to do).
function imageReady() {
  const s = ui.overview?.settings;
  if (s && (!s.imageEngine || !s.imageModel)) {
    hint("To create or edit images, first install the image engine (Setup → “AI engines”) and an image model (Setup → “Models”).", true);
    return false;
  }
  return true;
}

$("#image-toggle").onclick = async () => {
  if (ui.generating) return;
  const s = ui.overview?.settings;
  if (!ui.imageMode && !imageReady()) return;
  ui.imageMode = !ui.imageMode;
  if (!ui.imageMode) ui.editSource = null;
  renderPending(); // the picture that will change shows its "Area" button only while this is on
  renderImageToggle();
  const chosen = ui.imageMode && ui.overview.imageModels.find((m) => m.model.id === s.imageModel);
  if (chosen && !comfortable(chosen.fit))
    hint(`${chosen.model.name} needs about ${chosen.needGb} GB while it works, which is a lot for this PC (${chosen.fitNote}). Locruss checks the free memory before each image, and may make it smaller or refuse.`, chosen.fit === "tooBig");
  // Back to chatting: load the chat model again if it was unloaded for an image.
  if (!ui.imageMode && ui.status.phase === "stopped" && s?.model) invoke("start_engine").catch(() => {});
  $("#input").focus();
};

async function createImage(text) {
  // Editing: the picture to change (attached now, or chosen with "Edit"), and up to two more
  // attached pictures to take things from.
  const files = ui.pending;
  const edit = ui.editSource;
  if (files.some((f) => f.kind !== "image") || files.length + (edit ? 1 : 0) > 3) {
    hint("With 🎨 Image, attach the picture to change and at most two more pictures to use (3 in all). Other files can't be used.", true);
    return;
  }
  const source = edit ? null : files[0] || null;
  const more = edit ? files : files.slice(1);
  const painted = ui.painted && ui.painted.of === (edit || source)?.id ? ui.painted : null;
  if ((source || edit) && !canEditNow()) return;
  input.value = "";
  autosize();
  ui.pending = [];
  ui.editSource = null;
  ui.painted = null;
  renderPending();
  if (!ui.chat) ui.chat = { id: null, title: "", messages: [] };
  const shown = [...(edit ? [{ id: edit.id, name: edit.name, kind: "image", thumb: edit.thumb }] : []), ...files];
  const sentMsg = { role: "user", content: text, attachments: shown };
  ui.chat.messages.push(sentMsg);
  renderMessages(true);
  let started = false;
  const box = $("#messages");
  const el = messageEl({ role: "assistant", content: "" });
  const bubble = el.querySelector(".bubble");
  const show = (label, fraction) => {
    const wrap = document.createElement("div");
    wrap.className = "image-progress";
    const t = document.createElement("div");
    t.className = "switching";
    t.textContent = label;
    const track = document.createElement("div");
    track.className = "track";
    const fill = document.createElement("div");
    fill.className = "fill" + (fraction == null ? " indeterminate" : "");
    if (fraction != null) fill.style.width = `${Math.round(fraction * 100)}%`;
    track.appendChild(fill);
    wrap.append(t, track);
    bubble.replaceChildren(wrap);
  };
  show("Starting…", null);
  box.appendChild(el);
  watchSize(el);
  if (scroller.stick) toBottom();
  const channel = new Channel();
  channel.onmessage = (ev) => {
    if (ev.kind === "started") {
      started = true;
      if (ui.chatId !== ev.chatId) { ui.chatId = ev.chatId; loadChats(); }
    } else if (ev.kind === "progress") show(ev.text, ev.fraction);
    else if (ev.kind === "error") { el.className = "msg assistant error"; bubble.textContent = ev.message; }
  };
  setGenerating(true);
  // Shown in the top bar while the image is made (the model that does it, as the backend chooses it).
  const maker = source || edit ? ui.overview?.editingModel : ui.overview?.settings.imageModel;
  ui.imageBusy = { name: ui.overview?.imageModels.find((x) => x.model.id === maker)?.model.name || "The image model", editing: !!(source || edit) };
  renderStatus();
  try {
    const id = await invoke("create_image", {
      chatId: ui.chatId, prompt: text, shape: $("#image-shape").value,
      source: source ? source.id : null, editImage: edit ? edit.id : null, more: more.map((m) => m.id),
      painted: painted ? { w: painted.w, h: painted.h, cells: painted.cells } : null, onEvent: channel,
    });
    ui.chatId = id;
    ui.chat = await invoke("get_chat", { id });
    ui.project = projectOf(ui.chat);
    await loadChanges(id);
    renderCodingLine();
    renderMessages();
  } catch (err) {
    hint(String(err), true);
    if (!started) {
      ui.chat.messages = ui.chat.messages.filter((m) => m !== sentMsg);
      if (!ui.chat.messages.length && !ui.chatId) ui.chat = null;
      renderMessages();
      input.value = text;
      autosize();
      // Give the picture back, so nothing is lost.
      // (in front of anything attached while the image was being prepared)
      ui.pending = [...files, ...ui.pending.filter((p) => !files.some((f) => f.id === p.id))];
      ui.editSource = edit;
      ui.painted = painted;
      renderPending();
    } else if (ui.chatId) {
      // The chat now holds Locruss's answer saying it couldn't make the image.
      ui.chat = await invoke("get_chat", { id: ui.chatId }).catch(() => ui.chat);
      renderMessages();
    }
  } finally {
    ui.imageBusy = null;
    renderStatus();
    setGenerating(false);
    loadChats();
  }
}

/// An image model that can edit is set up (Setup → "Models for each task" → "Editing images").
function canEditNow() {
  const s = ui.overview?.settings;
  if (!s || ui.overview.editingModel) return true;
  const name = ui.overview.imageModels.find((x) => x.model.id === s.imageModel)?.model.name || "The image model";
  hint(`${name} can only create images, not edit them. In Setup → “Models”, download an image model that can edit (filter “Editing images”).`, true);
  return false;
}

// ------------------------------------------------------------------ coding chats

function renderCodeToggle() {
  const b = $("#code-toggle");
  b.classList.toggle("on", ui.coding);
  b.setAttribute("aria-pressed", ui.coding);
  b.title = `Coding chat: answered by a coding model, and you can add a project folder for the AI to read. Click to turn ${ui.coding ? "off" : "on"} for this chat.`;
  renderCodingLine();
}

// The line above the message box while a chat is a coding chat: which model answers, and the project
// folder. It is its own row, so tips, errors and attached files (the rows above it) never cover it.
function renderCodingLine() {
  const line = $("#coding-line");
  line.classList.toggle("hidden", !ui.coding);
  if (!ui.coding) { line.replaceChildren(); return; }
  const el = (tag, cls, text) => { const e = document.createElement(tag); if (cls) e.className = cls; e.textContent = text; return e; };
  const sep = () => el("span", "sep", "·");
  const link = (text, title, run) => { const x = el("button", "", text); x.type = "button"; x.title = title; x.onclick = run; return x; };
  const ov = ui.overview;
  const coder = ov?.codingAnswerer && ov.models.find((m) => m.model.id === ov.codingAnswerer)?.model.name;
  const parts = [el("span", "", "</> Coding chat"), sep()];
  const p = ui.project;
  if (coder || p) {
    parts.push(el("span", "who", coder || "no coding model installed"));
    parts.push(sep());
    if (p) {
      const f = el("span", "proj", `📁 ${p.name}`);
      f.title = `${p.folder}\nIn this chat the AI can list, read and search the files in this folder, and propose changes to them: you see each change and decide whether it is applied. It can also propose a command to run there (tests, a build): you see each command and decide whether it runs. Web search is not used.`;
      const x = link("✕", "Remove the folder from this chat (the folder itself is not touched)", removeProject);
      x.classList.add("proj-x");
      x.setAttribute("aria-label", "Remove the project folder from this chat");
      parts.push(f, x);
      if (ui.chatId) {
        // Automatic approval: this chat only, and off again when Locruss is closed.
        const chatId = ui.chatId, on = !!ui.autoChanges;
        const auto = link(on ? "Changes: applied automatically" : "Changes: ask me first",
          on ? "The AI's changes to files in this folder are applied at once and shown with Undo. Click to be asked before each change again."
             : "You see every change the AI proposes and decide whether it is applied. Click to have changes applied at once in this chat (each still shown with Undo); off again when Locruss is closed.",
          async () => { try {
            if (!on && !(await confirmBox("Apply the AI's changes without asking, in this chat?\n\nEvery change to a file in the project folder is then written at once and shown with Undo. Text inside the project's files can mislead the AI, so use this only for a project you trust. It is off again when Locruss is closed.", "Apply without asking"))) return;
            await invoke("set_auto_changes", { chatId, on: !on }); if (ui.chatId === chatId) { ui.autoChanges = !on; renderCodingLine(); } } catch (e) { hint(String(e), true); } });
        auto.setAttribute("aria-pressed", String(on));
        if (on) auto.classList.add("auto-on");
        parts.push(sep(), auto);
      }
      if (!coder) parts.push(sep(), link("Get a coding model", "A project folder needs a coding model. Opens Setup.", () => switchView("setup")));
    } else {
      parts.push(link("📁 Add project folder", "Let the AI read the files of one project of yours in this chat, and propose changes to them and commands to run there, which you approve one by one.", addProject));
    }
  } else {
    parts.push(el("span", "who", "answered by your chat model"));
    parts.push(sep());
    parts.push(link("Get a coding model", "Coding models answer code questions better, and one is needed to add a project folder. Opens Setup.", () => switchView("setup")));
  }
  line.replaceChildren(...parts);
}

$("#code-toggle").onclick = async () => {
  if (ui.generating) return;
  // Turning coding off also takes the project folder off the chat.
  if (ui.coding && ui.project && !(await removeProject())) return;
  ui.coding = !ui.coding;
  renderCodeToggle();
  if (ui.chatId) {
    try { await call("set_chat_coding", { id: ui.chatId, coding: ui.coding }); ui.chat.coding = ui.coding; if (!ui.coding) ui.autoChanges = false; } catch { /* shown */ }
  }
  $("#input").focus();
};

// ------------------------------------------------------------------ project folder of a coding chat

function projectOf(chat) {
  const folder = chat?.project;
  return folder ? { folder, name: folder.split(/[\\/]/).filter(Boolean).pop() || folder } : null;
}

async function addProject() {
  if (ui.generating) return;
  const askedIn = ui.chatId;
  try {
    const picked = await invoke("pick_project", { chatId: askedIn });
    if (ui.chatId !== askedIn) {
      // Another chat was opened while the folder was being chosen: it is not this chat's folder.
      if (picked && !askedIn) invoke("clear_project", { chatId: null }).catch(() => {});
      return;
    }
    if (picked) {
      ui.autoChanges = false; // asked again for a new folder
      ui.project = picked;
      if (ui.chat) { ui.chat.project = picked.folder; ui.chat.coding = true; }
      hint(`The AI can now read the files in “${picked.name}” in this chat, and propose changes and commands, which you approve. Web search is not used here.`);
    }
  } catch (err) {
    hint(String(err), true);
  }
  renderCodingLine();
  $("#input").focus();
}

// Returns whether the folder is off the chat.
async function removeProject(quiet = false) {
  if (ui.generating) return false;
  try {
    await invoke("clear_project", { chatId: ui.chatId });
    ui.project = null;
    if (ui.chat) delete ui.chat.project;
    const read = (ui.chat?.messages || []).some((m) => (m.tools || []).some((t) => ["list", "file", "find", "change", "run"].includes(t.kind)));
    ui.autoChanges = false; // it was given for that folder
    const note = read ? " Web search stays off in this chat, because it has read your files." : "";
    hint(`Project folder removed from this chat. The folder itself was not touched.${note}`);
  } catch (err) {
    hint(String(err), true);
    return false;
  }
  renderCodingLine();
  if (quiet !== true) $("#input").focus();
  return true;
}

$("#composer-hint .icon-btn").onclick = clearHint;

// ------------------------------------------------------------------ web search

function renderWebToggle() {
  const on = !!ui.overview?.settings.webSearch;
  const b = $("#web-toggle");
  b.classList.toggle("on", on);
  b.setAttribute("aria-pressed", on);
  b.title = on
    ? "Web search is ON: the AI may search the internet. Only the search words and pages it opens leave this PC. Click to turn off."
    : "Web search is off: the AI only uses what it already knows. Click to let it search the internet.";
}

$("#web-toggle").onclick = async () => {
  const on = !ui.overview.settings.webSearch;
  await call("set_web_search", { enabled: on });
  ui.overview.settings.webSearch = on;
  renderWebToggle();
  hint(on ? "Web search on: the AI can look things up online." : "Web search off: nothing leaves this PC.");
  $("#input").focus();
};

function showProviderFields() {
  const p = $("#search-provider").value;
  document.querySelectorAll(".provider-field").forEach((el) => el.classList.toggle("hidden", el.dataset.provider !== p));
}
$("#search-provider").onchange = showProviderFields;

const saveSearch = () => call("save_search_settings", {
  provider: $("#search-provider").value,
  braveApiKey: $("#brave-key").value,
  searxngUrl: $("#searxng-url").value,
});
$("#search-save").onclick = async () => { await saveSearch(); await refresh(); toast("Search settings saved."); };
$("#search-test").onclick = async () => {
  const out = $("#search-test-result");
  out.textContent = "Searching…";
  try {
    await saveSearch();
    const [n, via] = await invoke("test_search");
    out.textContent = n ? `✓ Works (${n} results via ${via}).` : `${via} returned no results.`;
  } catch (e) {
    out.textContent = "✗ " + e;
  }
  refresh();
};

/// The model wants to search the web: shows the exact search and waits for the user's answer.
/// Nothing has been sent at this point.
function askSearch(el, ev) {
  el.querySelector(".ask")?.remove();
  const box = document.createElement("div");
  box.className = "ask";
  const text = document.createElement("div");
  text.innerHTML = `🌐 Search the web for <b></b>?<span class="muted small"> This search is sent to your search provider; nothing else from the chat is.</span>`;
  text.querySelector("b").textContent = `“${ev.query}”`;
  const row = document.createElement("div");
  row.className = "ask-actions";
  const answer = (allow, always) => { box.remove(); invoke("answer_search", { id: ev.id, allow, always }).catch(() => {}); };
  for (const [label, cls, allow, always] of [["Search", "btn small primary", true, false], ["Search, and don't ask again in this chat", "btn small", true, true], ["Don't search", "btn small", false, false]]) {
    const b = document.createElement("button");
    b.type = "button"; b.className = cls; b.textContent = label;
    b.disabled = true; // a second click meant for the question before this one must not land here
    b.onclick = () => answer(allow, always);
    row.appendChild(b);
  }
  setTimeout(() => row.querySelectorAll("button").forEach((b) => { b.disabled = false; }), 500);
  box.append(text, row);
  el.appendChild(box);
  box.scrollIntoView({ block: "nearest" });
  // (The keyboard is not moved to it: Enter typed for something else must never approve a search.)
}

function setGenerating(on) {
  ui.generating = on;
  if (!on) document.querySelectorAll("#messages .ask").forEach((a) => a.remove()); // an unanswered question ends with the answer
  if (on) clearHint(); // a tip or error about the previous attempt
  $("#send").textContent = on ? "Stop" : "Send";
  $("#send").classList.toggle("stop", on);
  ctxButtons();
  renderLock();
}

boot();
