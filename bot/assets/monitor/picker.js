// Search Scripts: one bot's machine's scripts to search, and Load or Load and start the one
// chosen, on the bot whose Scripts section is open or on a selection. A panel over the page, the
// whole of a phone's; Back closes it.

import { app, botPath, get, postHost } from "./api.js";
import { each, say, send, sentAt, SLOW_MS, usedDefaults } from "./commands.js";
import { LOAD, START, applies, byId, can, machineOf, nameOf, readOnly, scriptRuns } from "./model.js";
import * as options from "./options.js";
import { $, esc, icon, patch, plural, span, who } from "./ui.js";

const PAGE = 50;
const TYPING_MS = 200;
const SHOW = [["", "All"], ["downloaded", "Downloaded"], ["outdated", "Outdated"], ["local", "Local"]];
/** What a script's status is called; one that isn't here yet says nothing. */
const STATUS = new Map([["up_to_date", "Downloaded"], ["outdated", "Outdated"], ["modified", "Edited locally"], ["local", "Local"], ["removed", "Removed from repo"]]);

/** The open picker: who it's for, what's asked for and found, and what's chosen. Null when closed. */
let pick = null;
/** The request whose answer counts. */
let asked = 0, typing = 0;
/** What's looked for. The order stays for the next time it opens. */
const look = { q: "", status: "", category: "", sort: "name" };

const dialog = () => $("#picker");
const targets = () => {
  if (pick.custom) return pick.custom.botId ? [byId(pick.custom.botId)].filter(Boolean) : [];
  const here = pick.ids.map(byId).filter(Boolean);
  // Of a selection, those that can load one now: some may have closed or gone offline since.
  const able = pick.many ? here.filter(b => applies[LOAD.route](b) && !readOnly(b)) : here;
  return able.length ? able : here;
};
/** The bot whose machine's scripts are shown, or null for the host's own repository. */
const source = () => {
  if (pick.custom) return pick.custom.botId ?? null;
  return targets().find(b => b.online)?.id ?? pick.ids[0];
};
const apiFor = (from, route) => from ? botPath(from, route) : `/api/host${route}`;
const machines = () => [...new Set(targets().map(machineOf))];
const fileName = path => path.split("/").pop().replace(/\.[tj]s$/, "");
const titleOf = s => s.name || fileName(s.path);
/** Some scripts' headers say "null". */
const text = value => typeof value !== "string" || /^\s*(null)?\s*$/i.test(value) ? "" : value.trim();
const texts = value => Array.isArray(value) ? value.filter(v => typeof v === "string") : [];
const time = value => Date.parse(text(value)) || 0;
/** A script as its machine sent it, with nothing in it but what the list shows. */
const script = s => ({ path: s.path, name: text(s.name), description: text(s.description), status: text(s.status), size: Number.isFinite(s.size) ? s.size : 0, updated: time(s.updated) });
const folder = name => name.charAt(0).toUpperCase() + name.slice(1);
const bytes = n => n < 1024 ? `${n} B` : `${Math.round(n / 1024)} KB`;
const day = at => new Date(at).toLocaleDateString([], { day: "numeric", month: "short", year: "numeric" });

// Opening and closing --------------------------------------------------------------------------

/** Opens it for `ids`: the bot that's open, or (`many`) a selection, whose progress shows in the bar. */
export function openPicker(ids, many = false) {
  if (pick || !ids.length) return;
  pick = { ids, many, rows: null, matched: 0, fetched: 0, categories: [], more: false, chosen: null, details: new Map(), question: null, sending: null, problem: "", refreshing: false };
  const d = dialog();
  d.dataset.section = many ? "fleet" : "scripts";
  Object.assign(look, { q: "", status: "", category: "" });
  $("#pickerSearch").value = "";
  $("#pickerSort").value = look.sort;
  // A phone's Back closes it.
  history.pushState({ ...history.state, picker: true }, "");
  draw();
  d.showModal();
  // A keyboard that covers half the list comes only when it's asked for.
  (matchMedia("(pointer: coarse)").matches ? d : $("#pickerSearch")).focus();
  search();
}
/** Opens Search Scripts to pick a single script for another place (a bot's playlist, an Army Queue step). */
export function openScriptPicker({ section = "fleet", forLabel, actionLabel = "Choose script", botId = null, onPick }) {
  if (pick) return;
  pick = { ids: botId ? [botId] : [], many: false, custom: { forLabel, actionLabel, botId, onPick }, rows: null, matched: 0, fetched: 0, categories: [], more: false, chosen: null, details: new Map(), question: null, sending: null, problem: "", refreshing: false };
  const d = dialog();
  d.dataset.section = section;
  Object.assign(look, { q: "", status: "", category: "" });
  $("#pickerSearch").value = "";
  $("#pickerSort").value = look.sort;
  history.pushState({ ...history.state, picker: true }, "");
  draw();
  d.showModal();
  (matchMedia("(pointer: coarse)").matches ? d : $("#pickerSearch")).focus();
  search();
}
function closed() {
  pick = null;
  asked++;
  clearTimeout(typing);
  if (history.state?.picker) history.back();
}
/** The address's history moved: Back closes an open picker, and Forward doesn't bring one back. */
export function moved() {
  if (pick && !history.state?.picker) dialog().close();
  else if (!pick && history.state?.picker) history.back();
}

