// The fleet: what needs the user, the bots by machine, the tables, and the selection.

import { app } from "./api.js";
import { trace } from "./charts.js";
import { button, job } from "./commands.js";
import { savedAccounts, savedGroups } from "./launch.js";
import { machineLine, machineNamed } from "./machines.js";
import {
  AUTO, AUTO_STOP, EQUIP_SET, FORGET, GOTO, HEADLESS, JOIN, LAG_KILLER, LOAD, RELOGIN, START, STOP, applies, bots, byId, goldPerHour, inGame, machineOf, nameOf, paused, placeOf,
  readOnly, scriptRuns, status, trouble,
} from "./model.js";
import { bar, brief, clock, esc, fmt, icon, plural, span, who } from "./ui.js";

/** How the list is shown and what's picked in it; app.js changes it. */
export const fleet = { view: "status", sort: null, filter: "", selecting: false, picked: new Set() };
export const VIEWS = [["status", "Status"], ["accounts", "Accounts"], ["totals", "Totals"]];

const dot = (kind, text) => `<span class="state ${kind}"><i class="dot"></i><span>${esc(text)}</span></span>`;
/** The room number blurs in streamer mode. */
export const mapHtml = map => { const m = (map || "").match(/^(.*?)(-\d+)$/); return m ? `${esc(m[1])}<span class="priv">${esc(m[2])}</span>` : esc(map || "–"); };

// Needs you ------------------------------------------------------------------------------------

/** What needs the user, worst first: [{ b, ...trouble }]. */
export const needs = () => bots().map(b => ({ b, ...trouble(b) })).filter(n => n.kind)
  .sort((a, b) => (a.kind === "bad" ? 0 : 1) - (b.kind === "bad" ? 0 : 1));
export const summary = () => {
  const live = bots().filter(b => b.online), gold = live.reduce((n, b) => n + (goldPerHour(b) ?? 0), 0);
  return live.length ? `${live.filter(scriptRuns).length} of ${live.length} running · <span class="priv">${brief(gold)}</span> gold/h` : "No bots online";
};
export function needsHtml(list, machines) {
  const live = bots().filter(b => b.online), n = list.length + machines.length;
  const kills = live.reduce((a, b) => a + (b.snapshot?.stats.kills ?? 0), 0);
  const gold = live.reduce((a, b) => a + (goldPerHour(b) ?? 0), 0);
  const sum = live.length ? `<p class="sum">${live.filter(scriptRuns).length} of ${live.length} running · <span class="priv">${fmt(gold)}</span> gold/h · ${fmt(kills)} kills</p>` : "";
  if (!bots().length) return "";
  if (!n) return `<section class="needs calm"><h2>${live.length ? dot("ok", live.length === 1 ? "Your bot is running smoothly." : `All ${live.length} bots are running smoothly.`) : "No bots are online."}</h2>${sum}</section>`;
  const row = (key, kind, name, why, acts, secret = true) => `<li data-key="${esc(key)}"><i class="dot ${kind}"></i>${secret ? who(name) : `<b>${esc(name)}</b>`}<span>${esc(why)}</span><span class="acts">${acts}</span></li>`;
  const rows = [
    ...list.map(x => {
      const b = x.b, fix = x.command && !readOnly(b) ? button(b, x.command) : "";
      return [x.kind, row(b.id, x.kind, nameOf(b), x.why, fix || `<button type="button" class="btn" data-open="${esc(b.id)}" data-section="${x.open ?? "overview"}">${x.open === "log" ? "Open log" : "Details"}</button>`)];
    }),
    ...machines.map(m => [m.kind, row(`machine ${m.host} ${m.about} ${m.id ?? ""}`, m.kind, m.who, m.why, `<button type="button" class="btn" data-go="machines">Details</button>`, !!m.secret)]),
  ].sort((a, b) => (a[0] === "bad" ? 0 : 1) - (b[0] === "bad" ? 0 : 1));
  return `<section class="needs" aria-labelledby="needsTitle"><h2 id="needsTitle">Needs you <em>${n}</em></h2>${sum}<ul>${rows.map(r => r[1]).join("")}</ul></section>`;
}

// The bots -------------------------------------------------------------------------------------

const seenAgo = b => b.lastSeen ? `seen ${span(app.state.now - b.lastSeen)} ago` : "seen earlier";
function scriptLine(b) {
  const s = b.snapshot;
  if (!s?.script.name) return ["No script", s?.auto && b.online ? s.auto : ""];
  if (!b.online) return [s.script.name, seenAgo(b)];
  return [s.script.name, scriptRuns(b) && s.stats.runSeconds != null ? `${clock(s.stats.runSeconds)}${paused(b) ? ", paused" : ""}` : s.script.status.replace(/^\[|\]$/g, "").toLowerCase()];
}
const pick = b => `<input type="checkbox" data-pick="${esc(b.id)}" aria-label="Select ${esc(nameOf(b))}"${fleet.picked.has(b.id) ? " checked" : ""}>`;
const opener = b => `<button type="button" class="name priv" data-open="${esc(b.id)}">${esc(nameOf(b))}</button>`;

