// The optimizer's browser page: runs and their phases, a live view of what a running phase does (its event log streamed
// over Server-Sent Events), commands to it with their answers, and the layouts drawn with belts that look like belts
// (and, if asked, the items planned on them, moving at belt speed).
"use strict";

const $ = (s, r = document) => r.querySelector(s);
const $$ = (s, r = document) => [...r.querySelectorAll(s)];
const enc = encodeURIComponent;
const esc = (s) => String(s ?? "").replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
const clock = (t) => new Date(t * 1000).toLocaleTimeString([], { hour12: false });
const fmtS = (s) => (s == null || s < 0 ? "∞" : s < 90 ? `${s.toFixed(0)} s` : s < 5400 ? `${(s / 60).toFixed(1)} min` : `${(s / 3600).toFixed(1)} h`);
// (Below 0.01/s two significant digits: a by-product of 0.0001/s is not 0.)
const fmtRate = (r) => (r >= 10 ? r.toFixed(1) : r >= 1 ? r.toFixed(2) : r >= 0.01 || r === 0 ? r.toFixed(3) : r.toPrecision(2)).replace(/\.?0+$/, "");

async function api(path, opts) {
  const r = await fetch(path, opts);
  const t = await r.text();
  let v;
  try { v = JSON.parse(t); } catch { v = t; }
  if (!r.ok) throw new Error((v && v.error) || t || r.statusText);
  return v;
}
const post = (path, body) => api(path, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body ?? {}) });
function msg(el, text, kind) { el.textContent = text || ""; el.className = "msg" + (kind ? " " + kind : ""); }

// --- tabs ----------------------------------------------------------------------------------------------------------

let tab = "runs";
function showTab(name) {
  tab = name;
  $$("nav button").forEach((b) => b.classList.toggle("active", b.dataset.tab === name));
  $$(".tab").forEach((s) => s.classList.toggle("active", s.id === "tab-" + name));
  if (name === "queue") loadQueue();
  if (name === "results") loadResults();
  if (name === "new") { loadJobs(); loadGame((jobObj() || {}).data); }
  if (name === "runs") { resizeCanvas(); requestDraw(); }
}
$$("nav button").forEach((b) => b.addEventListener("click", () => showTab(b.dataset.tab)));

// --- runs list -----------------------------------------------------------------------------------------------------

const S = {
  runs: [],
  run: null, // the selected run's name
  detail: null, // GET /api/runs/:name
  es: null, // its event stream
  status: {}, // phase -> { t, s }: the latest status event
  cmds: new Map(), // id -> { id, to, text, state, message, t }
  log: [], // { t, phase, job, text, cls }
  logDirty: false,
  layouts: new Map(), // file -> { what, t, w, h, valid }
  trials: {}, // phase -> count
};

async function loadRuns() {
  try { S.runs = await api("/api/runs"); } catch { return; }
  renderRuns();
}
function renderRuns() {
  const f = $("#runFilter").value.trim().toLowerCase();
  const ul = $("#runList");
  ul.innerHTML = S.runs
    .filter((r) => !f || r.name.toLowerCase().includes(f))
    .map((r) => {
      const pips = r.phases.map((p) => `<span class="pip" title="${esc(p.phase)}: ${esc(p.state)}" style="background:${STATE_COLORS[p.state] || "var(--line)"}"></span>`).join("");
      const best = r.best && r.best.w ? `${r.best.w} × ${r.best.h}` : "";
      return `<li data-run="${esc(r.name)}" class="${r.name === S.run ? "sel" : ""}">
        <div class="name" title="${esc(r.name)}">${esc(r.name)}</div>
        <div class="sub"><span class="dot ${r.running ? "running" : ""}"></span><span class="pips">${pips}</span><span>${r.kind === "blocks" ? "factory" : "one box"}</span><span>${best}</span></div>
      </li>`;
    })
    .join("") || `<li class="muted">no runs yet: start one from New run</li>`;
}
const STATE_COLORS = { done: "#3f8a4a", running: "#4da3ff", failed: "#c0453e", stopped: "#a88a2a", stale: "#c9a227", ready: "#5d6b7a", waiting: "#3a3f46", unavailable: "#2c3036" };
$("#runList").addEventListener("click", (ev) => {
  const li = ev.target.closest("li[data-run]");
  if (li) location.hash = "run=" + enc(li.dataset.run);
});
$("#runFilter").addEventListener("input", renderRuns);

function hashRun() {
  const m = location.hash.match(/run=([^&]+)/);
  return m ? decodeURIComponent(m[1]) : null;
}
window.addEventListener("hashchange", () => { const r = hashRun(); if (r && r !== S.run) openRun(r); });

// --- one run -------------------------------------------------------------------------------------------------------

function openRun(name) {
  if (S.es) { S.es.close(); S.es = null; }
  Object.assign(S, { run: name, detail: null, status: {}, cmds: new Map(), log: [], layouts: new Map(), trials: {} });
  $("#logFilter").innerHTML = '<option value="">the run</option>';
  renderLog();
  view.file = null; view.data = null; view.fitted = false;
  $("#runName").textContent = name;
  $("#runBest").textContent = "";
  $("#phaseOpts").hidden = true;
  DV.last = "";
  showTab("runs");
  renderRuns();
  renderStatus();
  renderCmds();
  loadDetail().then(() => pickLayout(true));
  connect();
}

function connect() {
  const name = S.run;
  // The last 400 kB of the log at first: enough for the recent history, quick to replay.
  const es = new EventSource(`/api/runs/${enc(name)}/events?from=-400000`);
  S.es = es;
  const conn = $("#conn");
  es.addEventListener("hello", () => { conn.textContent = "live"; conn.className = "conn live"; });
  es.onmessage = (m) => {
    if (S.run !== name) return;
    let ev;
    try { ev = JSON.parse(m.data); } catch { return; }
    handle(ev);
  };
  es.onerror = () => {
    // (The browser reconnects by itself, from the last event it had: Last-Event-ID.)
    conn.textContent = es.readyState === EventSource.CLOSED ? "offline" : "reconnecting";
    conn.className = "conn retry";
  };
}

let detailTimer = null;
function refreshDetailSoon() {
  clearTimeout(detailTimer);
  detailTimer = setTimeout(loadDetail, 300);
}

function handle(ev) {
  const at = ev.t || Date.now() / 1000;
  switch (ev.kind) {
    case "say":
      pushLog({ t: at, phase: ev.phase, job: ev.job, text: ev.text });
      break;
    case "phase":
      pushLog({ t: at, phase: ev.phase, text: `── ${ev.state}${ev.message ? ": " + ev.message : ""}`, cls: "p" });
      if (ev.state !== "started") delete S.status[ev.phase];
      refreshDetailSoon();
      loadRuns();
      statusDirty();
      break;
    case "status":
      S.status[ev.phase] = { t: at, s: ev.status };
      statusDirty();
      if (DV.phase === ev.phase) detailSoon(ev.phase === "plan" ? 2000 : 5000);
      break;
    case "command": {
      const c = S.cmds.get(ev.id) || { id: ev.id, to: ev.phase, t: at };
      if (ev.text) c.text = ev.text;
      // (A late "received" never overwrites the answer.)
      if (!(ev.state === "received" && (c.state === "applied" || c.state === "refused"))) c.state = ev.state;
      if (ev.message) c.message = ev.message;
      c.to = c.to || ev.phase;
      S.cmds.set(ev.id, c);
      cmdsDirty();
      break;
    }
    case "layout":
      S.layouts.set(ev.file, { what: ev.what, t: at, w: ev.w, h: ev.h, valid: ev.valid });
      layoutEvent(ev.file);
      if (DV.phase && ev.file.startsWith(DV.phase + "/")) detailSoon(3000);
      break;
    case "trial":
      S.trials[ev.phase] = (S.trials[ev.phase] || 0) + 1;
      break;
  }
}

async function loadDetail() {
  const name = S.run;
  if (!name) return;
  let d;
  try { d = await api(`/api/runs/${enc(name)}`); } catch (e) { $("#runName").textContent = `${name}: ${e.message}`; return; }
  if (S.run !== name) return;
  const shown = DV.phase && S.detail && S.detail.phases.find((p) => p.phase === DV.phase);
  const was = shown ? `${shown.state}|${shown.summary}` : "";
  const fresh = !S.detail;
  S.detail = d;
  renderRunHead();
  if (DV.phase) {
    const now = d.phases.find((p) => p.phase === DV.phase);
    if (fresh) renderDetail(true);
    else if (now && `${now.state}|${now.summary}` !== was) detailSoon(300);
  }
  $("#runBest").textContent = d.best && d.best.w ? `best: ${d.best.title || d.best.w + " × " + d.best.h}` : "";
  renderPhases();
  renderCmdTargets();
  renderLayoutPick();
  statusDirty();
  renderVerdicts(name, d);
  renderHistory(name, d);
}

// --- verdicts: the sim's (sim/verdict.json) and the game check's (check/verdict.json) --------------------------------

// A run's file as JSON; null when it is not there (or does not read).
async function fileJson(name, path) {
  try { return await api(`/api/runs/${enc(name)}/file?optional=true&path=${enc(path)}`); } catch (e) { return null; }
}

// A port's bar: what it got against its plan (the mark at 100%, the bar drawn up to 120%).
function verdictBar(label, pct, tol) {
  const w = Math.max(0, Math.min(120, pct)) / 1.2;
  const shortCls = pct < 100 - tol ? " short" : "";
  return `<div class="bar"><span title="${esc(label)}">${esc(label)}</span>`
    + `<span class="track"><span class="fill${shortCls}" style="width:${w.toFixed(1)}%"></span>`
    + `<span class="mark" style="left:${(100 / 1.2).toFixed(1)}%"></span></span>`
    + `<span>${pct.toFixed(0)}%</span></div>`;
}

// Packs by game hour as a small line.
function sparkline(values) {
  if (!values || values.length < 2) return "";
  const max = Math.max(...values, 1);
  const pts = values.map((v, i) => `${(i / (values.length - 1)) * 100},${34 - (v / max) * 32}`).join(" ");
  return `<svg viewBox="0 0 100 36" preserveAspectRatio="none"><polyline points="${pts}" vector-effect="non-scaling-stroke"/></svg>`;
}

// The flow model's verdict (sim/verdict.json); [all]: every recipe short of plan, not the first 8.
function simVerdict(sim, all) {
  let html = `<div class="v"><div class="v-head"><strong>Flow model</strong><span>${esc(sim.level)} (${esc(sim.label)})</span>`
    + `<span class="${sim.pass ? "pass" : "fail"}">${sim.pass ? "PASS" : "FAIL"}</span>`
    + (sim.stopped ? `<span class="muted">stopped early</span>` : "")
    + `<span class="muted">${(sim.game_seconds / 3600).toFixed(1)} game h in ${fmtS(sim.seconds)}</span></div>`;
  for (const [item, p] of Object.entries(sim.ports || {})) html += verdictBar(item, p.pct, 5);
  if (sim.by_hour && sim.by_hour.length > 1) html += `<div class="muted">packs by game hour</div>${sparkline(sim.by_hour)}`;
  if (sim.short && sim.short.length) {
    html += `<div class="muted">recipes short of plan (${sim.short.length} of ${sim.recipes})</div><ul>`
      + (all ? sim.short : sim.short.slice(0, 8)).map((x) => `<li>${esc(x.recipe)}: ${x.pct.toFixed(0)}%, ${x.machines} machine${x.machines === 1 ? "" : "s"}, mostly ${esc(x.usual)}</li>`).join("")
      + `</ul>`;
  }
  if (sim.warnings && sim.warnings.length) html += `<div class="muted">not in the model: ${esc(sim.warnings.join("; "))}</div>`;
  return html + `</div>`;
}

// The game check's verdict (check/verdict.json); [all]: every note and idle machine named.
function checkVerdict(chk, all) {
  let html = `<div class="v"><div class="v-head"><strong>Game check</strong><span>${esc(chk.level || "")} (${esc(chk.label || "")})</span>`
    + `<span class="${chk.passed ? "pass" : "fail"}">${chk.passed ? "PASS" : "FAIL"}</span></div>`;
  for (const t of chk.output_totals || []) html += verdictBar(t.item, t.planned > 0 ? (100 * t.got) / t.planned : 0, 5);
  if (chk.fails && chk.fails.length) html += `<ul>${chk.fails.map((f) => `<li>${esc(f)}</li>`).join("")}</ul>`;
  const extra = [];
  if (chk.idle && chk.idle.length) extra.push(`${chk.idle.length} idle machine${chk.idle.length === 1 ? "" : "s"}${chk.idle_fail ? "" : " (spares)"}`);
  if (chk.inserters_stuck) extra.push(`${chk.inserters_stuck} inserters stuck`);
  if (chk.belts_stuck) extra.push(`${chk.belts_stuck} belts stuck`);
  if (chk.notes && chk.notes.length) extra.push(`${chk.notes.length} note${chk.notes.length === 1 ? "" : "s"}`);
  if (extra.length) html += `<div class="muted">${esc(extra.join(", "))}</div>`;
  if (all && chk.notes && chk.notes.length) html += `<ul>${chk.notes.map((n) => `<li>${esc(typeof n === "string" ? n : JSON.stringify(n))}</li>`).join("")}</ul>`;
  if (all && chk.idle && chk.idle.length) html += `<div class="muted">idle: ${esc(chk.idle.map((x) => (typeof x === "string" ? x : x.recipe || x.name || JSON.stringify(x))).join(", "))}</div>`;
  return html + `</div>`;
}

let verdictSeq = 0;
async function renderVerdicts(name, d) {
  const seq = ++verdictSeq;
  const has = (p) => d.phases.some((x) => x.phase === p && (x.state === "done" || x.state === "stopped"));
  const [sim, chk, lv] = await Promise.all([
    has("sim") ? fileJson(name, "sim/verdict.json") : null,
    has("check") ? fileJson(name, "check/verdict.json") : null,
    has("emit") ? fileJson(name, "emit/levels/levels.json") : null,
  ]);
  if (seq !== verdictSeq || S.run !== name) return;
  let html = "";
  if (sim) html += simVerdict(sim, false);
  if (chk) html += checkVerdict(chk, false);
  // The help levels' blueprints (emit/levels): the factory with the level's parts, and the test copy as the check
  // leaves it.
  if (lv && lv.levels && lv.levels.length) {
    const btn = (f, text, title) => f ? `<button data-lvcopy="${esc("emit/levels/" + f)}" title="${esc(title)}">${esc(text)}</button>` : "";
    html += `<div class="v"><div class="v-head"><strong>Level blueprints</strong><span class="muted">copy a blueprint string</span></div>`
      + lv.levels.map((l) => {
        const parts = Object.entries((l.test && l.test.parts) || {}).map(([n, c]) => `${c} ${n}`).join(", ") || "no parts";
        return `<div>${btn(l.factory && l.factory.file, `${l.level} ${l.label}`, `the factory with ${l.level}'s parts: ${parts}`)} `
          + `${btn(l.test && l.test.file, "test copy", `the test copy as the check leaves it at ${l.level}`)} <span class="muted">${esc(parts)}</span></div>`;
      }).join("") + `</div>`;
  }
  $("#verdictPanel").hidden = !html;
  $("#verdicts").innerHTML = html;
}

// --- history: the flow model's and the game check's runs over game time (<phase>/series.json) -----------------------
// Two graphs: each target's output rate against its plan, and every recipe's crafts as a share of its plan, by time.

const HIST = { key: "", docs: {}, seq: 0 };
// Chart colours, checked for the panel surface (#24272c) with the dataviz palette validator: the categorical slots
// in order (one per output), and the diverging pair for a share of plan (red below, a neutral grey at plan, blue above).
const VIZ = {
  series: ["#338ced", "#e76624", "#00a888", "#d28e05"],
  below: "#eb6263",
  mid: "#383838",
  above: "#338ced",
  grid: "#3a3f46",
  ink: "#e3e4e6",
  ink2: "#9aa0a8",
  surface: "#24272c",
};

async function renderHistory(name, d) {
  const seq = ++HIST.seq;
  const ph = (p) => d.phases.find((x) => x.phase === p && (x.state === "done" || x.state === "stopped"));
  const sim = ph("sim"), chk = ph("check");
  // (Read again only when a run of either has ended since.)
  const key = JSON.stringify([name, sim && sim.finished, chk && chk.finished]);
  if (key === HIST.key) return;
  const [ms, gs] = await Promise.all([
    sim ? fileJson(name, "sim/series.json") : null,
    chk ? fileJson(name, "check/series.json") : null,
  ]);
  if (seq !== HIST.seq || S.run !== name) return;
  HIST.key = key;
  HIST.docs = {};
  if (ms && ms.t && ms.t.length > 1) HIST.docs.model = ms;
  if (gs && gs.t && gs.t.length > 1) HIST.docs.game = gs;
  const kinds = Object.keys(HIST.docs);
  $("#historyPanel").hidden = !kinds.length;
  if (!kinds.length) return;
  const pick = $("#histSource");
  const was = pick.value;
  pick.innerHTML = "";
  for (const k of kinds) {
    const o = document.createElement("option");
    o.value = k;
    o.textContent = `${k === "model" ? "flow model" : "game check"} at ${HIST.docs[k].level}`;
    pick.append(o);
  }
  if (kinds.includes(was)) pick.value = was;
  drawHistory();
}

for (const id of ["#histSource", "#histWindow", "#histAll", "#histTable"]) $(id).addEventListener("change", () => drawHistory());
// A typed window: redrawn as it is typed (a moment after the last key).
let histTyped = 0;
$("#histWindowMin").addEventListener("input", () => { clearTimeout(histTyped); histTyped = setTimeout(() => drawHistory(), 300); });
let histResize = 0;
window.addEventListener("resize", () => { clearTimeout(histResize); histResize = setTimeout(() => { if (!$("#historyPanel").hidden) drawHistory(); }, 200); });

const hoursText = (s) => `${(s / 3600).toFixed(s % 3600 ? 1 : 0)} h`;
// A span of game time: seconds, minutes or hours, to a decimal or two where it has them.
const spanText = (s) => (s < 60 ? `${+s.toFixed(1)} s` : s < 3600 ? `${+(s / 60).toFixed(1)} min` : `${+(s / 3600).toFixed(2)} h`);

// The rates' window, game seconds: one from the list, or "other…" and the minutes typed beside it (nothing usable
// typed: 1 h).
function histWindowS() {
  const v = $("#histWindow").value;
  $("#histWindowOther").hidden = v !== "other";
  if (v !== "other") return +v;
  const m = parseFloat($("#histWindowMin").value);
  return m > 0 ? m * 60 : 3600;
}
const perMin = (x) => (x >= 10 ? x.toFixed(0) : x >= 1 ? x.toFixed(1) : x.toFixed(2));

// What [total] gained a second over the [win] seconds before each sample (from the build, at first).
function ratesOver(t, total, win) {
  const out = new Array(t.length);
  let j = -1;
  for (let i = 0; i < t.length; i++) {
    while (j + 1 < i && t[j + 1] <= t[i] - win) j++;
    const t0 = j >= 0 ? t[j] : 0, v0 = j >= 0 ? total[j] : 0;
    out[i] = t[i] > t0 ? (total[i] - v0) / (t[i] - t0) : 0;
  }
  return out;
}

// [total] at game second [s]: the last sample at or before it (none before the first: 0).
function totalAt(t, total, s) {
  let lo = 0, hi = t.length - 1, k = -1;
  while (lo <= hi) {
    const m = (lo + hi) >> 1;
    if (t[m] <= s + 1e-9) { k = m; lo = m + 1; } else hi = m - 1;
  }
  return k >= 0 ? total[k] : 0;
}

// A recipe's share of its plan over the measured part of the run (the warm-up left out).
function measuredPct(doc, r) {
  const end = doc.t[doc.t.length - 1];
  const from = Math.min(doc.warmup_s, end);
  const span = end - from;
  if (!(r.plan_crafts_per_s > 0) || span <= 0) return null;
  return (100 * (totalAt(doc.t, r.total, end) - totalAt(doc.t, r.total, from))) / (r.plan_crafts_per_s * span);
}

function niceStep(span, n) {
  const raw = span / n, p = Math.pow(10, Math.floor(Math.log10(raw)));
  for (const m of [1, 2, 2.5, 5, 10]) if (m * p >= raw) return m * p;
  return 10 * p;
}
function hourStep(h) {
  for (const s of [0.25, 0.5, 1, 2, 3, 4, 6, 12, 24, 48]) if (h / s <= 8) return s;
  return 96;
}

const SVGNS = "http://www.w3.org/2000/svg";
function svgEl(tag, attrs, text) {
  const e = document.createElementNS(SVGNS, tag);
  for (const [k, v] of Object.entries(attrs || {})) e.setAttribute(k, v);
  if (text != null) e.textContent = text;
  return e;
}
function div(cls, text) {
  const e = document.createElement("div");
  if (cls) e.className = cls;
  if (text != null) e.textContent = text;
  return e;
}

// OKLab mixing for the diverging scale.
function hexRgb(h) { return [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16) / 255); }
const toLin = (c) => (c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4));
const toSrgb = (c) => (c <= 0.0031308 ? 12.92 * c : 1.055 * Math.pow(c, 1 / 2.4) - 0.055);
function oklab(hex) {
  const [r, g, b] = hexRgb(hex).map(toLin);
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  return [0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s, 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s, 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s];
}
function fromOklab([L, A, B]) {
  const l = Math.pow(L + 0.3963377774 * A + 0.2158037573 * B, 3);
  const m = Math.pow(L - 0.1055613458 * A - 0.0638541728 * B, 3);
  const s = Math.pow(L - 0.0894841775 * A - 1.291485548 * B, 3);
  const rgb = [4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s, -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s, -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s];
  return "#" + rgb.map((c) => Math.round(Math.max(0, Math.min(1, toSrgb(c))) * 255).toString(16).padStart(2, "0")).join("");
}
// 0% .. 100% .. 200% and more, in 41 steps.
const PCT_RAMP = (() => {
  const [lo, mid, hi] = [oklab(VIZ.below), oklab(VIZ.mid), oklab(VIZ.above)];
  const mix = (a, b, f) => a.map((x, i) => x + (b[i] - x) * f);
  return Array.from({ length: 41 }, (_, k) => (k <= 20 ? fromOklab(mix(lo, mid, k / 20)) : fromOklab(mix(mid, hi, (k - 20) / 20))));
})();
const pctColor = (p) => PCT_RAMP[Math.round(Math.max(0, Math.min(200, p)) / 5)];

