// One bot: its header, the index of its sections, and what each section holds.

import { app, botPath, get, headers, readEvents } from "./api.js";
import { chatHtml, sync as syncChat } from "./chat.js";
import { MEASURES, hourChart, sixHourChart } from "./charts.js";
import { answerOf, button } from "./commands.js";
import { controlHtml, sync as syncControl } from "./control.js";
import { mapHtml, needs } from "./fleet.js";
import { processLine } from "./machines.js";
import {
  CLOSE, EVENT_KIND, FOCUS, FORGET, LOAD, MANUAL_HOLD, MANUAL_RELEASE, RESTART, START, applies, bots, can, goldPerHour, inGame, isMuted,
  machineOf, nameOf, paused, perHour, placeOf, readOnly, runCommands, scriptRuns, stalledFor, status,
} from "./model.js";
import { bellHtml, isQuiet } from "./notify.js";
import { optionsHtml, sync } from "./options.js";
import { playlistHtml, sync as syncScheduler } from "./scheduler.js";
import { bar, brief, clock, copy, esc, exact, fmt, icon, patch, short, span } from "./ui.js";
import { sync as syncVault, vaultHtml } from "./vault.js";

/** The index, in order: section, label, icon, and the feature its machine needs. */
const SECTIONS = [["overview", "Overview"], ["control", "Control", "script"], ["vault", "Vault", "vault"], ["scripts", "Scripts", "scriptOptions"], ["chat", "Chat", "chat"], ["log", "Log"]];
export const isSection = name => SECTIONS.some(s => s[0] === name);

/** What's open in the sections, kept from bot to bot. */
export const look = { hours: "1", measure: "kills", log: "events", scriptsTab: "script" };

const dot = (kind, text) => `<span class="state ${kind}"><i class="dot"></i><span>${esc(text)}</span></span>`;

// The frame ------------------------------------------------------------------------------------

export function headHtml(b) {
  if (!b) return `<button type="button" class="btn sq back" data-do="close-bot" aria-label="Back to bots">${icon("back")}</button><div class="who"><h2 id="botName">Bot not found</h2></div><button type="button" class="btn sq close" data-do="close-bot" aria-label="Close">${icon("x")}</button>`;
  const s = b.snapshot, [label, kind] = status(b);
  const is = [`${placeOf(b)} on ${esc(machineOf(b))}`, s?.class && `${esc(s.class)}${s.level ? ` ${s.level}` : ""}`].filter(Boolean).join(" · ");
  return `<button type="button" class="btn sq back" data-do="close-bot" aria-label="Back to the bots">${icon("back")}</button>
    <div class="who"><h2 id="botName"><span class="priv">${esc(nameOf(b))}</span></h2><p>${dot(kind, label)}<span>${is}</span></p></div>
    ${bellHtml(b)}<button type="button" class="btn sq" id="botMenuBtn" popovertarget="botMenu" aria-label="More actions">${icon("more")}</button>
    <button type="button" class="btn sq switch-bot" popovertarget="switcher" aria-label="Another bot">${icon("down")}</button>
    <button type="button" class="btn sq close" data-do="close-bot" aria-label="Close">${icon("x")}</button>`;
}

