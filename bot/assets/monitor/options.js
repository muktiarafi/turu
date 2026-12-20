// A loaded script's Script Options: GET and POST /api/bots/<id>/script/options. They're read when
// the section opens, after a save, and when another script is loaded while nothing is edited, so
// an update never throws away what's typed.

import { botPath, get } from "./api.js";
import { say, send } from "./commands.js";
import { byId, nameOf, readOnly, scriptRuns } from "./model.js";
import { ask, esc, plural, who } from "./ui.js";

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
  if (of?.id !== b.id) return `<div class="waiting" role="status" aria-label="Reading the Script Options"><i></i><i></i><i></i></div>`;
  if (!options) return `<p class="quiet">Couldn't read the Script Options: ${esc(problem)}</p><button type="button" class="btn" data-do="options-again">Try again</button>`;
  if (options.options === "none") {
    return `<p class="quiet">${options.script ? "This script has no Script Options." : "Its script's options show up here once one is loaded."}</p>`;
  }
  const locked = !!readOnly(b), saved = options.options === "saved", many = options.categories.length > 1;
  const note = invalid() ? "That isn't a whole number." : edits.size ? `${plural(edits.size, "change")} not saved` : scriptRuns(b) ? "Most scripts read these when they start." : "";
  return `<p class="quiet">${saved ? `Saved in ${esc(options.file)}.` : `Nothing is saved in ${esc(options.file)} yet: a run uses these defaults.`}</p>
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
export async function save() {
  if (!of || !edits.size || invalid()) return;
  const payload = {};
  for (const [key, value] of edits) {
    const [category, name] = JSON.parse(key);
    // The control API takes the plain options by name and the rest by category.
    if (category === "Options") payload[name] = value;
    else (payload[category] ??= {})[name] = value;
  }
  await store(of.id, "/script/options", payload, "Script Options saved.");
}
export async function toDefaults() {
  const b = of && byId(of.id);
  if (!b) return;
  if (await ask("Reset to defaults?", `Every Script Option of ${esc(fileName(options?.script))} on ${who(nameOf(b))} goes back to its default, and is saved.`, "Reset", true)) {
    await store(b.id, "/script/options?reset=1", undefined, "Script Options are back to their defaults.");
  }
}