// Searching ------------------------------------------------------------------------------------

async function search(more = false) {
  const mine = ++asked, at = pick, from = source();
  // Another bot's machine answers now: its list starts over.
  if (at.from !== from) {
    more = false;
    at.details.clear();
    if (at.from && at.chosen) inform(at.chosen);
  }
  at.from = from;
  const query = new URLSearchParams({ details: 1, limit: PAGE, offset: more ? at.rows.length : 0, sort: look.sort });
  for (const name of ["q", "status", "category"]) if (look[name]) query.set(name, look[name]);
  at.more = more;
  at.searching = true;
  drawList();
  try {
    const found = await get(apiFor(from, `/scripts/search?${query}`));
    if (mine !== asked) return;
    const rows = (Array.isArray(found.scripts) ? found.scripts : []).filter(s => typeof s?.path === "string").map(script);
    // A list that changed between two pages may give a script again.
    const had = new Set(more ? at.rows.map(s => s.path) : []);
    at.rows = more ? [...at.rows, ...rows.filter(s => !had.has(s.path))] : rows;
    at.ended = !rows.length;
    at.matched = Number.isFinite(found.matched) ? found.matched : rows.length;
    at.fetched = time(found.fetched);
    at.categories = texts(found.categories);
    at.failed = "";
    if (!more) {
      if (at.chosen && !rows.some(s => s.path === at.chosen.path) && !at.sending) choose(null);
      $("#pickerList").scrollTop = 0;
    }
  } catch (e) {
    if (mine !== asked) return;
    at.failed = e.message;
    at.failedMore = more;
  }
  at.searching = at.more = false;
  draw();
}
const left = () => pick.rows && !pick.ended && pick.rows.length < pick.matched;
function near() {
  const list = $("#pickerList");
  if (pick && left() && !pick.searching && !pick.failed && list.scrollHeight - list.scrollTop - list.clientHeight < 600) search(true);
}
function set(name, value) {
  if (look[name] === value) return;
  look[name] = value;
  search();
}
const DO = {
  "picker-close": () => dialog().close(),
  "picker-clear": () => { Object.assign(look, { q: "", status: "", category: "" }); $("#pickerSearch").value = ""; search(); $("#pickerSearch").focus(); },
  "picker-again": () => search(!!pick.failedMore),
  "picker-more": () => search(true),
  "picker-refresh": refresh,
  "picker-load": () => go("load"),
  "picker-start": () => go("start"),
  "picker-choose": () => pickCustom(),
  "picker-sure": () => go(pick.question, true),
  "picker-cancel": () => { const was = pick.question; pick.question = null; drawFoot(); $(`#picker [data-do="picker-${was}"]`)?.focus(); },
};
async function pickCustom() {
  const at = pick;
  if (!at?.custom || !at.chosen || at.sending) return;
  Object.assign(at, { problem: "", sending: "choose" });
  drawFoot();
  try {
    await at.custom.onPick(at.chosen);
    at.sending = null;
    if (pick === at) dialog().close();
  } catch (e) {
    at.sending = null;
    if (pick === at) {
      at.problem = e.message || "Couldn't pick that script.";
      drawFoot();
    }
  }
}
async function refresh() {
  const at = pick;
  at.refreshing = true;
  at.stale = "";
  drawCount();
  const from = source();
  const reply = await (from ? send(from, "/scripts/refresh", undefined, true) : postHost("/api/host/scripts/refresh")).catch(e => { at.stale = e.message; });
  at.refreshing = false;
  if (pick !== at) return;
  if (!reply) at.stale ||= "Already refreshing.";
  else { at.details.clear(); if (at.chosen) inform(at.chosen); search(); }
  drawCount();
}