function drawHistory() {
  const doc = HIST.docs[$("#histSource").value];
  const box = $("#history");
  box.textContent = "";
  if (!doc) return;
  // No shorter than the samples are apart: a rate needs two of them.
  const asked = histWindowS();
  const win = Math.max(asked, doc.every_s || 0);
  const end = doc.t[doc.t.length - 1];
  $("#histInfo").textContent = `${doc.t.length} samples, one every ${doc.every_s} game s; ${hoursText(Math.min(doc.warmup_s, end))} warm-up, then measured to ${hoursText(end)}${win > asked ? `; rates over ${spanText(win)}, the samples' spacing` : ""}`;
  const W = Math.max(360, box.clientWidth - 2);
  box.append(outputChart(doc, win, W));
  box.append(recipeHeat(doc, win, W, $("#histAll").checked));
  if ($("#histTable").checked) box.append(historyTable(doc));
}

// Each target's output rate over the window before each moment, items/min, with its plan.
function outputChart(doc, win, W) {
  const wrap = div("hist-chart");
  const outs = doc.outputs || [];
  wrap.append(div("hist-title", "Output over game time"));
  wrap.append(div("hist-sub muted", `items/min over the ${spanText(win)} before each moment; the dashed line is the plan`));
  if (!outs.length) { wrap.append(div("muted", "no outputs recorded")); return wrap; }
  const H = 190, m = { l: 46, r: 48, t: 8, b: 22 };
  const pw = W - m.l - m.r, phh = H - m.t - m.b;
  const t = doc.t, end = t[t.length - 1];
  const rows = outs.map((o) => ratesOver(t, o.total, win).map((x) => x * 60));
  const top = Math.max(...rows.flat(), ...outs.map((o) => o.plan_per_s * 60 * 1.15), 1e-9);
  const ys = niceStep(top, 4), ymax = Math.ceil(top / ys) * ys;
  const mag = Math.floor(Math.log10(ys) + 1e-9);
  const tickDecimals = Math.max(0, -mag + (Math.abs(ys / Math.pow(10, mag) - 2.5) < 1e-9 ? 1 : 0));
  const X = (s) => m.l + (s / end) * pw, Y = (v) => m.t + phh - (v / ymax) * phh;
  const svg = svgEl("svg", { width: W, height: H, viewBox: `0 0 ${W} ${H}`, class: "hist-svg", role: "img", "aria-label": "output rate over game time" });
  // Warm-up: a recessive band.
  const wu = Math.min(doc.warmup_s, end);
  if (wu > 0) {
    svg.append(svgEl("rect", { x: m.l, y: m.t, width: X(wu) - m.l, height: phh, fill: VIZ.grid, opacity: 0.35 }));
    if (X(wu) - m.l > 54) svg.append(svgEl("text", { x: m.l + 4, y: m.t + 12, fill: VIZ.ink2, "font-size": 11 }, "warm-up"));
  }
  for (let v = 0; v <= ymax + 1e-9; v += ys) {
    svg.append(svgEl("line", { x1: m.l, x2: m.l + pw, y1: Y(v), y2: Y(v), stroke: VIZ.grid, "stroke-width": 1 }));
    svg.append(svgEl("text", { x: m.l - 6, y: Y(v) + 4, fill: VIZ.ink2, "font-size": 11, "text-anchor": "end", class: "num" }, v.toFixed(tickDecimals)));
  }
  const hs = hourStep(end / 3600);
  for (let h = 0; h * 3600 <= end + 1e-6; h += hs) {
    svg.append(svgEl("text", { x: X(h * 3600), y: H - 6, fill: VIZ.ink2, "font-size": 11, "text-anchor": "middle", class: "num" }, `${h} h`));
  }
  outs.forEach((o, k) => {
    const col = VIZ.series[k % VIZ.series.length];
    const plan = o.plan_per_s * 60;
    if (plan > 0) {
      svg.append(svgEl("line", { x1: m.l, x2: m.l + pw, y1: Y(plan), y2: Y(plan), stroke: col, "stroke-width": 1, "stroke-dasharray": "5 4", opacity: 0.85 }));
      svg.append(svgEl("text", { x: m.l + pw + 4, y: Y(plan) + 4, fill: VIZ.ink2, "font-size": 11 }, "plan"));
    }
    // At most two points a pixel: its lowest and its highest sample, in their order, so a short dip or spike still
    // shows when there are more samples than pixels.
    const pts = [];
    let px = -1, lo = 0, hi = 0;
    const flush = () => {
      if (px < 0) return;
      for (const i of lo === hi ? [lo] : [Math.min(lo, hi), Math.max(lo, hi)]) pts.push(`${X(t[i]).toFixed(1)},${Y(rows[k][i]).toFixed(1)}`);
    };
    for (let i = 0; i < t.length; i++) {
      const x = Math.floor(X(t[i]));
      if (x !== px) { flush(); px = x; lo = hi = i; continue; }
      if (rows[k][i] < rows[k][lo]) lo = i;
      if (rows[k][i] > rows[k][hi]) hi = i;
    }
    flush();
    svg.append(svgEl("polyline", { points: pts.join(" "), fill: "none", stroke: col, "stroke-width": 2, "stroke-linejoin": "round", "stroke-linecap": "round" }));
  });
  // The crosshair and its readout: every output at the nearest sample.
  const cross = svgEl("line", { y1: m.t, y2: m.t + phh, stroke: VIZ.ink2, "stroke-width": 1, visibility: "hidden" });
  svg.append(cross);
  const tip = div("hist-tip");
  tip.hidden = true;
  const hit = svgEl("rect", { x: m.l, y: m.t, width: pw, height: phh, fill: "transparent", tabindex: 0 });
  const show = (px) => {
    const s = Math.max(0, Math.min(end, ((px - m.l) / pw) * end));
    let i = 0, lo = 0, hi = t.length - 1;
    while (lo <= hi) { const mm = (lo + hi) >> 1; if (t[mm] <= s) { i = mm; lo = mm + 1; } else hi = mm - 1; }
    cross.setAttribute("x1", X(t[i]));
    cross.setAttribute("x2", X(t[i]));
    cross.setAttribute("visibility", "visible");
    tip.textContent = "";
    tip.append(div("muted", `${hoursText(t[i])}${t[i] <= doc.warmup_s ? ", warm-up" : ""}`));
    outs.forEach((o, k) => {
      const row = div("hist-tip-row");
      const key = document.createElement("span");
      key.className = "key";
      key.style.background = VIZ.series[k % VIZ.series.length];
      const v = document.createElement("strong");
      v.textContent = `${perMin(rows[k][i])}/min`;
      const plan = o.plan_per_s * 60;
      row.append(key, v, document.createTextNode(` ${o.item}${plan > 0 ? `, ${((100 * rows[k][i]) / plan).toFixed(0)}% of plan` : ""}`));
      tip.append(row);
    });
    tip.hidden = false;
    const x = X(t[i]);
    tip.style.left = `${x + 12 + 200 > W ? x - 212 : x + 12}px`;
    tip.style.top = `${m.t}px`;
  };
  hit.addEventListener("pointermove", (e) => show(e.offsetX));
  hit.addEventListener("pointerleave", () => { cross.setAttribute("visibility", "hidden"); tip.hidden = true; });
  hit.addEventListener("focus", () => show(m.l + pw));
  hit.addEventListener("blur", () => { cross.setAttribute("visibility", "hidden"); tip.hidden = true; });
  svg.append(hit);
  const plot = div("hist-plot");
  plot.append(svg, tip);
  wrap.append(plot);
  if (outs.length > 1) {
    const lg = div("hist-legend");
    outs.forEach((o, k) => {
      const it = document.createElement("span");
      const key = document.createElement("span");
      key.className = "key";
      key.style.background = VIZ.series[k % VIZ.series.length];
      it.append(key, document.createTextNode(o.item));
      lg.append(it);
    });
    wrap.append(lg);
  }
  return wrap;
}

// Every recipe's crafts as a share of its plan, by time: a row a recipe (lowest over the measured part first), a
// column a window.
function recipeHeat(doc, win, W, all) {
  const wrap = div("hist-chart");
  const t = doc.t, end = t[t.length - 1];
  const rs = (doc.recipes || []).filter((r) => r.plan_crafts_per_s > 0).map((r) => ({ r, pct: measuredPct(doc, r) }));
  rs.sort((a, b) => (a.pct ?? 1e9) - (b.pct ?? 1e9) || a.r.recipe.localeCompare(b.r.recipe));
  const shown = all ? rs : rs.slice(0, 30);
  const label = 180, gap = 1;
  const pw = W - label - 8;
  // A column a window, but no more columns than pixels (a short window over a long run gets wider columns), and
  // whole sample spacings: a column of 126 s on samples 30 s apart would count 120 s or 150 s of crafts against 126.
  const perPixel = end / Math.max(1, Math.floor(pw));
  let bin = Math.max(win, perPixel);
  if (doc.every_s > 0) bin = doc.every_s * Math.ceil(bin / doc.every_s - 1e-9);
  const why = bin <= win ? "" : perPixel > win ? " (a column a pixel)" : " (whole samples)";
  wrap.append(div("hist-title", "Recipes against their plan"));
  wrap.append(div("hist-sub muted", `crafts as a share of the plan, by ${spanText(bin)}${why}; ${shown.length < rs.length ? `the ${shown.length} lowest of ${rs.length}` : `all ${rs.length}`}, lowest over the measured part first`));
  if (!shown.length) { wrap.append(div("muted", "no planned recipes recorded")); return wrap; }
  const nb = Math.max(1, Math.ceil(end / bin - 1e-9));
  const rowH = all ? Math.max(5, Math.min(14, Math.floor(420 / shown.length))) : 14;
  const H = shown.length * rowH + 20;
  const cells = shown.map(({ r }) => {
    const v = [];
    for (let b = 0; b < nb; b++) {
      const a = b * bin, z = Math.min(end, (b + 1) * bin);
      const crafts = totalAt(t, r.total, z) - totalAt(t, r.total, a);
      v.push(z > a ? (100 * crafts) / (r.plan_crafts_per_s * (z - a)) : 0);
    }
    return v;
  });
  const cv = document.createElement("canvas");
  const dpr = window.devicePixelRatio || 1;
  cv.width = W * dpr;
  cv.height = H * dpr;
  cv.style.width = `${W}px`;
  cv.style.height = `${H}px`;
  cv.className = "hist-heat";
  cv.tabIndex = 0;
  const g = cv.getContext("2d");
  g.scale(dpr, dpr);
  g.font = "12px system-ui, -apple-system, 'Segoe UI', sans-serif";
  g.textBaseline = "middle";
  const cw = pw / nb;
  shown.forEach(({ r }, i) => {
    const y = i * rowH;
    if (rowH >= 10) {
      g.fillStyle = VIZ.ink;
      let txt = r.recipe;
      while (txt.length > 4 && g.measureText(txt).width > label - 8) txt = txt.slice(0, -2);
      if (txt !== r.recipe) txt = txt.slice(0, -1) + "…";
      g.fillText(txt, 0, y + rowH / 2);
    }
    for (let b = 0; b < nb; b++) {
      g.fillStyle = pctColor(cells[i][b]);
      g.fillRect(label + b * cw, y, Math.max(1, cw - (cw >= 4 ? gap : 0)), rowH - (rowH >= 6 ? gap : 0));
    }
  });
  // Where the warm-up ends.
  const wu = Math.min(doc.warmup_s, end);
  if (wu > 0 && wu < end) {
    g.fillStyle = VIZ.ink2;
    g.fillRect(label + (wu / bin) * cw - 0.5, 0, 1, shown.length * rowH);
  }
  g.fillStyle = VIZ.ink2;
  g.font = "11px system-ui, -apple-system, 'Segoe UI', sans-serif";
  g.textAlign = "center";
  const hs = hourStep(end / 3600);
  for (let h = 0; h * 3600 <= end + 1e-6; h += hs) g.fillText(`${h} h`, label + ((h * 3600) / bin) * cw, shown.length * rowH + 10);
  const tip = div("hist-tip");
  tip.hidden = true;
  const at = (px, py) => {
    const i = Math.floor(py / rowH), b = Math.floor((px - label) / cw);
    if (i < 0 || i >= shown.length || b < 0 || b >= nb) return null;
    return [i, b];
  };
  const show = (i, b, px, py) => {
    const r = shown[i].r, p = cells[i][b];
    const a = b * bin, z = Math.min(end, (b + 1) * bin);
    tip.textContent = "";
    const v = document.createElement("strong");
    v.textContent = `${p.toFixed(0)}% of plan`;
    tip.append(v, div("", r.recipe));
    tip.append(div("muted", `${hoursText(a)} to ${hoursText(z)}: ${perMin((p / 100) * r.plan_crafts_per_s * 60)} crafts/min of ${perMin(r.plan_crafts_per_s * 60)} planned, ${r.machines} machine${r.machines === 1 ? "" : "s"}`));
    const mp = shown[i].pct;
    if (mp != null) tip.append(div("muted", `${mp.toFixed(0)}% over the measured part`));
    tip.hidden = false;
    tip.style.left = `${px + 14 + 260 > W ? px - 274 : px + 14}px`;
    tip.style.top = `${Math.max(0, py - 10)}px`;
  };
  cv.addEventListener("pointermove", (e) => {
    const h = at(e.offsetX, e.offsetY);
    if (!h) { tip.hidden = true; return; }
    show(h[0], h[1], e.offsetX, e.offsetY);
  });
  cv.addEventListener("pointerleave", () => { tip.hidden = true; });
  cv.addEventListener("focus", () => show(0, nb - 1, label + pw - 1, 0));
  cv.addEventListener("blur", () => { tip.hidden = true; });
  const plot = div("hist-plot");
  plot.append(cv, tip);
  wrap.append(plot);
  // The scale: below plan, at plan, above.
  const lg = div("hist-legend");
  const bar = document.createElement("span");
  bar.className = "ramp";
  bar.style.background = `linear-gradient(to right, ${PCT_RAMP.join(", ")})`;
  lg.append(document.createTextNode("0%"), bar, document.createTextNode("200% and more; grey at the plan (100%), the grey line ends the warm-up"));
  wrap.append(lg);
  return wrap;
}

// The numbers: each output and recipe over the measured part.
function historyTable(doc) {
  const wrap = div("hist-chart");
  wrap.append(div("hist-title", "Over the measured part"));
  const end = doc.t[doc.t.length - 1];
  const from = Math.min(doc.warmup_s, end), span = Math.max(1e-9, end - from);
  const tb = document.createElement("table");
  tb.className = "hist-table";
  const row = (cells, head) => {
    const tr = document.createElement("tr");
    cells.forEach((c, k) => {
      const td = document.createElement(head ? "th" : "td");
      td.textContent = c;
      if (k > 0) td.className = "num";
      tr.append(td);
    });
    tb.append(tr);
  };
  row(["", "machines", "planned /min", "measured /min", "of plan"], true);
  for (const o of doc.outputs || []) {
    const got = ((totalAt(doc.t, o.total, end) - totalAt(doc.t, o.total, from)) / span) * 60;
    row([`${o.item} (output)`, "", perMin(o.plan_per_s * 60), perMin(got), o.plan_per_s > 0 ? `${((100 * got) / (o.plan_per_s * 60)).toFixed(0)}%` : ""]);
  }
  const rs = (doc.recipes || []).map((r) => ({ r, pct: measuredPct(doc, r) }));
  rs.sort((a, b) => (a.pct ?? 1e9) - (b.pct ?? 1e9) || a.r.recipe.localeCompare(b.r.recipe));
  for (const { r, pct } of rs) {
    const got = ((totalAt(doc.t, r.total, end) - totalAt(doc.t, r.total, from)) / span) * 60;
    row([r.recipe, String(r.machines), perMin(r.plan_crafts_per_s * 60), perMin(got), pct == null ? "" : `${pct.toFixed(0)}%`]);
  }
  wrap.append(tb);
  return wrap;
}

$("#verdicts").addEventListener("click", async (ev) => {
  const b = ev.target.closest("button[data-lvcopy]");
  if (!b || !S.run) return;
  try {
    const t = await api(`/api/runs/${enc(S.run)}/file?path=${enc(b.dataset.lvcopy)}`);
    await navigator.clipboard.writeText(typeof t === "string" ? t.trim() : JSON.stringify(t));
    b.title = `copied ${b.dataset.lvcopy}`;
    b.classList.add("copied");
  } catch (e) {
    b.title = e.message;
  }
});

function runningPhases() {
  return S.detail ? S.detail.phases.filter((p) => p.state === "running").map((p) => p.phase) : [];
}

// --- phases --------------------------------------------------------------------------------------------------------

const PHASE_HELP = {
  plan: "Works out the machines and the flows between them (the production plan).",
  split: "Splits the plan into blocks, each laid out by itself.",
  blocks: "Searches a layout for every block; runs until its time is up or it is stopped.",
  reshape: "Searches the blocks far from the shape a floorplan of their real areas asks for again at that shape; the stitch then picks among every shape.",
  stitch: "Puts the blocks' layouts together into the factory, on command only; may run beside the block search and steers it.",
  merge: "Makes neighbouring blocks of the stitched factory one block, searched again from where they lie; kept when the factory gets smaller.",
  search: "Searches a layout for the whole job in one box.",
  emit: "Writes the result: the blueprint string and the files to check.",
  sim: "Runs the factory in the flow model.",
  check: "Builds the factory in the game and checks it.",
};
const LIMITED = new Set(["blocks", "reshape", "stitch", "merge", "search"]);

function renderPhases() {
  const d = S.detail;
  const queued = new Map();
  for (const q of d.queue || []) if (q.state === "queued" && !queued.has(q.phase)) queued.set(q.phase, q);
  $("#phases").innerHTML = d.phases
    .map((p, i) => {
      const q = queued.get(p.phase);
      const state = q ? "queued" : p.state;
      let buttons = "";
      if (p.state === "running") {
        buttons = `<button data-cmd="stop" data-to="${p.phase}" title="Finish the step under way and keep the best">Stop</button>
                   <button data-cmd="stop now" data-to="${p.phase}" class="danger" title="Stop at once, keeping the best so far">Stop now</button>
                   <button data-kill="${p.phase}" class="danger" title="${esc(KILL_TIP)}">Kill</button>`;
      } else if (q) {
        buttons = `<button data-cancel="${q.id}">Cancel</button>`;
      } else if (p.state !== "unavailable") {
        const again = ["done", "stopped", "failed", "stale"].includes(p.state);
        buttons = `<button data-start="${p.phase}">${again ? "Run again…" : "Start…"}</button>`;
      }
      let why = p.state === "stale" && p.changed && p.changed.length ? `changed since: ${p.changed.join(", ")}` : p.summary;
      if (p.phase === "stitch" && p.state !== "running" && d.blocks && d.blocks.length) {
        // What a stitch now would have: every block needs a layout.
        const have = d.blocks.filter((b) => b.layout).length;
        const note = have === d.blocks.length ? `all ${have} blocks have a layout` : `${have} of ${d.blocks.length} blocks have a layout`;
        why = why ? `${note}; last: ${why}` : note;
      }
      const tip = `${PHASE_HELP[p.phase] || ""}${why ? "\n\n" + why : ""}`;
      return `${i ? '<span class="phase-arrow">›</span>' : ""}<div class="phase ${state}${DV.phase === p.phase ? " sel" : ""}" data-phase="${p.phase}" title="${esc(tip + "\n\nClick for its details.")}">
        <div class="t"><span class="n">${esc(p.phase)}</span><span class="s">${esc(state)}</span></div>
        <div class="sum">${esc(why || "")}</div>
        <div class="b">${buttons}</div></div>`;
    })
    .join("");
}

$("#phases").addEventListener("click", async (ev) => {
  const b = ev.target.closest("button");
  if (!b) return;
  if (b.dataset.cmd) sendCommand(b.dataset.to, b.dataset.cmd);
  else if (b.dataset.kill) killPhase(b.dataset.kill);
  else if (b.dataset.cancel) {
    try { await post(`/api/queue/${b.dataset.cancel}/cancel`); } catch (e) { alert(e.message); }
    loadDetail();
  } else if (b.dataset.start) openPhaseOpts(b.dataset.start);
});

const KILL_TIP = "End the phase's process at once, whatever it is doing (when Stop does not stop it): what it saved before stays, what it was doing is lost";

// Kills a running phase's process at once (POST /api/runs/<run>/kill), after asking.
async function killPhase(phase) {
  if (!confirm(`Kill ${phase} now?\n\n${KILL_TIP}.`)) return;
  try {
    await post(`/api/runs/${enc(S.run)}/kill`, { phase });
  } catch (e) { alert(e.message); }
  loadDetail();
}

let optPhase = null;
function openPhaseOpts(phase) {
  optPhase = phase;
  $("#optPhase").textContent = phase;
  const limited = LIMITED.has(phase);
  $("#optLimit").closest("label").hidden = !limited;
  $("#optUntil").closest("label").hidden = !(phase === "blocks" || phase === "search" || phase === "merge" || phase === "stitch");
  $("#optThreads").closest("label").hidden = !limited && phase !== "plan";
  const checked = phase === "sim" || phase === "check";
  $("#optFresh").closest("label").hidden = !limited && phase !== "check";
  $("#optCheck").hidden = !checked;
  if (checked) openCheckForm(phase);
  $("#optLimit").value = "";
  $("#optUntil").checked = false;
  $("#optThreads").value = "";
  $("#optFresh").checked = false;
  const notes = {
    stitch: "Stitches the blocks' layouts as they are now" + (S.detail && S.detail.stitch_time
      ? `, then compacts for ${fmtS(S.detail.stitch_time.secs)} (${S.detail.stitch_time.why}); a limit sets another time.`
      : "."),
    merge: "Continues from the merges kept before, unless started fresh or the stitch has a new best.",
    reshape: "Refines what it reshaped before, unless started fresh.",
    sim: "Runs the emitted test copy in the flow model at this level: the game check's verdict in minutes.",
    check: "Runs the emitted test copy in a headless Factorio; goes on from its checkpoint unless started fresh.",
  };
  msg($("#optMsg"), notes[phase] || "");
  $("#phaseOpts").hidden = false;
}
$("#optCancel").addEventListener("click", () => { $("#phaseOpts").hidden = true; });
$("#optUntil").addEventListener("change", () => { $("#optLimit").disabled = $("#optUntil").checked; });
$("#optGo").addEventListener("click", async () => {
  const body = { phase: optPhase };
  const lim = parseFloat($("#optLimit").value);
  if (optPhase === "plan") {
    const th = parseInt($("#optThreads").value, 10);
    if (th > 0) body.threads = th;
  }
  if (LIMITED.has(optPhase)) {
    if ($("#optUntil").checked) body.until_stopped = true;
    else if (lim > 0) body.limit_s = lim;
    const th = parseInt($("#optThreads").value, 10);
    if (th > 0) body.threads = th;
    body.fresh = $("#optFresh").checked;
  }
  if (optPhase === "sim" || optPhase === "check") {
    if (!$("#cfLevel")) { msg($("#optMsg"), "the options are still loading", "bad"); return; }
    body.level = $("#cfLevel").value;
    body.check_flags = cfArgs();
    if (optPhase === "check") body.fresh = $("#optFresh").checked;
  }
  try {
    const r = await post(`/api/runs/${enc(S.run)}/start`, body);
    msg($("#optMsg"), `queued (#${r.queued})`, "ok");
    setTimeout(() => { $("#phaseOpts").hidden = true; }, 800);
    loadDetail();
  } catch (e) { msg($("#optMsg"), e.message, "bad"); }
});