function row(b, openId) {
  const s = b.snapshot, [label, kind] = status(b), [script, under] = scriptLine(b), gold = goldPerHour(b), live = inGame(b);
  const vitals = live ? `<span title="HP ${fmt(s.hp.cur)} / ${fmt(s.hp.max)}">${bar(s.hp.cur / s.hp.max, "ok")}</span><span title="MP ${fmt(s.mp.cur)} / ${fmt(s.mp.max)}">${bar(s.mp.cur / s.mp.max, "act")}</span>` : "";
  return `<div class="row${b.online ? "" : " off"}${fleet.picked.has(b.id) ? " picked" : ""}" data-key="${esc(b.id)}" data-row="${esc(b.id)}"${openId === b.id ? ' aria-current="true"' : ""}>
    <label class="c-pick">${pick(b)}</label><div class="c-state">${dot(kind, label)}</div>
    <div class="c-who">${opener(b)}<small>${placeOf(b)}</small></div>
    <div class="c-script"><span title="${esc(script)}">${esc(script)}</span><small>${esc(under)}</small></div>
    <div class="c-map">${live ? `<span>${mapHtml(s.map)}</span><small>${esc(s.cell)}, ${esc(s.pad)}</small>` : ""}</div>
    <div class="c-vitals">${vitals}</div><div class="c-trace">${trace(b)}</div>
    <div class="c-gold"><b class="priv">${gold == null ? "–" : fmt(gold)}</b><small>gold/h</small></div></div>`;
}

const none = -Infinity;
/** The columns of each view: title, what it sorts by, its cell, and whether it's a number. */
const COLUMNS = {
  status: [["Status", b => status(b)[0]], ["Character", nameOf], ["Script", b => b.snapshot?.script.name ?? ""], ["Map", b => b.snapshot?.map ?? ""], ["HP, MP"], ["Last hour", b => (b.hour ?? []).reduce((a, v) => a + (v ?? 0), 0)], ["Gold/h", b => goldPerHour(b) ?? none]],
  accounts: [
    ["Character", nameOf, opener],
    ["Level", b => b.snapshot?.level ?? none, b => fmt(b.snapshot?.level), true],
    ["Class", b => b.snapshot?.class ?? "", b => esc(b.snapshot?.class ?? "–")],
    ["Gold", b => b.snapshot?.gold ?? none, b => `<span class="priv">${fmt(b.snapshot?.gold)}</span>`, true],
    ["AC", b => b.snapshot?.coins ?? none, b => fmt(b.snapshot?.coins), true],
    ["Bag", b => b.snapshot?.inventory.used ?? none, b => { const i = b.snapshot?.inventory; return i?.slots ? `${fmt(i.used)} / ${fmt(i.slots)}` : "–"; }, true],
    ["Map", b => b.snapshot?.map ?? "", b => inGame(b) ? mapHtml(b.snapshot.map) : "–"],
  ],
  totals: [
    ["Character", nameOf, opener],
    ...[["Kills", "kills"], ["Drops", "drops"], ["Quests", "questsCompleted"], ["Deaths", "deaths"], ["Relogins", "relogins"]]
      .map(([title, k]) => [title, b => b.snapshot?.stats[k] ?? none, b => fmt(b.snapshot?.stats[k]), true]),
  ],
};
const CLASSES = ["c-state", "c-who", "c-script", "c-map", "c-vitals", "c-trace", "c-gold"];
export function sortBy(column) {
  const s = fleet.sort;
  fleet.sort = s?.column !== column ? { column, down: false } : s.down ? null : { column, down: true };
}
function sorted(list) {
  const by = fleet.sort && COLUMNS[fleet.view][fleet.sort.column]?.[1];
  if (!by) return list;
  const way = fleet.sort.down ? -1 : 1;
  return [...list].sort((a, b) => { const x = by(a), y = by(b); return (typeof x === "string" ? x.localeCompare(y) : x < y ? -1 : x > y ? 1 : 0) * way; });
}
const heading = (title, i) => `<button type="button" data-sort="${i}">${title}${fleet.sort?.column === i ? icon(fleet.sort.down ? "down" : "sort") : ""}</button>`;
const order = i => fleet.sort?.column === i ? ` aria-sort="${fleet.sort.down ? "descending" : "ascending"}"` : "";

