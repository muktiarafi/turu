// Notifications: what to be told about on this device, and telling it. They come from the open
// page, from the states it gets anyway: nothing more is asked of Turu, and a closed page tells
// nothing. `news.js` decides what's new.

import { app, commanded, note } from "./api.js";
import { machineTrouble } from "./machines.js";
import { answersLate, bots, isMuted, nameOf } from "./model.js";
import { DROPS, KINDS, compose, prefOf, setPref, support, tidyPrefs, wanted, watcher } from "./news.js";
import { $, esc, icon, patch, store, toast } from "./ui.js";

const PREFS = "turu-monitor-notify";
/** What someone does from this page is no news to them, nor what comes of it this long after. */
const OWN_DOING_MS = 30000;

const read = () => { try { return JSON.parse(store.get(PREFS) ?? "{}"); } catch { return {}; } };
let prefs = tidyPrefs(read());
function save() { store.set(PREFS, JSON.stringify(prefs)); changed(); }
// Another page of this browser changed them.
window.addEventListener("storage", e => { if (e.key === PREFS) { prefs = tidyPrefs(read()); changed(); } });

let changed = () => {}, open = () => {};
/** `go` opens a bot's log by its id, or with null the machines. */
export function wire(render, go) {
  changed = render;
  open = go;
  navigator.serviceWorker?.addEventListener("message", e => { const bot = e.data?.bot; if (bot === null || typeof bot === "string") open(bot); });
  if (telling()) worker().catch(() => {});
}

const hidden = () => document.body.classList.contains("streamer");
const here = () => support({
  secure: isSecureContext, api: "Notification" in window, permission: window.Notification?.permission, port: location.port,
  apple: /iP(hone|ad|od)/.test(navigator.userAgent) || (/Macintosh/.test(navigator.userAgent) && navigator.maxTouchPoints > 1),
  standalone: navigator.standalone === true || matchMedia("(display-mode: standalone)").matches,
});
/** They're on, and the browser still lets them through. */
export const telling = () => prefs.on && here().can && Notification.permission === "granted";

// Telling ----------------------------------------------------------------------------------------

/** Phones show a notification only through a service worker. It does nothing else: the page never comes from it. */
async function worker() {
  if (!navigator.serviceWorker) return null;
  const there = await navigator.serviceWorker.getRegistration();
  if (there?.active) return there;
  await navigator.serviceWorker.register("/sw.js");
  return navigator.serviceWorker.ready;
}
/** Those shown without the service worker, which can't list them. */
const loose = new Set();
/** Shows one; a click opens the log of `bot` (an id), the machines (null) or just the page (false). */
async function show({ title, body, tag }, bot) {
  const options = { body, tag, icon: "/assets/icon-192.png", data: { bot, url: bot === false ? "/" : bot == null ? "/#/machines" : `/#/bot/${encodeURIComponent(bot)}/log` } };
  // Phones refuse the other way, so it's waited for, also while it starts for the first time.
  const registered = await worker().catch(() => null);
  if (registered) { await registered.showNotification(title, options); return; }
  const shown = new Notification(title, options);
  shown.onclick = () => { window.focus(); if (bot !== false) open(bot); shown.close(); };
  shown.onclose = () => loose.delete(shown);
  loose.add(shown);
}

const watch = watcher();
/** Looks for news, also while they're off: what happened then isn't told later. Every second, since a game that froze sends no new state. */
export function tell() {
  const { state } = app;
  if (!state || app.link !== "live") return;
  const at = performance.now();
  for (const { bot, items } of watch.scan(state, at, { machines: machineTrouble(), late: answersLate })) {
    if (!telling()) continue;
    const name = bot && nameOf(bot), own = bot && at - (commanded.get(bot.id) ?? -Infinity) < OWN_DOING_MS;
    const left = items.filter(i => wanted(prefs, name, i)
      && !(own && ["scriptStopped", "logout", "relogin", "connectionLost"].includes(i.event))
      && !(i.kind === "gains" && isMuted(bot)));
    if (left.length) show(compose(name, left, hidden()), bot?.id ?? null).catch(e => note(`A notification couldn't be shown: ${e.message}`, "", "err"));
  }
}
/** In streamer mode the ones on the screen go: they have names. */
export async function hide() {
  for (const shown of loose) shown.close();
  loose.clear();
  const registered = await navigator.serviceWorker?.getRegistration().catch(() => null);
  for (const shown of await registered?.getNotifications?.() ?? []) shown.close();
}

// The panel --------------------------------------------------------------------------------------

/** Where the switch is while the browser asks, and what came of a test. */
let asking = false, said = "";

const toggle = (id, label, about, on, data, more = "") => `<div class="opt" data-key="${esc(id)}"><label for="${esc(id)}">${label}${about ? `<small>${about}</small>` : ""}</label><input type="checkbox" class="switch" id="${esc(id)}" ${data}${on ? " checked" : ""}${more}></div>`;
const drops = (id, label, is, data) => `<div class="opt" data-key="${esc(id)}"><label for="${esc(id)}">${label}</label><select id="${esc(id)}" ${data}>${DROPS.map(([v, text]) => `<option value="${v}"${v === is ? " selected" : ""}>${text}</option>`).join("")}</select></div>`;
/** The choices of all bots, or of one called `name`. */
const choices = (tell, name) => KINDS.filter(([kind]) => name == null || kind !== "machine").map(([kind, label, about], i) => {
  const id = name == null ? `tell-${kind}` : `tell-${kind}-${encodeURIComponent(name)}`, data = `data-notify="${kind}"${name == null ? "" : ` data-who="${esc(name)}"`}`;
  return kind === "drops" ? drops(id, label, tell[kind], data) : toggle(id, label, name == null ? about : "", tell[kind], data);
}).join("");

