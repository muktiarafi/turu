// The page: where it is (the address), what it draws, and what each click does.
//
//   #/                   the bots
//   #/machines           the machines
//   #/bot/<id>/<section> a bot, beside the bots on a wide screen
//   #key=<key>           a link from Turu: the key is kept on this device and taken off the address

import { app, journal, onChange, setKey, stream } from "./api.js";
import * as bot from "./bot.js";
import { clearJob, each, job, retry, run, runMany, say, wire as wireCommands } from "./commands.js";
import * as chat from "./chat.js";
import * as control from "./control.js";
import { VIEWS, bulkCommand, bulkHtml, bulkMoreHtml, chosen, fleet, listHtml, needs, needsHtml, pickGroup, sortBy, summary } from "./fleet.js";
import { keepHours, machineTrouble, machinesPage, wire as wireMachines } from "./machines.js";
import { AUTO, AUTO_STOP, FORGET, HOUSE, LOAD, LOGIN, LOGOUT, PAUSE, RELOGIN, RESUME, START, STOP, bots, byId, mute, nameOf, roomless } from "./model.js";
import * as notify from "./notify.js";
import * as options from "./options.js";
import { drawPicker, moved, openPicker, wire as wirePicker } from "./picker.js";
import { $, ask, clock, copy, esc, exact, fill, icon, patch, plural, store, who } from "./ui.js";
import * as vault from "./vault.js";

const VIEW = "turu-monitor-view", SECTION = "turu-monitor-section", STREAMER = "turu-monitor-streamer";

// The address ----------------------------------------------------------------------------------

