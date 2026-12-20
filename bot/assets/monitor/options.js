// A loaded script's Script Options: GET and POST /api/bots/<id>/script/options. They're read when
// the section opens, after a save, and when another script is loaded while nothing is edited, so
// an update never throws away what's typed.

import { botPath, get } from "./api.js";
import { hold, say, send, usedDefaults } from "./commands.js";
import { byId, can, nameOf, readOnly, scriptRuns } from "./model.js";
import { $, ask, esc, patch, plural, toast, who } from "./ui.js";

let changed = () => {};
export const wire = f => { changed = f; };

/** The bot and script they're of, the options, why they couldn't be read, and what's edited. */
let of = null, options = null, problem = "";
/** The { id, script } being read: an answer for an earlier one is dropped. */
let asking = null;
/** [category, name] as JSON -> the value typed. */
const edits = new Map();
const keyOf = (category, name) => JSON.stringify([category, name]);
const plain = text => String(text).replaceAll("_", " ");
const fileName = path => String(path ?? "").split(/[\\/]/).pop();

export const unsaved = () => edits.size > 0;
function reset() { of = null; options = null; problem = ""; edits.clear(); }
/** Another script was loaded on a bot: its options are read again. Another bot's, edits included, stay. */
export function replaced(id) {
  if (asking?.id === id) asking = null;
  if (of?.id === id) reset();
}

/** Reads them if they aren't this bot's and this script's. */
export async function sync(b) {
  const script = b.snapshot?.script.path ?? b.snapshot?.script.name ?? null;
  if (of?.id === b.id && (of.script === script || edits.size)) return;
  if (asking?.id === b.id && asking.script === script) return;
  const mine = asking = { id: b.id, script };
  if (of?.id !== b.id) reset();
  let read = null, why = "";
  try {
    read = tidy(await get(botPath(b.id, "/script/options")));
  } catch (e) {
    why = e.message;
  }
  if (asking !== mine) return;
  asking = null;
  [of, options, problem] = [mine, read, why];
  edits.clear();
  changed();
}
/** The answer comes from the bot's machine as it is: only lists where the page goes through them. */
const list = value => Array.isArray(value) ? value.filter(v => v && typeof v === "object") : [];
const tidy = read => ({ ...read, categories: list(read.categories).map(c => ({ ...c, options: list(c.options) })) });

export function again() { of = null; changed(); }

function control(category, o, id, locked) {
  const key = keyOf(category, o.name), value = edits.has(key) ? edits.get(key) : o.value;
  const attrs = `id="${id}" data-option="${esc(key)}"${locked ? " disabled" : ""}`;
  const fields = new Map([
    ["bool", () => `<input type="checkbox" role="switch" class="switch" ${attrs}${value ? " checked" : ""}>`],
    ["int", () => `<input type="text" inputmode="numeric" ${attrs} value="${esc(value)}"${whole(value) == null ? ' aria-invalid="true"' : ""}>`],
    ["choice", () => `<select ${attrs}>${(Array.isArray(o.choices) ? o.choices : []).map(c => `<option value="${esc(c)}"${c === value ? " selected" : ""}>${esc(plain(c))}</option>`).join("")}</select>`],
  ]);
  const field = fields.get(o.kind) ?? (() => `<input type="text" ${attrs} value="${esc(value)}" autocomplete="off">`);
  return `<div class="option${edits.has(key) ? " edited" : ""}" data-key="${esc(key)}"><label for="${id}">${esc(o.displayName || o.name)}${o.description ? `<small>${esc(o.description)}</small>` : ""}</label>${field()}</div>`;
}
function whole(value) {
  const text = String(value).trim();
  return /^-?\d+$/.test(text) && Number.isSafeInteger(Number(text)) ? Number(text) : null;
}
const find = key => {
  const [category, name] = JSON.parse(key);
  return options?.categories.find(c => c.name === category)?.options.find(o => o.name === name);
};
const invalid = () => [...edits].some(([key, value]) => find(key)?.kind === "int" && whole(value) == null);

