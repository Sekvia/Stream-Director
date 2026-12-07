// Stream Director control panel.
"use strict";
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (sel, root = document) => root.querySelector(sel);
const $$ = (sel, root = document) => [...root.querySelectorAll(sel)];
let S = null;            // settings
let status = {};
const lineEls = new Map(); // line id -> element

// ------------------------------------------------------------------ helpers
function toast(text, isError) {
  const t = $("#toast");
  t.textContent = text;
  t.className = "toast" + (isError ? " error" : "");
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => t.classList.add("hidden"), isError ? 7000 : 3500);
}
async function call(cmd, args) {
  try { return await invoke(cmd, args); } catch (e) { toast(String(e), true); throw e; }
}
function esc(s) { const d = document.createElement("div"); d.textContent = s ?? ""; return d.innerHTML; }
function time() { return new Date().toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" }); }
function trimList(el, max = 300) { while (el.children.length > max) el.firstElementChild.remove(); }
function stickToBottom(el, fn) {
  const atBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
  fn();
  if (atBottom) el.scrollTop = el.scrollHeight;
}
async function saveSettings(note) {
  await call("save_settings", { settings: S });
  if (note) toast(note);
  renderPresetSelects();
}

// ------------------------------------------------------------------ tabs
$$(".tab").forEach((b) => b.addEventListener("click", () => {
  $$(".tab").forEach((x) => x.classList.toggle("active", x === b));
  $$(".panel").forEach((p) => p.classList.toggle("active", p.id === "tab-" + b.dataset.tab));
  if (b.dataset.tab === "setup") renderOverlayUrls();
}));

// ------------------------------------------------------------------ status chips
function renderStatus() {
  const chips = [];
  chips.push(status.running ? `<span class="chip live">● LIVE</span>` : `<span class="chip">Stopped</span>`);
  if (status.dry_run) chips.push(`<span class="chip warn">Test mode</span>`);
  if (status.quiet) chips.push(`<span class="chip warn">Quiet</span>`);
  chips.push(`<span class="chip ${status.overlay_connected ? "good" : ""}">Overlay ${status.overlay_connected ? "connected" : "not connected"}</span>`);
  if (!status.dry_run) {
    let left = "";
    if (status.avatar_live && status.session_secs_left != null && status.session_secs_left < 7200) {
      const s = status.session_secs_left;
      left = ` · ${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")} left`;
    }
    const title = status.handover ? ` title="Session handover: ${esc(status.handover)}"` : "";
    chips.push(`<span class="chip ${status.avatar_live ? "good" : ""}"${title}>Avatar ${status.avatar_live ? "live" : "off"}${left}</span>`);
  }
  chips.push(`<span class="chip ${status.obs_connected ? "good" : ""}">OBS ${status.obs_connected ? "✓" : "–"}</span>`);
  // "Thinking…" while waiting for Claude's first words, "Speaking…" once the line is under way.
  if (status.thinking) chips.push(`<span class="chip">Thinking…</span>`);
  else if (status.speaking) chips.push(`<span class="chip on">Speaking…</span>`);
  $("#chips").innerHTML = chips.join("");
  $("#startBtn").textContent = status.running ? "Stop" : "Start";
  $("#startBtn").classList.toggle("primary", !status.running);
  $("#quietBtn").classList.toggle("active", !!status.quiet);
  $("#quietBtn").textContent = status.quiet ? "Quiet (click to resume)" : "Be quiet";
  if (!status.running) $("#micMeter").classList.add("hidden");
  $("#chatRate").textContent = status.running ? `${Math.round(status.chat_rate_per_min || 0)}/min` : "";
}

// ------------------------------------------------------------------ live tab
$("#startBtn").addEventListener("click", async () => {
  if (status.running) await call("stop"); else await call("start");
  status = await invoke("status"); renderStatus();
});
$("#quietBtn").addEventListener("click", async () => {
  await call("set_quiet", { quiet: !status.quiet });
  status.quiet = !status.quiet; renderStatus();
});
$("#sayForm").addEventListener("submit", async (e) => {
  e.preventDefault();
  const text = $("#sayText").value.trim();
  if (!text) return;
  await call("say", { text });
  $("#sayText").value = "";
});
$("#livePreset").addEventListener("change", async (e) => { S.active_preset = e.target.value; await saveSettings(); });
$("#liveDry").addEventListener("change", async (e) => { S.dry_run = e.target.checked; await saveSettings(e.target.checked ? "Test mode on: no avatar, lines only show here" : "Test mode off: the avatar will speak"); });
$("#liveMic").addEventListener("change", async (e) => {
  S.mic_mode = e.target.checked;
  const which = S.mic_device || "your default Windows mic";
  await saveSettings(!e.target.checked ? "Co-host mic off"
    : `Co-host mic on: the host listens to ${which}` + (S.dry_run ? " (once Test mode is off)" : ""));
});

function addLine(ev) {
  const list = $("#lines");
  let el = lineEls.get(ev.id);
  stickToBottom(list, () => {
    if (!el) {
      el = document.createElement("div");
      el.className = "item streaming";
      list.appendChild(el);
      lineEls.set(ev.id, el);
      if (lineEls.size > 300) lineEls.delete(lineEls.keys().next().value);
    }
    const latency = ev.latency_ms != null ? `${(ev.latency_ms / 1000).toFixed(1)}s to first word` : "";
    el.innerHTML = `<div class="meta"><span class="tag ${ev.source}">${ev.source}</span><span>${time()}</span><span>${latency}</span></div>${esc(ev.text)}`;
    el.classList.toggle("streaming", !ev.done);
    trimList(list);
  });
}
function addChat(m) {
  const list = $("#chat");
  stickToBottom(list, () => {
    const el = document.createElement("div");
    el.className = "item";
    el.innerHTML = `<div class="meta"><span class="tag ${m.platform}">${m.platform}</span><b>${esc(m.author)}</b></div>${esc(m.text)}`;
    list.appendChild(el);
    trimList(list);
  });
}
function addLog(level, text) {
  const list = $("#log");
  stickToBottom(list, () => {
    const el = document.createElement("div");
    el.className = "logline " + level;
    el.textContent = `${time()}  ${text}`;
    list.appendChild(el);
    trimList(list, 400);
  });
}
// Co-host mic level: the Live tab meter while streaming, the Settings meter while testing.
function renderMicLevel(ev) {
  const pct = Math.round(Math.min(1, ev.level) * 100) + "%";
  if (ev.test) {
    $("#micTestBar").style.width = pct;
    return;
  }
  const m = $("#micMeter");
  m.classList.toggle("hidden", !ev.device || !status.running);
  m.classList.toggle("paused", !!ev.paused);
  $(".lbl", m).textContent = `Mic · ${ev.device}` + (ev.paused ? " · paused while the host talks" : "");
  $(".bar i", m).style.width = pct;
}
function renderMeters(scores) {
  $("#feedMeters").innerHTML = scores.map((s) =>
    `<div class="meter ${s.ok ? "" : "bad"}">${esc(s.label)}${s.ok ? "" : " (not captured)"}
      <div class="bar"><i style="width:${Math.round(Math.min(1, s.change) * 100)}%"></i></div></div>`).join("");
}

listen("director", ({ payload: ev }) => {
  switch (ev.type) {
    case "log": addLog(ev.level, ev.text); if (ev.level === "error") toast(ev.text, true); break;
    case "line": addLine(ev); break;
    case "chat": addChat(ev.message); break;
    case "status": status = ev; renderStatus(); break;
    case "feed_scores": renderMeters(ev.scores); break;
    case "mic_level": renderMicLevel(ev); break;
  }
});

// ------------------------------------------------------------------ presets
const PRESET_FIELDS = ["name", "algorithm", "look_at", "style_prompt", "screen_interval_secs", "min_gap_secs",
  "max_gap_secs", "change_threshold", "chat_weight", "chat_busy_rate", "max_words"];
const BUILTIN = ["just_chatting", "browsing", "production", "gaming", "protest"];
let editingPreset = null;

function renderPresetSelects() {
  const opts = S.presets.map((p) => `<option value="${esc(p.id)}">${esc(p.name)}</option>`).join("");
  $("#livePreset").innerHTML = opts;
  $("#livePreset").value = S.active_preset;
  $("#presetSelect").innerHTML = opts;
  if (!editingPreset || !S.presets.some((p) => p.id === editingPreset)) editingPreset = S.active_preset;
  $("#presetSelect").value = editingPreset;
  fillPresetForm();
  $("#liveDry").checked = S.dry_run;
  $("#liveMic").checked = S.mic_mode;
  renderChatToggles();
}

// Which chats to read this stream. A platform without a channel in Settings can't be switched on.
const CHAT_FIELDS = { youtube: ["youtube_video", "chat_youtube"], twitch: ["twitch_channel", "chat_twitch"], kick: ["kick_channel", "chat_kick"] };
function renderChatToggles() {
  $$(".chatToggles [data-platform]").forEach((label) => {
    const [channelField, onField] = CHAT_FIELDS[label.dataset.platform];
    const configured = !!(S[channelField] || "").trim();
    const box = $("input", label);
    box.disabled = !configured;
    box.checked = configured && S[onField];
    label.classList.toggle("off", !configured);
    label.title = configured ? `Read ${label.textContent.trim()} chat this stream` : "Set your channel in Settings › Chat first";
  });
}
$$(".chatToggles [data-platform] input").forEach((box) => box.addEventListener("change", async () => {
  const platform = box.closest("[data-platform]").dataset.platform;
  S[CHAT_FIELDS[platform][1]] = box.checked;
  await saveSettings(`${platform[0].toUpperCase() + platform.slice(1)} chat ${box.checked ? "on" : "off"}`);
}));
// "Picky about speaking": stored as a word, shown as a 3-step slider.
const PICKINESS = ["talkative", "normal", "reserved", "selective"];
const PICKINESS_LABEL = { talkative: "Talkative", normal: "Normal", reserved: "Reserved", selective: "Selective" };
// "Topics & tone": also a word, shown as a 3-step slider.
const TONES = ["family_friendly", "open", "mature"];
const TONE_LABEL = { family_friendly: "Family-friendly", open: "Open", mature: "Mature (18+)" };
function fillPresetForm() {
  const p = S.presets.find((x) => x.id === editingPreset);
  if (!p) return;
  const pi = PICKINESS.indexOf(p.pickiness);
  $("#p_pickiness").value = pi < 0 ? 1 : pi;
  const ti = TONES.indexOf(p.tone);
  $("#p_tone").value = ti < 0 ? 1 : ti;
  // A hand-edited value above the slider's normal range still shows (and saves) as it is.
  $("#p_change_threshold").max = Math.max(0.5, p.change_threshold || 0);
  for (const f of PRESET_FIELDS) $("#p_" + f).value = p[f];
  $("#delPresetBtn").disabled = BUILTIN.includes(p.id);
  $("#resetPresetBtn").disabled = !BUILTIN.includes(p.id);
  explainPreset();
}
function readPresetForm(p) {
  for (const f of PRESET_FIELDS) {
    const el = $("#p_" + f);
    p[f] = el.type === "number" || el.type === "range" ? parseFloat(el.value || "0") : el.value;
  }
  p.max_words = Math.round(p.max_words);
  p.pickiness = PICKINESS[+$("#p_pickiness").value] || "normal";
  p.tone = TONES[+$("#p_tone").value] || "open";
}

// Plain-language help under the sliders; follows the chosen algorithm and the slider positions.
function changeLevel(v) {
  if (v < 0.04) return "very sensitive";
  if (v < 0.1) return "sensitive";
  if (v < 0.2) return "moderate";
  if (v < 0.35) return "relaxed";
  return "only big changes";
}
function explainPreset() {
  const algo = $("#p_algorithm").value;
  const change = parseFloat($("#p_change_threshold").value || "0");
  const share = parseFloat($("#p_chat_weight").value || "0");
  const busy = parseFloat($("#p_chat_busy_rate").value || "0") || 20;
  const pct = Math.round(share * 100);
  const adaptive = algo === "adaptive" || algo === "feed_rotation";

  for (const el of $$(".sliders input[type=range]")) {
    const fill = ((parseFloat(el.value) - parseFloat(el.min)) / (parseFloat(el.max) - parseFloat(el.min))) * 100;
    el.style.setProperty("--fill", fill + "%");
  }
  $("#v_change_threshold").textContent = `${change.toFixed(2)} · ${changeLevel(change)}`;
  $("#v_chat_weight").textContent = `${pct}% chat · ${100 - pct}% screen`;

  const what = "Every time it looks, the host compares the picture with how it was the last time it considered "
    + "it (spoke about it, or chose to stay quiet). 0 = identical, 1 = completely different. ";
  $("#h_change_threshold").textContent = algo === "feed_rotation"
    ? what + "Not used by Feed rotation: it always talks about the feed that changed most or hasn't been "
      + "mentioned for longest."
    : what + "When the difference passes this level, something happened worth a comment. Small movement "
      + "(the mouse, a little animation) scores about 0.05, a playing video or scrolling 0.1–0.3, a new page "
      + "or scene switch 0.5 or more. Slow changes add up until they cross the line."
      + (algo === "chat_first" ? " In Chat first, chat always goes first; the screen only gets a turn when it changed this much." : "");

  if (algo === "screen_first" || algo === "chat_first") {
    $("#h_chat_weight").textContent = `Not used by ${algo === "screen_first" ? "Screen first" : "Chat first"}: `
      + "that algorithm always puts the " + (algo === "screen_first" ? "screen" : "chat")
      + " first. Pick Balanced or Adaptive to control the mix.";
  } else {
    $("#h_chat_weight").textContent = `How many of the host's lines should be about chat. At ${pct}%, about `
      + `${Math.round(share * 8)} of every 8 lines answer chat (when there is chat worth answering) and the rest `
      + "are about the screen. Quiet chat never forces chat lines."
      + (adaptive ? " This is the starting point: busy chat pushes it up, quiet chat pulls it down." : "")
      + (algo === "feed_rotation" ? " Chat turns are bridges: a chat message tied to what's on a feed." : "");
  }

  const picky = PICKINESS[+$("#p_pickiness").value] || "normal";
  $("#v_pickiness").textContent = PICKINESS_LABEL[picky];
  $("#h_pickiness").textContent = "When the host gets a turn to speak (a change on screen, chat, or the timer), how readily it stays "
    + "silent instead. " + {
      talkative: "Talkative: it always says something, even a small remark or a quick reaction.",
      normal: "Normal: it stays quiet only when there's really nothing new. The log shows when it does.",
      reserved: "Reserved: it speaks when something new or noteworthy happens or chat has something worth answering, "
        + "and lets small or repetitive things pass.",
      selective: "Selective: it speaks only when it has something genuinely interesting, funny or useful, and is happy to "
        + "stay quiet otherwise.",
    }[picky] + " \"Say something after\" still makes it fill long silences.";

  const tone = TONES[+$("#p_tone").value] || "open";
  $("#v_tone").textContent = TONE_LABEL[tone];
  $("#h_tone").textContent = {
    family_friendly: "Family-friendly: clean language. Politics, religion and other heated topics get a short, neutral reply "
      + "or a change of subject.",
    open: "Open: the host talks about whatever chat brings up (politics, religion, news, money, conflicts) directly and "
      + "fairly, in casual language with the odd mild swear.",
    mature: "Mature (18+): blunt opinions, strong language and dark humour; controversial topics head-on. Still no sexual "
      + "content, slurs or harassment.",
  }[tone] + " At every level it never announces what it won't talk about or repeats a refusal. To give the host your "
    + "views, write them in the personality (Settings) or this preset's style.";

  $("#h_chat_busy_rate").textContent = adaptive
    ? `At ${busy} messages a minute the host aims for exactly ${pct}% chat. Busier chat raises that (up to `
      + `${Math.min(95, Math.round(pct * 1.5))}% at ${busy * 1.5}+/min), quieter chat lowers it (down to `
      + `${Math.round(pct * 0.25)}%).`
    : "Only used by Adaptive and Feed rotation, which give chat more turns when it gets busy.";
}
["#p_algorithm", "#p_change_threshold", "#p_chat_weight", "#p_chat_busy_rate", "#p_pickiness", "#p_tone"].forEach((id) =>
  $(id).addEventListener("input", explainPreset));
$("#presetSelect").addEventListener("change", (e) => { editingPreset = e.target.value; fillPresetForm(); });
$("#savePresetBtn").addEventListener("click", async () => {
  readPresetForm(S.presets.find((x) => x.id === editingPreset));
  const note = !status.running ? "Preset saved"
    : editingPreset === S.active_preset ? "Preset saved: the host uses it from its next line"
    : "Preset saved for later (the Live tab is running a different preset)";
  await saveSettings(note);
});
$("#dupPresetBtn").addEventListener("click", async () => {
  const src = S.presets.find((x) => x.id === editingPreset);
  const copy = structuredClone(src);
  readPresetForm(copy);
  copy.id = "custom_" + Date.now().toString(36);
  copy.name = src.name + " (copy)";
  S.presets.push(copy);
  editingPreset = copy.id;
  await saveSettings("Preset duplicated");
});
$("#delPresetBtn").addEventListener("click", async () => {
  if (BUILTIN.includes(editingPreset)) return;
  S.presets = S.presets.filter((x) => x.id !== editingPreset);
  if (S.active_preset === editingPreset) S.active_preset = S.presets[0].id;
  editingPreset = S.active_preset;
  await saveSettings("Preset deleted");
});
$("#resetPresetBtn").addEventListener("click", async () => {
  // Removing a built-in preset makes the app restore its default on save.
  S.presets = S.presets.filter((x) => x.id !== editingPreset);
  await saveSettings();
  S = await call("get_settings");
  renderPresetSelects();
  toast("Preset reset to default");
});

// ------------------------------------------------------------------ feeds
function renderFeeds() {
  $("#feedRows").innerHTML = S.feeds.map((f, i) => {
    const isWin = f.kind.type === "window";
    const match = isWin ? f.kind.title_contains : f.kind.source_name;
    return `<tr data-i="${i}">
      <td><input type="checkbox" class="f-on" ${f.enabled ? "checked" : ""}></td>
      <td><input class="f-label" value="${esc(f.label)}" placeholder="e.g. Main square, north side (@streamer)"></td>
      <td>${isWin ? "Window" : "OBS source"}</td>
      <td><input class="f-match" value="${esc(match)}"></td>
      <td><button class="f-del">Remove</button></td></tr>`;
  }).join("") || `<tr><td colspan="5" class="muted">No feeds yet.</td></tr>`;
}
function readFeeds() {
  $$("#feedRows tr[data-i]").forEach((tr) => {
    const f = S.feeds[+tr.dataset.i];
    f.enabled = $(".f-on", tr).checked;
    f.label = $(".f-label", tr).value;
    const m = $(".f-match", tr).value;
    if (f.kind.type === "window") f.kind.title_contains = m; else f.kind.source_name = m;
  });
}
$("#feedRows").addEventListener("click", (e) => {
  if (!e.target.classList.contains("f-del")) return;
  readFeeds();
  S.feeds.splice(+e.target.closest("tr").dataset.i, 1);
  renderFeeds();
});
function newFeed(label, kind) {
  return { id: crypto.randomUUID(), label, kind, enabled: true };
}
$("#addWindowBtn").addEventListener("click", async () => {
  const picker = $("#windowPicker");
  if (!picker.classList.contains("hidden")) { picker.classList.add("hidden"); return; }
  const wins = await call("list_windows");
  picker.innerHTML = wins.length
    ? `<div class="muted" style="padding:4px 8px">Click a window to add it:</div>` + wins.map((w, i) =>
        `<div class="win" data-i="${i}"><span>${esc(w.title)}</span><span class="muted">${esc(w.app)} · ${w.width}×${w.height}</span></div>`).join("")
    : `<div class="muted">No windows found.</div>`;
  picker.classList.remove("hidden");
  picker.onclick = (e) => {
    const row = e.target.closest(".win");
    if (!row) return;
    const w = wins[+row.dataset.i];
    readFeeds();
    // Use the start of the title as the match text; edit it if the title changes during the stream.
    const match = w.title.split(/ [-–|] /)[0].slice(0, 60);
    S.feeds.push(newFeed(match, { type: "window", title_contains: match }));
    renderFeeds();
    row.remove();
  };
});
$("#addObsBtn").addEventListener("click", () => {
  readFeeds();
  S.feeds.push(newFeed("", { type: "obs_source", source_name: "" }));
  renderFeeds();
});
$("#saveFeedsBtn").addEventListener("click", async () => {
  readFeeds();
  await saveSettings("Feeds saved");
});

// ------------------------------------------------------------------ settings
function getPath(obj, path) { return path.split(".").reduce((o, k) => o?.[k], obj); }
function setPath(obj, path, val) {
  const keys = path.split("."); const last = keys.pop();
  keys.reduce((o, k) => o[k], obj)[last] = val;
}
// Microphones for co-host mode. The saved one stays in the list even if it's unplugged right now.
async function renderMicList() {
  let mics = [];
  try { mics = (await invoke("list_mics")) || []; } catch (e) { toast(String(e), true); }
  const def = mics.find((m) => m.is_default);
  const opts = [`<option value="">Windows default${def ? ` (${esc(def.name)})` : ""}</option>`]
    .concat(mics.map((m) => `<option value="${esc(m.name)}">${esc(m.name)}</option>`));
  if (S.mic_device && !mics.some((m) => m.name === S.mic_device)) {
    opts.push(`<option value="${esc(S.mic_device)}">${esc(S.mic_device)} (not connected)</option>`);
  }
  const sel = $("#micDevice");
  const keep = sel.options.length ? sel.value : S.mic_device; // keep an unsaved choice on refresh
  sel.innerHTML = opts.join("");
  sel.value = keep ?? "";
  if (sel.value !== (keep ?? "")) sel.value = "";
}
$("#refreshMics").addEventListener("click", async () => { await renderMicList(); toast("Microphone list updated"); });
$("#testMic").addEventListener("click", async (e) => {
  const btn = e.target;
  btn.disabled = true;
  $("#micTestLabel").textContent = "Listening for 4 seconds: say something…";
  try {
    const r = await invoke("test_mic", { device: $("#micDevice").value });
    const loud = Math.round(r.peak * 100);
    $("#micTestLabel").textContent = r.peak >= 0.35
      ? `Heard you on "${r.device}" (loudest ${loud}%). Good to go.`
      : `Very quiet on "${r.device}" (loudest ${loud}%). Is this the right mic, or is it muted?`;
  } catch (err) {
    $("#micTestLabel").textContent = String(err);
  }
  $("#micTestBar").style.width = "0%";
  btn.disabled = false;
});

function fillSettingsForm() {
  $$("#settingsForm [name]").forEach((el) => {
    const v = getPath(S, el.name);
    if (el.type === "checkbox") el.checked = !!v; else el.value = v ?? "";
  });
}
$("#settingsForm").addEventListener("submit", async (e) => {
  e.preventDefault();
  $$("#settingsForm [name]").forEach((el) => {
    let v = el.type === "checkbox" ? el.checked : el.value;
    if (el.type === "number") v = parseInt(v || "0", 10);
    setPath(S, el.name, v);
  });
  await saveSettings("Settings saved");
  $("#savedNote").textContent = "Saved " + time() + (S.server_port ? "" : "");
});
async function refreshKeys() {
  const st = await call("secret_status");
  $$(".keyrow").forEach((row) => {
    const set = st[row.dataset.key];
    const b = $(".state", row);
    b.textContent = set ? "saved ✓" : "not set";
    b.className = "state " + (set ? "set" : "unset");
  });
}
$$(".keyrow .saveKey").forEach((btn) => btn.addEventListener("click", async () => {
  const row = btn.closest(".keyrow");
  const input = $("input", row);
  await call("set_secret", { key: row.dataset.key, value: input.value });
  input.value = "";
  await refreshKeys();
  toast("Key saved");
}));
function showResult(text, isError) {
  const r = $("#testResult");
  r.textContent = text;
  r.className = "result" + (isError ? " error" : "");
}
async function runTest(btn, fn) {
  const label = btn.textContent;
  btn.disabled = true; btn.textContent = "…";
  try { showResult(await fn()); } catch (e) { showResult(String(e), true); }
  btn.disabled = false; btn.textContent = label;
}
$("#testClaude").addEventListener("click", (e) => runTest(e.target, () => invoke("test_claude")));
$("#testObs").addEventListener("click", (e) => runTest(e.target, () => invoke("test_obs")));
$("#testAnam").addEventListener("click", (e) => runTest(e.target, async () => {
  const r = await invoke("test_anam");
  return `Anam OK: persona "${r.persona}", avatar "${r.avatar}", voice "${r.voice}".`;
}));
$("#openLogs").addEventListener("click", async () => {
  const p = await call("log_path");
  try { await window.__TAURI__.opener.openPath(p); } catch { toast("Logs are in: " + p); }
});

// ------------------------------------------------------------------ OBS setup
const LOOKS = [
  ["bubble", "Circle bubble", "400 × 400"],
  ["rounded", "Rounded frame", "480 × 320"],
  ["cutout", "Cut-out (green screen)", "720 × 720"],
  ["raw", "Plain video", "640 × 426"],
];
async function renderOverlayUrls() {
  const rows = await Promise.all(LOOKS.map(async ([look, name, size]) => {
    const url = await invoke("overlay_url", { look });
    return `<div class="urlrow"><b>${name}<br><span class="muted">${size}</span></b><input readonly value="${esc(url)}"><button data-url="${esc(url)}">Copy</button></div>`;
  }));
  $("#overlayUrls").innerHTML = rows.join("");
  $$("#overlayUrls button").forEach((b) => b.addEventListener("click", async () => {
    await navigator.clipboard.writeText(b.dataset.url);
    toast("Overlay URL copied: paste it into an OBS Browser Source");
  }));
}

// ------------------------------------------------------------------ updates
let pendingUpdate = null;
function showUpdate(info) {
  pendingUpdate = info;
  $("#updTitle").textContent = `Update available: v${info.version} (you have v${info.current})`;
  $("#updNotes").textContent = info.notes || "";
  $("#updState").textContent = "";
  $("#updInstall").disabled = false;
  $("#updateBanner").classList.remove("hidden");
}
listen("update-available", ({ payload }) => {
  if (sessionStorage.getItem("skipUpdate") === payload.version) return;
  showUpdate(payload);
});
listen("update-progress", ({ payload: p }) => {
  if (p.done) { $("#updState").textContent = "Installing… Stream Director will restart."; return; }
  const mb = (n) => (n / 1048576).toFixed(1);
  $("#updState").textContent = p.total ? `Downloading ${mb(p.downloaded)} / ${mb(p.total)} MB` : `Downloading ${mb(p.downloaded)} MB`;
});
$("#updLater").addEventListener("click", () => {
  if (pendingUpdate) sessionStorage.setItem("skipUpdate", pendingUpdate.version);
  $("#updateBanner").classList.add("hidden");
});
$("#updInstall").addEventListener("click", async () => {
  if (status.running) { toast("Stop the director before updating, so your stream isn't interrupted.", true); return; }
  $("#updInstall").disabled = true;
  $("#updState").textContent = "Starting download…";
  try { await invoke("install_update"); }
  catch (e) { $("#updState").textContent = String(e); $("#updInstall").disabled = false; }
});
$("#checkUpdate").addEventListener("click", async (e) => {
  e.target.disabled = true;
  $("#updResult").textContent = "Checking…";
  try {
    const info = await invoke("check_update");
    if (info) { $("#updResult").textContent = `v${info.version} is available.`; showUpdate(info); }
    else $("#updResult").textContent = "You have the latest version.";
  } catch (err) {
    $("#updResult").textContent = "Couldn't check: " + err;
  }
  e.target.disabled = false;
});

// ------------------------------------------------------------------ boot
(async () => {
  try {
    const v = await window.__TAURI__.app.getVersion();
    $(".brand").insertAdjacentHTML("beforeend", ` <span class="muted" style="font-weight:400;font-size:12px">v${esc(v)}</span>`);
    $("#curVersion").textContent = "v" + v;
  } catch {}
  S = await call("get_settings");
  status = await call("status");
  renderStatus();
  renderPresetSelects();
  renderFeeds();
  await renderMicList();
  fillSettingsForm();
  refreshKeys();
})();
