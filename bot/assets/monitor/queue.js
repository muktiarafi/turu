// Army Queue: squads of accounts run in order, presets, per-step and per-member script selection
// via the shared Search Scripts picker, and Start / Pause / Resume / Stop.

import { app, get, note, postHost } from "./api.js";
import { openScriptPicker } from "./picker.js";
import { ask, bar, esc, icon, plural, who } from "./ui.js";

const POLL_MS = 2000;

let data = null;
let req = 0;
let readingReq = 0;
let failed = "";
let sending = "";
let said = null;
let timer = null;
let open = false;
let changed = () => {};

export const wire = f => { changed = f; };

function say(text, bad = false) {
  said = { text, bad, until: performance.now() + (bad ? 15000 : 6000) };
  changed();
}
function saidHtml() {
  if (!said) return "";
  if (performance.now() > said.until) { said = null; return ""; }
  return `<p class="said${said.bad ? " bad" : ""}" role="status">${esc(said.text)}</p>`;
}

const isReading = () => readingReq !== 0 && readingReq === req;

export function syncQueue(active) {
  const entered = active && !open;
  open = active;
  if (!active || !app.state?.capabilities?.hasArmyQueue) {
    req++;
    clearInterval(timer);
    timer = null;
    readingReq = 0;
    return;
  }
  if (entered) {
    failed = "";
    readQueue(true);
  } else if (!data && !isReading() && !failed) {
    readQueue();
  }
  if (!timer) {
    timer = setInterval(() => {
      if (open && !sending && !isReading() && !failed && data?.status?.running) readQueue();
    }, POLL_MS);
  }
}

export function readQueue(force = false) {
  if (!app.state || !app.state.capabilities?.hasArmyQueue) return;
  if (!force && isReading()) return;
  const mine = ++req;
  readingReq = mine;
  failed = "";
  get("/api/host/army-queue").then(
    reply => { if (mine === req) { data = reply; failed = ""; } },
    e => { if (mine === req) failed = e.message; },
  ).finally(() => {
    if (readingReq === mine) readingReq = 0;
    if (mine === req) changed();
  });
}

export async function queueAction(action, payload) {
  if (sending) return;
  if (action === "stop") {
    if (!await ask("Stop Army Queue?", "The queue won't start any more squads. Clients already running stay open.", "Stop queue", true)) return;
  }
  req++;
  sending = action;
  said = null;
  changed();
  try {
    const reply = await postHost(`/api/host/army-queue/${action}`, payload);
    req++;
    data = reply;
    failed = "";
    note(`Army Queue ${action}: done`, "", "cmd");
    if (action === "preset" && payload?.name) say(`Loaded preset ${payload.name}.`);
  } catch (e) {
    note(`Army Queue ${action}: ${e.message}`, "", "err");
    say(e.message, true);
  } finally {
    sending = "";
    changed();
  }
}

export function chooseStepScript(stepIndex, memberIndex = null) {
  const step = data?.config?.steps?.[stepIndex];
  if (!step) return;
  const member = memberIndex != null ? step.accounts?.[memberIndex] : null;
  const label = member ? `${who(member.label)} in ${esc(step.name)}` : esc(step.name);
  openScriptPicker({
    section: "fleet",
    forLabel: `for ${label} (Army Queue)`,
    actionLabel: "Use this script",
    botId: null,
    onPick: async script => {
      req++;
      const reply = await postHost("/api/host/army-queue/step-script", { step: stepIndex, member: memberIndex, path: script.path, download: true });
      req++;
      data = reply;
      failed = "";
      note(`Army Queue script: ${script.path}`);
      say(`Set script to ${script.name || fileName(script.path)}.`);
      changed();
    },
  });
}

export async function clearStepScript(stepIndex, memberIndex = null) {
  await queueAction("step-script", { step: stepIndex, member: memberIndex, path: "" });
}

const fileName = path => String(path ?? "").split(/[\\/]/).pop();
const dot = (kind, text) => `<span class="state ${kind}"><i class="dot"></i><span>${esc(text)}</span></span>`;
const STEP_KIND = { Pending: "off", Running: "ok", Completed: "ok" };
const MEMBER_KIND = {
  Idle: "off", Waiting: "off", "Launching...": "warn", Running: "ok", Finished: "ok",
  "Account Missing": "bad", "Launch Failed": "bad", "Already Open": "warn", "Didn't Start": "bad",
};

