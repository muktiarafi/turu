// Launch: saved groups and accounts from this host's accounts.json (never passwords), with who is
// already online, and one-tap Launch or Launch group. Also shares saved groups with the roster's
// quick-select menu.

import { app, get, note, postHost } from "./api.js";
import { ask, esc, icon, plural } from "./ui.js";

const READ_EVERY_MS = 15000;
const MODE_LABEL = { tab: "In a tab", window: "In its own window", headless: "Headless in a tab" };

let data = null;
let reading = false;
let failed = "";
let readAt = 0;
let filter = "";
/** What's launching right now: key ("group:<name>" | "user:<username>") -> true. */
const launching = new Set();
/** Last result per row key: { text, bad, until }. */
const notes = new Map();
let changed = () => {};

export const wire = f => { changed = f; };
export const savedGroups = () => data?.groups ?? [];
export const savedAccounts = () => data?.accounts ?? [];
export const setFilter = value => { filter = value; changed(); };

let pageOpen = false;
/** Called by app.js when Launch becomes active or inactive: reads once on entry, never polls while away. */
export function syncLaunch(active) {
  const entered = active && !pageOpen;
  pageOpen = active;
  if (!active) return;
  if (entered) failed = "";
  if (app.state?.capabilities?.canLaunchAccounts && (entered || (!data && !failed))) keepAccounts(entered);
}

/** Reads saved accounts once (on Launch entry or when opening Quick Select). */
export function keepAccounts(force = false) {
  if (!app.state || reading || !app.state.capabilities?.canLaunchAccounts) return;
  if (!force && (failed || (data && performance.now() - readAt < READ_EVERY_MS))) return;
  reading = true;
  if (force) failed = "";
  get("/api/host/accounts").then(
    read => { data = read; failed = ""; readAt = performance.now(); },
    e => { failed = e.message; },
  ).finally(() => { reading = false; changed(); });
}

function sayRow(key, html, bad = false) {
  notes.set(key, { html, bad, until: performance.now() + (bad ? 15000 : 8000) });
  changed();
}
function rowNote(key) {
  const n = notes.get(key);
  if (!n) return "";
  if (performance.now() > n.until) { notes.delete(key); return ""; }
  return `<p class="said${n.bad ? " bad" : ""}" role="status">${n.html}</p>`;
}

export async function launchAccount(username, label) {
  const key = `user:${username.toLowerCase()}`;
  if (launching.has(key)) return;
  launching.add(key);
  notes.delete(key);
  changed();
  try {
    const reply = await postHost("/api/host/accounts/launch", { username });
    if (reply.failed?.length) {
      note(`Launch: ${reply.failed[0].error}`, label, "err");
      sayRow(key, esc(reply.failed[0].error), true);
    } else if (reply.skipped?.length) {
      note("Launch: already running", label, "cmd");
      sayRow(key, "Already running.");
    } else {
      note("Launch: done", label, "cmd");
      sayRow(key, "Launched.");
    }
    keepAccounts(true);
  } catch (e) {
    note(`Launch: ${e.message}`, label, "err");
    sayRow(key, esc(e.message), true);
  } finally {
    launching.delete(key);
    changed();
  }
}

export async function launchGroup(groupName) {
  const group = (data?.groups ?? []).find(g => g.name === groupName);
  if (!group) return;
  const offline = Math.max(0, group.totalCount - group.onlineCount);
  const count = offline || group.totalCount;
  // ask() writes `title` with textContent and `body` as HTML.
  if (!await ask(`Launch group ${group.name}?`, `Launch ${plural(count, "account")} in ${esc(group.name)}.`, "Launch group")) return;
  const key = `group:${group.name.toLowerCase()}`;
  if (launching.has(key)) return;
  launching.add(key);
  notes.delete(key);
  changed();
  try {
    const reply = await postHost("/api/host/accounts/launch", { group: group.name });
    const parts = [];
    const htmlParts = [];
    if (reply.launched?.length) { const t = `Launched ${reply.launched.length}`; parts.push(t); htmlParts.push(t); }
    if (reply.skipped?.length) { const t = `${reply.skipped.length} already online`; parts.push(t); htmlParts.push(t); }
    if (reply.failed?.length) {
      parts.push(`${plural(reply.failed.length, "account")} failed`);
      htmlParts.push(`${reply.failed.length} failed: ${reply.failed.map(f => `<span class="priv">${esc(f.username)}</span> (${esc(f.error)})`).join(", ")}`);
    }
    const bad = !!reply.failed?.length && !reply.launched?.length;
    note(`Launch group ${group.name}: ${parts.join(" · ") || "Done."}`, "", bad ? "err" : "cmd");
    sayRow(key, htmlParts.join(" · ") || "Done.", bad);
    keepAccounts(true);
  } catch (e) {
    note(`Launch group ${group.name}: ${e.message}`, "", "err");
    sayRow(key, esc(e.message), true);
  } finally {
    launching.delete(key);
    changed();
  }
}

const dot = (kind, text) => `<span class="state ${kind}"><i class="dot"></i><span>${esc(text)}</span></span>`;