// Choosing -------------------------------------------------------------------------------------

function choose(script) {
  pick.chosen = script;
  pick.question = null;
  pick.problem = "";
  if (script) inform(script);
}
/** Reads what the list doesn't say: the whole description, the maps and what it imports. */
async function inform({ path }) {
  const at = pick;
  if (at.details.has(path)) return;
  // Cleared or asked for again meanwhile, this answer is no longer the one to show.
  const mine = {}, current = () => at.details.get(path) === mine;
  at.details.set(path, mine);
  try {
    const read = await get(apiFor(source(), `/scripts/info?path=${encodeURIComponent(path)}`));
    if (current()) at.details.set(path, read);
  } catch {
    if (current()) at.details.delete(path);
  }
  if (pick === at) drawList();
}

// Loading --------------------------------------------------------------------------------------

/** The bots that have something to stop first. */
const busy = what => targets().filter(b => scriptRuns(b) || (what === "start" && b.online && b.snapshot?.auto));
const route = (what, path, stop) => what === "start" ? `${START.route}${stop ? "?stop=1" : ""}`
  : `${LOAD.route}?path=${encodeURIComponent(path)}&download=1${stop ? "&stop=1" : ""}`;

async function go(what, sure = false) {
  const at = pick, { path } = at.chosen, name = titleOf(at.chosen), stops = new Set(busy(what).map(b => b.id));
  if (stops.size && !sure) {
    at.question = what;
    at.problem = "";
    drawFoot();
    $('#picker [data-do="picker-sure"]')?.focus();
    return;
  }
  const payload = what === "start" ? { path, download: true } : undefined;
  if (at.many) {
    const to = targets().map(b => b.id);
    dialog().close();
    each({ label: `${what === "start" ? "Load and start" : "Load"} ${name}`, route: LOAD.route }, to.map(id => ({ id, route: route(what, path, stops.has(id)), payload })));
    return;
  }
  const [id] = at.ids;
  const targetBot = byId(id);
  Object.assign(at, { question: null, problem: "", sending: what });
  drawFoot();
  // Match desktop/Android flow: on single-bot "Load and start", load first and check if the
  // script needs its Script Options dialog before starting.
  if (what === "start" && targetBot && can(targetBot, "scriptOptions")) {
    const loaded = await send(id, route("load", path, stops.has(id)), undefined, true).catch(e => { at.problem = e.message; });
    if (!loaded) {
      at.sending = null;
      if (pick === at) {
        at.problem ||= "Another script is already loading on this bot. Wait for it to finish and try again.";
        drawFoot();
      } else if (at.problem) say(id, `Couldn't load ${name}: ${at.problem}`, true);
      return;
    }
    options.replaced(id);
    let opts = null, needsConfig = false;
    try {
      opts = await get(botPath(id, "/script/options"));
      needsConfig = options.shouldConfigure(opts);
    } catch { /* fall through to direct start */ }
    if (needsConfig) {
      at.sending = null;
      const latest = byId(id);
      if (pick === at && latest?.online) {
        dialog().close();
        options.openStartOptions(latest, { preloaded: opts, label: name, stop: stops.has(id) });
      }
      return;
    }
    const started = await send(id, stops.has(id) ? `${START.route}?stop=1` : START.route, undefined, true).catch(e => { at.problem = e.message; });
    at.sending = null;
    if (started) {
      if (pick === at) dialog().close();
      say(id, usedDefaults(started) ? `Started ${name} with default Script Options (none were saved).` : `Started ${name}.`);
    } else if (pick === at) {
      at.problem ||= "Couldn't start script.";
      drawFoot();
    } else if (at.problem) say(id, `Couldn't start ${name}: ${at.problem}`, true);
    return;
  }
  const reply = await send(id, route(what, path, stops.has(id)), payload, true).catch(e => { at.problem = e.message; });
  at.sending = null;
  if (reply) {
    options.replaced(id);
    if (pick === at) dialog().close();
    say(id, what !== "start" ? `Loaded ${name}.` : usedDefaults(reply) ? `Started ${name} with default Script Options (none were saved).` : `Started ${name}.`);
  } else if (pick === at) {
    at.problem ||= "Another script is already loading on this bot. Wait for it to finish and try again.";
    drawFoot();
  } else if (at.problem) say(id, `Couldn't load ${name}: ${at.problem}`, true);
}