export function queuePage() {
  if (!app.state) return `<div class="sheet waiting" role="status" aria-label="Loading Army Queue">${"<div class=\"row\"><i></i><i></i><i></i></div>".repeat(4)}</div>`;
  if (!app.state.capabilities?.hasArmyQueue || (data && !data.available)) {
    return `<section class="sheet empty"><h2>Army Queue isn't available here</h2><p>This host doesn't run Army Queue. Open Monitor &amp; Control from a desktop Turu to run squads in order.</p></section>`;
  }
  if (!data) {
    if (failed) return `<section class="sheet empty"><h2>Couldn't read Army Queue</h2><p>${esc(failed)}</p><button type="button" class="btn" data-queue="again">Try again</button></section>`;
    return `<div class="sheet waiting" role="status" aria-label="Reading Army Queue">${"<div class=\"row\"><i></i><i></i><i></i></div>".repeat(4)}</div>`;
  }
  const { config, presets = [], status } = data;
  const allow = !!app.state.allowControl;
  const running = !!status?.running, paused = !!status?.paused;
  const hasAccounts = (config?.steps ?? []).some(s => (s.accounts ?? []).length > 0);
  const stateKind = running ? (paused ? "warn" : "ok") : "off";
  const stateWord = running ? (paused ? "Paused" : `Running squad ${status.activeStep} of ${config.steps.length}`) : "Idle";

  const presetPicker = presets.length ? `<label class="inline-select"><span>Preset</span><select data-queue-preset${running || !allow || sending ? " disabled" : ""}>
    <option value="">Load preset…</option>
    ${presets.map(p => `<option value="${esc(p)}"${p === config.name ? " selected" : ""}>${esc(p)}</option>`).join("")}
  </select></label>` : "";

  const controls = !allow ? "" : running
    ? `${status.canPause ? `<button type="button" class="btn" data-queue="pause"${sending === "pause" ? ' aria-busy="true"' : ""}>${icon("pause")}<span>Pause</span></button>` : ""}
       ${status.canResume ? `<button type="button" class="btn pri" data-queue="resume"${sending === "resume" ? ' aria-busy="true"' : ""}>${icon("play")}<span>Resume</span></button>` : ""}
       <button type="button" class="btn dan" data-queue="stop"${sending === "stop" ? ' aria-busy="true"' : ""}>${icon("stop")}<span>Stop queue</span></button>`
    : `<button type="button" class="btn pri" data-queue="start"${!hasAccounts || sending ? " disabled" : ""}${sending === "start" ? ' aria-busy="true"' : ""}>${icon("play")}<span>Start queue</span></button>`;

  const stepsHtml = (config?.steps ?? []).map((step, i) => {
    const sk = STEP_KIND[step.status] ?? "off";
    const stepScript = step.scriptPath ? fileName(step.scriptPath) : "No squad script";
    const editable = allow && !running;
    const members = (step.accounts ?? []).map((m, j) => {
      const mk = MEMBER_KIND[m.status] ?? "off";
      const custom = !!m.scriptPath;
      return `<li data-key="${esc(`${i}:${m.username}`)}">
        <div class="queue-member"><b class="priv">${esc(m.label)}</b><span class="queue-script" title="${esc(m.scriptPath || step.scriptPath || "")}">${esc(m.scriptLabel)}</span></div>
        <div class="queue-status">${dot(mk, m.status)}</div>
        ${editable ? `<div class="acts"><button type="button" class="btn quietly" data-queue-pick="${i}" data-queue-member="${j}">${icon("scripts")}<span>Script</span></button>${custom ? `<button type="button" class="btn quietly" data-queue-clear="${i}" data-queue-member="${j}" aria-label="Use squad script for ${esc(m.label)}">${icon("x")}</button>` : ""}</div>` : ""}
      </li>`;
    }).join("");
    return `<article class="sheet panel squad${running && status.activeStep === i + 1 ? " active" : ""}" data-key="step-${i}">
      <div class="title">
        <h3>${i + 1}. ${esc(step.name)}</h3>
        ${dot(sk, step.status)}
      </div>
      <div class="squad-script">
        <span title="${esc(step.scriptPath ?? "")}">${icon("scripts")}<span>${esc(stepScript)}</span></span>
        ${editable ? `<div class="acts"><button type="button" class="btn" data-queue-pick="${i}">${icon("scripts")}<span>${step.scriptPath ? "Change script" : "Choose script"}</span></button>${step.scriptPath ? `<button type="button" class="btn quietly" data-queue-clear="${i}">Clear</button>` : ""}</div>` : ""}
      </div>
      ${members ? `<ul class="fleet-list compact">${members}</ul>` : `<p class="quiet">No accounts in this squad. Add members in Turu: Army › Army Queue.</p>`}
    </article>`;
  }).join("");

  return `<h2 class="sr">Army Queue</h2>
    ${!allow ? `<p class="aside">Control is off. Turn on Allow Control in Turu: Options › Application › Monitor &amp; Control to start or edit the queue.</p>` : ""}
    <section class="sheet panel" data-key="queue-head">
      <div class="title"><h2>${esc(config?.name || "Army Queue")}</h2>${dot(stateKind, stateWord)}</div>
      <p class="quiet">${esc(status?.text || "Ready to start queue.")}</p>
      ${running ? `<div class="queue-bar">${bar((status.progress ?? 0) / 100, paused ? "warn" : "act")}</div>` : ""}
      <div class="acts queue-acts">${controls}${presetPicker}</div>
      ${saidHtml()}
      <p class="quiet queue-meta">Stagger ${config.delayBetweenLaunchesSeconds}s · Between squads ${config.delayBetweenStepsSeconds}s · Timeout ${config.timeoutMinutes}m</p>
    </section>
    ${hasAccounts || (config?.steps ?? []).length ? stepsHtml : `<section class="sheet empty"><h2>No squads configured</h2><p>Create squads and pick accounts in Turu: Army › Army Queue, or load a preset above.</p></section>`}`;
}