function botsHtml() {
  // By name: two entries of one character are one to be told about. Those with a choice stay when they're gone.
  const names = new Map(Object.values(prefs.bots).map(p => [p.name.toLowerCase(), p.name]));
  for (const b of bots()) if (b.snapshot?.name) names.set(nameOf(b).toLowerCase(), nameOf(b));
  if (!names.size) return `<p class="quiet">Bots appear here once they log into the game.</p>`;
  return [...names.values()].sort((a, b) => a.localeCompare(b)).map(name => {
    const pref = prefOf(prefs, name), is = pref?.muted ? "none" : pref?.own ? "own" : "same", id = `who-${encodeURIComponent(name)}`;
    const options = [["same", "Use default"], ["own", "Custom"], ["none", "Muted"]];
    return `<div class="opt" data-key="${esc(id)}"><label for="${esc(id)}" class="priv">${esc(name)}</label><select id="${esc(id)}" data-notify="bot" data-who="${esc(name)}">${options.map(([v, text]) => `<option value="${v}"${v === is ? " selected" : ""}>${text}</option>`).join("")}</select></div>
      ${is === "own" ? `<div class="own" data-key="own ${esc(name)}" role="group" aria-label="What to tell for this bot">${choices(pref.own, name)}</div>` : ""}`;
  }).join("");
}
const usesList = () => prefs.tell.drops === "list" || Object.values(prefs.bots).some(p => p.own?.drops === "list");

export function panelHtml() {
  const { can, why, command } = here(), on = telling();
  if (!can) return `<p class="aside">${esc(why)}${command ? ` <code>${esc(command)}</code>.` : ""}</p>`;
  const first = toggle("notifyOn", "Enable on this device", "", on || asking, 'data-notify="on"', asking ? ' aria-busy="true"' : "");
  if (!on) return `${first}<p class="said" role="status">${asking ? "Waiting for browser notification permission…" : esc(said)}</p>`;
  return `${first}<div class="acts"><button type="button" class="btn" data-do="notify-test">${icon("bell")}<span>Send test</span></button><p class="said" role="status">${esc(said)}</p></div>
    <h3>Notify me when</h3>${choices(prefs.tell)}
    ${usesList() ? `<label class="watch" data-key="items">Items to watch for<input type="text" data-notify="items" class="text" value="${esc(prefs.items)}" placeholder="Void Aura, Nulgath Larvae" autocomplete="off" autocapitalize="none" spellcheck="false"><small>Comma-separated keywords (partial item names work).</small></label>` : ""}
    <h3>Bots</h3>${botsHtml()}`;
}
export function draw() {
  const on = telling(), bell = $("#notify");
  bell.setAttribute("aria-label", `Notifications, ${on ? "on" : "off"}`);
  patch(bell, icon(on ? "bell" : "belloff"));
  if ($("#notifyDialog").open) patch($("#notifyBody"), panelHtml());
}
export function openPanel() {
  said = "";
  patch($("#notifyBody"), panelHtml());
  $("#notifyDialog").showModal();
}

async function turnOn() {
  said = "";
  // Asked only from the switch: a page that asks by itself is refused for good.
  if (Notification.permission !== "granted") {
    asking = true;
    changed();
    const answer = await Notification.requestPermission().catch(() => "default");
    asking = false;
    if (answer !== "granted") { said = answer === "default" ? "Notification permission was dismissed. Toggle it on again to re-prompt." : ""; changed(); return; }
  }
  prefs.on = true;
  save();
  await worker().catch(e => note(`Notifications: the service worker didn't start: ${e.message}`, "", "err"));
}
export async function test() {
  said = "";
  try {
    await show({ title: "Turu", body: "Notifications are working on this device.", tag: `test ${Date.now()}` }, false);
    said = "Test notification sent. If you don't see it, check your OS notification settings and Do Not Disturb / Focus mode.";
  } catch (e) { said = `Couldn't send notification: ${e.message}`; }
  changed();
}
/** A switch, a choice or the list changed. */
export function edit(field) {
  const { notify: what, who } = field.dataset;
  if (what === "on") {
    if (asking) return;
    if (field.checked) { turnOn(); return; }
    said = "";
    prefs.on = false;
  } else if (what === "items") prefs.items = field.value;
  else if (what === "bot") setPref(prefs, who, field.value === "none" ? { muted: true } : { muted: false, own: field.value === "own" ? prefOf(prefs, who)?.own ?? { ...prefs.tell } : null });
  else {
    const to = who == null ? prefs.tell : prefOf(prefs, who)?.own;
    if (to) to[what] = what === "drops" ? field.value : field.checked;
  }
  save();
}

// A bot's own bell, in its header ------------------------------------------------------------------

export const isQuiet = b => !!prefOf(prefs, nameOf(b))?.muted;
/** Mutes a bot, or goes back to what it was told of before. */
export function quiet(b) {
  const mute = !isQuiet(b);
  setPref(prefs, nameOf(b), { muted: mute });
  save();
  toast(mute ? "Notifications muted." : "Notifications unmuted.", { name: nameOf(b) });
}
export const bellHtml = b => telling() && b.snapshot?.name ? `<button type="button" class="btn sq" data-key="bell" data-do="quiet-bot" aria-pressed="${isQuiet(b)}" aria-label="Mute this bot's notifications" title="${isQuiet(b) ? "Muted" : "Mute this bot's notifications"}">${icon(isQuiet(b) ? "belloff" : "bell")}</button>` : "";