// --- the sim and check phases' options: the help level and every option of the check -------------------------------
//
// Every option is a box, filled in with the level's value (the job's history interval for history-s). What goes to
// the phase is only what differs from that, as flags on top of the level's (the line under the boxes shows them). An
// option the level turns on cannot be turned off here (the level names the verdict): pick another level. For the sim,
// the options the flow model runs without (the script rules, meters and robots of levels 2 to 5) are greyed out and
// the game run's own settings are left out.

// /api/check-options, once: options, groups, levels (each option's value under each, the flags the model runs
// without).
let CHECK_OPTS = null;
// Options the phase gives itself: the run folder's job and ports, and --resume (the "fresh" box decides it).
const PHASE_SETS = new Set(["--job", "--ports", "--resume"]);
// Options in game seconds (a hint shows them in hours or minutes).
const CF_SECONDS = new Set(["warmup", "measure", "history_s", "seed_stop", "feed_stop", "kit_after", "quota_window",
  "loop_first", "loop_keep_time"]);
// The form: its phase, the job's checks section (level, history_s), and the boxes the user changed (kept when the
// level changes: field -> { v, on }).
const CF = { phase: null, job: {}, edits: {} };

async function openCheckForm(phase) {
  const box = $("#optCheck");
  box.innerHTML = '<span class="muted">loading the options…</span>';
  let job;
  try {
    if (!CHECK_OPTS) CHECK_OPTS = await api("/api/check-options");
    job = await fileJson(S.run, "job.json");
  } catch (e) { box.innerHTML = `<span class="msg bad">${esc(e.message)}</span>`; return; }
  if (optPhase !== phase) return;
  CF.phase = phase;
  CF.job = (job && job.checks) || {};
  CF.edits = {};
  const jobLevel = CHECK_OPTS.levels.some((l) => l.name === CF.job.level) ? CF.job.level : CHECK_OPTS.default_level;
  box.innerHTML = `<div class="cf-head">
      <label title="How much the check helps the factory along: L0 the blueprint as built, up to L5 every lack fed">level
        <select id="cfLevel">${CHECK_OPTS.levels.map((l) => `<option value="${l.name}">${esc(`${l.name} ${l.label}${l.name === jobLevel ? " (the job's)" : ""}`)}</option>`).join("")}</select></label>
      <span id="cfAbout" class="muted"></span>
      <span class="grow"></span>
      <button id="cfReset" type="button" title="Every box back to the level's value">reset to the level</button>
    </div>
    <div id="cfNote" class="cf-note"></div>
    <div id="cfGroups"></div>
    <div class="cf-sent">flags on top of the level's: <code id="cfSent"></code></div>`;
  $("#cfLevel").value = jobLevel;
  cfFill();
}

const cfLevel = () => CHECK_OPTS.levels.find((l) => l.name === $("#cfLevel").value);
const cfOption = (field) => CHECK_OPTS.options.find((o) => o.field === field);
const cfSame = (a, b) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null);

// An option's value as the form starts it: the level's, the job's history interval for history-s (which the phase
// applies unless told otherwise).
function cfStart(o, lv) {
  if (o.field === "history_s" && CF.job.history_s > 0) return CF.job.history_s;
  return lv.values[o.field];
}

function cfFill() {
  const lv = cfLevel();
  const sim = CF.phase === "sim";
  $("#cfAbout").textContent = lv.about;
  const out = lv.not_in_model;
  $("#cfNote").innerHTML = !sim ? "" : (out.length
    ? `<span class="cf-warn">The flow model runs without ${out.map((f) => `<code>${esc(f)}</code>`).join(" ")}: it builds the real parts, voids and starters, not the script rules, meters, feeding or robots, so its verdict at ${esc(lv.name)} is not the game's.</span> `
    : `The flow model builds and runs everything ${esc(lv.name)} sets. `) + "The options it runs without are greyed out.";
  const open = new Set([...document.querySelectorAll("#cfGroups details[open]")].map((d) => d.dataset.group));
  if (!open.size) open.add("run");
  $("#cfGroups").innerHTML = CHECK_OPTS.groups.filter((g) => !(sim && g.id === "game")).map((g) => {
    const os = CHECK_OPTS.options.filter((o) => o.group === g.id && !PHASE_SETS.has(o.flag));
    return `<details data-group="${g.id}"${open.has(g.id) ? " open" : ""}><summary>${esc(g.title)} <span class="cf-count muted"></span></summary>
      <div class="cf-grid">${os.map((o) => cfField(o, lv, sim)).join("")}</div></details>`;
  }).join("");
  // The user's own changes stay (where the new level leaves room for them).
  for (const [field, e] of Object.entries(CF.edits)) {
    const el = document.querySelector(`#cfGroups .cf-field[data-field="${field}"]`);
    if (!el) continue;
    const v = el.querySelector("[data-v]");
    const on = el.querySelector("[data-on]");
    if (on && !on.disabled && e.on !== undefined) on.checked = e.on;
    if (v && !(v.type === "checkbox" && v.disabled)) {
      if (v.type === "checkbox") v.checked = e.v;
      else if (!(on && on.disabled && e.on === false)) v.value = e.v;
    }
  }
  cfUpdate();
}

function cfField(o, lv, sim) {
  const v = cfStart(o, lv);
  const fromLevel = !cfSame(lv.values[o.field], o.default);
  const off = sim && !o.model;
  const id = `cf_${o.field}`;
  const dis = off ? " disabled" : "";
  const choices = (sel) => (sel == null && o.kind === "choice" ? '<option value="">none</option>' : "")
    + o.choices.map((c) => `<option${c === sel ? " selected" : ""}>${esc(c)}</option>`).join("");
  let input;
  switch (o.kind) {
    case "flag":
      // (On under the level: the level names the verdict, so it stays on.)
      input = `<input type="checkbox" data-v id="${id}"${v ? " checked" : ""}${v || off ? " disabled" : ""}>`;
      break;
    case "float":
    case "int":
      input = `<input type="number" step="${o.kind === "int" ? 1 : "any"}" data-v id="${id}" value="${v ?? ""}" placeholder="none"${dis}>`;
      break;
    case "choice":
      input = `<select data-v id="${id}"${dis}>${choices(v)}</select>`;
      break;
    case "opt_float":
    case "opt_int":
    case "opt_choice": {
      // On or off, and its value (the option's const when turned on without one).
      const on = v != null;
      const val = on ? v : o.const;
      const vd = on && !off ? "" : " disabled";
      const inner = o.kind === "opt_choice"
        ? `<select data-v${vd}>${choices(val)}</select>`
        : `<input type="number" step="${o.kind === "opt_int" ? 1 : "any"}" data-v value="${val}"${vd}>`;
      input = `<input type="checkbox" data-on id="${id}"${on ? " checked" : ""}${on || off ? " disabled" : ""}>${inner}`;
      break;
    }
    default: // str; append (given once for each value)
      input = `<input type="text" data-v id="${id}" value="${esc(Array.isArray(v) ? v.join(" ") : v ?? "")}" placeholder="${o.kind === "append" ? "X,Y …" : "none"}"${dis}>`;
  }
  const unit = CF_SECONDS.has(o.field) ? '<span class="cf-unit muted"></span>' : "";
  const tip = `${o.flag}: ${o.help}${off ? "\n\nThe flow model runs without it." : ""}${fromLevel ? `\n\n${lv.name} sets it.` : ""}`;
  return `<div class="cf-field${off ? " off" : ""}${fromLevel ? " level" : ""}" data-field="${o.field}" title="${esc(tip)}">
    <label for="${id}" class="cf-name">${esc(o.flag.slice(2))}${fromLevel ? ` <span class="cf-tag">${esc(lv.name)}</span>` : ""}</label>
    <div class="cf-row">${input}${unit}</div>
    <div class="cf-help">${esc(o.help)}</div></div>`;
}

// The flags one box gives on top of the level's: none while it holds the value the form started with.
function cfFieldArgs(el, lv) {
  if (el.classList.contains("off")) return [];
  const o = cfOption(el.dataset.field);
  const start = cfStart(o, lv);
  const v = el.querySelector("[data-v]");
  const on = el.querySelector("[data-on]");
  const t = v && v.type !== "checkbox" ? v.value.trim() : "";
  switch (o.kind) {
    case "flag":
      return v.checked && !start ? [o.flag] : [];
    case "float":
    case "int":
      return t !== "" && Number(t) !== Number(start) ? [o.flag, t] : [];
    case "choice":
      return t !== (start ?? "") ? [o.flag, t] : [];
    case "opt_float":
    case "opt_int":
    case "opt_choice":
      if (!on.checked) return [];
      if (t === "") return start == null ? [o.flag] : [];
      return start == null || String(t) !== String(start) ? [o.flag, t] : [];
    case "append":
      return t.split(/\s+/).filter(Boolean).flatMap((x) => (start || []).includes(x) ? [] : [o.flag, x]);
    default:
      return t !== (start ?? "") && t !== "" ? [o.flag, t] : [];
  }
}

// Every box's flags, in the options' order (a list: a value may hold spaces).
function cfArgs() {
  const lv = cfLevel();
  return [...document.querySelectorAll("#cfGroups .cf-field")].flatMap((el) => cfFieldArgs(el, lv));
}

function cfHint(s) {
  if (!(s > 0)) return "";
  return s >= 3600 ? `${+(s / 3600).toFixed(2)} h` : s >= 60 ? `${+(s / 60).toFixed(1)} min` : `${s} s`;
}

// Marks the changed boxes, counts them by group, shows the hours and the flags that go.
function cfUpdate() {
  const lv = cfLevel();
  for (const d of document.querySelectorAll("#cfGroups details")) {
    let level = 0;
    let changed = 0;
    for (const el of d.querySelectorAll(".cf-field")) {
      const ch = cfFieldArgs(el, lv).length > 0;
      el.classList.toggle("changed", ch);
      changed += ch;
      level += el.classList.contains("level");
      const u = el.querySelector(".cf-unit");
      if (u) {
        const v = el.querySelector("[data-v]");
        u.textContent = v.value.trim() === "" ? "" : `s = ${cfHint(Number(v.value))}`;
      }
    }
    d.querySelector(".cf-count").textContent = [level ? `${level} set by ${lv.name}` : "", changed ? `${changed} changed` : ""]
      .filter(Boolean).join(" · ");
  }
  const args = cfArgs();
  $("#cfSent").textContent = args.length ? args.map((a) => (/\s/.test(a) ? `"${a}"` : a)).join(" ") : `none: ${lv.name} as it is`;
}

$("#optCheck").addEventListener("change", (ev) => {
  if (ev.target.id === "cfLevel") { cfFill(); return; }
  cfInput(ev);
});
$("#optCheck").addEventListener("input", cfInput);
$("#optCheck").addEventListener("click", (ev) => {
  if (ev.target.id !== "cfReset") return;
  CF.edits = {};
  cfFill();
});
function cfInput(ev) {
  const el = ev.target.closest(".cf-field");
  if (!el) return;
  const on = el.querySelector("[data-on]");
  const v = el.querySelector("[data-v]");
  if (on && ev.target === on) v.disabled = !on.checked;
  CF.edits[el.dataset.field] = { v: v.type === "checkbox" ? v.checked : v.value, on: on ? on.checked : undefined };
  cfUpdate();
}

// --- commands ------------------------------------------------------------------------------------------------------

function renderCmdTargets() {
  const sel = $("#cmdTo");
  const cur = sel.value;
  const rs = runningPhases();
  sel.innerHTML = rs.map((p) => `<option>${p}</option>`).join("") + `<option value="*">any phase</option>`;
  if (rs.includes(cur) || cur === "*") sel.value = cur;
}

async function sendCommand(to, text) {
  const local = { id: "local" + Date.now(), to, text, state: "sent", t: Date.now() / 1000 };
  try {
    const r = await post(`/api/runs/${enc(S.run)}/command`, { to, text });
    const c = S.cmds.get(r.id) || {};
    // The phase's answer may be here already (it reads commands ten times a second).
    S.cmds.set(r.id, { ...local, ...c, id: r.id, text, to, state: c.state || "sent" });
  } catch (e) {
    S.cmds.set(local.id, { ...local, state: "refused", message: e.message });
  }
  cmdsDirty();
}
$("#cmdForm").addEventListener("submit", (ev) => {
  ev.preventDefault();
  const text = $("#cmdText").value.trim();
  if (!text) return;
  sendCommand($("#cmdTo").value, text);
  $("#cmdText").value = "";
});

let cmdsQueued = false;
function cmdsDirty() {
  if (cmdsQueued) return;
  cmdsQueued = true;
  requestAnimationFrame(() => { cmdsQueued = false; renderCmds(); });
}
function renderCmds() {
  const rows = [...S.cmds.values()].sort((a, b) => b.t - a.t).slice(0, 30);
  $("#cmds tbody").innerHTML = rows
    .map((c) => `<tr><td class="muted">${clock(c.t)}</td><td>${esc(c.to || "")}</td><td>${esc(c.text || "")}</td>
      <td class="state ${c.state}">${c.state}</td><td>${esc(c.message || "")}</td></tr>`)
    .join("") || `<tr><td class="muted">Commands to a running phase and their answers show here.</td></tr>`;
}

// --- live status ---------------------------------------------------------------------------------------------------

let statusQueued = false;
function statusDirty() {
  if (statusQueued) return;
  statusQueued = true;
  requestAnimationFrame(() => { statusQueued = false; renderStatus(); });
}

function renderStatus() {
  const running = runningPhases();
  const ctl = [];
  const parts = [];
  let line = "";
  for (const phase of running) {
    const st = S.status[phase];
    const s = st && st.s;
    if (phase === "blocks" && s && s.blocks) {
      const total = s.left < 0 ? 0 : s.elapsed + s.left;
      line = `${s.phase} · ${fmtS(s.elapsed)} in · ${s.left < 0 ? "until stopped" : fmtS(s.left) + " left"} · ${s.lanes} lanes, ${s.threads} threads${s.paused ? " · paused" : ""}${s.stopping ? " · stopping" : ""}`;
      ctl.push(`<span class="grp">${s.paused ? '<button data-c="resume">Resume</button>' : '<button data-c="pause">Pause</button>'}</span>
        <span class="grp">limit <button data-c="limit +300">+5 min</button><button data-c="limit +1800">+30 min</button><button data-c="limit -300">−5 min</button><button data-c="limit none" title="Until stopped">∞</button></span>
        <span class="grp">lanes <button data-c="lanes ${Math.max(1, s.lanes - 1)}">−</button><button data-c="lanes ${s.lanes + 1}">+</button></span>
        <span class="grp"><button data-c="focus off">Focus off</button></span>`);
      parts.push(total ? `<div class="bar"><div style="width:${(100 * s.elapsed / total).toFixed(1)}%"></div></div>` : "");
      parts.push(blocksTable(s));
    } else if (phase === "search" && s) {
      const total = s.left < 0 ? 0 : s.elapsed + s.left;
      line = `${fmtS(s.elapsed)} in · ${s.left < 0 ? "until stopped" : fmtS(s.left) + " left"} · ${S.trials.search || 0} trials seen`;
      ctl.push(`<span class="grp">limit <button data-c="limit +300">+5 min</button><button data-c="limit +1800">+30 min</button><button data-c="limit none" title="Until stopped">∞</button></span>`);
      parts.push(total ? `<div class="bar"><div style="width:${(100 * s.elapsed / total).toFixed(1)}%"></div></div>` : "");
      parts.push(`<div class="kv"><span>best</span><span>${s.best ? `${s.best.w} × ${s.best.h} (${s.best.w * s.best.h} tiles), score ${(+s.best.score).toFixed(1)}` : "none yet"}</span></div>`);
    } else if (s && s.what !== undefined) {
      // A phase's own status (reshape, merge): its time, the step under way, a few figures.
      const total = s.left < 0 ? 0 : s.elapsed + s.left;
      // (No "left": a phase that runs to its end, as the plan does.)
      line = `${phase} · ${fmtS(s.elapsed)} in${s.left == null ? "" : ` · ${s.left < 0 ? "until stopped" : fmtS(s.left) + " left"}`}`;
      parts.push(total ? `<div class="bar"><div style="width:${(100 * s.elapsed / total).toFixed(1)}%"></div></div>` : "");
      parts.push(`<div class="kv"><span>now</span><span>${esc(s.what || "…")}</span></div>`);
      for (const [k, v] of s.rows || []) parts.push(`<div class="kv"><span>${esc(k)}</span><span>${esc(v)}</span></div>`);
    } else {
      const last = [...S.log].reverse().find((l) => l.phase === phase);
      parts.push(`<div class="kv"><span>${esc(phase)}</span><span>${last ? esc(last.text) : "running"}</span></div>`);
    }
    ctl.push(`<span class="grp" data-to="${phase}"><button data-c="stop" title="${esc(phase)}: finish the step under way and keep the best">Stop ${esc(phase)}</button><button data-c="stop now" class="danger" title="Stop at once, keeping the best so far">now</button><button data-kill="${phase}" class="danger" title="${esc(KILL_TIP)}">kill</button></span>`);
  }
  if (!running.length) {
    parts.push(`<div class="muted" style="padding:6px 0">No phase of this run is running. Start one from the phases above.</div>`);
  }
  $("#statusLine").textContent = line;
  $("#controls").innerHTML = ctl.join("");
  $("#status").innerHTML = parts.join("");
}

function blocksTable(s) {
  const rows = s.blocks.map((b) => {
    const id = b.variant ? `${b.block}:${b.variant}` : `${b.block}`;
    const name = b.variant ? `${b.block} · ×${(+b.factor).toFixed(2)}` : `${b.block}`;
    const size = b.w ? `${b.w}×${b.h}` : "—";
    const first = b.first_w && (b.first_w !== b.w || b.first_h !== b.h) ? `<span class="muted"> from ${b.first_w}×${b.first_h}</span>` : "";
    const skip = b.state === "skipped" ? `<button data-c="unskip ${id}">unskip</button>` : `<button data-c="skip ${id}" title="No more search time for it">skip</button>`;
    const tip = `${b.machines} machines, weight ${(+b.weight).toFixed(1)}; ${b.turns} turns, ${b.stalls} without a better layout${b.critical ? "; sets the factory's size (the last stitch)" : ""}`;
    return `<tr class="${b.critical ? "crit" : ""} ${b.threads ? "busy" : ""}" title="${esc(tip)}">
      <td>${name}</td><td class="st-${esc(b.state)}">${esc(b.state)}</td><td>${size}${first}</td>
      <td>${b.threads || ""}</td><td>${fmtS(b.spent)}</td><td>${b.since_better < 0 ? "—" : fmtS(b.since_better)}</td>
      <td><button data-c="focus ${id}" title="Every lane on it until focus off">focus</button>${skip}</td></tr>`;
  });
  return `<table><thead><tr><th>block</th><th>state</th><th>size</th><th title="threads on it now">thr.</th><th title="search time it has had">search</th><th title="since its last better layout">better</th><th></th></tr></thead><tbody>${rows.join("")}</tbody></table>`;
}

$("#statusPanel").addEventListener("click", (ev) => {
  const k = ev.target.closest("button[data-kill]");
  if (k) { killPhase(k.dataset.kill); return; }
  const b = ev.target.closest("button[data-c]");
  if (!b) return;
  const grp = b.closest("[data-to]");
  const to = grp ? grp.dataset.to : guessTarget(b.dataset.c);
  sendCommand(to, b.dataset.c);
});
function guessTarget(c) {
  const rs = runningPhases();
  if (/^(pause|resume|lanes|focus|skip|unskip)/.test(c)) return "blocks";
  if (c.startsWith("limit")) return rs.includes("blocks") ? "blocks" : rs.includes("search") ? "search" : "*";
  return "*";
}

// --- log -----------------------------------------------------------------------------------------------------------

function pushLog(l) {
  S.log.push(l);
  if (S.log.length > 20000) S.log.splice(0, 5000);
  const key = l.job ? `job:${l.job}` : `phase:${l.phase}`;
  const sel = $("#logFilter");
  if (l.phase && !sel.querySelector(`option[value="phase:${CSS.escape(l.phase)}"]`)) sel.insertAdjacentHTML("beforeend", `<option value="phase:${esc(l.phase)}">${esc(l.phase)}</option>`);
  if (l.job && !sel.querySelector(`option[value="${CSS.escape(key)}"]`)) sel.insertAdjacentHTML("beforeend", `<option value="${esc(key)}">${esc(l.phase)} ${esc(l.job)}</option>`);
  if (!S.logDirty) { S.logDirty = true; requestAnimationFrame(renderLog); }
}
function renderLog() {
  S.logDirty = false;
  const f = $("#logFilter").value;
  const pre = $("#log");
  const lines = S.log.filter((l) => !f || (f.startsWith("job:") ? "job:" + l.job === f : "phase:" + l.phase === f));
  pre.innerHTML = lines
    .slice(-1500)
    .map((l) => `<span class="muted">${clock(l.t)}</span> <span class="${l.cls || ""}">${esc(l.phase)}${l.job ? " " + esc(l.job) : ""}</span> ${esc(l.text)}`)
    .join("\n");
  if ($("#logFollow").checked) pre.scrollTop = pre.scrollHeight;
}
$("#logFilter").addEventListener("change", renderLog);

// --- layouts -------------------------------------------------------------------------------------------------------