/** The bots the filter leaves, as the list shows them. */
export function shown() {
  const q = fleet.filter.trim().toLowerCase();
  return bots().filter(b => !q || `${machineOf(b)} ${b.label} ${nameOf(b)} ${status(b)[0]} ${b.snapshot?.script.name ?? ""} ${b.snapshot?.map ?? ""}`.toLowerCase().includes(q));
}

export function listHtml(openId) {
  if (!app.state) return `<div class="sheet waiting" role="status" aria-label="Loading the bots">${"<div class=\"row\"><i></i><i></i><i></i><i></i></div>".repeat(4)}</div>`;
  const list = shown();
  if (!list.length) {
    return bots().length
      ? `<div class="sheet empty"><h2>No bots match “${esc(fleet.filter.trim())}”</h2><p>Search matches character names, status, scripts, maps, and machines.</p><button type="button" class="btn" data-do="clear-filter">Clear filter</button></div>`
      : `<div class="sheet empty"><h2>No bots connected yet</h2><p>Open a game tab in Turu or start an Army to see your bots here.</p><p>To monitor bots on another computer, set up Report to Another Monitor under Options › Application.</p></div>`;
  }
  if (fleet.view !== "status") {
    const columns = COLUMNS[fleet.view];
    const head = columns.map(([title, , , num], i) => `<th scope="col"${num ? ' class="num"' : ""}${order(i)}>${heading(title, i)}</th>`).join("");
    const rows = sorted(list).map(b => `<tr data-key="${esc(b.id)}"${openId === b.id ? ' aria-current="true"' : ""}><td class="c-pick">${pick(b)}</td>${columns.map(([, , cell, num]) => `<td${num ? ' class="num"' : ""}>${cell(b)}</td>`).join("")}</tr>`).join("");
    return `<div class="sheet scroll" data-key="${fleet.view}"><table><thead><tr><td class="c-pick"></td>${head}</tr></thead><tbody>${rows}</tbody></table></div>`;
  }
  // This machine, then each one reporting here, then what's offline.
  const names = [...new Set(list.filter(b => b.online).map(machineOf))];
  const groups = names.map(name => [name, `on ${name}`, list.filter(b => b.online && machineOf(b) === name)]);
  const off = list.filter(b => !b.online);
  if (off.length) groups.push(["Offline", "off", off]);
  const head = `<div class="row head">${'<span class="c-pick"></span>'}${COLUMNS.status.map(([title, by], i) => `<span class="${CLASSES[i]}">${by ? heading(title, i) : title}</span>`).join("")}</div>`;
  return `<div class="sheet" data-key="status">${groups.map(([name, key, l]) => {
    const m = key === "off" ? null : machineNamed(name);
    const all = l.every(b => fleet.picked.has(b.id));
    return `<section class="group" data-key="${esc(key)}" aria-label="${esc(name)}"><h2><span>${esc(name)}</span><small>${[plural(l.length, "bot"), m && machineLine(m)].filter(Boolean).join(" · ")}</small>${fleet.picked.size || fleet.selecting ? `<button type="button" class="link" data-pick-group="${esc(key)}">${all ? "Select none" : "Select all"}</button>` : ""}</h2>${head}${sorted(l).map(b => row(b, openId)).join("")}</section>`;
  }).join("")}</div>`;
}
export function pickGroup(key) {
  const group = shown().filter(b => key === (b.online ? `on ${machineOf(b)}` : "off"));
  const all = group.every(b => fleet.picked.has(b.id));
  for (const b of group) all ? fleet.picked.delete(b.id) : fleet.picked.add(b.id);
}

/** Matches a saved account group's members (username or display name) against currently shown bots. */
function botsInSavedGroup(group) {
  const byUser = new Map(savedAccounts().map(a => [a.username.toLowerCase(), a.label?.toLowerCase()]));
  const members = new Set();
  for (const u of group.accounts ?? []) {
    const low = u.toLowerCase();
    members.add(low);
    const label = byUser.get(low);
    if (label) members.add(label);
  }
  return shown().filter(b => members.has(nameOf(b).toLowerCase()) || members.has((b.label ?? "").toLowerCase()));
}