export function optionsHtml(b) {
  if (of?.id !== b.id) return `<div class="waiting" role="status" aria-label="Loading Script Options"><i></i><i></i><i></i></div>`;
  if (!options) return `<p class="quiet">Couldn't load Script Options: ${esc(problem)}</p><button type="button" class="btn" data-do="options-again">Try again</button>`;
  if (options.options === "none") {
    return `<p class="quiet">${options.script ? "This script has no configurable options." : "Load a script to view its options here."}</p>`;
  }
  const locked = !!readOnly(b), saved = options.options === "saved", many = options.categories.length > 1;
  const note = invalid() ? "Enter a whole number." : edits.size ? `${plural(edits.size, "unsaved change")}` : scriptRuns(b) ? "Most scripts only read these options when they start." : "";
  return `<p class="quiet">${saved ? `Saved in ${esc(options.file)}.` : `Using defaults — not saved to ${esc(options.file)} yet.`}</p>
    <form id="options" novalidate>${options.categories.map((c, i) => `<fieldset>${many ? `<legend>${esc(plain(c.name))}</legend>` : ""}${c.options.map((o, j) => control(c.name, o, `option-${i}-${j}`, locked)).join("")}</fieldset>`).join("")}
    ${locked ? "" : `<div class="foot"><span role="status"${invalid() ? ' class="bad"' : ""}>${note}</span>${edits.size ? `<button type="button" class="btn" data-do="options-discard">Discard</button>` : `<button type="button" class="btn" data-do="options-reset">Reset to defaults</button>`}<button type="submit" class="btn pri"${!edits.size || invalid() ? " disabled" : ""}>Save options</button></div>`}</form>`;
}

export function edit(field) {
  const key = field.dataset.option, o = find(key);
  if (!o) return;
  const value = o.kind === "bool" ? field.checked : field.value;
  const now = o.kind === "int" ? whole(value) ?? value : value;
  now === o.value ? edits.delete(key) : edits.set(key, now);
  changed();
}
export function discard() { edits.clear(); changed(); }

async function store(id, route, payload, done) {
  const reply = await send(id, route, payload);
  if (!reply || of?.id !== id) return;
  options = tidy(reply);
  edits.clear();
  say(id, done);
}
const UNSAFE_KEYS = new Set(["__proto__", "constructor", "prototype"]);
function buildPayload(map) {
  const payload = Object.create(null);
  for (const [key, value] of map) {
    const [category, name] = JSON.parse(key);
    if (UNSAFE_KEYS.has(category) || UNSAFE_KEYS.has(name)) continue;
    // The control API takes the plain options by name and the rest by category.
    if (category === "Options") payload[name] = value;
    else (payload[category] ??= Object.create(null))[name] = value;
  }
  return payload;
}
export async function save() {
  if (!of || !edits.size || invalid()) return;
  await store(of.id, "/script/options", buildPayload(edits), "Script Options saved.");
}
export async function toDefaults() {
  const b = of && byId(of.id);
  if (!b) return;
  if (await ask("Reset to defaults?", `Reset all Script Options for ${esc(fileName(options?.script))} on ${who(nameOf(b))} back to defaults and save?`, "Reset", true)) {
    await store(b.id, "/script/options?reset=1", undefined, "Script Options reset to defaults.");
  }
}

// Pre-start Script Options dialog (matches desktop & Android flow) --------------------------------

/** Matches desktop/Android: prompt before starting when the script declares options and either
 *  doesn't set `dontPreconfigure`, or declares CoreBots' `SkipOption` and it isn't checked. */
export function shouldConfigure(opts) {
  if (!opts || opts.options === "none") return false;
  const cats = Array.isArray(opts.categories)
    ? opts.categories.filter(c => c && typeof c === "object" && Array.isArray(c.options) && c.options.length > 0)
    : [];
  if (!cats.length) return false;
  if (opts.dontPreconfigure !== true) return true;
  for (const cat of cats) {
    const skip = cat.options.find(o => o && o.name === "SkipOption");
    if (skip) return skip.value !== true;
  }
  return false;
}

/** Active pre-start dialog state: { botId, label, expectedScript, stop, opts, edits: Map, reset: bool, sending: bool, problem: string }. */
let modal = null;
export const isStartOptionsSending = () => !!modal?.sending;