function layoutLabel(file) {
  const m = file.match(/^blocks\/block_(\d+)\//);
  if (m) return `block ${m[1]}`;
  const r = file.match(/^reshape\/block_(\d+)\//);
  if (r) return `block ${r[1]} reshaped`;
  const g = file.match(/^merge\/\d+_blocks_(\d+)_(\d+)\//);
  if (g) return `blocks ${g[1]} and ${g[2]} merged`;
  if (file.startsWith("merge/result")) return "factory (merge)";
  if (file.startsWith("stitch/result")) return "factory (stitch)";
  if (file.startsWith("stitch/last")) return "last stitch, not valid";
  if (file.startsWith("search/")) return "search best";
  if (file.startsWith("emit/")) return "emitted result";
  const d = file.match(/^diag\/([^/]+)\//);
  if (d) return `diag: ${d[1].replace(/_/g, " ")}`;
  return file;
}

function knownLayouts() {
  const m = new Map();
  for (const l of (S.detail && S.detail.layouts) || []) m.set(l.file, l.modified);
  for (const [f, l] of S.layouts) m.set(f, Math.max(m.get(f) || 0, l.t));
  return m;
}

function renderLayoutPick() {
  const sel = $("#layoutPick");
  const cur = sel.value;
  const ls = [...knownLayouts().keys()].sort((a, b) => layoutOrder(a) - layoutOrder(b) || a.localeCompare(b, undefined, { numeric: true }));
  sel.innerHTML = `<option value="">newest, following</option>` + ls.map((f) => `<option value="${esc(f)}">${esc(layoutLabel(f))}</option>`).join("");
  sel.value = ls.includes(cur) ? cur : "";
}
function layoutOrder(f) {
  return f.startsWith("emit/") ? 0 : f.startsWith("merge/result") ? 1 : f.startsWith("stitch/result") ? 2 : f.startsWith("search/") ? 3 : f.startsWith("stitch/last") ? 4 : 5;
}

function newestLayout() {
  let best = null, bt = -1;
  for (const [f, t] of knownLayouts()) {
    // (A stitch that is not valid is shown only when picked.)
    if (f.startsWith("stitch/last")) continue;
    if (t > bt) { bt = t; best = f; }
  }
  return best;
}

function pickLayout(fresh) {
  const want = $("#layoutPick").value || newestLayout();
  if (!want) { view.file = null; view.data = null; setInfo("no layout yet"); requestDraw(); return; }
  if (want !== view.file || fresh) loadLayout(want, want !== view.file);
}
$("#layoutPick").addEventListener("change", () => pickLayout(true));

let layoutTimer = null;
function layoutEvent(file) {
  if (![...$("#layoutPick").options].some((o) => o.value === file)) renderLayoutPick();
  const following = !$("#layoutPick").value;
  if (file === view.file || (following && !file.startsWith("stitch/last"))) {
    // (Several in a second while a search improves: only the last is loaded.)
    clearTimeout(layoutTimer);
    layoutTimer = setTimeout(() => loadLayout(file, file !== view.file), 250);
  }
}

async function loadLayout(file, refit) {
  const name = S.run;
  let d;
  try { d = await api(`/api/runs/${enc(name)}/file?path=${enc(file)}`); } catch (e) { setInfo(`${file}: ${e.message}`); return; }
  if (S.run !== name) return;
  const sameBox = view.data && view.data.w === d.w && view.data.h === d.h;
  view.file = file;
  setLayout(d);
  if (refit || !view.fitted || !sameBox) fitView();
  requestDraw();
}

function setInfo(t) { $("#layoutInfo").textContent = t; }

// --- drawing -------------------------------------------------------------------------------------------------------

const cv = $("#view");
const ctx = cv.getContext("2d");
const view = { file: null, data: null, scale: 20, ox: 20, oy: 20, fitted: false, highlight: null };

const DIRS = { N: [0, -1], E: [1, 0], S: [0, 1], W: [-1, 0] };
const ROT = { N: 0, E: Math.PI / 2, S: Math.PI, W: -Math.PI / 2 };
const LEFT = { N: "W", E: "N", S: "E", W: "S" };
const RIGHT = { N: "E", E: "S", S: "W", W: "N" };
const OPP = { N: "S", E: "W", S: "N", W: "E" };

// Belt tiers: colour, item speed (tiles per second; a lane carries 4 items per tile when full).
const TIERS = {
  "": { col: "#e0b02a", speed: 1.875 },
  "fast-": { col: "#d8462f", speed: 3.75 },
  "express-": { col: "#3d8ee0", speed: 5.625 },
  "turbo-": { col: "#5cbd4c", speed: 7.5 },
};
function tier(name) {
  const m = name.match(/^(fast-|express-|turbo-)/);
  return TIERS[m ? m[1] : ""];
}
function hashColor(s) {
  let h = 0;
  for (const c of s) h = (h * 31 + c.charCodeAt(0)) | 0;
  return `hsl(${Math.abs(h) % 360} 45% 60%)`;
}
const FLUID_COLORS = { water: "#3a7fd0", "crude-oil": "#3b2a1f", "heavy-oil": "#a0521d", "light-oil": "#d8a030", "petroleum-gas": "#7d4a9a", "sulfuric-acid": "#c8d040", lubricant: "#3fa34a", steam: "#c8ccd0" };

// Icons from the game's files, when the server has them; else coloured dots and text.
const icons = new Map();
let haveIcons = false;
function icon(name) {
  if (!name || !haveIcons) return null;
  let e = icons.get(name);
  if (!e) {
    e = { img: new Image(), ok: false };
    e.img.onload = () => { e.ok = true; requestDraw(); };
    e.img.onerror = () => { e.ok = false; };
    e.img.src = `/api/icon/${enc(name)}`;
    icons.set(name, e);
  }
  return e.ok ? e.img : null;
}
function drawIcon(img, cx, cy, size) {
  // (Game icons are mipmapped strips: the first square is the full-size one.)
  const s = img.naturalHeight;
  ctx.drawImage(img, 0, 0, s, s, cx - size / 2, cy - size / 2, size, size);
}

/** The layout as drawn: entities, the tiles they cover, belt pieces with their shape and place along their line. */
function setLayout(d) {
  const ents = d.entities.map((e) => ({ ...e, w: e.w || 1, h: e.h || 1 }));
  const grid = new Map();
  for (const e of ents) for (let dx = 0; dx < e.w; dx++) for (let dy = 0; dy < e.h; dy++) grid.set(`${e.x + dx},${e.y + dy}`, e);
  const at = (x, y) => grid.get(`${x},${y}`);
  const BELTY = new Set(["BELT", "UG_IN", "UG_OUT", "SPLITTER", "LOADER_IN", "LOADER_OUT"]);

  // Belt pieces: one per tile (a splitter has two).
  const pieces = new Map();
  for (const e of ents) {
    if (!BELTY.has(e.kind)) continue;
    for (let dx = 0; dx < e.w; dx++) for (let dy = 0; dy < e.h; dy++) {
      const x = e.x + dx, y = e.y + dy;
      pieces.set(`${x},${y}`, { e, x, y, dir: e.dir, curve: 0, pos: null, next: null, len: 1 });
    }
  }
  const outputsInto = (p, x, y) => {
    // A piece pushes into the tile ahead of it (an underground entrance pushes below ground).
    if (p.e.kind === "UG_IN") return false;
    const [dx, dy] = DIRS[p.dir];
    return p.x + dx === x && p.y + dy === y;
  };
  for (const p of pieces.values()) {
    if (p.e.kind !== "BELT") continue;
    const [bx, by] = DIRS[OPP[p.dir]];
    const behind = pieces.get(`${p.x + bx},${p.y + by}`);
    if (behind && outputsInto(behind, p.x, p.y)) continue;
    const [lx, ly] = DIRS[LEFT[p.dir]], [rx, ry] = DIRS[RIGHT[p.dir]];
    const l = pieces.get(`${p.x + lx},${p.y + ly}`), r = pieces.get(`${p.x + rx},${p.y + ry}`);
    const fromL = l && outputsInto(l, p.x, p.y), fromR = r && outputsInto(r, p.x, p.y);
    if (fromL && !fromR) p.curve = -1; // comes in from the left side, turns
    else if (fromR && !fromL) p.curve = 1;
  }
  // Where each piece's items go next: the tile ahead, or an entrance's exit.
  for (const p of pieces.values()) {
    const [dx, dy] = DIRS[p.dir];
    if (p.e.kind === "UG_IN") {
      for (let k = 1; k <= 12; k++) {
        const q = pieces.get(`${p.x + dx * k},${p.y + dy * k}`);
        if (q && q.e.kind === "UG_OUT" && q.e.name === p.e.name && q.dir === p.dir) { p.next = q; p.len = k; q.pair = p; break; }
      }
    } else {
      const q = pieces.get(`${p.x + dx},${p.y + dy}`);
      if (q && q.e.kind !== "UG_OUT" && q.dir !== OPP[p.dir]) p.next = q;
    }
  }
  // Each piece's place along its line (tiles from where the line ends), so items run on from tile to tile.
  const posOf = (p) => {
    if (p.pos !== null) return p.pos;
    p.pos = 0; // (guards a loop)
    p.pos = p.next ? posOf(p.next) - p.len : 0;
    return p.pos;
  };
  for (const p of pieces.values()) posOf(p);

  // Pipes: which neighbours each connects to.
  const PIPEY = new Set(["PIPE", "PIPE_UG", "INFINITY_PIPE", "TANK", "VALVE"]);
  const pipes = [];
  for (const e of ents) {
    if (e.kind !== "PIPE" && e.kind !== "INFINITY_PIPE") continue;
    const links = [];
    for (const [k, [dx, dy]] of Object.entries(DIRS)) {
      const n = at(e.x + dx, e.y + dy);
      if (n && PIPEY.has(n.kind) && (n.net == null || e.net == null || n.net === e.net)) links.push(k);
      else if (n && n.kind === "MACHINE" && e.net != null) links.push(k);
    }
    pipes.push({ e, links });
  }

  const ports = [];
  for (const p of (d.ports && d.ports.inputs) || []) ports.push({ ...p, out: false });
  for (const p of (d.ports && d.ports.outputs) || []) ports.push({ ...p, out: true });

  let x0 = 0, y0 = 0, x1 = d.w, y1 = d.h;
  for (const p of ports) { x0 = Math.min(x0, p.x); y0 = Math.min(y0, p.y); x1 = Math.max(x1, p.x + 1); y1 = Math.max(y1, p.y + 1); }
  view.data = d;
  view.ents = ents;
  view.grid = grid;
  view.pieces = [...pieces.values()];
  view.pipes = pipes;
  view.ports = ports;
  view.bounds = { x0, y0, x1, y1 };
  const errs = (d.errors || []).length;
  setInfo(`${layoutLabel(view.file)}: ${d.w} × ${d.h} (${d.w * d.h} tiles) · ${ents.filter((e) => e.kind === "MACHINE").length} machines · ${d.counts ? d.counts.belts : 0} belts${errs ? ` · ${errs} errors` : ""}`);
  renderLegend();
}

function renderLegend() {
  const d = view.data;
  if (!d) { $("#legend").innerHTML = ""; return; }
  const nets = Object.entries(d.nets || {}).sort((a, b) => a[1].item.localeCompare(b[1].item));
  const items = nets.map(([id, n]) => {
    const col = n.fluid ? FLUID_COLORS[n.item] || hashColor(n.item) : hashColor(n.item);
    const sel = view.highlight === +id ? ' style="outline:1px solid var(--accent)"' : "";
    return `<span data-net="${id}"${sel} title="net ${id}: ${esc(n.item)}, ${fmtRate(n.rate)}/s planned on ${n.belts} ${n.fluid ? "pipe" : "belt"}${n.belts > 1 ? "s" : ""}; click to pick it out"><i style="background:${col}"></i>${esc(n.item)} <span class="muted">${fmtRate(n.rate)}/s</span></span>`;
  });
  const errs = (d.errors || []).map((e) => `<span style="color:var(--bad)" title="${esc(e.message)}">✖ ${esc(e.type)} at (${e.x}, ${e.y})</span>`);
  const notes = (d.notes || []).map((n) => `<span class="muted">${esc(n)}</span>`);
  $("#legend").innerHTML = items.concat(errs, notes).join("");
}
$("#legend").addEventListener("click", (ev) => {
  const s = ev.target.closest("[data-net]");
  if (!s) return;
  view.highlight = view.highlight === +s.dataset.net ? null : +s.dataset.net;
  renderLegend();
  requestDraw();
});

function resizeCanvas() {
  const r = cv.getBoundingClientRect();
  const dpr = window.devicePixelRatio || 1;
  if (!r.width) return;
  cv.width = Math.round(r.width * dpr);
  cv.height = Math.round(r.height * dpr);
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
}
function fitView() {
  if (!view.bounds) return;
  const r = cv.getBoundingClientRect();
  const b = view.bounds;
  // Room for the port labels beside the box.
  const padX = 150, padY = 40;
  const s = Math.min((r.width - 2 * padX) / (b.x1 - b.x0), (r.height - 2 * padY) / (b.y1 - b.y0));
  view.scale = Math.max(1, Math.min(48, s));
  view.ox = (r.width - (b.x1 - b.x0) * view.scale) / 2 - b.x0 * view.scale;
  view.oy = (r.height - (b.y1 - b.y0) * view.scale) / 2 - b.y0 * view.scale;
  view.fitted = true;
}

let drawQueued = false;
function requestDraw() {
  if (drawQueued) return;
  drawQueued = true;
  requestAnimationFrame(() => { drawQueued = false; draw(performance.now() / 1000); });
}
// While something moves, draw about 30 times a second (only when the page and the runs tab are shown).
let lastFrame = 0;
function tick(now) {
  requestAnimationFrame(tick);
  const moving = view.data && $("#animate").checked && tab === "runs" && !document.hidden;
  if (!moving || now - lastFrame < 33) return;
  lastFrame = now;
  draw(now / 1000);
}
requestAnimationFrame(tick);

function draw(t) {
  const r = cv.getBoundingClientRect();
  const W = r.width, H = r.height;
  ctx.clearRect(0, 0, W, H);
  const d = view.data;
  if (!d) {
    ctx.fillStyle = "#9aa0a8";
    ctx.font = "13px system-ui, sans-serif";
    ctx.fillText($("#layoutInfo").textContent || "no layout", 16, 24);
    return;
  }
  const s = view.scale;
  const sx = (x) => view.ox + x * s, sy = (y) => view.oy + y * s;
  // Only what is in sight.
  const vx0 = Math.floor(-view.ox / s) - 2, vy0 = Math.floor(-view.oy / s) - 2;
  const vx1 = Math.ceil((W - view.ox) / s) + 2, vy1 = Math.ceil((H - view.oy) / s) + 2;
  const seen = (e) => e.x + e.w >= vx0 && e.x <= vx1 && e.y + e.h >= vy0 && e.y <= vy1;
  const hl = view.highlight;
  const dim = (e) => hl != null && e.net !== hl;

  // The box: ground, and the grid when zoomed in.
  ctx.fillStyle = "#34342c";
  ctx.fillRect(sx(0), sy(0), d.w * s, d.h * s);
  if (s >= 10) {
    ctx.strokeStyle = "#ffffff0d";
    ctx.lineWidth = 1;
    ctx.beginPath();
    for (let x = Math.max(0, vx0); x <= Math.min(d.w, vx1); x++) { ctx.moveTo(sx(x) + 0.5, sy(0)); ctx.lineTo(sx(x) + 0.5, sy(d.h)); }
    for (let y = Math.max(0, vy0); y <= Math.min(d.h, vy1); y++) { ctx.moveTo(sx(0), sy(y) + 0.5); ctx.lineTo(sx(d.w), sy(y) + 0.5); }
    ctx.stroke();
  }
  ctx.strokeStyle = "#6a6a5a";
  ctx.strokeRect(sx(0) - 0.5, sy(0) - 0.5, d.w * s + 1, d.h * s + 1);

  const animate = $("#animate").checked;
  const tt = animate ? t : 0;

  // Pipes under everything.
  for (const p of view.pipes) {
    const e = p.e;
    if (!seen(e)) continue;
    ctx.globalAlpha = dim(e) ? 0.25 : 1;
    drawPipe(e, p.links, sx(e.x), sy(e.y), s);
  }
  // Belts.
  for (const p of view.pieces) {
    if (p.x < vx0 || p.x > vx1 || p.y < vy0 || p.y > vy1) continue;
    ctx.globalAlpha = dim(p.e) ? 0.25 : 1;
    drawBeltPiece(p, sx(p.x), sy(p.y), s, tt);
  }
  ctx.globalAlpha = 1;
  // Splitters on top of their belt pieces.
  for (const e of view.ents) if (e.kind === "SPLITTER" && seen(e)) { ctx.globalAlpha = dim(e) ? 0.25 : 1; drawSplitter(e, sx(e.x), sy(e.y), s); }
  ctx.globalAlpha = 1;
  // Items on belts.
  if ($("#showItems").checked && s >= 5) {
    for (const p of view.pieces) {
      if (p.x < vx0 || p.x > vx1 || p.y < vy0 || p.y > vy1 || dim(p.e)) continue;
      drawItems(p, sx(p.x), sy(p.y), s, tt);
    }
  }
  // Everything else.
  const labels = $("#showLabels").checked;
  for (const e of view.ents) {
    if (!seen(e)) continue;
    const k = e.kind;
    if (k === "BELT" || k === "UG_IN" || k === "UG_OUT" || k === "SPLITTER" || k === "PIPE" || k === "INFINITY_PIPE") continue;
    ctx.globalAlpha = hl != null && e.net !== hl && k !== "MACHINE" ? 0.3 : 1;
    const x = sx(e.x), y = sy(e.y), w = e.w * s, h = e.h * s;
    if (k === "MACHINE") drawMachine(e, x, y, w, h, s, labels);
    else if (k === "INSERTER") drawInserter(e, x, y, s);
    else if (k === "POLE") drawPole(e, x, y, w, h, s);
    else if (k === "PIPE_UG") drawPipeUg(e, x, y, s);
    else if (k === "BEACON") box(x, y, w, h, "#6b5a8e", "#a48fd0", e.name, s, labels);
    else if (k === "TANK") box(x, y, w, h, fluidCol(e) || "#5d6670", "#9aa3ad", e.name, s, labels);
    else if (k === "CHEST") box(x, y, w, h, "#7a5a32", "#b08850", "", s, false);
    else if (k === "INFINITY_CHEST") box(x, y, w, h, "#8a3a7a", "#d070c0", "", s, false);
    else if (k === "LOADER_IN" || k === "LOADER_OUT") box(x, y, w, h, "#555", "#999", "", s, false);
    else if (k === "VALVE") drawValve(e, x, y, s);
    else box(x, y, w, h, "#555", "#999", e.name, s, labels);
  }
  ctx.globalAlpha = 1;
  // Blocks, ports, errors.
  if (d.blocks) {
    ctx.lineWidth = 2;
    ctx.setLineDash([6, 4]);
    ctx.strokeStyle = "#e08a2c";
    ctx.fillStyle = "#e08a2c";
    ctx.font = "bold 12px system-ui, sans-serif";
    ctx.textAlign = "left";
    ctx.textBaseline = "top";
    for (const b of d.blocks) {
      ctx.strokeRect(sx(b.x), sy(b.y), b.w * s, b.h * s);
      if (b.w * s > 50) ctx.fillText("block " + b.block, sx(b.x) + 4, sy(b.y) + 3);
    }
    ctx.setLineDash([]);
  }
  drawPorts();
  if ($("#showErrors").checked) {
    for (const e of d.errors || []) {
      const cx = sx(e.x + 0.5), cy = sy(e.y + 0.5), rr = Math.max(6, s * 0.7);
      ctx.strokeStyle = "#ff4d40";
      ctx.lineWidth = 2.5;
      ctx.beginPath();
      ctx.arc(cx, cy, rr, 0, Math.PI * 2);
      ctx.stroke();
      ctx.fillStyle = "#ff4d40";
      ctx.font = `bold ${Math.max(10, s * 0.6)}px system-ui, sans-serif`;
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.fillText("!", cx, cy);
    }
  }
  if ($("#showItems").checked && s < 5) {
    ctx.fillStyle = "#9aa0a8";
    ctx.font = "12px system-ui, sans-serif";
    ctx.textAlign = "left";
    ctx.textBaseline = "top";
    ctx.fillText("zoom in to see the items on the belts", 10, 8);
  }
}

/**
 * One tile of belt, drawn in its own frame: travel is "up" (north), the tile spans -0.5..0.5. A straight piece is a
 * dark band with the tier's coloured rails and chevrons that move at the belt's speed; a curve is a quarter ring; an
 * underground entrance or exit has its hood on the far or near side.
 */
function drawBeltPiece(p, x, y, s, t) {
  const tr = tier(p.e.name);
  ctx.save();
  ctx.translate(x + s / 2, y + s / 2);
  ctx.rotate(ROT[p.dir]);
  ctx.scale(s, s);
  const k = p.e.kind;
  const lw = Math.max(1 / s, 0.06);
  const shift = ((t * tr.speed) % 0.5 + 0.5) % 0.5; // chevrons every half tile
  if (p.curve) {
    // Centre of the quarter ring: the corner between the side it comes from and the side it leaves by.
    const cx = p.curve < 0 ? -0.5 : 0.5, cy = -0.5;
    const a0 = Math.PI / 2, a1 = p.curve < 0 ? 0 : Math.PI;
    const ccw = p.curve > 0 ? false : true;
    ctx.fillStyle = "#2b2b28";
    ctx.beginPath();
    ctx.arc(cx, cy, 0.9, a0, a1, ccw);
    ctx.arc(cx, cy, 0.1, a1, a0, !ccw);
    ctx.closePath();
    ctx.fill();
    ctx.strokeStyle = tr.col;
    ctx.lineWidth = lw * 1.4;
    ctx.beginPath(); ctx.arc(cx, cy, 0.88, a0, a1, ccw); ctx.stroke();
    ctx.beginPath(); ctx.arc(cx, cy, 0.12, a0, a1, ccw); ctx.stroke();
    if (s >= 8) {
      ctx.strokeStyle = "#5a5a52";
      ctx.lineWidth = lw;
      for (let u = shift; u < 1; u += 0.5) {
        const a = a0 + (a1 - a0) * u;
        const ux = Math.cos(a), uy = Math.sin(a);
        ctx.beginPath();
        ctx.moveTo(cx + ux * 0.2, cy + uy * 0.2);
        ctx.lineTo(cx + ux * 0.8, cy + uy * 0.8);
        ctx.stroke();
      }
    }
  } else {
    // (Local y runs from 0.5 at the back to -0.5 at the front.)
    const yBack = k === "UG_OUT" ? 0.1 : 0.5, yFront = k === "UG_IN" ? -0.1 : -0.5;
    ctx.fillStyle = "#2b2b28";
    ctx.fillRect(-0.4, yFront, 0.8, yBack - yFront);
    ctx.strokeStyle = tr.col;
    ctx.lineWidth = lw * 1.4;
    ctx.beginPath();
    ctx.moveTo(-0.38, yBack); ctx.lineTo(-0.38, yFront);
    ctx.moveTo(0.38, yBack); ctx.lineTo(0.38, yFront);
    ctx.stroke();
    if (s >= 8) {
      ctx.strokeStyle = "#5a5a52";
      ctx.lineWidth = lw;
      ctx.beginPath();
      for (let u = shift; u < 1; u += 0.5) {
        const cy = 0.5 - u;
        if (cy > yBack || cy - 0.15 < yFront) continue;
        ctx.moveTo(-0.28, cy); ctx.lineTo(0, cy - 0.15); ctx.lineTo(0.28, cy);
      }
      ctx.stroke();
    }
    if (k === "UG_IN" || k === "UG_OUT") {
      // The hood: where the belt goes below ground (an entrance's front, an exit's back).
      const hy = k === "UG_IN" ? -0.5 : -0.1;
      ctx.fillStyle = "#4a4a44";
      ctx.fillRect(-0.45, hy, 0.9, 0.6);
      ctx.fillStyle = tr.col;
      ctx.fillRect(-0.45, k === "UG_IN" ? -0.5 : 0.38, 0.9, 0.12);
      ctx.strokeStyle = "#1a1a18";
      ctx.lineWidth = lw;
      ctx.strokeRect(-0.45, hy, 0.9, 0.6);
      // An arrow on the hood: in (down) or out (up).
      ctx.strokeStyle = "#d8d8d0";
      ctx.lineWidth = lw * 1.2;
      ctx.beginPath();
      const ay = hy + 0.3;
      if (k === "UG_IN") { ctx.moveTo(-0.15, ay - 0.08); ctx.lineTo(0, ay + 0.06); ctx.lineTo(0.15, ay - 0.08); }
      else { ctx.moveTo(-0.15, ay + 0.06); ctx.lineTo(0, ay - 0.08); ctx.lineTo(0.15, ay + 0.06); }
      ctx.stroke();
    }
  }
  ctx.restore();
  // The way an underground goes, faintly, when zoomed in.
  if (p.e.kind === "UG_IN" && p.next && s >= 6) {
    const [dx, dy] = DIRS[p.dir];
    ctx.strokeStyle = tr.col;
    ctx.globalAlpha *= 0.35;
    ctx.setLineDash([2, 4]);
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.moveTo(x + s / 2 + dx * s * 0.5, y + s / 2 + dy * s * 0.5);
    ctx.lineTo(x + s / 2 + dx * s * (p.len - 0.5), y + s / 2 + dy * s * (p.len - 0.5));
    ctx.stroke();
    ctx.setLineDash([]);
    ctx.globalAlpha /= 0.35;
  }
}

function drawSplitter(e, x, y, s) {
  const tr = tier(e.name);
  const [dx] = DIRS[e.dir];
  // The bar across both lanes, at the front of the tiles.
  const w = e.w * s, h = e.h * s;
  ctx.fillStyle = "#4a4a44";
  ctx.strokeStyle = tr.col;
  ctx.lineWidth = Math.max(1, s * 0.08);
  const t = 0.32 * s;
  let rx = x + s * 0.06, ry = y + s * 0.06, rw = w - s * 0.12, rh = h - s * 0.12;
  if (dx) { rx = x + (w - t) / 2; rw = t; } else { ry = y + (h - t) / 2; rh = t; }
  ctx.fillRect(rx, ry, rw, rh);
  ctx.strokeRect(rx, ry, rw, rh);
}

/** Items on one belt piece: the net's planned rate shared over its belts and both lanes, spaced to match. */
function drawItems(p, x, y, s, t) {
  const n = p.e.net != null && view.data.nets ? view.data.nets[p.e.net] : null;
  if (!n || n.fluid || !(n.rate > 0)) return;
  const tr = tier(p.e.name);
  const lane = n.rate / Math.max(1, n.belts) / 2; // items per second on a lane
  const per = Math.min(4, lane / tr.speed); // items per tile on a lane (4 when full)
  if (per < 0.01) return;
  const gap = 1 / per;
  const img = icon(n.item);
  const size = 0.34;
  const k = p.e.kind;
  // The part of the tile items are seen on (an entrance's front and an exit's back are under the hood).
  const u0 = k === "UG_OUT" ? 0.55 : 0, u1 = k === "UG_IN" ? 0.45 : 1;
  ctx.save();
  ctx.translate(x + s / 2, y + s / 2);
  ctx.rotate(ROT[p.dir]);
  ctx.scale(s, s);
  for (const side of [-1, 1]) {
    // Line coordinate c = pos + u; items where (c - speed t) is a whole number of gaps (lanes half a gap apart).
    const off = side > 0 ? gap / 2 : 0;
    const base = p.pos - t * tr.speed - off;
    let m = Math.ceil(base / gap);
    for (;; m++) {
      const u = m * gap - base;
      if (u >= 1) break;
      if (u < u0 || u > u1) continue;
      let ix, iy;
      if (p.curve) {
        const cx = p.curve < 0 ? -0.5 : 0.5, cy = -0.5;
        const r = 0.5 + side * 0.2 * (p.curve < 0 ? 1 : -1);
        const a0 = Math.PI / 2, a1 = p.curve < 0 ? 0 : Math.PI;
        const a = a0 + (a1 - a0) * u;
        ix = cx + Math.cos(a) * r;
        iy = cy + Math.sin(a) * r;
      } else {
        ix = side * 0.2;
        iy = 0.5 - u;
      }
      if (img) {
        ctx.save();
        ctx.translate(ix, iy);
        ctx.rotate(-ROT[p.dir]);
        drawIcon(img, 0, 0, size);
        ctx.restore();
      } else {
        ctx.fillStyle = hashColor(n.item);
        ctx.beginPath();
        ctx.arc(ix, iy, 0.12, 0, Math.PI * 2);
        ctx.fill();
        ctx.strokeStyle = "#111";
        ctx.lineWidth = 0.03;
        ctx.stroke();
      }
    }
  }
  ctx.restore();
}

function fluidCol(e) {
  const n = e.net != null && view.data.nets ? view.data.nets[e.net] : null;
  const f = e.fluid || (n && n.fluid ? n.item : null);
  return f ? FLUID_COLORS[f] || hashColor(f) : null;
}

function drawPipe(e, links, x, y, s) {
  const cx = x + s / 2, cy = y + s / 2;
  const col = fluidCol(e) || "#7d8790";
  ctx.lineCap = "round";
  ctx.strokeStyle = "#5c636b";
  ctx.lineWidth = s * 0.42;
  ctx.beginPath();
  for (const k of links) { const [dx, dy] = DIRS[k]; ctx.moveTo(cx, cy); ctx.lineTo(cx + dx * s * 0.5, cy + dy * s * 0.5); }
  if (!links.length) { ctx.moveTo(cx - 0.01, cy); ctx.lineTo(cx + 0.01, cy); }
  ctx.stroke();
  ctx.strokeStyle = col;
  ctx.lineWidth = s * 0.22;
  ctx.stroke();
  ctx.lineCap = "butt";
  if (e.kind === "INFINITY_PIPE") { ctx.strokeStyle = "#d070c0"; ctx.lineWidth = 2; ctx.strokeRect(x + s * 0.15, y + s * 0.15, s * 0.7, s * 0.7); }
}
function drawPipeUg(e, x, y, s) {
  const col = fluidCol(e) || "#7d8790";
  ctx.fillStyle = "#5c636b";
  ctx.fillRect(x + s * 0.2, y + s * 0.2, s * 0.6, s * 0.6);
  ctx.fillStyle = col;
  ctx.fillRect(x + s * 0.32, y + s * 0.32, s * 0.36, s * 0.36);
  // The side it connects above ground.
  const [dx, dy] = DIRS[e.dir];
  ctx.strokeStyle = "#5c636b";
  ctx.lineWidth = s * 0.3;
  ctx.beginPath();
  ctx.moveTo(x + s / 2, y + s / 2);
  ctx.lineTo(x + s / 2 + dx * s * 0.5, y + s / 2 + dy * s * 0.5);
  ctx.stroke();
}
function drawValve(e, x, y, s) {
  box(x, y, s, s, "#5c636b", "#9aa3ad", "", s, false);
  arrow(x + s / 2, y + s / 2, OPP[e.dir], s * 0.6, "#e8e8e0", Math.max(1, s / 10));
}

function box(x, y, w, h, fill, stroke, label, s, labels) {
  ctx.fillStyle = fill;
  ctx.fillRect(x + 1, y + 1, w - 2, h - 2);
  ctx.strokeStyle = stroke;
  ctx.lineWidth = 1;
  ctx.strokeRect(x + 1.5, y + 1.5, w - 3, h - 3);
  if (labels && label && Math.min(w, h) >= 40) {
    ctx.fillStyle = "#e8e8e0";
    ctx.font = `${Math.max(9, Math.min(12, s * 0.35))}px system-ui, sans-serif`;
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    wrapText(label, x + w / 2, y + h / 2, w - 6, Math.max(10, s * 0.4));
  }
}

function drawMachine(e, x, y, w, h, s, labels) {
  const key = e.recipe || e.name;
  ctx.fillStyle = "#3d4046";
  ctx.fillRect(x + 1, y + 1, w - 2, h - 2);
  ctx.fillStyle = e.recipe ? hashColor(e.recipe) : "#888";
  ctx.globalAlpha *= 0.35;
  ctx.fillRect(x + 2, y + 2, w - 4, h - 4);
  ctx.globalAlpha /= 0.35;
  ctx.strokeStyle = "#8a8f98";
  ctx.lineWidth = 1;
  ctx.strokeRect(x + 1.5, y + 1.5, w - 3, h - 3);
  const img = icon(e.recipe) || null;
  const m = Math.min(w, h);
  if (img && m >= 14) {
    drawIcon(img, x + w / 2, y + h / 2 - (labels && m >= 70 ? m * 0.1 : 0), m * 0.5);
    const ent = icon(e.name);
    if (ent && m >= 50) drawIcon(ent, x + m * 0.17, y + m * 0.17, m * 0.24);
  }
  if (labels && m >= 40 && (!img || m >= 70)) {
    ctx.fillStyle = "#ecece6";
    ctx.font = `${Math.max(9, Math.min(12, s * 0.33))}px system-ui, sans-serif`;
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    wrapText(key, x + w / 2, img ? y + h * 0.8 : y + h / 2, w - 6, Math.max(10, s * 0.38));
  }
  if (e.modules && e.modules.length && m >= 30) {
    ctx.fillStyle = "#8ec0ff";
    for (let i = 0; i < e.modules.length && i < 6; i++) ctx.fillRect(x + 4 + i * m * 0.12, y + h - m * 0.14, m * 0.09, m * 0.09);
  }
}

const INSERTER_COLORS = { "burner-inserter": "#8a7a6a", inserter: "#d9a400", "long-handed-inserter": "#c0392b", "fast-inserter": "#2f7fd8", "bulk-inserter": "#52b043", "stack-inserter": "#52b043" };
/** An inserter: its base, and the arm from where it picks (its direction) over to where it drops. */
function drawInserter(e, x, y, s) {
  const col = INSERTER_COLORS[e.name] || "#d9a400";
  const reach = e.name.startsWith("long") ? 2 : 1;
  ctx.fillStyle = "#3a3a36";
  ctx.fillRect(x + s * 0.22, y + s * 0.22, s * 0.56, s * 0.56);
  ctx.strokeStyle = col;
  ctx.lineWidth = 1;
  ctx.strokeRect(x + s * 0.22 + 0.5, y + s * 0.22 + 0.5, s * 0.56 - 1, s * 0.56 - 1);
  const len = reach === 2 ? 1.2 : 0.75;
  arrow(x + s / 2, y + s / 2, OPP[e.dir], s * len, col, Math.max(1.2, s / 9));
}
function drawPole(e, x, y, w, h, s) {
  const big = e.w > 1;
  ctx.fillStyle = big ? "#6a6f78" : "#6d4c2a";
  const m = Math.min(w, h) * (big ? 0.7 : 0.38);
  ctx.fillRect(x + (w - m) / 2, y + (h - m) / 2, m, m);
  ctx.strokeStyle = big ? "#a8aeb8" : "#a7784a";
  ctx.lineWidth = 1;
  ctx.strokeRect(x + (w - m) / 2 + 0.5, y + (h - m) / 2 + 0.5, m - 1, m - 1);
  void s;
}

function arrow(cx, cy, dir, len, col, lw) {
  const [dx, dy] = DIRS[dir];
  ctx.strokeStyle = col;
  ctx.lineWidth = lw;
  ctx.beginPath();
  ctx.moveTo(cx - dx * len / 2, cy - dy * len / 2);
  ctx.lineTo(cx + dx * len / 2, cy + dy * len / 2);
  const hx = cx + dx * len / 2, hy = cy + dy * len / 2, h = Math.min(len * 0.35, lw * 4 + 3);
  ctx.moveTo(hx - dx * h - dy * h * 0.8, hy - dy * h + dx * h * 0.8);
  ctx.lineTo(hx, hy);
  ctx.lineTo(hx - dx * h + dy * h * 0.8, hy - dy * h - dx * h * 0.8);
  ctx.stroke();
}

function wrapText(t, cx, cy, maxW, lh) {
  const words = t.split("-");
  const lines = [];
  let cur = "";
  for (const w of words) {
    const nx = cur ? cur + "-" + w : w;
    if (ctx.measureText(nx).width > maxW && cur) { lines.push(cur); cur = w; } else cur = nx;
  }
  lines.push(cur);
  lines.slice(0, 3).forEach((l, i) => ctx.fillText(l, cx, cy + (i - (Math.min(3, lines.length) - 1) / 2) * lh));
}

// Ports: inputs green, outputs orange; a marked tile where the item crosses the edge and a label beside the box (labels
// close together are spread apart, each with a line to its port).
const EDGES = ["west", "east", "north", "south"];
function drawPorts() {
  const ports = view.ports;
  if (!ports || !ports.length) return;
  const s = view.scale, b = view.bounds, ox = view.ox, oy = view.oy;
  const fs = 12, gap = fs + 3;
  ctx.font = `${fs}px system-ui, sans-serif`;
  ctx.textBaseline = "middle";
  for (const p of ports) {
    const px = ox + p.x * s, py = oy + p.y * s, col = p.out ? "#e8892b" : "#3bb85f";
    ctx.fillStyle = col;
    ctx.globalAlpha = 0.3;
    ctx.fillRect(px, py, s, s);
    ctx.globalAlpha = 1;
    ctx.strokeStyle = col;
    ctx.lineWidth = s >= 6 ? 2 : 1;
    ctx.strokeRect(px + 0.5, py + 0.5, s - 1, s - 1);
    const img = icon(p.item);
    if (img && s >= 12) drawIcon(img, px + s / 2, py + s / 2, s * 0.75);
  }
  for (const edge of EDGES) {
    const side = edge === "west" || edge === "east";
    const mine = ports.filter((p) => (EDGES.includes(p.edge) ? p.edge : "west") === edge);
    if (!mine.length) continue;
    // One label per port, or per item when they would not fit beside the box.
    let groups = mine.map((p) => ({ item: p.item, out: p.out, ports: [p] }));
    if (side && groups.length * gap > (b.y1 - b.y0) * s + 60) {
      const by = new Map();
      for (const p of mine) {
        const k = (p.out ? "o:" : "i:") + p.item;
        if (!by.has(k)) by.set(k, { item: p.item, out: p.out, ports: [] });
        by.get(k).ports.push(p);
      }
      groups = [...by.values()];
    }
    const gs = groups.map((g) => {
      const total = g.ports.reduce((a, p) => a + +p.rate, 0);
      const label = `${g.out ? "out" : "in"}: ${g.item} ${g.ports.length > 1 ? g.ports.length + " × " + fmtRate(total / g.ports.length) : fmtRate(total)}/s`;
      return {
        ...g,
        label,
        cx: g.ports.reduce((a, p) => a + ox + (p.x + 0.5) * s, 0) / g.ports.length,
        cy: g.ports.reduce((a, p) => a + oy + (p.y + 0.5) * s, 0) / g.ports.length,
        tw: ctx.measureText(label).width,
      };
    });
    if (side) {
      gs.sort((a, c) => a.cy - c.cy);
      gs.forEach((g, i) => { g.ly = i ? Math.max(g.cy, gs[i - 1].ly + gap) : g.cy; });
      const bottom = oy + b.y1 * s + 30;
      for (let i = gs.length - 1; i >= 0; i--) {
        const lim = i === gs.length - 1 ? bottom : gs[i + 1].ly - gap;
        if (gs[i].ly > lim) gs[i].ly = lim;
      }
      gs.forEach((g) => { g.align = edge === "west" ? "right" : "left"; g.lx = edge === "west" ? ox + b.x0 * s - 10 : ox + b.x1 * s + 10; });
    } else {
      gs.sort((a, c) => a.cx - c.cx);
      const rows = [];
      for (const g of gs) {
        const want = g.cx - g.tw / 2;
        let r = rows.findIndex((end) => end + 6 <= want);
        if (r < 0) { r = rows.length; rows.push(-Infinity); }
        rows[r] = want + g.tw;
        g.align = "center";
        g.lx = g.cx;
        g.ly = edge === "north" ? oy + b.y0 * s - 10 - r * gap : oy + b.y1 * s + 10 + r * gap;
      }
    }
    for (const g of gs) {
      const col = g.out ? "#e8892b" : "#3bb85f";
      const ex = g.align === "right" ? g.lx + 2 : g.align === "left" ? g.lx - 2 : g.lx;
      const ey = g.align === "center" ? g.ly + (edge === "north" ? fs / 2 : -fs / 2) : g.ly;
      ctx.strokeStyle = col;
      ctx.lineWidth = 1;
      ctx.globalAlpha = 0.6;
      ctx.beginPath();
      for (const p of g.ports) { ctx.moveTo(ox + (p.x + 0.5) * s, oy + (p.y + 0.5) * s); ctx.lineTo(ex, ey); }
      ctx.stroke();
      ctx.globalAlpha = 1;
      const bx = g.align === "right" ? g.lx - g.tw : g.align === "left" ? g.lx : g.lx - g.tw / 2;
      ctx.fillStyle = "#1b1d21";
      ctx.globalAlpha = 0.85;
      ctx.fillRect(bx - 2, g.ly - fs * 0.65, g.tw + 4, fs * 1.3);
      ctx.globalAlpha = 1;
      ctx.textAlign = g.align;
      ctx.fillStyle = col;
      ctx.fillText(g.label, g.lx, g.ly);
    }
  }
}

// Pan, zoom, hover.
let drag = null;
cv.addEventListener("mousedown", (ev) => { drag = { x: ev.clientX, y: ev.clientY, ox: view.ox, oy: view.oy }; cv.classList.add("drag"); });
window.addEventListener("mouseup", () => { drag = null; cv.classList.remove("drag"); });
cv.addEventListener("mousemove", (ev) => {
  if (drag) {
    view.ox = drag.ox + ev.clientX - drag.x;
    view.oy = drag.oy + ev.clientY - drag.y;
    requestDraw();
    return;
  }
  showTip(ev);
});
cv.addEventListener("mouseleave", () => { $("#tip").hidden = true; });
cv.addEventListener("wheel", (ev) => {
  ev.preventDefault();
  const r = cv.getBoundingClientRect();
  const mx = ev.clientX - r.left, my = ev.clientY - r.top;
  const ns = Math.max(0.3, Math.min(160, view.scale * Math.exp(-ev.deltaY * 0.0015)));
  view.ox = mx - (mx - view.ox) * (ns / view.scale);
  view.oy = my - (my - view.oy) * (ns / view.scale);
  view.scale = ns;
  requestDraw();
}, { passive: false });
cv.addEventListener("dblclick", () => { fitView(); requestDraw(); });
$("#fit").addEventListener("click", () => { fitView(); requestDraw(); });
for (const id of ["#showItems", "#animate", "#showLabels", "#showErrors"]) $(id).addEventListener("change", () => requestDraw());
window.addEventListener("resize", () => { resizeCanvas(); requestDraw(); });

function showTip(ev) {
  const tip = $("#tip");
  if (!view.data) { tip.hidden = true; return; }
  const r = cv.getBoundingClientRect();
  const tx = Math.floor((ev.clientX - r.left - view.ox) / view.scale), ty = Math.floor((ev.clientY - r.top - view.oy) / view.scale);
  const lines = [];
  const e = view.grid.get(`${tx},${ty}`);
  if (e) {
    lines.push(`${e.name}${e.recipe ? " → " + e.recipe : ""}  (${tx}, ${ty}) ${e.dir}`);
    if (e.kind === "INSERTER") lines.push(`picks ${{ N: "north", E: "east", S: "south", W: "west" }[e.dir]}, drops ${{ N: "south", E: "west", S: "north", W: "east" }[e.dir]}`);
    if (e.item) lines.push(`item: ${e.item}`);
    if (e.fluid) lines.push(`fluid: ${e.fluid}`);
    if (e.modules && e.modules.length) lines.push(`modules: ${e.modules.join(", ")}`);
    const n = e.net != null && view.data.nets ? view.data.nets[e.net] : null;
    if (n) lines.push(`net ${e.net}: ${n.item}, ${fmtRate(n.rate)}/s planned on ${n.belts} ${n.fluid ? "pipe" : "belt"}${n.belts > 1 ? "s" : ""}`);
  }
  for (const p of view.ports || []) if (p.x === tx && p.y === ty) lines.push(`${p.out ? "output" : "input"} port: ${p.item} ${fmtRate(+p.rate)}/s (${p.edge})`);
  for (const er of view.data.errors || []) if (er.x === tx && er.y === ty) lines.push(`✖ ${er.type}: ${er.message}`);
  for (const b of view.data.blocks || []) if (tx >= b.x && tx < b.x + b.w && ty >= b.y && ty < b.y + b.h && !lines.length) lines.push(`block ${b.block} (${b.w} × ${b.h})`);
  if (!lines.length) { tip.hidden = true; return; }
  tip.textContent = lines.join("\n");
  tip.hidden = false;
  const w = tip.offsetWidth;
  const left = ev.clientX - r.left + 14;
  tip.style.left = (left + w > r.width ? ev.clientX - r.left - w - 10 : left) + "px";
  tip.style.top = ev.clientY - r.top + 14 + "px";
}

// --- new run -------------------------------------------------------------------------------------------------------

let jobs = [];
async function loadJobs() {
  if (jobs.length) return;
  try { jobs = await api("/api/jobs"); } catch { jobs = []; }
  renderJobs();
}
function renderJobs() {
  const f = $("#jobFilter").value.trim().toLowerCase();
  $("#jobList").innerHTML = jobs
    .filter((j) => !f || j.toLowerCase().includes(f))
    .map((j) => `<li data-job="${esc(j)}"><div class="name" title="${esc(j)}">${esc(j.split("/").pop().replace(/\.json$/, ""))}</div><div class="sub">${esc(j.split("/").slice(0, -1).join("/"))}</div></li>`)
    .join("") || `<li class="muted">no job files found</li>`;
}
$("#jobFilter").addEventListener("input", renderJobs);
let jobStem = null;
$("#jobList").addEventListener("click", async (ev) => {
  const li = ev.target.closest("li[data-job]");
  if (!li) return;
  $$("#jobList li").forEach((l) => l.classList.toggle("sel", l === li));
  try {
    const j = await api(`/api/job?path=${enc(li.dataset.job)}`);
    $("#jobText").value = j.text;
    const o = jobObj();
    loadGame(o && o.data);
    fillForm();
    jobStem = li.dataset.job.split("/").pop().replace(/\.json$/, "");
    $("#newName").placeholder = `${jobStem} (and the time)`;
    checkJob();
  } catch (e) { msg($("#jobMsg"), e.message, "bad"); }
});
async function checkJob() {
  const text = $("#jobText").value;
  try { JSON.parse(text); } catch (e) { msg($("#jobMsg"), "not JSON: " + e.message, "bad"); return false; }
  const r = await api("/api/validate", { method: "POST", body: text });
  if (r.ok) {
    const j = JSON.parse(text);
    msg($("#jobMsg"), `looks right: ${j.blocks ? "a factory of blocks" : "one box"}, ${(j.targets || []).length} targets`, "ok");
  } else msg($("#jobMsg"), r.error, "bad");
  return r.ok;
}
$("#checkJob").addEventListener("click", checkJob);
// [start]: "auto" (every phase up to the block search or the emit), "plan" (the plan only), or nothing.
async function createRun(start) {
  if (!(await checkJob())) return;
  const name = $("#newName").value.trim() || (jobStem ? `${jobStem} ${stamp()}` : "");
  try {
    const r = await post("/api/runs", { job: $("#jobText").value, name: name || null, start: start ? [start] : [] });
    msg($("#jobMsg"), `created ${r.name}${r.queued.length ? `, ${r.queued.length} phases queued` : ""}`, "ok");
    await loadRuns();
    location.hash = "run=" + enc(r.name);
  } catch (e) { msg($("#jobMsg"), e.message, "bad"); }
}
function stamp() {
  const d = new Date();
  const p = (n) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}${p(d.getMinutes())}${p(d.getSeconds())}`;
}
$("#createRun").addEventListener("click", () => createRun(null));
$("#createPlan").addEventListener("click", () => createRun("plan"));
$("#createStart").addEventListener("click", () => createRun("auto"));

// --- details: a phase's (click the phase) or the run's settings, in the main column -----------------------------------

const DV = { phase: null, seq: 0, timer: null, last: "", form: null };
const ic = (name) => (haveIcons && name ? `<img class="ic" src="/api/icon/${enc(name)}" alt="" onerror="this.remove()">` : "");
const cap = (s) => s.charAt(0).toUpperCase() + s.slice(1);
const fx = (v, d = 1) => (v == null || !isFinite(v) ? "—" : (+v).toFixed(d));

function closeDetail() {
  DV.phase = null;
  $("#detailPanel").hidden = true;
  renderPhases();
}
$("#detailClose").addEventListener("click", closeDetail);
$("#phases").addEventListener("click", (ev) => {
  if (ev.target.closest("button")) return;
  const card = ev.target.closest(".phase[data-phase]");
  if (!card) return;
  if (DV.phase === card.dataset.phase) closeDetail();
  else openDetail(card.dataset.phase);
});
$("#settingsBtn").addEventListener("click", () => (DV.phase === "settings" ? closeDetail() : openDetail("settings")));
$("#continueBtn").addEventListener("click", async () => {
  try {
    const r = await post(`/api/runs/${enc(S.run)}/continue`);
    $("#continueBtn").title = r.queued.length ? `queued ${r.queued.length} phases` : "nothing left to queue";
    loadDetail();
  } catch (e) { alert(e.message); }
});

// The head of the run: settings always; "Queue the rest" while a phase it would queue has not run.
function renderRunHead() {
  const d = S.detail;
  $("#settingsBtn").hidden = !d;
  if (!d) return;
  const queued = new Set((d.queue || []).filter((q) => q.state === "queued" || q.state === "running").map((q) => q.phase));
  const blocks = d.phases.some((p) => p.phase === "blocks");
  const last = blocks ? (d.phases.some((p) => p.phase === "reshape") ? "reshape" : "blocks") : "emit";
  const upto = d.phases.slice(0, d.phases.findIndex((p) => p.phase === last) + 1);
  $("#continueBtn").hidden = !upto.some((p) => !["done", "stopped", "running"].includes(p.state) && !queued.has(p.phase));
}

function openDetail(phase) {
  DV.phase = phase;
  DV.last = "";
  DV.seq++;
  $("#detailPanel").hidden = false;
  $("#detail").innerHTML = `<div class="muted pad">loading…</div>`;
  renderPhases();
  if (phase !== "settings") {
    $("#logFilter").value = [...$("#logFilter").options].some((o) => o.value === phase) ? phase : $("#logFilter").value;
    renderLog();
  }
  renderDetail(true);
}

// Again when what it shows may have changed: a status or a layout of its phase (at most every 2 s), the phase's state.
function detailSoon(ms = 2000) {
  if (!DV.phase || DV.timer) return;
  DV.timer = setTimeout(() => { DV.timer = null; renderDetail(false); }, ms);
}

async function renderDetail(fresh) {
  const phase = DV.phase;
  const d = S.detail;
  if (!phase || !d) return;
  const seq = DV.seq;
  const p = d.phases.find((x) => x.phase === phase);
  $("#detailTitle").textContent = phase === "settings" ? "Settings" : cap(phase);
  $("#detailSub").textContent = p ? `${p.state}${p.summary ? " · " + p.summary : ""}` : "";
  const box = $("#detail");
  const fn = { settings: settingsDetail, plan: planDetail, split: splitDetail, blocks: blocksDetail, reshape: blocksDetail,
    stitch: layoutDetail, merge: layoutDetail, search: layoutDetail, emit: emitDetail, sim: checkDetail, check: checkDetail }[phase];
  if (!fn) { box.innerHTML = `<div class="muted pad">${esc(PHASE_HELP[phase] || "")}</div>`; return; }
  try {
    const el = await fn(phase, d, fresh);
    if (seq !== DV.seq || DV.phase !== phase || el === undefined) return;
    box.replaceChildren(el);
  } catch (e) {
    if (seq === DV.seq) box.innerHTML = `<div class="msg bad pad">${esc(e.message)}</div>`;
  }
}

async function fileText(name, path) {
  try { const v = await api(`/api/runs/${enc(name)}/file?optional=true&path=${enc(path)}`); return v == null ? null : typeof v === "string" ? v : JSON.stringify(v); } catch { return null; }
}
function html(s) { const t = document.createElement("template"); t.innerHTML = s.trim(); return t.content.firstElementChild; }

// --- settings: the job, with what a phase that ran read locked ---

async function settingsDetail(_, d, fresh) {
  if (!fresh) return undefined; // (Kept as edited: the panel is not redrawn under the user.)
  const el = html(`<div class="settings">
    <div class="row">
      <button class="primary" data-act="save">Save</button>
      <button data-act="revert">Revert</button>
      <label title="Hide the settings that are locked"><input type="checkbox" data-act="open" checked> only what can change</label>
      <label title="The whole job as JSON: settings the form has no field for"><input type="checkbox" data-act="json"> JSON</label>
      <span class="msg"></span>
    </div>
    <div class="note">Settings a phase that ran (or runs) has read are locked: start a new run to change those. The rest can
      change for the phases to come; a queued phase reads the job when it starts. Time budgets, threads and the checks
      after emit can change at any time.</div>
    <div class="job-edit"><form class="job-form" autocomplete="off" onsubmit="return false"></form><textarea spellcheck="false" hidden></textarea></div>
  </div>`);
  const [form, text, m] = [$("form", el), $("textarea", el), $(".msg", el)];
  if (DV.form) FORMS.splice(FORMS.indexOf(DV.form), 1);
  const f = (DV.form = new JobForm(form, text, m));
  form.classList.add("only-open");
  text.style.minHeight = "420px";
  const load = async () => {
    text.value = S.detail.job;
    const o = f.obj() || {};
    loadGame(o.data, m);
    try {
      const r = await api(`/api/runs/${enc(S.run)}/settings?paths=${enc(f.paths().join(","))}`);
      f.locks = Object.fromEntries(Object.entries(r.locks).filter(([, v]) => v));
      const n = Object.keys(f.locks).length;
      msg(m, r.settled.length ? `${r.settled.join(", ")} ran: ${n} of the form's settings locked` : "nothing ran yet: every setting can change", "ok");
    } catch (e) { msg(m, e.message, "bad"); }
    f.fill();
  };
  el.addEventListener("click", async (ev) => {
    const a = ev.target.dataset.act;
    if (a === "revert") load();
    else if (a === "json") text.hidden = !ev.target.checked;
    else if (a === "open") form.classList.toggle("only-open", ev.target.checked);
    else if (a === "save") {
      if (f.obj() === null) { msg(m, "the JSON has an error", "bad"); return; }
      try {
        const r = await post(`/api/runs/${enc(S.run)}/settings`, { job: text.value });
        msg(m, r.changed.length ? `saved: ${r.changed.join(", ")}` : "nothing changed", "ok");
        await loadDetail();
        const keep = m.textContent;
        await load();
        msg(m, keep, "ok");
      } catch (e) { msg(m, e.message, "bad"); }
    }
  });
  await load();
  return el;
}

// --- plan: how the planner went (plan/trace.jsonl), and the plan's machines ---

async function planDetail(_, d) {
  const [trace, plan] = await Promise.all([fileText(S.run, "plan/trace.jsonl"), fileJson(S.run, "plan/plan.json")]);
  const key = `${(trace || "").length}|${plan ? (plan.machines || []).length : 0}|${$("#detailPanel").clientWidth}`;
  if (key === DV.last) return undefined;
  DV.last = key;
  const steps = (trace || "").split("\n").filter(Boolean).map((l) => { try { return JSON.parse(l); } catch { return null; } }).filter(Boolean);
  const el = div("plan-detail");
  if (steps.length) {
    el.append(planSummary(steps, plan));
    el.append(planChart(steps, Math.max(320, $("#detail").clientWidth - 24)));
    const t = planRounds(steps);
    if (t) el.append(t);
  } else {
    el.append(div("muted pad", plan ? "No trace of the planner: planned before it kept one (plan/trace.jsonl)." : "No plan yet."));
  }
  if (plan) el.append(planMachines(plan));
  return el;
}

function planSummary(steps, plan) {
  const relaxed = steps.find((s) => s.kind === "relaxed");
  const chosen = [...steps].reverse().find((s) => s.kind === "chosen");
  const best = steps.filter((s) => ["round", "balanced", "chosen"].includes(s.kind)).reduce((a, s) => Math.min(a, s.cost), Infinity);
  const tiles = [];
  const tile = (label, value, sub) => tiles.push(`<div class="stat"><div class="l">${esc(label)}</div><div class="v">${value}</div>${sub ? `<div class="s">${esc(sub)}</div>` : ""}</div>`);
  if (chosen) tile("the plan's cost", fx(chosen.cost), `${chosen.recipes} recipes, ${chosen.machines} machines (rounded per recipe)`);
  else if (isFinite(best)) tile("best so far", fx(best), "whole-machine cost");
  if (relaxed) tile("lower bound", fx(relaxed.cost), "fractional machines: no plan costs less");
  if (relaxed && (chosen || isFinite(best))) {
    const c = chosen ? chosen.cost : best;
    tile("over the bound", `${fx((100 * (c - relaxed.cost)) / relaxed.cost, 0)}%`, "what whole machines cost");
  }
  if (plan) tile("machines", (plan.machines || []).length, `${new Set((plan.machines || []).map((m) => m.recipe)).size} recipes`);
  const t = steps[steps.length - 1].t;
  tile("time", fmtS(t), steps.some((s) => s.kind === "search") ? `${new Set(steps.filter((s) => s.point).map((s) => s.point.search)).size} searches a round` : "");
  return html(`<div class="stats">${tiles.join("")}</div>`);
}

// The planner's costs over its time: each whole-machine cost it reached (the plain program's rounds, the integer
// program's solution, each balanced exactly, the plan), the integer program's best and proven bound per round, and the
// plain program's objective as the lower bound. One axis: every value is a cost in machine area.
function planChart(steps, W) {
  const H = 300, m = { l: 56, r: 150, t: 14, b: 34 };
  const iw = W - m.l - m.r, ih = H - m.t - m.b;
  const relaxed = steps.find((s) => s.kind === "relaxed");
  const costs = steps.filter((s) => ["round", "balanced", "chosen"].includes(s.kind));
  // Per round of the integer program: the best of its searches and the best bound of them, as they went.
  const rounds = new Map();
  for (const s of steps.filter((x) => x.kind === "search" && x.point)) {
    if (!rounds.has(s.round)) rounds.set(s.round, { by: new Map(), best: [], bound: [] });
    const r = rounds.get(s.round);
    r.by.set(s.point.search, s.point);
    const ps = [...r.by.values()];
    const best = Math.min(...ps.map((p) => (p.primal == null ? Infinity : p.primal)));
    const bound = Math.max(...ps.map((p) => (p.dual == null ? -Infinity : p.dual)));
    if (isFinite(best) && (!r.best.length || best < r.best[r.best.length - 1][1])) r.best.push([s.t, best]);
    if (isFinite(bound) && (!r.bound.length || bound > r.bound[r.bound.length - 1][1])) r.bound.push([s.t, bound]);
    r.end = s.t;
  }
  const t1 = Math.max(1, steps[steps.length - 1].t);
  const final = [...steps].reverse().find((s) => s.kind === "chosen");
  const ref = final ? final.cost : costs.length ? Math.min(...costs.map((c) => c.cost)) : null;
  const vals = [...costs.map((c) => c.cost), ...[...rounds.values()].flatMap((r) => [...r.best, ...r.bound].map((p) => p[1]))];
  if (relaxed) vals.push(relaxed.cost);
  let lo = Math.min(...vals), hi = Math.max(...vals);
  // (The plain program's first rounds can cost many times the plan: the axis stops at three times the plan, what is
  // above it drawn on the edge.)
  if (ref) hi = Math.min(hi, 3 * ref);
  lo = Math.max(0, lo - 0.05 * (hi - lo));
  if (!(hi > lo)) hi = lo + 1;
  const x = (t) => m.l + (t / t1) * iw;
  const y = (v) => m.t + ih - ((Math.min(v, hi) - lo) / (hi - lo)) * ih;
  const svg = svgEl("svg", { width: W, height: H, class: "hist-svg plan-chart", role: "img", "aria-label": "the planner's costs over time" });
  const ys = niceStep(hi - lo, 5);
  for (let v = Math.ceil(lo / ys) * ys; v <= hi + 1e-9; v += ys) {
    svg.append(svgEl("line", { x1: m.l, x2: m.l + iw, y1: y(v), y2: y(v), class: "pc-grid" }));
    svg.append(svgEl("text", { x: m.l - 6, y: y(v) + 4, class: "pc-tick", "text-anchor": "end" }, fx(v, ys < 1 ? 1 : 0)));
  }
  const xs = niceStep(t1, 6);
  for (let t = 0; t <= t1 + 1e-9; t += xs) {
    svg.append(svgEl("line", { x1: x(t), x2: x(t), y1: m.t + ih, y2: m.t + ih + 4, class: "pc-axis" }));
    svg.append(svgEl("text", { x: x(t), y: m.t + ih + 16, class: "pc-tick", "text-anchor": "middle" }, fmtS(t)));
  }
  svg.append(svgEl("line", { x1: m.l, x2: m.l + iw, y1: m.t + ih, y2: m.t + ih, class: "pc-axis" }));
  svg.append(svgEl("text", { x: m.l + iw / 2, y: H - 4, class: "pc-tick", "text-anchor": "middle" }, "planner time"));
  const label = (yv, text, cls) => svg.append(svgEl("text", { x: m.l + iw + 6, y: yv + 4, class: `pc-dl ${cls || ""}` }, text));
  const stepPath = (pts, tEnd) => {
    if (!pts.length) return "";
    let dd = `M${x(pts[0][0])},${y(pts[0][1])}`;
    for (let i = 1; i < pts.length; i++) dd += `H${x(pts[i][0])}V${y(pts[i][1])}`;
    return dd + `H${x(tEnd)}`;
  };
  if (relaxed) {
    svg.append(svgEl("line", { x1: m.l, x2: m.l + iw, y1: y(relaxed.cost), y2: y(relaxed.cost), class: "pc-ref" }));
    label(y(relaxed.cost), `lower bound ${fx(relaxed.cost)}`, "muted");
  }
  let lastX = -Infinity, row = 0;
  for (const [k, r] of rounds) {
    const end = r.end;
    if (r.bound.length) svg.append(svgEl("path", { d: stepPath(r.bound, end), class: "pc-ln", stroke: VIZ.series[2], "stroke-dasharray": "5 3" }));
    if (r.best.length) svg.append(svgEl("path", { d: stepPath(r.best, end), class: "pc-ln", stroke: VIZ.series[1] }));
    if (!r.best.length) continue;
    // (Rounds close together: their labels on two rows.)
    const lx = x(r.best[0][0]) + 3;
    row = lx - lastX < 52 ? 1 - row : 0;
    lastX = lx;
    svg.append(svgEl("text", { x: lx, y: m.t + 10 + 12 * row, class: "pc-tick" }, `round ${k}`));
  }
  // Whole-machine costs: a mark each (above the axis: on its edge, as a triangle).
  for (const c of costs) {
    const over = c.cost > hi;
    const cx = x(c.t), cy = y(c.cost);
    svg.append(over ? svgEl("path", { d: `M${cx - 5},${cy + 7}L${cx + 5},${cy + 7}L${cx},${cy - 1}Z`, fill: VIZ.series[0], class: "pc-mk" })
      : svgEl("circle", { cx, cy, r: c.kind === "chosen" ? 6 : 4, fill: c.kind === "chosen" ? VIZ.series[0] : "var(--panel)", stroke: VIZ.series[0], "stroke-width": 2, class: "pc-mk" }));
  }
  if (final) label(y(final.cost), `the plan ${fx(final.cost)}`);
  // Legend: what each mark and line is.
  const legend = div("hist-legend");
  const key = (sw, text) => legend.append(html(`<span>${sw}${esc(text)}</span>`));
  key(`<svg width="14" height="10"><circle cx="7" cy="5" r="4" fill="none" stroke="${VIZ.series[0]}" stroke-width="2"/></svg>`, "whole-machine cost reached (filled: the plan)");
  if (rounds.size) {
    key(`<svg width="18" height="10"><line x1="0" x2="18" y1="5" y2="5" stroke="${VIZ.series[1]}" stroke-width="2"/></svg>`, "integer program: best of its searches");
    key(`<svg width="18" height="10"><line x1="0" x2="18" y1="5" y2="5" stroke="${VIZ.series[2]}" stroke-width="2" stroke-dasharray="5 3"/></svg>`, "integer program: proven bound");
  }
  if (relaxed) key(`<svg width="18" height="10"><line x1="0" x2="18" y1="5" y2="5" class="pc-ref"/></svg>`, "lower bound (fractional machines)");
  if (costs.some((c) => c.cost > hi)) {
    key(`<svg width="14" height="10"><path d="M2,9L12,9L7,1Z" fill="${VIZ.series[0]}"/></svg>`, `above ${fx(hi, 0)}, three times the plan (on the top edge)`);
  }
  // Crosshair: what each was at that moment.
  const tip = div("hist-tip");
  tip.hidden = true;
  const cross = svgEl("line", { y1: m.t, y2: m.t + ih, class: "pc-cross" });
  cross.style.display = "none";
  svg.append(cross);
  const at = (pts, t) => { let v = null; for (const [pt, pv] of pts) if (pt <= t) v = pv; return v; };
  svg.addEventListener("mousemove", (ev) => {
    const r = svg.getBoundingClientRect();
    const px = ev.clientX - r.left;
    if (px < m.l || px > m.l + iw) { cross.style.display = "none"; tip.hidden = true; return; }
    const t = ((px - m.l) / iw) * t1;
    cross.setAttribute("x1", px); cross.setAttribute("x2", px); cross.style.display = "";
    const rows = [`<b>${fmtS(t)}</b>`];
    const last = [...costs].reverse().find((c) => c.t <= t);
    if (last) rows.push(`${esc(last.label)}: ${fx(last.cost)} (${last.recipes} recipes)`);
    for (const [k, rr] of rounds) {
      if (!rr.best.length || rr.best[0][0] > t || (rr.end < t && k !== Math.max(...rounds.keys()))) continue;
      rows.push(`round ${k}: best ${fx(at(rr.best, t))}, bound ${fx(at(rr.bound, t))}`);
    }
    if (relaxed) rows.push(`lower bound ${fx(relaxed.cost)}`);
    tip.innerHTML = rows.join("<br>");
    tip.hidden = false;
    tip.style.left = `${Math.min(px + 12, W - 240)}px`;
    tip.style.top = `${m.t}px`;
  });
  svg.addEventListener("mouseleave", () => { cross.style.display = "none"; tip.hidden = true; });
  const wrap = div("hist-chart");
  wrap.append(div("hist-title", "Cost of the plan as the planner went"), legend);
  const plot = div("hist-plot");
  plot.append(svg, tip);
  wrap.append(plot);
  return wrap;
}

// Each round of the integer program: its searches' best, the best bound, the gap between them, nodes and time.
function planRounds(steps) {
  const by = new Map();
  for (const s of steps) {
    if (s.kind !== "search" || !s.point) continue;
    if (!by.has(s.round)) by.set(s.round, { label: s.label, recipes: s.recipes, pts: new Map(), t0: s.t, t1: s.t });
    const r = by.get(s.round);
    r.pts.set(s.point.search, s.point);
    r.t1 = s.t;
  }
  if (!by.size) return null;
  const rows = [...by].map(([k, r]) => {
    const ps = [...r.pts.values()];
    const best = Math.min(...ps.map((p) => p.primal ?? Infinity));
    const bound = Math.max(...ps.map((p) => p.dual ?? -Infinity));
    // (On a tie the planner keeps the lowest seed's.)
    const winner = ps.filter((p) => p.primal === best).sort((a, b) => a.search - b.search)[0];
    // (A bound a hair above the best is the solver's tolerance: no gap.)
    const gap = isFinite(best) && isFinite(bound) && best > 0 ? Math.max(0, (100 * (best - bound)) / best) : null;
    const nodes = ps.reduce((a, p) => a + p.nodes, 0);
    const done = ps.filter((p) => p.end).length;
    return `<tr><td>${k}</td><td>${r.recipes}</td><td>${done}/${ps.length}${winner ? ` <span class="muted">(best: seed ${winner.search})</span>` : ""}</td>
      <td>${fx(best)}</td><td>${fx(bound)}</td><td>${gap == null ? "—" : fx(gap, 1) + "%"}</td><td>${nodes}</td><td>${fmtS(r.t1 - r.t0)}</td></tr>`;
  });
  return html(`<table class="hist-table plan-rounds"><caption>The integer program, round by round (its own objective: machines' area and one machine for each recipe used)</caption>
    <thead><tr><th>round</th><th>recipes</th><th>searches done</th><th>best</th><th>bound</th><th>gap</th><th>nodes</th><th>time</th></tr></thead><tbody>${rows.join("")}</tbody></table>`);
}

function planMachines(plan) {
  const by = new Map();
  for (const mm of plan.machines || []) {
    const k = `${mm.recipe}|${mm.machine}`;
    const e = by.get(k) || { recipe: mm.recipe, machine: mm.machine, n: 0, crafts: 0, out: 0, product: mm.product, area: 0 };
    e.n++; e.crafts += mm.crafts || 0; e.out += mm.outputRate || 0; e.area += (mm.w || 3) * (mm.h || 3);
    by.set(k, e);
  }
  const rows = [...by.values()].sort((a, b) => b.n - a.n || a.recipe.localeCompare(b.recipe));
  // (rawRates holds the fluids too; fluidRates is their part of it.)
  const ins = Object.entries(plan.rawRates || {}).filter(([, v]) => v > 1e-9).sort((a, b) => b[1] - a[1]);
  const outs = Object.entries(plan.outputs || {}).filter(([, v]) => v > 1e-9);
  const chips = (xs) => xs.map(([k, v]) => `<span class="chip">${ic(k.split("#")[0])}${esc(k)} <b>${fmtRate(v)}/s</b></span>`).join("");
  return html(`<div class="plan-machines">
    ${ins.length ? `<div class="chips"><span class="muted">in</span>${chips(ins)}</div>` : ""}
    ${outs.length ? `<div class="chips"><span class="muted">out</span>${chips(outs)}</div>` : ""}
    <table class="hist-table"><caption>${(plan.machines || []).length} machines by recipe</caption>
    <thead><tr><th>recipe</th><th>machine</th><th>machines</th><th>crafts/s</th><th>makes/s</th><th>tiles</th></tr></thead>
    <tbody>${rows.map((r) => `<tr><td>${ic(r.product || r.recipe.split("#")[0])}${esc(r.recipe)}</td><td>${ic(r.machine)}${esc(r.machine)}</td><td>${r.n}</td>
      <td>${fmtRate(r.crafts)}</td><td>${r.product ? `${fmtRate(r.out)} ${esc(r.product)}` : "—"}</td><td>${r.area}</td></tr>`).join("")}</tbody></table></div>`);
}

// --- split: the blocks of machines on their floorplan, and what goes between them ---

async function splitDetail(_, d) {
  const sp = await fileJson(S.run, "split/split.json");
  const W = Math.max(320, $("#detail").clientWidth - 24);
  const key = sp ? `${sp.blocks.length}|${sp.w}x${sp.h}|${sp.links.length}|${W}` : "none";
  if (key === DV.last) return undefined;
  DV.last = key;
  if (!sp) return div("muted pad", "No split yet.");
  const byId = new Map(((sp.plan && sp.plan.machines) || []).map((m) => [m.id, m]));
  const blocks = sp.blocks.map((ids, i) => {
    const rec = new Map();
    for (const id of ids) {
      const m = byId.get(id);
      const k = m ? m.recipe : "?";
      const e = rec.get(k) || { recipe: k, product: m && m.product, n: 0 };
      e.n++;
      rec.set(k, e);
    }
    const ins = sp.links.filter((l) => l.to === i), outs = sp.links.filter((l) => l.from === i);
    return { i, n: ids.length, recipes: [...rec.values()].sort((a, b) => b.n - a.n), ins, outs, box: (sp.boxes || [])[i] };
  });
  const el = div("split-detail");
  const between = sp.links.filter((l) => l.from >= 0 && l.to >= 0);
  el.append(html(`<div class="stats">
    <div class="stat"><div class="l">blocks</div><div class="v">${blocks.length}</div><div class="s">${sp.machines} machines</div></div>
    <div class="stat"><div class="l">floorplan</div><div class="v">${sp.w} × ${sp.h}</div><div class="s">the blocks' boxes as split (before their layouts)</div></div>
    <div class="stat"><div class="l">links between blocks</div><div class="v">${between.length}</div><div class="s">${sp.ports} ports; ${sp.links.length - between.length} to the edge</div></div>
  </div>`));
  el.append(splitPlan(sp, blocks, W));
  el.append(html(`<table class="hist-table split-table"><caption>Each block's machines (by recipe) and what it takes and sends</caption>
    <thead><tr><th>block</th><th>machines</th><th>recipes</th><th>takes</th><th>sends</th></tr></thead>
    <tbody>${blocks.map((b) => `<tr data-block="${b.i + 1}"><td>${b.i + 1}</td><td>${b.n}</td>
      <td>${b.recipes.map((r) => `<span class="chip">${ic(r.product || r.recipe.split("#")[0])}${esc(r.recipe)} ×${r.n}</span>`).join(" ")}</td>
      <td>${linkChips(b.ins, "from")}</td><td>${linkChips(b.outs, "to")}</td></tr>`).join("")}</tbody></table>`));
  return el;
}
function linkChips(ls, end) {
  return ls.map((l) => `<span class="chip" title="${esc(l.item)} ${fmtRate(l.rate)}/s ${end} ${l[end] < 0 ? "the edge" : "block " + (l[end] + 1)}">${ic(l.item)}${fmtRate(l.rate)}/s ${l[end] < 0 ? "edge" : (end === "from" ? "from " : "to ") + (l[end] + 1)}</span>`).join(" ");
}

// The floorplan: each block's box (its number, machines, and its main recipes' icons), and its links to other blocks
// as lines between box centres (width by rate; fluids dashed).
function splitPlan(sp, blocks, W) {
  const pad = 8, sc = Math.min((W - 2 * pad) / sp.w, 460 / sp.h);
  const H = sp.h * sc + 2 * pad;
  const svg = svgEl("svg", { width: W, height: H, class: "hist-svg", role: "img", "aria-label": "the blocks' floorplan" });
  const X = (v) => pad + v * sc, Y = (v) => pad + v * sc;
  svg.append(svgEl("rect", { x: X(0), y: Y(0), width: sp.w * sc, height: sp.h * sc, fill: "none", stroke: VIZ.grid }));
  const centre = (i) => { const b = blocks[i].box; return b ? [X(b.x + b.w / 2), Y(b.y + b.h / 2)] : null; };
  const maxRate = Math.max(1e-9, ...sp.links.map((l) => l.rate));
  for (const l of sp.links) {
    if (l.from < 0 || l.to < 0) continue;
    const a = centre(l.from), b = centre(l.to);
    if (!a || !b) continue;
    svg.append(svgEl("line", { x1: a[0], y1: a[1], x2: b[0], y2: b[1], stroke: l.fluid ? VIZ.series[2] : VIZ.series[1], "stroke-width": 1 + 3 * Math.sqrt(l.rate / maxRate), "stroke-dasharray": l.fluid ? "4 3" : "", opacity: 0.8 },
    ));
  }
  for (const b of blocks) {
    if (!b.box) continue;
    const g = svgEl("g", { class: "split-box", "data-block": b.i + 1 });
    g.append(svgEl("rect", { x: X(b.box.x), y: Y(b.box.y), width: b.box.w * sc, height: b.box.h * sc, rx: 3, fill: VIZ.surface, stroke: VIZ.series[0], "stroke-width": 1.5 }));
    g.append(svgEl("text", { x: X(b.box.x) + 5, y: Y(b.box.y) + 14, fill: VIZ.ink, "font-size": 12, "font-weight": 600 }, `${b.i + 1}`));
    g.append(svgEl("text", { x: X(b.box.x) + 5, y: Y(b.box.y) + 27, fill: VIZ.ink2, "font-size": 10 }, `${b.n} machines`));
    if (haveIcons) {
      const size = Math.min(20, Math.max(10, (b.box.w * sc - 10) / 4));
      b.recipes.slice(0, Math.max(0, Math.floor((b.box.w * sc - 8) / (size + 2)))).forEach((r, k) => {
        const name = r.product || r.recipe.split("#")[0];
        if (Y(b.box.y) + 32 + size < Y(b.box.y + b.box.h)) g.append(svgEl("image", { href: `/api/icon/${enc(name)}`, x: X(b.box.x) + 5 + k * (size + 2), y: Y(b.box.y) + 32, width: size, height: size, preserveAspectRatio: "xMinYMid slice" }));
      });
    }
    const t = svgEl("title");
    t.textContent = `block ${b.i + 1}: ${b.n} machines\n${b.recipes.map((r) => `${r.recipe} ×${r.n}`).join("\n")}`;
    g.append(t);
    svg.append(g);
  }
  const wrap = div("hist-chart");
  wrap.append(div("hist-title", "Floorplan of the blocks"));
  const lg = div("hist-legend");
  lg.append(html(`<span><svg width="18" height="10"><line x1="0" x2="18" y1="5" y2="5" stroke="${VIZ.series[1]}" stroke-width="3"/></svg>items between blocks (width: rate)</span>`));
  lg.append(html(`<span><svg width="18" height="10"><line x1="0" x2="18" y1="5" y2="5" stroke="${VIZ.series[2]}" stroke-width="2" stroke-dasharray="4 3"/></svg>fluids</span>`));
  wrap.append(lg, svg);
  return wrap;
}

// --- blocks: every block's best layout, small; click one to see it in the layout view ---

async function blocksDetail(phase, d) {
  const dir = phase === "reshape" ? "reshape" : "blocks";
  const files = [...knownLayouts().entries()].filter(([f]) => new RegExp(`^${dir}/block_\\d+/result/layout\\.json$`).test(f))
    .sort((a, b) => a[0].localeCompare(b[0], undefined, { numeric: true }));
  const W = $("#detail").clientWidth;
  const key = files.map(([f, t]) => `${f}@${t}`).join(",") + `|${W}`;
  if (key === DV.last) return undefined;
  DV.last = key;
  if (!files.length) return div("muted pad", phase === "reshape" ? "No reshaped block yet." : "No block has a layout yet.");
  const el = div("blocks-detail");
  const all = (d.blocks || []).length;
  el.append(div("muted", `${files.length}${all && dir === "blocks" ? ` of ${all}` : ""} blocks with a layout; click one to see it in the layout view below`));
  const grid = div("block-grid");
  el.append(grid);
  const name = S.run;
  for (const [f] of files) {
    const card = html(`<button class="block-card" data-file="${esc(f)}" title="${esc(layoutLabel(f))}: show it in the layout view"><canvas></canvas><div class="bc-t"></div></button>`);
    grid.append(card);
    api(`/api/runs/${enc(name)}/file?path=${enc(f)}`).then((L) => {
      if (S.run !== name) return;
      const machines = L.entities.filter((e) => e.kind === "MACHINE").length;
      const belts = L.counts ? L.counts.belts : L.entities.filter((e) => e.kind === "BELT").length;
      $(".bc-t", card).innerHTML = `<b>${esc(layoutLabel(f))}</b> ${L.w} × ${L.h}<br><span class="muted">${machines} machines · ${belts} belts${(L.errors || []).length ? ` · <span class="bad">${L.errors.length} errors</span>` : ""}</span>`;
      thumb($("canvas", card), L, 180);
    }).catch(() => { $(".bc-t", card).textContent = `${layoutLabel(f)}: not readable`; });
  }
  grid.addEventListener("click", (ev) => {
    const c = ev.target.closest("[data-file]");
    if (!c) return;
    $("#layoutPick").value = c.dataset.file;
    pickLayout(true);
    $("#layoutPanel").scrollIntoView({ behavior: "smooth", block: "start" });
  });
  return el;
}

// A layout, small: machines filled by recipe, belts and pipes as their tiles, poles as dots.
function thumb(cv, L, size) {
  const sc = Math.max(1, Math.floor(Math.min(size / L.w, size / L.h) * 2) / 2);
  const dpr = window.devicePixelRatio || 1;
  cv.width = Math.ceil(L.w * sc * dpr);
  cv.height = Math.ceil(L.h * sc * dpr);
  cv.style.width = `${L.w * sc}px`;
  cv.style.height = `${L.h * sc}px`;
  const g = cv.getContext("2d");
  g.scale(dpr, dpr);
  g.fillStyle = "#1b1d21";
  g.fillRect(0, 0, L.w * sc, L.h * sc);
  for (const e of L.entities) {
    const w = (e.w || 1) * sc, h = (e.h || 1) * sc, x = e.x * sc, y = e.y * sc;
    switch (e.kind) {
      case "MACHINE": g.fillStyle = hashColor(e.recipe || e.name || ""); g.fillRect(x + 0.5, y + 0.5, w - 1, h - 1); break;
      case "BELT": case "UG_IN": case "UG_OUT": case "SPLITTER": case "LOADER_IN": case "LOADER_OUT": g.fillStyle = "#8a7a3a"; g.fillRect(x, y, w, h); break;
      case "PIPE": case "PIPE_UG": case "INFINITY_PIPE": case "TANK": case "VALVE": g.fillStyle = "#3f6f8f"; g.fillRect(x, y, w, h); break;
      case "INSERTER": g.fillStyle = "#6b6f76"; g.fillRect(x + w / 4, y + h / 4, w / 2, h / 2); break;
      case "POLE": g.fillStyle = "#9a7b4f"; g.fillRect(x + w / 3, y + h / 3, w / 3, h / 3); break;
      default: g.fillStyle = "#4a4f57"; g.fillRect(x, y, w, h);
    }
  }
}

// --- stitch, merge, search: the phase's layout in the layout view, with its numbers ---

async function layoutDetail(phase, d) {
  const want = phase === "stitch" ? ["stitch/result/layout.json", "stitch/last/layout.json"] : phase === "merge" ? ["merge/result/layout.json"] : ["search/result/layout.json"];
  const known = knownLayouts();
  const f = want.find((w) => known.has(w));
  const key = `${f}@${f ? known.get(f) : ""}`;
  if (key === DV.last) return undefined;
  DV.last = key;
  if (!f) return div("muted pad", "No layout from this phase yet.");
  const L = await fileJson(S.run, f);
  if (!L) return div("muted pad", `${f}: not readable`);
  if (view.file !== f) { $("#layoutPick").value = f; pickLayout(true); }
  const machines = L.entities.filter((e) => e.kind === "MACHINE").length;
  const c = L.counts || {};
  const errs = (L.errors || []).length;
  const el = div("layout-detail");
  el.append(html(`<div class="stats">
    <div class="stat"><div class="l">${esc(layoutLabel(f))}</div><div class="v">${L.w} × ${L.h}</div><div class="s">${L.w * L.h} tiles${errs ? "" : ", valid"}</div></div>
    <div class="stat"><div class="l">machines</div><div class="v">${machines}</div></div>
    <div class="stat"><div class="l">belts</div><div class="v">${c.belts ?? "—"}</div><div class="s">${c.undergrounds != null ? `${c.undergrounds} undergrounds` : ""}</div></div>
    <div class="stat"><div class="l">inserters</div><div class="v">${c.inserters ?? L.entities.filter((e) => e.kind === "INSERTER").length}</div></div>
    ${errs ? `<div class="stat"><div class="l">errors</div><div class="v bad">${errs}</div><div class="s">${esc((L.errors[0] && (L.errors[0].message || L.errors[0].kind || JSON.stringify(L.errors[0]))) || "")}</div></div>` : ""}
  </div>`));
  el.append(div("muted", "Shown in the layout view below."));
  return el;
}

// --- emit: the blueprint strings and the files written ---

async function emitDetail(_, d) {
  const files = (d.files || []).filter((f) => f.startsWith("emit/"));
  const key = files.join(",");
  if (key === DV.last) return undefined;
  DV.last = key;
  if (!files.length) return div("muted pad", "Nothing emitted yet.");
  const el = div("emit-detail");
  const strings = files.filter((f) => f.endsWith(".txt") && /string|blueprint/.test(f));
  for (const f of strings) {
    const t = await fileText(S.run, f);
    if (t == null) continue;
    el.append(html(`<div class="bp"><div class="row"><strong>${esc(f.slice(5))}</strong><span class="muted">${(t.length / 1024).toFixed(0)} kB</span>
      <button data-copy>Copy</button></div><textarea readonly spellcheck="false">${esc(t.trim())}</textarea></div>`));
  }
  el.append(html(`<div class="chips"><span class="muted">files</span>${files.map((f) => `<a class="chip" target="_blank" href="/api/runs/${enc(S.run)}/file?path=${enc(f)}">${esc(f.slice(5))}</a>`).join("")}</div>`));
  el.addEventListener("click", async (ev) => {
    const b = ev.target.closest("[data-copy]");
    if (!b) return;
    const ta = $("textarea", b.closest(".bp"));
    try { await navigator.clipboard.writeText(ta.value); b.textContent = "Copied"; } catch { ta.select(); document.execCommand("copy"); b.textContent = "Copied"; }
    setTimeout(() => { b.textContent = "Copy"; }, 1500);
  });
  return el;
}

// --- sim, check: the verdicts and the history are in their own panels ---

async function checkDetail(phase, d) {
  const p = d.phases.find((x) => x.phase === phase);
  const ran = p && ["done", "stopped", "failed", "stale"].includes(p.state);
  const v = ran ? await fileJson(S.run, `${phase}/verdict.json`) : null;
  const key = `${p ? p.state : ""}|${JSON.stringify(v || null).length}`;
  if (key === DV.last) return undefined;
  DV.last = key;
  const el = div("check-detail");
  if (!v) {
    const why = p && p.state === "running" ? "Running: its live status is in the Live panel." : p && p.state === "unavailable" ? p.summary : "No verdict yet.";
    el.append(div("muted pad", why));
    return el;
  }
  el.append(html(`<div class="verdicts">${phase === "sim" ? simVerdict(v, true) : checkVerdict(v, true)}</div>`));
  // Each output against its plan, in numbers.
  const rows = phase === "sim"
    ? Object.entries(v.ports || {}).map(([item, q]) => [item, q.items, q.rate, q.planned, q.pct])
    : (v.output_totals || []).map((t) => [t.item, t.got, null, t.planned, t.planned > 0 ? (100 * t.got) / t.planned : 0]);
  if (rows.length) {
    el.append(html(`<table class="hist-table"><caption>Outputs against the plan</caption>
      <thead><tr><th>output</th><th>${phase === "sim" ? "items" : "got"}</th>${phase === "sim" ? "<th>rate/s</th>" : ""}<th>planned${phase === "sim" ? "/s" : ""}</th><th>share</th></tr></thead>
      <tbody>${rows.map(([item, got, rate, planned, pct]) => `<tr><td>${ic(item)}${esc(item)}</td><td>${fmtRate(got || 0)}</td>${phase === "sim" ? `<td>${fmtRate(rate || 0)}</td>` : ""}<td>${fmtRate(planned || 0)}</td><td>${fx(pct, 0)}%</td></tr>`).join("")}</tbody></table>`));
  }
  if (!$("#historyPanel").hidden) {
    const go = html(`<div class="row"><button>History (below)</button></div>`);
    go.addEventListener("click", () => $("#historyPanel").scrollIntoView({ behavior: "smooth", block: "start" }));
    el.append(go);
  }
  return el;
}

// --- job form ------------------------------------------------------------------------------------------------------
// The main settings of the job in the JSON next to it, both ways: a change in the form rewrites the JSON (settings the
// form has no field for stay as they are; a field left empty takes the default), a change in the JSON fills the form.
// Names come from the game data the job names (/api/game).

const JOB_EDGES = ["north", "east", "south", "west"];
// A field: [label, path, kind, extra]. Kinds: text, num, int, check, select (options: list or a key of the game
// lists), list (comma-separated names, datalist for one).
const JOB_FORM = [
  { title: "Game", fields: [
    ["game data", "data", "select", { options: "files", none: "recipes.json (base game, Space Age)" }],
    ["machine", "machine", "text", { list: "machines", placeholder: "assembling-machine-2", tip: "the machine for crafting recipes when [machines] is not given" }],
    ["machines", "machines", "list", { list: "machines", placeholder: "the machine above (\"auto\": fastest per category)", tip: "allowed machines, comma-separated" }],
    ["quality", "quality", "text", { placeholder: "normal" }],
    ["fuel", "fuel", "text", { list: "items", placeholder: "coal" }],
  ] },
  { title: "Targets", table: "targets", cols: [["item", "name", "text", { list: "items" }], ["per second", "amount", "num", { step: "any" }]], add: { name: "", amount: 1 } },
  { title: "Inputs", table: "sources", note: "what comes in, and on which edge (raw resources the plan needs and no input names enter anywhere)", cols: [["item", "name", "text", { list: "items" }], ["edge", "edge", "select", { options: JOB_EDGES, none: "any" }]], add: { name: "", edge: "west" } },
  { title: "Outputs", table: "outputs", note: "where products leave (none listed: any edge)", cols: [["item", "name", "text", { list: "items" }], ["edge", "edge", "select", { options: JOB_EDGES, none: "any" }]], add: { name: "", edge: "east" } },
  { title: "Belts and inserters", fields: [
    ["belt tier", "belt_tier", "select", { options: "belt_tiers", none: "fast" }],
    ["belt stack size", "belt_stack_size", "int", { placeholder: "1", tip: "Space Age belt stacking" }],
    ["lane sharing", "lane_sharing", "check"],
    ["inserters", "inserters.allowed", "list", { list: "inserters", placeholder: "the default set", tip: "allowed inserters, comma-separated" }],
  ] },
  { title: "Search", fields: [
    ["time budget (s)", "search.time_budget_s", "num", { placeholder: "default", tip: "a factory of blocks gives its blocks blocks.block_time_share of it" }],
    ["threads", "search.threads", "int", { placeholder: "default" }],
    ["stop after (valid layouts)", "search.stop_after", "int", { placeholder: "the whole budget", tip: "end the search at this many valid layouts instead of the budget; a factory of blocks ends blocks.refine_s (60 s) after every block has a layout. A phase started with a time limit ignores it" }],
    ["seeds per size", "search.seeds_per_size", "int", { placeholder: "default" }],
    ["seed", "search.seed", "int", { placeholder: "default" }],
    ["box aspect (w/h)", "box.aspect", "num", { placeholder: "1" }],
    ["largest box size", "box.max_size", "int", { placeholder: "no limit" }],
  ] },
  { title: "Factory of blocks", toggle: "blocks", on: { max_machines: 16 }, note: "a job with more machines than this is split into blocks, searched one by one and stitched", fields: [
    ["max machines a block", "blocks.max_machines", "int"],
    ["size by", "blocks.size_by", "select", { options: ["weight", "machines"], none: "weight" }],
    ["block time share", "blocks.block_time_share", "num", { placeholder: "default", tip: "the share of search.time_budget_s the block search gets" }],
    ["local sinks below (/s)", "blocks.local_sinks", "num", { placeholder: "off", tip: "by-products made slower than this end in a chest in their block" }],
    ["robot links below (/s)", "blocks.bot_links", "num", { placeholder: "off", tip: "links between blocks this slow go by robots" }],
    ["templates", "blocks.templates", "check", { def: true, tip: "ready-made layouts for simple blocks (machine columns)" }],
    ["repack", "blocks.repack", "check"],
    ["merge", "blocks.merge", "check"],
  ] },
  { title: "Sushi loop", toggle: "sushi", on: { max_rate: 0.01 }, note: "items made and used inside, slower than this, share one belt loop", fields: [
    ["max rate (/s)", "sushi.max_rate", "num", { step: "any" }],
  ] },
  { title: "Checks after emit", toggle: "checks", on: { sim: true, level: "L0" }, note: "the flow model (minutes) and the game check (hours, where Factorio is installed) run after every emit", fields: [
    ["flow model", "checks.sim", "check", { def: true }],
    ["game check", "checks.game", "check", { tip: "only where the game is found (FACTORIO)" }],
    ["level", "checks.level", "select", { options: ["L0", "L1c", "L1", "L1s", "L2", "L2s", "L3", "L3s", "L4", "L5"], none: "L0" }],
    ["history every (game s)", "checks.history_s", "num", { placeholder: "none", tip: "record crafts and outputs over game time, for the History graphs" }],
  ] },
  { title: "Power, fluids, products", fields: [
    ["power", "power.mode", "select", { options: ["set-cover", "lattice", "none"], none: "set-cover" }],
    ["pole", "power.pole", "select", { options: "poles", none: "default" }],
    ["fluids", "fluids.mode", "select", { options: ["pipes", "infinity-pipe", "manual"], none: "pipes" }],
    ["products leave by", "sinks.mode", "select", { options: ["port", "chest"], none: "port" }],
  ] },
  { title: "Beacons and modules", toggle: "beacons", on: { mode: "lattice", beacon: "beacon", modules: ["speed-module-3", "speed-module-3"], per_machine: 2 }, fields: [
    ["placed", "beacons.mode", "select", { options: ["lattice", "set-cover"] }],
    ["beacon", "beacons.beacon", "select", { options: "beacons" }],
    ["beacon modules", "beacons.modules", "list", { list: "modules" }],
    ["beacons a machine", "beacons.per_machine", "int"],
    ["machine modules", "beacons.machine_modules", "list", { list: "modules", placeholder: "none" }],
  ] },
];

const G = { data: null, lists: { files: [], items: [], belt_tiers: [], machines: [], inserters: [], modules: [], beacons: [], poles: [] } };
async function loadGame(data, msgEl) {
  const want = data || "recipes.json";
  if (G.data === want) return;
  G.data = want;
  try {
    G.lists = await api(`/api/game?data=${enc(want)}`);
    G.lists.items = [...G.lists.items, ...G.lists.fluids];
  } catch (e) {
    msg(msgEl || $("#jobMsg"), `game data ${want}: ${e.message}`, "bad");
    return;
  }
  for (const k of ["items", "machines", "inserters", "modules", "beacons", "poles"])
    $(`#dl-${k}`).innerHTML = G.lists[k].map((n) => `<option value="${esc(n)}">`).join("");
  // Selects whose options come from the game data.
  for (const f of FORMS) {
    $$("select[data-opts]", f.form).forEach((s) => fillSelect(s));
    f.fill();
  }
}

const getPath = (o, p) => p.split(".").reduce((v, k) => (v == null ? undefined : v[k]), o);
function setPath(o, p, v) {
  const ks = p.split(".");
  let c = o;
  for (const k of ks.slice(0, -1)) {
    if (c[k] == null || typeof c[k] !== "object") c[k] = {};
    c = c[k];
  }
  const last = ks[ks.length - 1];
  if (v === undefined) delete c[last];
  else c[last] = v;
  // A section left empty goes (so its defaults apply).
  if (v === undefined && ks.length > 1) {
    const parent = getPath(o, ks.slice(0, -1).join("."));
    if (parent && typeof parent === "object" && !Array.isArray(parent) && !Object.keys(parent).length) setPath(o, ks.slice(0, -1).join("."), undefined);
  }
}

function fieldHtml([label, path, kind, x = {}]) {
  const tip = x.tip ? ` title="${esc(x.tip)}"` : "";
  const ph = x.placeholder ? ` placeholder="${esc(x.placeholder)}"` : "";
  const list = x.list ? ` list="dl-${x.list}"` : "";
  let input;
  if (kind === "check") input = `<input type="checkbox" data-path="${path}" data-kind="check"${x.def ? ' data-def="1"' : ""}>`;
  else if (kind === "select") input = `<select data-path="${path}" data-kind="select" data-opts="${esc(JSON.stringify(x.options))}" data-none="${esc(x.none || "")}"></select>`;
  else input = `<input data-path="${path}" data-kind="${kind}"${kind === "num" || kind === "int" ? ` type="number" step="${x.step || (kind === "int" ? 1 : "any")}"` : ""}${ph}${list} spellcheck="false">`;
  return `<label class="f"${tip} data-for="${path}"><span>${esc(label)}</span>${input}</label>`;
}
function fillSelect(s) {
  const o = JSON.parse(s.dataset.opts);
  const opts = Array.isArray(o) ? o : G.lists[o] || [];
  const cur = s.value;
  s.innerHTML = (s.dataset.none ? `<option value="">${esc(s.dataset.none)}</option>` : "") + opts.map((n) => `<option>${esc(n)}</option>`).join("");
  if (cur && !opts.includes(cur)) s.insertAdjacentHTML("beforeend", `<option>${esc(cur)}</option>`);
  s.value = cur;
}
function readField(el) {
  const v = el.value.trim();
  switch (el.dataset.kind) {
    case "check": return el.checked === !!el.dataset.def ? undefined : el.checked;
    case "num": return v === "" ? undefined : Number(v);
    case "int": return v === "" ? undefined : Math.round(Number(v));
    case "list": { const xs = v.split(",").map((x) => x.trim()).filter(Boolean); return xs.length ? xs : undefined; }
    default: return v === "" ? undefined : v;
  }
}

// A job form: the fieldsets of JOB_FORM in [form], both ways with the JSON in [text]; [locks] (setting -> the phase
// that read it) disables what a run can no longer change.
const FORMS = [];
class JobForm {
  constructor(form, text, msgEl) {
    Object.assign(this, { form, text, msgEl, locks: {} });
    FORMS.push(this);
    form.innerHTML = JOB_FORM.map((sec, i) => {
      const head = sec.toggle
        ? `<legend><label data-for="${sec.toggle}"><input type="checkbox" data-toggle="${sec.toggle}" data-sec="${i}"> ${esc(sec.title)}</label></legend>`
        : `<legend>${esc(sec.title)}</legend>`;
      const note = sec.note ? `<div class="note">${esc(sec.note)}</div>` : "";
      const body = sec.table
        ? `<table data-table="${sec.table}" data-sec="${i}"><tbody></tbody></table><button type="button" class="add" data-add="${i}">+ add</button>`
        : sec.fields.map(fieldHtml).join("");
      return `<fieldset data-sec="${i}">${head}${note}${body}</fieldset>`;
    }).join("");
    $$("select[data-opts]", form).forEach((s) => fillSelect(s));
    form.addEventListener("input", (ev) => { if (ev.target.tagName !== "SELECT" && ev.target.type !== "checkbox") this.changed(ev); });
    form.addEventListener("change", (ev) => { if (ev.target.tagName === "SELECT" || ev.target.type === "checkbox") this.changed(ev); });
    form.addEventListener("click", (ev) => this.clicked(ev));
    let timer = null;
    text.addEventListener("input", () => {
      clearTimeout(timer);
      timer = setTimeout(() => { const o = this.obj(); if (o) loadGame(o.data, msgEl); this.fill(); }, 300);
    });
  }
  // The job as the JSON holds it (null when it does not parse); its indent kept when written back.
  obj() {
    const t = this.text.value.trim();
    if (!t) return {};
    try { const v = JSON.parse(t); return v && typeof v === "object" && !Array.isArray(v) ? v : null; } catch { return null; }
  }
  write(o) {
    const m = this.text.value.match(/\n( +)"/);
    this.text.value = JSON.stringify(o, null, m ? m[1].length : 2) + "\n";
    this.text.dispatchEvent(new Event("edited"));
  }
  // Every setting the form shows, for a lock query.
  paths() {
    const ps = new Set(["data"]);
    for (const sec of JOB_FORM) {
      if (sec.toggle) ps.add(sec.toggle);
      if (sec.table) ps.add(sec.table);
      for (const f of sec.fields || []) ps.add(f[1]);
    }
    return [...ps];
  }
  fill() {
    const o = this.obj();
    const form = this.form;
    form.classList.toggle("stale", o === null);
    if (o === null) return; // (The JSON has an error: the form waits for it to parse.)
    for (const el of $$("[data-path]", form)) {
      if (el.closest("table")) continue;
      const v = getPath(o, el.dataset.path);
      if (el.dataset.kind === "check") el.checked = v === undefined ? !!el.dataset.def : !!v;
      else if (el.dataset.kind === "list") el.value = Array.isArray(v) ? v.join(", ") : v ?? "";
      else if (el.tagName === "SELECT") {
        if (v != null && ![...el.options].some((op) => op.value === String(v))) el.insertAdjacentHTML("beforeend", `<option>${esc(v)}</option>`);
        el.value = v ?? "";
      } else el.value = v ?? "";
    }
    JOB_FORM.forEach((sec, i) => {
      const fs = $(`fieldset[data-sec="${i}"]`, form);
      if (sec.toggle) {
        const on = o[sec.toggle] != null;
        $(`[data-toggle]`, fs).checked = on;
        for (const el of $$("[data-path]", fs)) el.disabled = !on;
      }
      if (sec.table) {
        const rows = Array.isArray(o[sec.table]) ? o[sec.table] : [];
        $("tbody", fs).innerHTML = rows.map((r, k) => `<tr data-row="${k}">${sec.cols.map(([label, key, kind, x = {}]) => {
          const v = r[key] ?? "";
          if (kind === "select") {
            const opts = (x.none ? [""] : []).concat(x.options);
            return `<td><select data-col="${key}" title="${esc(label)}">${opts.map((n) => `<option value="${esc(n)}"${String(v) === n ? " selected" : ""}>${esc(n || x.none)}</option>`).join("")}</select></td>`;
          }
          return `<td><input data-col="${key}" data-kind="${kind}" title="${esc(label)}" placeholder="${esc(label)}" value="${esc(v)}"${x.list ? ` list="dl-${x.list}"` : ""}${kind === "num" ? ' type="number" step="any"' : ""} spellcheck="false"></td>`;
        }).join("")}<td class="x"><button type="button" data-del="${k}" title="remove">×</button></td></tr>`).join("");
      }
    });
    this.applyLocks();
  }
  // What a phase that ran has read stays as it is: its fields disabled, with which phase read it.
  applyLocks() {
    const form = this.form;
    const lockOf = (p) => this.locks[p];
    const why = (by) => (by ? `read by ${by}, which ran: start a new run to change it` : "");
    for (const lab of $$("[data-for]", form)) {
      const by = lockOf(lab.dataset.for);
      lab.classList.toggle("locked", !!by);
      const mark = lab.closest("legend") || $("span", lab);
      if (mark) mark.dataset.lock = by || "";
      if (by) { lab.title = why(by); for (const el of $$("input, select", lab)) el.disabled = true; }
    }
    JOB_FORM.forEach((sec, i) => {
      if (!sec.table) return;
      const fs = $(`fieldset[data-sec="${i}"]`, form);
      const by = lockOf(sec.table);
      fs.classList.toggle("locked", !!by);
      $("legend", fs).dataset.lock = by || "";
      fs.title = why(by);
      if (by) for (const el of $$("input, select, button", fs)) el.disabled = true;
    });
    // A section with nothing left to change (hidden with "only what can change").
    for (const fs of $$("fieldset[data-sec]", form)) {
      const open = $$("[data-for]", fs).some((l) => !l.classList.contains("locked")) || ($("table", fs) && !fs.classList.contains("locked"));
      fs.classList.toggle("all-locked", !open);
    }
  }
  // A form change into the JSON.
  changed(ev) {
    const el = ev.target;
    const o = this.obj();
    if (o === null) { msg(this.msgEl, "the JSON has an error: fix it there first", "bad"); return; }
    if (el.dataset.toggle) {
      const sec = JOB_FORM[+el.dataset.sec];
      setPath(o, sec.toggle, el.checked ? (o[sec.toggle] ?? structuredClone(sec.on)) : undefined);
      this.write(o);
      this.fill();
    } else if (el.dataset.col) {
      const sec = JOB_FORM[+el.closest("table").dataset.sec];
      const k = +el.closest("tr").dataset.row;
      const rows = Array.isArray(o[sec.table]) ? o[sec.table] : (o[sec.table] = []);
      const v = el.value.trim();
      if (v === "") delete rows[k][el.dataset.col];
      else rows[k][el.dataset.col] = el.dataset.kind === "num" ? Number(v) : v;
      this.write(o);
    } else if (el.dataset.path) {
      setPath(o, el.dataset.path, readField(el));
      this.write(o);
      if (el.dataset.path === "data") loadGame(el.value, this.msgEl);
    }
  }
  clicked(ev) {
    const add = ev.target.closest("[data-add]");
    const del = ev.target.closest("[data-del]");
    if (!add && !del) return;
    const o = this.obj();
    if (o === null) { msg(this.msgEl, "the JSON has an error: fix it there first", "bad"); return; }
    const sec = JOB_FORM[+(add ? add.dataset.add : del.closest("table").dataset.sec)];
    const rows = Array.isArray(o[sec.table]) ? o[sec.table] : (o[sec.table] = []);
    if (add) rows.push(structuredClone(sec.add));
    else rows.splice(+del.dataset.del, 1);
    if (!rows.length && sec.table !== "targets") delete o[sec.table];
    this.write(o);
    this.fill();
    if (add) $(`fieldset[data-sec="${JOB_FORM.indexOf(sec)}"] tr:last-child input`, this.form)?.focus();
  }
}

const NEWF = new JobForm($("#jobForm"), $("#jobText"), $("#jobMsg"));
const jobObj = () => NEWF.obj();
const fillForm = () => NEWF.fill();
$("#showForm").addEventListener("change", () => { $("#jobForm").hidden = !$("#showForm").checked; });
$("#blankJob").addEventListener("click", () => {
  $("#jobText").value = JSON.stringify({
    targets: [{ name: "automation-science-pack", amount: 1 }],
    sources: [{ name: "iron-plate", edge: "west" }, { name: "copper-plate", edge: "west" }],
    outputs: [{ name: "automation-science-pack", edge: "east" }],
    machine: "assembling-machine-2",
    belt_tier: "fast",
    search: { time_budget_s: 600 },
  }, null, 2) + "\n";
  jobStem = null;
  $$("#jobList li").forEach((l) => l.classList.remove("sel"));
  $("#newName").placeholder = "(job name and time)";
  loadGame(null);
  fillForm();
  msg($("#jobMsg"), "a new job: set its targets and inputs", "ok");
});

// --- queue ---------------------------------------------------------------------------------------------------------

async function loadQueue() {
  let q;
  try { q = await api("/api/queue"); } catch { return; }
  const busy = q.items.filter((i) => i.state === "running").reduce((a, i) => a + i.threads, 0);
  $("#queueInfo").textContent = `${busy} of ${q.cores} cores busy`;
  const now = Date.now() / 1000;
  $("#queue tbody").innerHTML = q.items
    .map((i) => {
      const time = i.started ? fmtS((i.finished || now) - i.started) : "";
      const limit = i.until_stopped ? "until stopped" : i.limit_s ? fmtS(i.limit_s) : "";
      const act = i.state === "queued" ? `<button data-cancel="${i.id}">Cancel</button>` : i.state === "running" ? `<button data-cancel="${i.id}" class="danger" title="Stop now; killed a minute later if still running">Stop</button>` : "";
      return `<tr><td>${i.id}</td><td><a href="#run=${enc(i.run)}">${esc(i.run)}</a></td><td>${esc(i.phase)}</td>
        <td style="color:${STATE_COLORS[i.state] || "inherit"}">${esc(i.state)}</td><td>${i.threads}</td>
        <td>${i.started ? clock(i.started) : clock(i.queued) + " (queued)"}</td><td>${time}</td><td>${limit}</td><td>${act}</td><td>${esc(i.message || "")}</td></tr>`;
    })
    .join("") || `<tr><td colspan="10" class="muted">nothing queued yet</td></tr>`;
}
$("#queue").addEventListener("click", async (ev) => {
  const b = ev.target.closest("button[data-cancel]");
  if (!b) return;
  try { await post(`/api/queue/${b.dataset.cancel}/cancel`); } catch (e) { alert(e.message); }
  loadQueue();
});
$("#queue").addEventListener("click", (ev) => { if (ev.target.closest("a")) showTab("runs"); });

// --- results -------------------------------------------------------------------------------------------------------
// Each science (what a group of layouts makes) by help level: the best verdict of its layouts in the game, and below it
// in the flow model. A science opens to its layouts, each with its own verdicts; a run's name opens it in Runs.

const R = { data: null, open: new Set() };

async function loadResults() {
  try {
    R.data = await api("/api/results");
    msg($("#resultsMsg"), "");
  } catch (e) {
    msg($("#resultsMsg"), e.message, "bad");
    return;
  }
  renderResults();
}

const hrs = (h) => (h >= 10 ? h.toFixed(0) : h.toFixed(1)).replace(/\.0$/, "");
const lowest = (ports) => { const v = Object.values(ports || {}); return v.length ? Math.min(...v) : null; };

// The game's verdict: "pass 24 h", "fail 63%", "stopped 63%"; its fails as the tooltip.
function gameCell(v) {
  if (!v) return "";
  const pct = lowest(v.ports);
  const title = esc([`${v.level} ${v.label || ""}, ${hrs(v.hours)} game h (${hrs(v.warmup_hours)} h warm-up)`, ...(v.fails || [])].join("\n"));
  if (v.pass) return `<span class="g-pass" title="${title}">pass ${hrs(v.hours)} h</span>`;
  const word = v.stopped ? "stopped" : "fail";
  return `<span class="${v.stopped ? "g-stop" : "g-fail"}" title="${title}">${word}${pct != null ? " " + pct.toFixed(0) + "%" : ""}</span>`;
}
// The flow model's verdict, small, under the game's.
function modelCell(v) {
  if (!v) return "";
  const pct = lowest(v.ports);
  const what = v.pass ? "pass" : v.stopped ? "stopped" : "fail";
  return `<span class="m${v.pass ? " m-pass" : ""}" title="the flow model: ${hrs(v.hours)} game h">model ${what}${!v.pass && pct != null ? " " + pct.toFixed(0) + "%" : ""}</span>`;
}

function renderResults() {
  const d = R.data;
  if (!d) return;
  $("#results thead").innerHTML = `<tr><th>Science</th><th>Machines</th><th>Fairest pass</th>${d.levels
    .map((l) => `<th title="${esc(l.label)}">${esc(l.name)}<br><span class="muted">${esc(l.label)}</span></th>`)
    .join("")}</tr>`;
  const rows = [];
  for (const s of d.sciences) {
    const fairest = [...d.levels].reverse().find((l) => s.best[l.name] && s.best[l.name].game && s.best[l.name].game[1].pass);
    const open = R.open.has(s.item);
    const machines = s.layouts.length ? s.layouts.map((l) => l.machines ?? "?").join(" / ") : `<span class="note">${esc(s.note || "no layout yet")}</span>`;
    rows.push(`<tr class="sci" data-item="${esc(s.item)}"><td>${s.layouts.length ? (open ? "▾ " : "▸ ") : ""}<strong>${esc(s.name)}</strong></td><td>${machines}</td>
      <td>${fairest ? `<span class="g-pass">${esc(fairest.name)} ${esc(fairest.label)}</span>` : s.layouts.length ? "—" : ""}</td>${d.levels
      .map((l) => {
        const b = s.best[l.name];
        if (!b) return "<td></td>";
        const g = b.game ? gameCell(b.game[1]) : "";
        const run = !(b.game && b.game[1].pass) && b.running ? `<span class="g-run" title="${esc(b.running)}">running</span>` : "";
        return `<td>${g || run}${g && run ? " " + run : ""}${b.model ? modelCell(b.model[1]) : ""}</td>`;
      })
      .join("")}</tr>`);
    if (!open) continue;
    for (const l of s.layouts) {
      const name = l.legacy ? `<span title="an old campaign folder">${esc(l.run)}</span>` : `<a href="#run=${enc(l.run)}">${esc(l.run)}</a>`;
      const size = l.width ? `${l.width}×${l.height}` : "";
      const copy = l.legacy ? "" : ` <button data-copy="${esc(l.run)}" title="Copy the blueprint string">copy</button>`;
      rows.push(`<tr class="lay"><td>${name}${copy}</td><td>${l.machines ?? "?"} machines${l.entities ? `, ${l.entities} entities` : ""}${size ? `, ${size}` : ""}</td><td></td>${d.levels
        .map((lv) => {
          const g = l.game[lv.name], m = l.model[lv.name], run = l.running.includes(lv.name);
          return `<td>${gameCell(g)}${run ? ` <span class="g-run">running</span>` : ""}${modelCell(m)}</td>`;
        })
        .join("")}</tr>`);
    }
  }
  $("#results tbody").innerHTML = rows.join("") || `<tr><td colspan="${d.levels.length + 3}" class="muted">no layouts yet: emit a run's layout, then run its sim or check phase</td></tr>`;
}

$("#results").addEventListener("click", async (ev) => {
  const c = ev.target.closest("button[data-copy]");
  if (c) {
    try {
      const t = await api(`/api/runs/${enc(c.dataset.copy)}/file?path=${enc("emit/best_output_string.txt")}`);
      await navigator.clipboard.writeText(typeof t === "string" ? t.trim() : JSON.stringify(t));
      msg($("#resultsMsg"), `copied ${c.dataset.copy}'s blueprint string`, "ok");
    } catch (e) {
      msg($("#resultsMsg"), e.message, "bad");
    }
    return;
  }
  if (ev.target.closest("a")) { showTab("runs"); return; }
  const tr = ev.target.closest("tr.sci");
  if (!tr) return;
  const item = tr.dataset.item;
  R.open.has(item) ? R.open.delete(item) : R.open.add(item);
  renderResults();
});
$("#resultsReload").addEventListener("click", loadResults);

// --- start ---------------------------------------------------------------------------------------------------------

setInterval(() => {
  if (document.hidden) return;
  loadRuns();
  if (tab === "queue") loadQueue();
  if (S.run && tab === "runs") loadDetail();
}, 4000);
// The results change slowly (a verdict every few hours): every half minute while shown.
setInterval(() => { if (!document.hidden && tab === "results") loadResults(); }, 30000);

resizeCanvas();
api("/api/info").then((i) => { haveIcons = !!i.icons; requestDraw(); }).catch(() => {});
loadRuns().then(() => {
  const r = hashRun() || (S.runs[0] && S.runs[0].name);
  if (r) openRun(r);
});
