// Per-bot Scheduler playlist inside a bot's Scripts section: view, queue scripts via the shared
// Search Scripts picker, reorder, rename, clear, start and stop.

import { botPath, get, note, post } from "./api.js";
import { byId, can, nameOf, readOnly } from "./model.js";
import { openScriptPicker } from "./picker.js";
import { ask, clock, esc, icon, plural, who } from "./ui.js";

const POLL_MS = 2500;

let of = null;
let data = null;
let req = 0;
let readingFor = null;
let readingReq = 0;
let failed = "";
let sending = "";
let said = null;
let timer = null;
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

export function sync(b) {
  if (!b || !b.online || !can(b, "scheduler")) {
    req++;
    clearInterval(timer);
    timer = null;
    of = null;
    data = null;
    readingFor = null;
    readingReq = 0;
    failed = "";
    said = null;
    return;
  }
  if (of !== b.id) {
    req++;
    of = b.id;
    data = null;
    readingFor = null;
    readingReq = 0;
    failed = "";
    said = null;
    read(b, true);
  } else if (!data && !(readingFor === b.id && readingReq === req) && !failed) {
    read(b);
  }
  if (!timer) {
    timer = setInterval(() => {
      const live = of ? byId(of) : null;
      if (live && live.online && !sending && !(readingFor === live.id && readingReq === req) && !failed && (data?.running || live.snapshot?.script.scheduler)) read(live);
    }, POLL_MS);
  }
}

export function read(b, force = false) {
  if (!b?.online) return;
  const id = b.id;
  if (!force && readingFor === id && readingReq === req) return;
  const mine = ++req;
  readingFor = id;
  readingReq = mine;
  failed = "";
  get(botPath(id, "/scheduler")).then(
    reply => { if (mine === req && of === id) { data = reply; failed = ""; } },
    e => { if (mine === req && of === id) failed = e.message; },
  ).finally(() => {
    if (readingReq === mine) { readingFor = null; readingReq = 0; }
    if (mine === req) changed();
  });
}

export async function action(b, key, route) {
  if (!b || sending) return;
  const id = b.id;
  if (key === "clear") {
    const n = data?.entries?.length ?? 0;
    if (!await ask("Clear playlist?", `Remove all ${plural(n, "script")} from ${who(nameOf(b))}'s playlist?`, "Clear playlist", true)) return;
  }
  if (key === "stop") {
    if (!await ask("Stop playlist?", `Stop the running playlist and script on ${who(nameOf(b))}?`, "Stop playlist", true)) return;
  }
  req++;
  sending = key;
  said = null;
  changed();
  try {
    const reply = await post(id, route);
    req++;
    if (of === id) { data = reply; failed = ""; }
    note(`POST ${route} done`, nameOf(b));
  } catch (e) {
    note(`POST ${route} failed: ${e.message}`, nameOf(b), "err");
    if (of === id) say(e.message, true);
  } finally {
    sending = "";
    changed();
  }
}

export function addScript(b) {
  if (!b) return;
  const id = b.id;
  openScriptPicker({
    section: "scripts",
    forLabel: `to add to ${who(nameOf(b))}'s playlist`,
    actionLabel: "Add to playlist",
    botId: id,
    onPick: async script => {
      req++;
      const reply = await post(id, `/scheduler/add?path=${encodeURIComponent(script.path)}&download=1`);
      req++;
      note(`Added ${script.path} to playlist`, nameOf(b));
      if (of === id) {
        data = reply;
        failed = "";
        say(`Added ${script.name || script.path.split("/").pop()}.`);
      }
      changed();
    },
  });
}

const dot = (kind, text) => `<span class="state ${kind}"><i class="dot"></i><span>${esc(text)}</span></span>`;
const STATUS_KIND = {
  Queued: "off", Running: "ok", Completed: "ok", Stopped: "warn",
  Failed: "bad", "File Not Found": "bad", Disconnected: "bad",
};