/** The bot's More menu: Show on PC, Restart client, Close, Mute notifications, Forget. */
export function botMenuHtml(b) {
  if (!b) return "";
  const caps = app.state?.capabilities ?? {};
  const local = !b.machine;
  const allow = !readOnly(b);
  const items = [];
  if (allow && b.online && local && b.kind === "tab" && caps.canFocusTabs) {
    items.push(`<button type="button" class="item" data-command="${FOCUS.route}" data-id="${esc(b.id)}">${icon(FOCUS.icon)}<span>${FOCUS.label}</span></button>`);
  }
  if (allow && b.online && local && b.kind === "army") {
    items.push(`<button type="button" class="item" data-command="${RESTART.route}" data-id="${esc(b.id)}">${icon(RESTART.icon)}<span>${RESTART.label}</span></button>`);
  }
  if (allow && b.online && local && ((b.kind === "tab" && caps.canCloseTabs) || b.kind === "army")) {
    const label = b.kind === "tab" ? "Close tab" : "Close client";
    items.push(`<button type="button" class="item dan" data-command="${CLOSE.route}" data-id="${esc(b.id)}">${icon(CLOSE.icon)}<span>${label}</span></button>`);
  }
  const muted = isQuiet(b);
  items.push(`<button type="button" class="item" data-do="quiet-bot">${icon(muted ? "bell" : "belloff")}<span>${muted ? "Unmute notifications" : "Mute notifications"}</span></button>`);
  if (allow && applies[FORGET.route](b)) {
    items.push(`<button type="button" class="item dan" data-command="${FORGET.route}" data-id="${esc(b.id)}">${icon(FORGET.icon)}<span>${FORGET.label}</span></button>`);
  }
  return items.join("");
}
/** The run line: what it runs and the buttons for it, in the header, or over the index on a phone. */
export function runHtml(b) {
  if (!b) return "";
  const s = b.snapshot, gain = s?.session, gold = goldPerHour(b);
  const facts = !b.online ? [`Last seen ${b.lastSeen ? `${span(app.state.now - b.lastSeen)} ago` : "earlier"}`]
    : scriptRuns(b) ? [clock(s.stats.runSeconds), paused(b) && "paused", gold != null && `<span class="priv">${fmt(gold)}</span> gold/h`, gain && `<span class="priv">+${brief(gain.gold)}</span> gold`]
    : [s?.auto, s?.script.name && s.script.status.replace(/^\[|\]$/g, "").toLowerCase()].map(text => text && esc(text));
  const commands = readOnly(b) ? [] : runCommands(b);
  const holdBtn = !readOnly(b) && inGame(b) && can(b, "manualHold")
    ? button(b, s?.manualHold ? MANUAL_RELEASE : MANUAL_HOLD, { filled: !!s?.manualHold })
    : "";
  const acts = (commands.map(c => button(b, c)).join("") || (mayLoad(b) && !s.script.name ? chooser("Choose a script") : "")) + holdBtn;
  return `<div class="what"><b title="${esc(s?.script.name ?? "")}">${esc(s?.script.name ?? "No script")}</b><small>${facts.filter(Boolean).join(" · ") || "&nbsp;"}</small></div><div class="acts">${acts}</div>`;
}
const mayLoad = b => !readOnly(b) && applies[LOAD.route](b);
/** Opens Search Scripts for the open bot. */
const chooser = (label, filled = true) => `<button type="button" class="btn${filled ? " pri" : ""}" data-key="picker" data-do="picker">${icon("scripts")}<span>${label}</span></button>`;
/** An offline bot has them all: what it can't show says when it was last seen. */
export const sectionsOf = b => SECTIONS.filter(([, , feature]) => !b?.online || !feature || can(b, feature));
export const indexHtml = (b, section) => sectionsOf(b).map(([id, label]) =>
  `<button type="button" role="tab" id="tab-${id}" class="${id}" data-key="${id}" data-tab="${id}" aria-selected="${id === section}" aria-controls="botBody" tabindex="${id === section ? 0 : -1}">${icon(id)}<span>${label}</span></button>`).join("");
/** The other bots, those that need someone first. */
export function switcherHtml(id) {
  const first = new Set(needs().map(n => n.b.id));
  return [...bots()].sort((a, b) => first.has(b.id) - first.has(a.id))
    .map(b => `<button type="button" class="item" data-open="${esc(b.id)}"${b.id === id ? ' aria-current="true"' : ""}><b class="priv">${esc(nameOf(b))}</b>${dot(status(b)[1], status(b)[0])}</button>`).join("");
}