// Drawing --------------------------------------------------------------------------------------

/** Draws what the bots change: the page does this every second. */
export function drawPicker() {
  if (!pick) return;
  drawHead();
  drawCount();
  drawFoot();
}
function draw() {
  drawHead();
  drawCount();
  drawList();
  drawFoot();
  near();
}
function drawHead() {
  if (pick.custom) { patch($("#pickerFor"), pick.custom.forLabel); return; }
  const list = targets();
  patch($("#pickerFor"), pick.many ? `for ${plural(list.length, "bot")}: ${list.map(b => who(nameOf(b))).join(", ")}` : list[0] ? `for ${who(nameOf(list[0]))} on ${esc(machineOf(list[0]))}` : "Bot not found.");
}
const press = (name, items, now) => items.map(([id, label]) => `<button type="button" data-picker-${name}="${esc(id)}" aria-pressed="${id === now}">${esc(label)}</button>`).join("");
function drawCount() {
  patch($("#pickerShow"), press("show", SHOW, look.status));
  const folders = pick.categories.length || !look.category ? pick.categories : [look.category];
  patch($("#pickerFolders"), folders.length ? press("folder", [["", "All folders"], ...folders.map(f => [f, folder(f)])], look.category) : "");
  $("#pickerFolders").hidden = !folders.length;
  const found = !pick.rows ? "" : plural(pick.matched, "script");
  const age = pick.fetched && app.state ? span(app.state.now - pick.fetched) : "";
  const where = machines().length > 1 ? ` on ${esc(machineOf(byId(source()) ?? {}))}` : "";
  const from = source(), b = from ? byId(from) : null;
  const mayRefresh = from ? (b?.online && can(b, "scriptLoad") && !readOnly(b)) : !!app.state?.allowControl;
  const busyRefresh = pick.refreshing || (b && sentAt(b.id, "/scripts/refresh") != null);
  patch($("#pickerCount"), `<span role="status">${pick.stale ? `<span class="bad">Couldn't refresh list: ${esc(pick.stale)}</span>` : found}</span>${age ? `<span>Updated${where} ${age} ago</span>` : ""}${mayRefresh ? `<button type="button" class="btn quietly" data-do="picker-refresh"${busyRefresh ? ' aria-busy="true"' : ""}>${icon("relog")}<span>Refresh list</span></button>` : ""}`);
}

/** The script the open bot has loaded, as a path in its scripts folder. */
const isLoaded = path => !pick.many && !pick.custom && `/${(targets()[0]?.snapshot?.script.path ?? "").replaceAll("\\", "/")}`.endsWith(`/scripts/${path}`);
function rowHtml(s, i, first) {
  const chosen = s.path === pick.chosen?.path, status = STATUS.get(s.status) ?? "";
  const says = s.description;
  const about = [s.path, s.size && bytes(s.size), s.updated && `changed ${day(s.updated)}`].filter(Boolean).join(" · ");
  return `<li data-key="${esc(s.path)}"${chosen ? ' class="chosen"' : ""}><button type="button" data-script="${i}" aria-pressed="${chosen}" tabindex="${i === first ? 0 : -1}">
    <b>${esc(titleOf(s))}</b><em>${[isLoaded(s.path) && "Loaded now", status].filter(Boolean).join(" · ")}</em>${says && !chosen ? `<span>${esc(says)}</span>` : ""}<small>${esc(about)}</small></button>${chosen ? detailsHtml(s) : ""}</li>`;
}
function detailsHtml(s) {
  const read = pick.details.get(s.path), says = text(read?.description) || s.description;
  const maps = texts(read?.maps);
  const deps = texts(read?.deps).length, here = esc(machines().length > 1 ? "each machine" : machineOf(targets()[0] ?? {}));
  const does = new Map(Object.entries({
    not_downloaded: `Will download this script${deps ? ` and ${plural(deps, "required file")}` : ""} to ${here}.`,
    outdated: "Will download the latest version before loading.",
    modified: "Edited locally — loading will keep your local changes.",
    local: machines().length > 1 ? `Only exists on ${esc(machineOf(targets()[0] ?? {}))} — bots on other machines can't load it.` : "Local script (not from the repository).",
    removed: "No longer in the repository, but your downloaded copy can still be loaded.",
  })).get(text(read?.status) || s.status);
  return `<div class="more">${says ? `<p>${esc(says)}</p>` : ""}${maps.length ? `<p class="quiet">Maps: ${esc(maps.slice(0, 12).join(", "))}${maps.length > 12 ? ` and ${maps.length - 12} more` : ""}</p>` : ""}${does ? `<p class="quiet">${does}</p>` : ""}</div>`;
}
function drawList() {
  const el = $("#pickerList"), rows = pick.rows;
  el.setAttribute("aria-busy", !!pick.searching);
  const failed = pick.failed ? `<div class="empty"><h3>Couldn't load scripts</h3><p>${esc(pick.failed)}</p><button type="button" class="btn" data-do="picker-again">Try again</button></div>` : "";
  if (!rows) {
    patch(el, failed || `<div class="waiting" role="status" aria-label="Loading scripts">${"<p><i></i><i></i></p>".repeat(7)}</div>`);
    return;
  }
  if (!rows.length) {
    const filtered = look.q || look.status || look.category;
    patch(el, failed || (filtered ? `<div class="empty"><h3>No matching scripts</h3><p>${look.status === "outdated" && !look.q && !look.category ? "All downloaded scripts are up to date." : "Search checks names, descriptions, tags, and folders."}</p><button type="button" class="btn" data-do="picker-clear">Clear search and filters</button></div>`
      : `<div class="empty"><h3>No scripts available</h3><p>The script index hasn't been fetched yet. Click Refresh list to try again.</p></div>`));
    return;
  }
  const at = rows.findIndex(s => s.path === pick.chosen?.path), first = Math.max(0, at);
  const end = failed || (left() ? `<button type="button" class="btn" data-do="picker-more"${pick.more ? ' aria-busy="true"' : ""}><span>Show more</span></button>` : "");
  patch(el, `<ul>${rows.map((s, i) => rowHtml(s, i, first)).join("")}</ul>${end}`);
}

/** Why nothing can be loaded now, or "". */
function cannot() {
  const list = targets();
  if (!list.length) return "This bot is no longer available (tab closed or restarted).";
  if (pick.many) {
    if (list.some(b => applies[LOAD.route](b) && !readOnly(b))) return "";
    return list.every(readOnly) ? readOnly(list[0]) : "None of the selected bots can load a script right now (offline or closed).";
  }
  const [b] = list;
  return readOnly(b) ?? (!b.online ? "This bot is offline. Scripts can only be loaded while it's running." : !can(b, "scriptLoad") ? "This bot is running an older version of Turu that doesn't support remote script loading." : "");
}
function drawFoot() {
  const foot = $("#pickerFoot"), s = pick.chosen;
  if (pick.custom) {
    foot.classList.remove("asking");
    let customWhy = "";
    if (pick.custom.botId) {
      const b = byId(pick.custom.botId);
      customWhy = !b ? "It's gone: its tab closed, or its Turu started again."
        : !b.online ? "It's offline. Scripts can only be added while it runs."
        : readOnly(b) ?? "";
    } else if (!app.state?.allowControl) {
      customWhy = "Control is off. Turn on Allow Control in Turu: Options › Application › Monitor & Control.";
    }
    if (customWhy) { patch(foot, `<p role="status">${esc(customWhy)}</p>`); return; }
    if (!s) { patch(foot, `<p class="quiet">Choose a script from the list.</p>`); return; }
    const name = esc(titleOf(s));
    patch(foot, `<p>${pick.problem ? `<span class="bad" role="alert">${esc(pick.problem)}</span>` : `<b>${name}</b>`}</p><div class="acts"><button type="button" class="btn pri" data-do="picker-choose"${pick.sending ? ' aria-busy="true"' : ""}>${icon("scripts")}<span>${esc(pick.custom.actionLabel)}</span></button></div>`);
    return;
  }
  const why = cannot();
  foot.classList.toggle("asking", !!(pick.question && s && !why));
  if (why) { patch(foot, `<p role="status">${esc(why)}</p>`); return; }
  if (!s) { patch(foot, `<p class="quiet">Choose a script to load it${pick.many ? ` on ${plural(targets().length, "bot")}` : ""}.</p>`); return; }
  const name = esc(titleOf(s));
  if (pick.question) {
    const list = busy(pick.question), start = pick.question === "start", then = start ? "start" : "load";
    const runs = list.length === 1 ? `${pick.many ? `${who(nameOf(list[0]))} runs` : "It's running"} ${esc(list[0].snapshot.script.running ? list[0].snapshot.script.name ?? "a script" : list[0].snapshot.auto)}.` : list.length ? `${list.length === targets().length ? (list.length === 2 ? "Both" : `All ${list.length}`) : `${list.length} of the ${targets().length}`} bots are running something.` : "It has stopped since.";
    patch(foot, `<p role="status">${runs} ${list.length ? `Stop ${list.length > 1 ? "them" : "it"} and ${then} ${name}?` : `${start ? "Start" : "Load"} ${name}?`}</p><div class="acts"><button type="button" class="btn" data-do="picker-cancel">Cancel</button><button type="button" class="btn pri" data-do="picker-sure">${list.length ? `Stop and ${then}` : start ? "Start" : "Load"}</button></div>`);
    return;
  }
  const b = targets()[0];
  const act = (what, label, look) => {
    const sent = pick.sending === what ? (sentAt(b.id, route(what, s.path)) ?? (what === "start" ? sentAt(b.id, route("load", s.path)) : null) ?? performance.now()) : null;
    const slow = sent != null && performance.now() - sent > SLOW_MS;
    return `<button type="button" class="btn ${look}" data-do="picker-${what}"${sent != null ? ' aria-busy="true"' : pick.sending ? " disabled" : ""}>${icon(what === "start" ? "play" : "scripts")}<span>${slow ? `Waiting for ${esc(machineOf(b))}` : label}</span></button>`;
  };
  patch(foot, `<p>${pick.problem ? `<span class="bad" role="alert">${esc(pick.problem)}</span>` : `<b>${name}</b>${pick.many ? ` on ${plural(targets().length, "bot")}` : ""}`}</p><div class="acts">${act("load", "Load", "")}${act("start", "Load and start", "pri")}</div>`);
}

// Clicks and keys ------------------------------------------------------------------------------

export function wire() {
  const d = dialog(), list = $("#pickerList");
  d.addEventListener("close", closed);
  d.addEventListener("click", e => {
    if (e.target === d) {
      const r = d.getBoundingClientRect();
      if (e.clientX < r.left) d.close();
      return;
    }
    const t = e.target.closest("button");
    if (!t || !pick || t.getAttribute("aria-busy") === "true") return;
    const { script, pickerShow, pickerFolder } = t.dataset;
    if (script != null) {
      if (pick.sending) return;
      const s = pick.rows[+script];
      if (s.path === pick.chosen?.path) return;
      choose(s);
      drawList();
      drawFoot();
      t.scrollIntoView({ block: "nearest" });
    } else if (pickerShow != null) set("status", pickerShow);
    else if (pickerFolder != null) set("category", pickerFolder);
    else DO[t.dataset.do]?.();
    drawCount();
  });
  $("#pickerSearch").addEventListener("input", e => {
    clearTimeout(typing);
    typing = setTimeout(() => pick && set("q", e.target.value.trim()), TYPING_MS);
  });
  $("#pickerSort").addEventListener("change", e => set("sort", e.target.value));
  list.addEventListener("scroll", near, { passive: true });
  d.addEventListener("keydown", e => {
    if (e.altKey || e.ctrlKey || e.metaKey) return;
    const inSearch = e.target === $("#pickerSearch");
    if (e.key === "Escape" && pick?.question) { e.preventDefault(); DO["picker-cancel"](); return; }
    if (e.key === "/" && !inSearch) { e.preventDefault(); $("#pickerSearch").focus(); return; }
    const rows = [...list.querySelectorAll("[data-script]")], at = rows.indexOf(e.target);
    if ((!inSearch && at < 0) || !rows.length) return;
    const to = { ArrowDown: at + 1, ArrowUp: at - 1, Home: inSearch ? null : 0, End: inSearch ? null : rows.length - 1, Enter: inSearch ? 0 : null }[e.key];
    if (to == null) return;
    e.preventDefault();
    if (to < 0) { if (!inSearch) $("#pickerSearch").focus(); return; }
    const row = rows[Math.min(to, rows.length - 1)];
    row.focus();
  });
}