/** Quick-select popover menu: All shown, each machine, and each saved account group with matching bots. */
export function pickMenuHtml() {
  const list = shown();
  if (!list.length) return `<p>No bots to select.</p>`;
  const allPicked = list.every(b => fleet.picked.has(b.id));
  const items = [
    `<button type="button" class="item" data-pick-quick="all">${icon("check")}<span>${allPicked ? "Deselect all" : "Select all"}</span><em>${list.length}</em></button>`,
  ];
  const machines = [...new Set(list.filter(b => b.online).map(machineOf))];
  if (machines.length > 1) {
    for (const m of machines) {
      const n = list.filter(b => b.online && machineOf(b) === m).length;
      items.push(`<button type="button" class="item" data-pick-quick="machine:${esc(m)}">${icon("machine")}<span>${esc(m)}</span><em>${n}</em></button>`);
    }
  }
  for (const g of savedGroups()) {
    const matched = botsInSavedGroup(g);
    if (matched.length) {
      items.push(`<button type="button" class="item" data-pick-quick="group:${esc(g.name)}">${icon("launch")}<span>Group: ${esc(g.name)}</span><em>${matched.length}</em></button>`);
    }
  }
  if (fleet.picked.size) {
    items.push(`<button type="button" class="item" data-pick-quick="none">${icon("x")}<span>Clear selection</span><em>${fleet.picked.size}</em></button>`);
  }
  return items.join("");
}

export function pickQuick(spec) {
  const list = shown();
  if (spec === "none") { fleet.picked.clear(); fleet.selecting = false; return; }
  if (spec === "all") {
    const allPicked = list.every(b => fleet.picked.has(b.id));
    for (const b of list) allPicked ? fleet.picked.delete(b.id) : fleet.picked.add(b.id);
    return;
  }
  if (spec.startsWith("machine:")) {
    const m = spec.slice("machine:".length);
    const matched = list.filter(b => b.online && machineOf(b) === m);
    const all = matched.every(b => fleet.picked.has(b.id));
    for (const b of matched) all ? fleet.picked.delete(b.id) : fleet.picked.add(b.id);
    return;
  }
  if (spec.startsWith("group:")) {
    const name = spec.slice("group:".length);
    const group = savedGroups().find(g => g.name === name);
    if (!group) return;
    const matched = botsInSavedGroup(group);
    const all = matched.every(b => fleet.picked.has(b.id));
    for (const b of matched) all ? fleet.picked.delete(b.id) : fleet.picked.add(b.id);
  }
}

// The selection --------------------------------------------------------------------------------

/** What a selection can do, each counting the bots it applies to: in the bar, then under More. */
const BULK = [START, LOAD, STOP];
const BULK_MORE = [RELOGIN, EQUIP_SET, JOIN, GOTO, AUTO, { ...AUTO_STOP, label: "Stop auto" }, ...HEADLESS, ...LAG_KILLER, FORGET];
const idOf = command => command.id ?? command.route;
export const bulkCommand = id => [...BULK, ...BULK_MORE].find(c => idOf(c) === id);
export const chosen = command => [...fleet.picked].map(byId).filter(b => b && applies[command.route](b) && !readOnly(b));

export function bulkHtml() {
  if (job) {
    const count = state => job.items.filter(i => i.state === state).length;
    const waits = count("wait"), failed = count("bad"), done = count("ok");
    const items = job.items.map(i => `<li class="${i.state}" data-key="${esc(i.id)}">${i.state === "wait" ? '<i class="spin"></i>' : icon(i.state === "ok" ? "check" : "x")}<b class="priv">${esc(i.name)}</b>${i.why ? `<span>${esc(i.why)}</span>` : ""}</li>`).join("");
    return `<p><b>${esc(job.command.label)}</b> ${done} of ${job.items.length} done${failed ? `, ${failed} failed` : ""}</p><ul>${items}</ul>
      <div class="acts">${failed && !waits ? `<button type="button" class="btn" data-key="retry" data-do="retry">Retry ${failed}</button>` : ""}<button type="button" class="btn pri" data-key="clear-job" data-do="clear-job">${waits ? "Hide" : "Close"}</button></div>`;
  }
  const acts = counted(BULK).map(([c, n]) => `<button type="button" class="btn ${c.look}" data-key="${idOf(c)}" data-bulk="${idOf(c)}">${icon(c.icon)}<span>${c.label}</span> ${n}</button>`).join("")
    + (counted(BULK_MORE).length ? `<button type="button" class="btn" data-key="more" id="bulkMoreButton" popovertarget="bulkMore">${icon("more")}<span>More</span></button>` : "");
  const why = app.state.allowControl ? "No actions available for the selected bots." : "Control is off in Turu's Options.";
  return `<p><b>${fleet.picked.size}</b> selected</p><div class="acts">${acts || `<span>${why}</span>`}</div><button type="button" class="btn quietly" data-do="clear-picked">Clear</button>`;
}
const counted = commands => commands.map(c => [c, chosen(c).length]).filter(([, n]) => n);
/** What the bar's More opens. */
export const bulkMoreHtml = () => counted(BULK_MORE).map(([c, n]) => `<button type="button" class="item ${c.look}" data-key="${idOf(c)}" data-bulk="${idOf(c)}">${icon(c.icon)}<span>${c.label}</span><em>${n}</em></button>`).join("");