export function bodyHtml(b, section) {
  if (!b) return `<div class="empty"><p>This bot is no longer available. It may have been removed, closed, or restarted.</p></div>`;
  const answer = answerOf(b.id);
  const said = answer ? `<p class="answer${answer.bad ? " bad" : ""}" role="status">${esc(answer.text)}</p>` : "";
  const html = { overview, control: controlHtml, vault: vaultHtml, scripts, chat: chatHtml, log }[section](b);
  // Another bot or section starts at the top, with nothing left of the last one.
  return `<div class="section ${section}" data-key="${esc(`${b.id} ${section}`)}">${said}${html}</div>`;
}

// What a section reads besides the stream ----------------------------------------------------

/** The open bot's events and six hours (GET /api/bots/<id>), and when they were read. */
let detail = null, reading = false;
let changed = () => {};
export const wire = f => { changed = f; };
function keepDetail(b) {
  const newest = b.recent?.[0]?.seq ?? -1;
  // Events come when the stream shows a new one, the hours a minute at a time.
  if (reading || (detail?.id === b.id && detail.newest === newest && performance.now() - detail.at < 60000)) return;
  reading = true;
  get(botPath(b.id)).then(
    read => { detail = { id: b.id, newest, at: performance.now(), events: read.events, history: read.history }; },
    () => { detail = { id: b.id, newest, at: performance.now(), events: detail?.id === b.id ? detail.events : [], history: detail?.id === b.id ? detail.history : [] }; },
  ).finally(() => { reading = false; changed(); });
}
const detailOf = b => detail?.id === b.id ? detail : null;

/** After a section is drawn: reads what it needs, and follows the log while it's open. */
export function follow(b, section) {
  if (b && (section === "overview" ? look.hours === "6" : section === "log" && look.log === "events")) keepDetail(b);
  if (b?.online && section === "scripts") sync(b);
  syncScheduler(section === "scripts" && look.scriptsTab === "playlist" ? b : null);
  syncControl(section === "control" ? b : null);
  syncVault(section === "vault" ? b : null);
  syncChat(section === "chat" ? b : null);
  followLog(section === "log" && look.log !== "events" && b?.online ? b : null);
}

// Overview -------------------------------------------------------------------------------------

const seg = (name, items, now) => `<div class="seg" role="group">${items.map(([id, label]) => `<button type="button" data-${name}="${id}" aria-pressed="${id === now}">${label}</button>`).join("")}</div>`;
const meter = (label, cur, max, kind) => `<div class="meter"><p><span>${esc(label)}</span><span><b>${fmt(cur)}</b> / ${fmt(max)}</span></p>${bar(cur / max, kind)}</div>`;
const eventRow = e => `<li data-key="${e.seq} ${e.at}"><time>${exact(e.at)}</time><i class="dot ${EVENT_KIND[e.kind] ?? "off"}"></i><span>${esc(e.kind === "drop" ? `Dropped ${e.text}` : e.text)}</span></li>`;
const facts = rows => `<dl>${rows.filter(Boolean).map(([k, v]) => `<div><dt>${k}</dt><dd>${v}</dd></div>`).join("")}</dl>`;