export function launchPage() {
  if (!app.state) return `<div class="sheet waiting" role="status" aria-label="Loading saved accounts">${"<div class=\"row\"><i></i><i></i><i></i></div>".repeat(4)}</div>`;
  if (!app.state.capabilities?.canLaunchAccounts || (data && !data.available)) {
    return `<section class="sheet empty"><h2>Saved accounts aren't available here</h2><p>This host doesn't launch saved accounts (for example, a headless server without a keychain). Start accounts on the machine itself, or open Monitor &amp; Control from a desktop Turu.</p></section>`;
  }
  if (!data) {
    if (failed) return `<section class="sheet empty"><h2>Couldn't read saved accounts</h2><p>${esc(failed)}</p><button type="button" class="btn" data-launch="again">Try again</button></section>`;
    return `<div class="sheet waiting" role="status" aria-label="Reading saved accounts">${"<div class=\"row\"><i></i><i></i><i></i></div>".repeat(4)}</div>`;
  }
  const accounts = data.accounts ?? [], groups = data.groups ?? [];
  if (!accounts.length) {
    return `<section class="sheet empty"><h2>No saved accounts yet</h2><p>Add accounts and groups in Turu: Army › Accounts. Passwords stay in your system keychain and are never sent to the browser.</p></section>`;
  }
  const allow = !!app.state.allowControl;
  const setup = [
    data.server && `Server: ${esc(data.server)}`,
    esc(MODE_LABEL[data.mode] ?? data.mode ?? ""),
    data.script && `Script: ${esc(data.script)}${data.autoStart ? " (auto-start)" : ""}`,
  ].filter(Boolean).join(" · ");
  const readOnlyNote = allow ? "" : `<p class="aside">Control is off. Turn on Allow Control in Turu: Options › Application › Monitor &amp; Control to launch accounts.</p>`;

  const groupRows = groups.map(g => {
    const key = `group:${g.name.toLowerCase()}`;
    const offline = Math.max(0, g.totalCount - g.onlineCount);
    const busy = launching.has(key);
    const members = g.accounts.map(u => `<span class="priv">${esc(u)}</span>`).join(", ");
    const act = !allow ? "" : offline === 0
      ? dot("ok", "All online")
      : `<button type="button" class="btn pri" data-launch-group="${esc(g.name)}"${busy ? ' aria-busy="true"' : ""}>${icon("launch")}<span>Launch group (${offline})</span></button>`;
    return `<li data-key="${esc(key)}"><div class="launch-main"><div><b>${esc(g.name)}</b><small>${g.onlineCount} of ${plural(g.totalCount, "account")} online${members ? ` · ${members}` : ""}</small></div></div><div class="acts">${act}</div>${rowNote(key)}</li>`;
  }).join("");

  const q = filter.trim().toLowerCase();
  const shown = accounts.filter(a => !q || `${a.label} ${a.username} ${a.tags.join(" ")} ${a.groups.join(" ")}`.toLowerCase().includes(q));
  const accountRows = shown.map(a => {
    const key = `user:${a.username.toLowerCase()}`;
    const busy = launching.has(key);
    const meta = [
      a.displayName && a.displayName !== a.username && `<span class="priv">${esc(a.username)}</span>`,
      ...a.groups.map(g => esc(g)),
      ...a.tags.map(t => esc(t)),
    ].filter(Boolean).join(" · ");
    const act = !a.online && allow
      ? `<button type="button" class="btn" data-launch-user="${esc(a.username)}" data-launch-label="${esc(a.label)}"${busy ? ' aria-busy="true"' : ""}>${icon("launch")}<span>Launch</span></button>`
      : "";
    return `<li data-key="${esc(key)}"><div class="launch-main"><span class="launch-state">${dot(a.online ? "ok" : "off", a.online ? "Online" : "Offline")}</span><div><b class="priv">${esc(a.label)}</b>${meta ? `<small>${meta}</small>` : ""}</div></div>${act ? `<div class="acts">${act}</div>` : ""}${rowNote(key)}</li>`;
  }).join("");

  return `<h2 class="sr">Launch</h2>
    ${readOnlyNote}
    ${setup ? `<p class="quiet launch-meta">${setup} · Passwords stay in your system keychain.</p>` : ""}
    ${groups.length ? `<section class="sheet panel" data-key="launch-groups"><h2>Groups</h2><ul class="fleet-list">${groupRows}</ul></section>` : ""}
    <section class="sheet panel" data-key="launch-accounts">
      <div class="title"><h2>Accounts <small>${accounts.filter(a => a.online).length} of ${accounts.length} online</small></h2>
      ${accounts.length > 6 ? `<label class="search compact"><svg class="i" aria-hidden="true"><use href="#i-search"/></svg><span class="sr">Filter accounts</span><input type="search" data-launch-filter placeholder="Filter accounts" value="${esc(filter)}" autocomplete="off" spellcheck="false"></label>` : ""}</div>
      ${shown.length ? `<ul class="fleet-list">${accountRows}</ul>` : `<p class="quiet">No saved account matches “${esc(filter.trim())}”.</p>`}
    </section>`;
}