export function playlistHtml(b) {
  if (!b.online) return `<p class="quiet">Playlist is only available while the bot is online.</p>`;
  if (!can(b, "scheduler")) return `<p class="quiet">This bot is running an older version of Turu that doesn't support remote playlists.</p>`;
  if (of !== b.id || !data) {
    if (of === b.id && failed) return `<p class="bad" role="alert">Couldn't load playlist: ${esc(failed)}</p><button type="button" class="btn" data-sched="again">Try again</button>`;
    return `<div class="waiting" role="status" aria-label="Loading playlist">${"<p><i></i><i></i></p>".repeat(3)}</div>`;
  }
  const why = readOnly(b);
  const allow = !why;
  const entries = data.entries ?? [];
  const running = !!data.running;

  const acts = allow ? `<div class="acts">
    ${running
      ? `<button type="button" class="btn dan" data-sched-cmd="stop" data-sched-route="/scheduler/stop"${sending === "stop" ? ' aria-busy="true"' : ""}>${icon("stop")}<span>Stop playlist</span></button>`
      : `<button type="button" class="btn${entries.length ? " pri" : ""}" data-sched-cmd="start" data-sched-route="/scheduler/start"${!entries.length || sending ? " disabled" : ""}${sending === "start" ? ' aria-busy="true"' : ""}>${icon("play")}<span>Start playlist</span></button>
         <button type="button" class="btn${entries.length ? "" : " pri"}" data-sched="add"${sending ? " disabled" : ""}>${icon("plus")}<span>Add script</span></button>
         ${entries.length ? `<button type="button" class="btn dan" data-sched-cmd="clear" data-sched-route="/scheduler/clear"${sending === "clear" ? ' aria-busy="true"' : ""}>${icon("trash")}<span>Clear</span></button>` : ""}`}
  </div>` : `<p class="aside">${esc(why)}</p>`;

  const rows = entries.map((e, i) => {
    const kind = STATUS_KIND[e.status] ?? "off";
    const current = running && data.current === i;
    const dur = e.seconds != null ? clock(e.seconds) : "–";
    const rowActs = allow && !running ? `<div class="acts">
      <button type="button" class="btn sq quietly" data-sched-cmd="up:${esc(e.id)}" data-sched-route="/scheduler/move?id=${encodeURIComponent(e.id)}&by=-1" aria-label="Move ${esc(e.name)} up"${i === 0 || sending ? " disabled" : ""}>${icon("up")}</button>
      <button type="button" class="btn sq quietly" data-sched-cmd="dn:${esc(e.id)}" data-sched-route="/scheduler/move?id=${encodeURIComponent(e.id)}&by=1" aria-label="Move ${esc(e.name)} down"${i === entries.length - 1 || sending ? " disabled" : ""}>${icon("down")}</button>
      <button type="button" class="btn sq quietly" data-sched-cmd="rm:${esc(e.id)}" data-sched-route="/scheduler/remove?id=${encodeURIComponent(e.id)}" aria-label="Remove ${esc(e.name)}"${sending ? " disabled" : ""}>${icon("trash")}</button>
    </div>` : "";
    return `<li class="sched-row${current ? " current" : ""}" data-key="${esc(e.id)}">
      <span class="sched-num">${i + 1}</span>
      <div class="sched-name"><b title="${esc(e.path)}">${esc(e.name)}</b><small>${esc(dur)}</small></div>
      <div class="sched-state">${dot(kind, e.status)}</div>
      ${rowActs}
    </li>`;
  }).join("");

  return `<p class="quiet">${esc(data.summary || plural(entries.length, "script"))}</p>
    ${acts}
    ${saidHtml()}
    ${entries.length ? `<ol class="sched-list">${rows}</ol>` : `<p class="quiet">The playlist is empty. Add scripts from Search Scripts to run them one after another.</p>`}`;
}