function modalFind(key) {
  if (!modal) return null;
  const [category, name] = JSON.parse(key);
  return modal.opts.categories.find(c => c.name === category)?.options.find(o => o.name === name) ?? null;
}
function modalValue(category, o) {
  const key = keyOf(category, o.name);
  if (modal.edits.has(key)) return modal.edits.get(key);
  return modal.reset ? o.default : o.value;
}
function modalInvalid() {
  if (!modal) return false;
  return modal.opts.categories.some(c => c.options.some(o => o.kind === "int" && whole(modalValue(c.name, o)) == null));
}
function modalControl(category, o, id) {
  const key = keyOf(category, o.name), value = modalValue(category, o);
  const attrs = `id="${id}" data-start-opt="${esc(key)}"${modal.sending ? " disabled" : ""}`;
  const fields = new Map([
    ["bool", () => `<input type="checkbox" role="switch" class="switch" ${attrs}${value ? " checked" : ""}>`],
    ["int", () => `<input type="text" inputmode="numeric" ${attrs} value="${esc(value)}"${whole(value) == null ? ' aria-invalid="true"' : ""}>`],
    ["choice", () => `<select ${attrs}>${(Array.isArray(o.choices) ? o.choices : []).map(c => `<option value="${esc(c)}"${c === value ? " selected" : ""}>${esc(plain(c))}</option>`).join("")}</select>`],
  ]);
  const field = fields.get(o.kind) ?? (() => `<input type="text" ${attrs} value="${esc(value)}" autocomplete="off">`);
  return `<div class="option${modal.edits.has(key) ? " edited" : ""}" data-key="${esc(key)}"><label for="${id}">${esc(o.displayName || o.name)}${o.description ? `<small>${esc(o.description)}</small>` : ""}</label>${field()}</div>`;
}
function drawModal() {
  const dialog = $("#startOptionsDialog");
  if (!modal || !dialog) return;
  const closeBtn = $("#startOptionsClose");
  if (closeBtn) closeBtn.disabled = modal.sending;
  const b = byId(modal.botId), scriptName = modal.label || fileName(modal.opts.script) || b?.snapshot?.script.name || "Script";
  patch($("#startOptionsFor"), `${esc(scriptName)}${b ? ` on ${who(nameOf(b))}` : ""}`);
  const cats = modal.opts.categories.filter(c => c.options.length > 0);
  const many = cats.length > 1;
  const saved = modal.opts.options === "saved", file = modal.opts.file;
  const bad = modalInvalid();
  const statusText = modal.problem ? modal.problem
    : bad ? "Enter a whole number."
    : modal.reset ? "Reset to defaults (not saved yet)."
    : saved ? (file ? `Saved in ${file}.` : "Saved.")
    : (file ? `Using defaults — not saved to ${file} yet.` : "Using defaults — not saved yet.");
  patch($("#startOptionsForm"), `<div class="start-opts-body">${cats.map((c, i) => `<fieldset>${many ? `<legend>${esc(plain(c.name))}</legend>` : ""}${c.options.map((o, j) => modalControl(c.name, o, `start-opt-${i}-${j}`)).join("")}</fieldset>`).join("")}</div>
    <p class="said${modal.problem || bad ? " bad" : ""}" role="status">${esc(statusText)}</p>
    <div class="ends"><button type="button" class="btn" data-do="start-opts-reset"${modal.sending ? " disabled" : ""}>Reset to defaults</button><button type="button" class="btn" data-do="start-opts-close"${modal.sending ? " disabled" : ""}>Cancel</button><button type="submit" class="btn pri"${bad || modal.sending ? " disabled" : ""}${modal.sending ? ' aria-busy="true"' : ""}><span>Save &amp; Start</span></button></div>`);
}

const scriptOf = b => b?.snapshot?.script.path ?? b?.snapshot?.script.name ?? null;