function quietNote(b) {
  if (isMuted(b)) return scriptRuns(b) ? `<p class="aside">No-gains alerts are muted for this bot. <button type="button" class="link" data-mute="off">Unmute</button></p>` : "";
  const quiet = stalledFor(b);
  return quiet != null && scriptRuns(b) ? `<p class="aside warn"><span>No kills, gold, XP, drops, or quests since ${short(b.stalledSince)}. Some scripts wait intentionally.</span> <button type="button" class="link" data-mute="on">Mute for this bot</button></p>` : "";
}
function overview(b) {
  const s = b.snapshot, live = inGame(b);
  const six = look.hours === "6", read = detailOf(b);
  const chart = !six ? hourChart(b) : read ? `${seg("measure", MEASURES, look.measure)}${sixHourChart(read.history, look.measure)}` : `<div class="waiting" role="status" aria-label="Loading 6-hour history"><i></i></div>`;
  const run = s?.session, stats = s?.stats;
  const xp = run && perHour(run.xp, run.seconds);
  const sums = [
    run && b.online && `<span><b class="priv">+${fmt(run.gold)}</b> gold</span><span><b>+${fmt(run.xp)}</b> XP${xp != null ? ` (${fmt(xp)}/h)` : ""}</span>`,
    stats && [["kills", "kill"], ["drops", "drop"], ["questsCompleted", "quest"], ["deaths", "death"], ["relogins", "relogin"]].map(([k, one]) => `<span><b>${fmt(stats[k])}</b> ${stats[k] === 1 ? one : `${one}s`}</span>`).join(""),
  ].filter(Boolean).join("");
  const items = (title, list) => list?.length ? `<section><h3>${title}</h3><ul class="plain">${list.map(i => `<li>${esc(i)}</li>`).join("")}</ul></section>` : "";
  return `${quietNote(b)}
    ${live ? `<div class="meters">${meter("HP", s.hp.cur, s.hp.max, "ok")}${meter("MP", s.mp.cur, s.mp.max, "act")}${s.target ? meter(s.target.name, s.target.hp, s.target.maxHp, "bad") : ""}</div>` : ""}
    <section><div class="title"><h3>${six ? "Last 6 hours" : "Last hour"}</h3>${seg("hours", [["1", "1 hour"], ["6", "6 hours"]], look.hours)}</div>${chart}</section>
    ${sums ? `<section><h3>${b.online ? "This run" : "Last run"}</h3><p class="sums">${sums}</p></section>` : ""}
    <div class="two"><section><h3>Latest events</h3>${b.recent?.length ? `<ol class="events">${b.recent.slice(0, 6).map(eventRow).join("")}</ol>` : `<p class="quiet">Drops, deaths, relogins, and script errors will appear here.</p>`}</section>
    <section><h3>${b.online ? "Location &amp; info" : "Last known info"}</h3>${s ? facts([
      s.map && ["Map", mapHtml(s.map)], s.cell && ["Cell", `${esc(s.cell)}, ${esc(s.pad)}`], s.server && ["Server", esc(s.server)],
      s.level && ["Level", fmt(s.level)], s.gold && ["Gold", `<span class="priv">${fmt(s.gold)}</span>`], s.coins && ["AdventureCoins", fmt(s.coins)],
      s.inventory.slots && ["Bag", `${fmt(s.inventory.used)} / ${fmt(s.inventory.slots)}`], b.process && ["Process", processLine(b.process)],
    ]) : `<p class="quiet">Not in game yet.</p>`}</section>
    ${items("Equipped", s?.equipment)}${items("Active quests", s?.quests)}</div>`;
}

// Scripts --------------------------------------------------------------------------------------

function scripts(b) {
  const s = b.snapshot, name = s?.script.name;
  const hasScheduler = !b.online || can(b, "scheduler");
  const tab = hasScheduler && look.scriptsTab === "playlist" ? "playlist" : "script";
  const tabs = hasScheduler ? `<div class="tabs" role="tablist" aria-label="Scripts">
    <button type="button" role="tab" id="scripts-tab-script" data-scripts-tab="script" aria-selected="${tab === "script"}" tabindex="${tab === "script" ? 0 : -1}"><b>Script &amp; Options</b></button>
    <button type="button" role="tab" id="scripts-tab-playlist" data-scripts-tab="playlist" aria-selected="${tab === "playlist"}" tabindex="${tab === "playlist" ? 0 : -1}"><b>Playlist</b>${s?.script.scheduler ? `<span class="ok">Running</span>` : ""}</button>
  </div>` : "";
  if (tab === "playlist") {
    return `${tabs}<div role="tabpanel" aria-labelledby="scripts-tab-playlist">${playlistHtml(b)}</div>`;
  }
  const status = !name ? (mayLoad(b) ? "Choose a script to load or start." : "Load a script in Turu to see it here.")
    : scriptRuns(b) ? `${paused(b) ? "Paused" : "Running"} for ${clock(s.stats.runSeconds)}.`
    : b.online ? (s.script.status === "[Error]" ? "Stopped with an error. Check the Log tab for details." : "Not running.") : "Loaded when last seen.";
  const why = readOnly(b);
  const acts = [!why && applies[START.route](b) && button(b, START, { filled: false }), mayLoad(b) && chooser(name ? "Change script" : "Choose a script", !name)].filter(Boolean).join("");
  const inner = `<section><h3>${name ? esc(name) : "No script"}</h3><p class="quiet">${status}</p>${acts ? `<div class="acts">${acts}</div>` : ""}${why && b.online ? `<p class="aside">${esc(why)}</p>` : ""}</section>
    <section><h3>Script Options</h3>${b.online ? optionsHtml(b) : `<p class="quiet">Script Options are only available while the bot is online.</p>`}</section>`;
  return hasScheduler ? `${tabs}<div role="tabpanel" aria-labelledby="scripts-tab-script">${inner}</div>` : inner;
}