/** Where the page is: { page: "bots" | "machines" | "bot", id, section }. */
let place = { page: "bots" };
/** How far down the bots were when they were left. */
let listAt = 0;
const decode = text => { try { return decodeURIComponent(text); } catch { return text; } };
function readPlace() {
  const linked = location.hash.match(/^#key=([^&/]+)/);
  if (linked) {
    setKey(decode(linked[1]));
    history.replaceState(null, "", location.pathname + location.search);
  }
  const [, page, id, section] = location.hash.split("/");
  if (page === "bot" && id) place = { page: "bot", id: decode(id), section: bot.isSection(section) ? section : "overview" };
  else place = { page: page === "machines" ? "machines" : "bots" };
}
const address = p => p.page === "bot" ? `#/bot/${encodeURIComponent(p.id)}/${p.section}` : p.page === "machines" ? "#/machines" : "#/";
/** Goes there. Opening a bot adds to the history, so a phone's Back closes it; moving between bots and sections doesn't. */
async function go(to) {
  const leaves = place.page === "bot" && place.section === "scripts" && (to.page !== "bot" || to.id !== place.id || to.section !== "scripts");
  if (leaves && options.unsaved()) {
    if (!await ask("Leave without saving?", "The Script Options you changed aren't saved.", "Leave", true)) return;
    options.discard();
  }
  const within = place.page === "bot" && to.page === "bot";
  const from = place;
  if (from.page === "bot" && to.page === "bots" && history.state?.opened) history.back();
  else history[within ? "replaceState" : "pushState"](within ? history.state : { opened: to.page === "bot" && from.page === "bots" }, "", address(to));
  arrive(to, from);
}
function arrive(to, from) {
  if (from.page === "bots") listAt = $("#fleet").scrollTop;
  place = to;
  if (to.page === "bot") store.set(SECTION, to.section);
  render();
  if (to.page === "bot" && (from.page !== "bot" || from.id !== to.id)) {
    $("#botBody").scrollTop = 0;
    if (from.page !== "bot") $("#botBody").focus({ preventScroll: true });
  } else if (from.page === "bot" && to.page !== "bot") {
    const opener = [...document.querySelectorAll("#list [data-open]")].find(b => b.dataset.open === from.id);
    (opener ?? $("#fleet")).focus({ preventScroll: true });
  }
  // Beside an open bot the list stays where it is; another page starts at its top.
  if (to.page !== from.page && to.page !== "bot") $("#fleet").scrollTop = to.page === "bots" && from.page === "bot" ? Math.max(listAt, $("#fleet").scrollTop) : 0;
}
const open = (id, section) => go({ page: "bot", id, section: section ?? (place.page === "bot" ? place.section : store.get(SECTION) ?? "overview") });
const closeBot = () => go({ page: "bots" });
window.addEventListener("popstate", () => { moved(); const from = place; readPlace(); if (address(place) !== address(from)) arrive(place, from); });

// Drawing --------------------------------------------------------------------------------------

const TITLE = document.title;
function render() {
  const { state, link } = app;
  const list = state ? needs() : [], machines = state ? machineTrouble() : [], trouble = list.length + machines.length;
  const locked = link === "key";
  document.title = trouble ? `(${trouble}) ${TITLE}` : TITLE;

  // The bar and, on a phone, the fleet's places along the bottom.
  const places = [["bots", "Bots", "list", state ? String(bots().length) : "", false], ["machines", "Machines", "machine", machines.length ? String(machines.length) : "", true]];
  const here = place.page === "machines" ? "machines" : "bots";
  const placesHtml = places.map(([id, label, i, count, bad]) => `<a href="${id === "bots" ? "#/" : "#/machines"}" data-go="${id}"${id === here ? ' aria-current="page"' : ""}>${icon(i)}<span>${label}</span>${count ? `<em${bad ? ' class="bad"' : ""}>${count}</em>` : ""}</a>`).join("");
  patch($("#places"), placesHtml);
  patch($("#placesLow"), placesHtml);
  $("#placeName").textContent = here === "bots" ? "Bots" : "Machines";
  patch($("#placeSum"), state ? summary() : "");
  // The age moves every second: not something to read out each time.
  const age = state ? `<span aria-hidden="true">, figures ${clock((performance.now() - app.heard) / 1000)} old</span>` : "";
  patch($("#live"), { live: "", connecting: "Connecting", lost: `Reconnecting${age}`, key: "Key needed" }[link]);
  patch($("#update"), state?.update ? `<a class="chip" href="${esc(/^https:/.test(state.update.url) ? state.update.url : "#/")}" target="_blank" rel="noopener">Update to ${esc(state.update.version)}</a>` : "");
  $("#about").textContent = state ? `Turu ${state.version}, up ${clock(state.uptimeSeconds)}` : "";
  document.body.classList.toggle("old", !!state && link !== "live");

  patch($("#notice"), locked ? `<section class="sheet empty"><h2>${app.key ? "That key isn't right" : "This device needs the monitor key"}</h2><p>${app.key ? "It's wrong, or Turu made a new one." : "Turu gives its key to the devices you choose."} Copy it in Turu: Options › Application › Monitor &amp; Control, Copy Link or Copy Key.</p><form id="keyForm" class="fields"><label>Monitor key<input type="password" name="key" data-keep autocomplete="off" required></label><button class="btn pri">Use this key</button></form></section>` : "");

  const bare = locked && !state, onBot = place.page === "bot" && !bare, onMachines = place.page === "machines" && !bare;
  for (const [id, hidden] of [["needs", bare || onMachines], ["tools", bare || onMachines || !bots().length], ["list", bare || onMachines], ["machines", !onMachines], ["bot", !onBot]]) $(`#${id}`).hidden = hidden;
  const stage = $("#stage");
  stage.dataset.page = onBot ? "bot" : here;
  document.body.dataset.page = stage.dataset.page;
  if (onMachines) patch($("#machines"), machinesPage(machines));
  else if (!bare) {
    patch($("#needs"), needsHtml(list, machines));
    patch($("#views"), VIEWS.map(([id, label]) => `<button type="button" data-view="${id}" aria-pressed="${id === fleet.view}">${label}</button>`).join(""));
    patch($("#list"), listHtml(onBot ? place.id : null));
  }

  if (onBot && state) {
    const b = byId(place.id);
    // Its machine may not have the section the last bot had.
    const section = bot.sectionsOf(b).some(s => s[0] === place.section) ? place.section : "overview";
    stage.dataset.section = section;
    patch($("#botHead"), bot.headHtml(b));
    patch($("#botRun"), bot.runHtml(b));
    patch($("#botIndex"), b ? bot.indexHtml(b, section) : "");
    $("#botBody").setAttribute("aria-labelledby", `tab-${section}`);
    patch($("#botBody"), bot.bodyHtml(b, section));
    bot.follow(b, section);
  } else {
    delete stage.dataset.section;
    bot.follow(null);
  }

  for (const id of fleet.picked) if (!byId(id)) fleet.picked.delete(id);
  const bulk = (fleet.picked.size > 0 || !!job) && !onMachines && !!state;
  $("#bulk").hidden = !bulk;
  document.body.classList.toggle("selecting", fleet.selecting || fleet.picked.size > 0);
  document.body.classList.toggle("bulking", bulk);
  $("#select").setAttribute("aria-pressed", fleet.selecting);
  $("#select").textContent = fleet.selecting ? "Done" : "Select";
  if (bulk) patch($("#bulk"), bulkHtml());
  const menu = $("#bulkMore");
  if (menu.matches(":popover-open")) { if (bulk && $("#bulkMoreButton")) patch(menu, bulkMoreHtml()); else menu.hidePopover(); }
  if (state) keepHours();
  notify.tell();
  notify.draw();
  drawPicker();
}

// Clicks ---------------------------------------------------------------------------------------

const COMMANDS = Object.fromEntries([START, RESUME, PAUSE, STOP, AUTO, AUTO_STOP, HOUSE, RELOGIN, LOGOUT, LOGIN, FORGET].map(c => [c.route, c]));

function setStreamer(on) {
  document.body.classList.toggle("streamer", on);
  $("#streamer").setAttribute("aria-pressed", on);
  patch($("#streamer"), icon(on ? "eyeoff" : "eye"));
  store.set(STREAMER, on ? "1" : null);
  if (on) notify.hide();
}
function showJournal() {
  patch($("#journal"), journal.length ? [...journal].reverse().map(([at, text, name]) => `<p><time>${exact(at)}</time> ${name ? `${who(name)} ` : ""}${esc(text)}</p>`).join("") : `<p class="quiet">Nothing sent yet.</p>`);
  $("#journalDialog").showModal();
}
function pickOne(id, on) {
  on ? fleet.picked.add(id) : fleet.picked.delete(id);
  render();
}
/** Opens Search Scripts for the open bot, or for a selection. */
async function pickScript(ids, many) {
  if (options.unsaved() && ids.includes(place.id)) {
    if (!await ask("Change the script without saving?", "The Script Options you changed aren't saved.", "Discard them", true)) return;
    options.discard();
  }
  openPicker(ids, many);
}
/** Several bots' Join map and Go to player: the dialog asks where, and is the question whether to. */
const FILL = {
  join: async (command, list, title, names) => {
    const to = await fill(title, names, `<label class="wide">Map<input type="text" name="map" class="priv" placeholder="battleon-1234" required pattern=".*\\S.*" maxlength="64" autocomplete="off" autocapitalize="none" spellcheck="false"></label><label class="pick">Cell<input type="text" name="cell" placeholder="Enter" maxlength="64" autocomplete="off" spellcheck="false"></label>`, "Join");
    if (!to) return;
    const query = new URLSearchParams({ map: to.map, ...(to.cell ? { cell: to.cell } : {}) });
    const missed = reply => reply.map != null && roomless(reply.map).toLowerCase() !== roomless(to.map).toLowerCase() ? `it ended up in ${roomless(reply.map)}` : "";
    each({ ...command, label: `Join ${roomless(to.map)}` }, list.map(b => ({ id: b.id, route: `${command.route}?${query}`, missed })));
  },
  goto: async (command, list, title, names) => {
    const to = await fill(title, `${names}. It works only while the player is on the same server.`, `<label class="wide">Player<input type="text" name="name" class="priv" required pattern=".*\\S.*" maxlength="64" autocomplete="off" autocapitalize="none" spellcheck="false"></label>`, "Go");
    if (to) each(command, list.map(b => ({ id: b.id, route: `${command.route}?name=${encodeURIComponent(to.name)}` })));
  },
  loadout: async (command, list) => {
    const to = await vault.chooseSet(list);
    if (!to) return;
    const query = new URLSearchParams({ name: to.name, ...(to.stop ? { stop: 1 } : {}) });
    each({ ...command, label: `Equip ${to.label}` }, to.ids.map(id => ({ id, route: `${command.route}?${query}`, missed: vault.notAll })));
  },
};
function bulk(id) {
  const command = bulkCommand(id), list = chosen(command);
  const menu = $("#bulkMore");
  // Closed first: the dialog gives focus back to the button that opened the menu.
  if (menu.matches(":popover-open")) { menu.hidePopover(); $("#bulkMoreButton")?.focus(); }
  if (!list.length) return;
  if (command === LOAD) pickScript(list.map(b => b.id), true);
  else if (command.asks) FILL[command.asks](command, list, `${command.label}: ${plural(list.length, "bot")}`, list.map(b => who(nameOf(b))).join(", "));
  else runMany(list, command);
}
/** The section whose own buttons (`data-act`) are on the page. */
const section = () => ({ vault, chat })[$("#stage").dataset.section] ?? control;
const DO = {
  "more-options": control.toggleMore,
  "close-bot": closeBot,
  picker: () => pickScript([place.id], false),
  "clear-filter": () => { $("#filter").value = fleet.filter = ""; render(); $("#filter").focus(); },
  "clear-picked": () => { fleet.picked.clear(); fleet.selecting = false; render(); },
  "clear-job": () => { clearJob(); fleet.picked.clear(); fleet.selecting = false; render(); },
  retry,
  "options-again": options.again,
  "options-discard": options.discard,
  "options-reset": options.toDefaults,
  "copy-log": bot.copyLog,
  "copy-journal": () => copy(journal.map(([at, text, name]) => `${new Date(at).toISOString()} ${name ? `${name}: ` : ""}${text}`).join("\n")),
  key: () => { $("#menu").hidePopover(); $("#keyInput").value = app.key; $("#keyDialog").returnValue = ""; $("#keyDialog").showModal(); },
  journal: () => { $("#menu").hidePopover(); showJournal(); },
  notify: notify.openPanel,
  "notify-close": () => $("#notifyDialog").close(),
  "notify-test": notify.test,
  "quiet-bot": () => { const b = byId(place.id); if (b) notify.quiet(b); },
};

document.addEventListener("click", e => {
  const t = e.target.closest("button, a[data-go], input, label, select");
  if (!t) {
    // A click anywhere on a row opens it, or picks it while selecting on a phone.
    const row = e.target.closest("[data-row]");
    if (!row || getSelection().toString()) return;
    if (fleet.selecting) pickOne(row.dataset.row, !fleet.picked.has(row.dataset.row));
    else open(row.dataset.row);
    return;
  }
  const d = t.dataset;
  if (t.getAttribute("aria-busy") === "true") return;
  if (d.go) { e.preventDefault(); go({ page: d.go }); }
  else if (d.open != null) {
    $("#switcher").hidePopover();
    if (fleet.selecting && t.closest("[data-row]")) pickOne(d.open, !fleet.picked.has(d.open));
    else open(d.open, d.section);
  }
  else if (d.tab) open(place.id, d.tab);
  else if (d.command) {
    const b = byId(d.id);
    if (b && COMMANDS[d.command]) run(b, COMMANDS[d.command]);
  }
  else if (d.bulk) bulk(d.bulk);
  else if (d.act || d.skill) {
    const b = byId(place.id);
    if (b?.snapshot) d.skill ? control.skill(b, Number(d.skill)) : section().pressed(b, d.act);
  }
  else if (d.vaultTab) vault.show(d.vaultTab);
  else if (d.again) section().again(d.again);
  else if (d.pickGroup != null) { pickGroup(d.pickGroup); render(); }
  else if (d.sort != null) { sortBy(+d.sort); render(); }
  else if (d.view) { fleet.view = d.view; fleet.sort = null; store.set(VIEW, d.view); render(); }
  else if (d.hours) { bot.look.hours = d.hours; render(); }
  else if (d.measure) { bot.look.measure = d.measure; render(); }
  else if (d.log) { bot.look.log = d.log; render(); }
  else if (d.mute) { const b = byId(place.id); if (b) { mute(b, d.mute === "on"); render(); } }
  else if (d.do) DO[d.do]?.();
});
$("#select").addEventListener("click", () => { fleet.selecting = !fleet.selecting; if (!fleet.selecting) fleet.picked.clear(); render(); });
$("#streamer").addEventListener("click", () => setStreamer(!document.body.classList.contains("streamer")));
$("#filter").addEventListener("input", e => { fleet.filter = e.target.value; render(); });
$("#switcher").addEventListener("beforetoggle", e => { if (e.newState === "open") patch($("#switcher"), bot.switcherHtml(place.id)); });
// Over the bar, at its button: a popover is placed in the window, not beside what opens it.
$("#bulkMore").addEventListener("beforetoggle", e => {
  if (e.newState !== "open") return;
  patch(e.target, bulkMoreHtml());
  const at = $("#bulkMoreButton").getBoundingClientRect();
  e.target.style.maxHeight = `${at.top - 16}px`;
  e.target.style.bottom = `${innerHeight - at.top + 8}px`;
  e.target.style.left = `${Math.max(8, Math.min(at.left, innerWidth - 268))}px`;
});
$("#fillCancel").addEventListener("click", () => $("#fillDialog").close());
document.addEventListener("change", e => {
  const d = e.target.dataset, b = place.page === "bot" ? byId(place.id) : null;
  if (d.form != null) control.edit(e.target);
  else if (d.vault) vault.edit(e.target);
  else if (d.notify) notify.edit(e.target);
  else if (d.game && b) control.toggle(b, e.target);
  else if (d.number && b) control.number(b, e.target);
  if (e.target.dataset.pick != null) pickOne(e.target.dataset.pick, e.target.checked);
  else if (e.target.dataset.option != null) options.edit(e.target);
});
document.addEventListener("input", e => {
  const d = e.target.dataset;
  if (d.option != null) options.edit(e.target);
  else if (d.form != null) control.edit(e.target);
  else if (d.vault) vault.edit(e.target);
  else if (d.say) chat.edit(e.target);
  else if (d.notify === "items") notify.edit(e.target);
  else if (d.number) control.typeNumber(e.target);
});
document.addEventListener("submit", async e => {
  const form = e.target;
  if (form.method === "dialog") return;
  e.preventDefault();
  if (form.id === "options") options.save();
  else if (form.id === "keyForm") setKey(form.elements.key.value);
  else if (form.id === "move" || form.id === "goto") control.submit(form);
  else if (form.id === "quest") vault.submit();
  else if (form.id === "say") chat.submit();
  else if (form.id === "join") {
    const b = byId(place.id), value = name => form.elements[name].value.trim();
    if (!b || !value("map")) { form.elements.map.focus(); return; }
    const query = ["map", "cell", "pad"].filter(value).map(n => `${n}=${encodeURIComponent(value(n))}`).join("&");
    if (await run(b, { label: "Join", route: `/map/join?${query}` })) say(b.id, `Joined ${value("map")}.`);
  }
});
$("#keyDialog").addEventListener("close", () => { if ($("#keyDialog").returnValue === "save") setKey($("#keyInput").value); $("#keyInput").value = ""; });

document.addEventListener("keydown", e => {
  if (e.defaultPrevented || document.querySelector("dialog[open]") || e.altKey || e.ctrlKey || e.metaKey) return;
  const typing = e.target.closest("input:not([type=checkbox]), select, textarea");
  // Esc leaves a number as it was; Enter sends it, as leaving it does.
  if (e.target.dataset.number && e.key === "Escape") control.cancelNumber(e.target);
  if (e.target.dataset.number && e.key === "Enter") { const b = byId(place.id); if (b) control.number(b, e.target); return; }
  if (e.key === "Escape" && typing) { e.target.blur(); return; }
  if (e.key === "Escape" && place.page === "bot" && !document.querySelector(":popover-open")) { closeBot(); return; }
  if (e.key === "/" && !typing && !$("#tools").hidden) { e.preventDefault(); $("#filter").focus(); return; }
  if (typing) return;
  const move = { ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1 }[e.key];
  if (!move) return;
  const item = e.target.closest("#bulkMore .item"), opens = e.target.id === "bulkMoreButton" && $("#bulkMore").matches(":popover-open");
  if (item || opens) {
    const items = [...document.querySelectorAll("#bulkMore .item")];
    e.preventDefault();
    items[(item ? items.indexOf(item) + move + items.length : move > 0 ? 0 : items.length - 1) % items.length]?.focus();
    return;
  }
  const tab = e.target.closest("[role=tab]"), row = e.target.closest("#list [data-open]");
  const all = tab ? [...tab.closest("[role=tablist]").querySelectorAll("[role=tab]")] : row ? [...document.querySelectorAll("#list [data-open]")] : null;
  if (!all || (row && !e.key.match(/Up|Down/))) return;
  e.preventDefault();
  const next = all[(all.indexOf(tab ?? row) + move + all.length) % all.length];
  next.focus();
  if (tab) next.dataset.vaultTab ? vault.show(next.dataset.vaultTab) : open(place.id, next.dataset.tab);
});

// Going ----------------------------------------------------------------------------------------

const saved = store.get(VIEW);
// Nila's names for the same tables.
fleet.view = { resources: "totals" }[saved] ?? (VIEWS.some(v => v[0] === saved) ? saved : "status");
setStreamer(store.get(STREAMER) === "1");
onChange(render);
wireCommands(render, () => place.page === "bot" ? place.id : null);
wireMachines(render);
options.wire(render);
control.wire(render);
vault.wire(render);
chat.wire(render);
notify.wire(render, id => id == null ? go({ page: "machines" }) : open(id, "log"));
bot.wire(render);
wirePicker();
readPlace();
render();
// The page was loaded again with Search Scripts open.
moved();
stream();