export function openStartOptions(b, { preloaded, label = "", stop = false } = {}) {
  const dialog = $("#startOptionsDialog");
  if (!b || !preloaded || !dialog) return;
  modal = { botId: b.id, label, expectedScript: preloaded.script ?? scriptOf(b), initialScript: scriptOf(b), stop, opts: tidy(preloaded), edits: new Map(), reset: false, sending: false, problem: "" };
  drawModal();
  if (!dialog.open) dialog.showModal();
  const body = dialog.querySelector(".start-opts-body");
  if (body) body.scrollTop = 0;
  (dialog.querySelector("#startOptionsForm input, #startOptionsForm select, #startOptionsForm .btn.pri") ?? dialog).focus({ preventScroll: true });
}
export function closeStartOptions(force = false) {
  if (!force && modal?.sending) return;
  const dialog = $("#startOptionsDialog");
  modal = null;
  if (dialog?.open) dialog.close();
}
export function editStartOption(field) {
  if (!modal || modal.sending) return;
  const key = field.dataset.startOpt, o = modalFind(key);
  if (!o) return;
  const value = o.kind === "bool" ? field.checked : field.value;
  const val = o.kind === "int" ? whole(value) ?? value : value;
  const base = modal.reset ? o.default : o.value;
  val === base ? modal.edits.delete(key) : modal.edits.set(key, val);
  modal.problem = "";
  drawModal();
}
export function resetStartOptions() {
  if (!modal || modal.sending) return;
  modal.reset = true;
  modal.edits.clear();
  modal.problem = "";
  drawModal();
}
export async function submitStartOptions() {
  if (!modal || modal.sending || modalInvalid()) return;
  const b = byId(modal.botId);
  if (!b) { closeStartOptions(true); return; }
  const mine = modal;
  const currentScript = scriptOf(b);
  if (mine.expectedScript && currentScript && currentScript !== mine.expectedScript && currentScript !== mine.initialScript) {
    mine.problem = "Another script was loaded on this bot. Close this dialog and try again.";
    drawModal();
    return;
  }
  mine.sending = true;
  mine.problem = "";
  drawModal();
  const payload = buildPayload(mine.edits);
  const hasChanges = mine.edits.size > 0 || mine.reset || mine.opts.options !== "saved";
  const startRoute = mine.stop ? "/script/start?stop=1" : "/script/start";
  try {
    let reply;
    if (can(b, "scriptLoad")) {
      const body = hasChanges ? { ...(mine.reset ? { resetOptions: true } : {}), options: payload } : undefined;
      reply = await send(b.id, startRoute, body, true);
    } else {
      if (hasChanges) {
        const optRoute = mine.reset ? "/script/options?reset=1" : "/script/options";
        const saved = await send(b.id, optRoute, payload, true);
        if (!saved) {
          if (modal === mine) {
            mine.sending = false;
            mine.problem = "Options are already being saved on this bot. Wait a moment and try again.";
            drawModal();
          }
          return;
        }
        replaced(b.id);
        mine.opts = tidy(saved);
        mine.edits.clear();
        mine.reset = false;
      }
      reply = await send(b.id, startRoute, undefined, true);
    }
    if (reply) {
      replaced(b.id);
      if (modal === mine) closeStartOptions(true);
      const name = mine.label || fileName(mine.opts.script) || b.snapshot?.script.name || "Script";
      say(b.id, `Started ${name}.`);
    } else if (modal === mine) {
      mine.sending = false;
      mine.problem = "Another start command is already in flight on this bot. Wait a moment and try again.";
      drawModal();
    }
  } catch (e) {
    if (modal === mine) {
      mine.sending = false;
      mine.problem = e.message || "Couldn't start script.";
      drawModal();
    } else {
      toast(e.message || "Couldn't start script.", { name: nameOf(b), bad: true });
    }
  }
}

/** Starts a single bot's loaded script, opening the Script Options dialog first when desktop/Android would. */
export async function startBot(b, { stop = false } = {}) {
  if (!b) return;
  if (of?.id === b.id && edits.size > 0) {
    if (!await ask("Start without saving Script Options?", "Your Script Options changes in the Scripts tab haven't been saved yet. Discard them and continue?", "Discard & continue", true)) return;
    discard();
  }
  const startRoute = stop ? "/script/start?stop=1" : "/script/start";
  if (can(b, "scriptOptions")) {
    const release = hold(b.id, "/script/start");
    if (!release) return;
    const expectedScript = scriptOf(b);
    let opts = null;
    try {
      opts = tidy(await get(botPath(b.id, "/script/options")));
    } catch { /* fall through to normal start */ } finally {
      release();
    }
    const latest = byId(b.id);
    if (!latest || !latest.online || scriptRuns(latest) || latest.snapshot?.auto || (expectedScript && scriptOf(latest) !== expectedScript)) return;
    if (shouldConfigure(opts)) {
      if (document.querySelector("dialog[open]")) return;
      openStartOptions(latest, { preloaded: opts, stop });
      return;
    }
    b = latest;
  }
  const reply = await send(b.id, startRoute);
  if (reply && usedDefaults(reply)) say(b.id, "Started with default Script Options (none were saved).");
  else if (reply) say(b.id, `Started ${b.snapshot?.script.name || "script"}.`);
}