// Log ------------------------------------------------------------------------------------------

const LOGS = [["events", "Events"], ["script", "Script log"], ["debug", "Debug log"]];
function log(b) {
  const read = detailOf(b);
  let body;
  if (look.log === "events") {
    const list = read?.events ? [...read.events].reverse() : b.recent ?? [];
    body = list.length ? `<ol class="events long">${list.map(eventRow).join("")}</ol>` : `<p class="quiet">Drops, deaths, relogins, and script activity will appear here.</p>`;
  } else if (!b.online) {
    body = `<p class="quiet">Logs are only available while the bot is online.</p>`;
  } else {
    body = `<div class="log" id="log" data-live data-key="${look.log}" tabindex="0" role="log" aria-label="${look.log === "script" ? "Script log" : "Debug log"}"></div>`;
  }
  return `<div class="title">${seg("log", LOGS, look.log)}${look.log !== "events" && b.online ? `<button type="button" class="btn" data-do="copy-log" aria-label="Copy the log">${icon("copy")}<span>Copy</span></button>` : ""}</div>${body}`;
}
export const copyLog = () => copy($log()?.textContent ?? "");
const $log = () => document.getElementById("log");

/** Lines a log keeps on the page. */
const LOG_LINES = 2000;
/** The stream being read: which bot's which log, where it is, and how to stop it. */
let reads = null;
function followLog(b) {
  const key = b && `${b.id} ${look.log}`;
  if (reads && reads.key !== key) { reads.stop.abort(); reads = null; }
  if (!b || reads) return;
  const box = $log();
  if (!box) return;
  // A box that was left and opened again goes on from its last line.
  const mine = reads = { key, stop: new AbortController() };
  readLog(b.id, look.log, box, mine).catch(() => {}).finally(() => {
    // It ended: the bot relogged, Army restarted it, or the connection dropped. Again in 2 s.
    setTimeout(() => { if (reads === mine) { reads = null; changed(); } }, 2000);
  });
}
async function readLog(id, kind, box, mine) {
  const since = box.next ?? 0;
  const r = await fetch(botPath(id, `/log/stream?type=${kind}&since=${since}`), { headers: headers(), cache: "no-store", signal: mine.stop.signal });
  if (!r.ok || !r.body) throw new Error(`HTTP ${r.status}`);
  if (!box.childElementCount) patch(box, `<p class="quiet">Nothing logged yet.</p>`);
  await readEvents(r, "lines", data => {
    const { lines, next } = JSON.parse(data);
    const atEnd = box.scrollHeight - box.scrollTop - box.clientHeight < 24;
    if (since === 0 && !box.next) box.replaceChildren();
    box.next = next;
    box.append(...lines.slice(-LOG_LINES).map(l => {
      const line = document.createElement("p"), time = document.createElement("time");
      time.textContent = exact(l.time);
      line.append(time, ` ${l.text}\n`);
      return line;
    }));
    while (box.childElementCount > LOG_LINES) box.firstElementChild.remove();
    if (atEnd) box.scrollTop = box.scrollHeight;
  });
}
