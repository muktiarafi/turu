// The page: where it is (the address), what it draws, and what each click does.
//
//   #/                   the bots
//   #/launch             saved accounts and groups launcher
//   #/queue              Army Queue
//   #/butler             Butler
//   #/machines           the machines
//   #/bot/<id>/<section> a bot, beside the bots on a wide screen
//   #key=<key>           a link from Turu: the key is kept on this device and taken off the address

import { app, clearJournal, journal, note, onChange, postHost, setKey, stream } from "./api.js";
import * as bot from "./bot.js";
import * as butler from "./butler.js";
import { clearJob, each, job, retry, run, runMany, say, wire as wireCommands } from "./commands.js";
import * as chat from "./chat.js";
import * as control from "./control.js";
import { VIEWS, bulkCommand, bulkHtml, bulkMoreHtml, chosen, fleet, listHtml, needs, needsHtml, pickGroup, pickMenuHtml, pickQuick, sortBy, summary } from "./fleet.js";
import * as launch from "./launch.js";
import { keepHours, machineTrouble, machinesPage, wire as wireMachines } from "./machines.js";
import { AUTO, AUTO_STOP, CLOSE, FOCUS, FORGET, HOUSE, LOAD, LOGIN, LOGOUT, MANUAL_HOLD, MANUAL_RELEASE, PAUSE, RELOGIN, RESTART, RESUME, START, STOP, bots, byId, mute, nameOf, roomless, scriptRuns } from "./model.js";
import * as notify from "./notify.js";
import * as options from "./options.js";
import { drawPicker, moved, openPicker, wire as wirePicker } from "./picker.js";
import * as queue from "./queue.js";
import * as scheduler from "./scheduler.js";
import { $, ask, clock, copy, esc, exact, fill, icon, patch, plural, store, toast, who } from "./ui.js";
import * as vault from "./vault.js";

const VIEW = "turu-monitor-view", SECTION = "turu-monitor-section", STREAMER = "turu-monitor-streamer";
const FLEET_PAGES = new Set(["bots", "launch", "queue", "butler", "machines"]);

// The address ----------------------------------------------------------------------------------

/** Where the page is: { page: "bots" | "launch" | "queue" | "butler" | "machines" | "bot", id, section }. */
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
  else place = { page: FLEET_PAGES.has(page) ? page : "bots" };
}
const address = p => p.page === "bot" ? `#/bot/${encodeURIComponent(p.id)}/${p.section}` : p.page === "bots" ? "#/" : `#/${p.page}`;
/** Goes there. Opening a bot adds to the history, so a phone's Back closes it; moving between bots and sections doesn't. */
async function go(to) {
  const leaves = place.page === "bot" && place.section === "scripts" && (to.page !== "bot" || to.id !== place.id || to.section !== "scripts");
  if (leaves && options.unsaved()) {
    if (!await ask("Leave without saving?", "Your Script Options changes haven't been saved yet.", "Leave", true)) return;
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
  const places = [
    ["bots", "Bots", "list", state ? String(bots().length) : "", false],
    ["launch", "Launch", "launch", "", false],
    ["queue", "Army Queue", "queue", "", false],
    ["butler", "Butler", "butler", "", false],
    ["machines", "Machines", "machine", machines.length ? String(machines.length) : "", true],
  ];
  const here = place.page === "bot" ? "bots" : place.page;
  const placesHtml = places.map(([id, label, i, count, bad]) => `<a href="${id === "bots" ? "#/" : `#/${id}`}" data-go="${id}"${id === here ? ' aria-current="page"' : ""}>${icon(i)}<span>${label}</span>${count ? `<em${bad ? ' class="bad"' : ""}>${count}</em>` : ""}</a>`).join("");
  patch($("#places"), placesHtml);
  patch($("#placesLow"), placesHtml);
  const PLACE_TITLE = { bots: "Bots", launch: "Launch", queue: "Army Queue", butler: "Butler", machines: "Machines" };
  $("#placeName").textContent = PLACE_TITLE[here] ?? "Bots";
  patch($("#placeSum"), state ? summary() : "");
  // The age moves every second: not something to read out each time.
  const age = state ? `<span aria-hidden="true">, updated ${clock((performance.now() - app.heard) / 1000)} ago</span>` : "";
  patch($("#live"), { live: "", connecting: "Connecting", lost: `Reconnecting${age}`, key: "Key needed" }[link]);
  const upd = state?.update;
  if (upd?.install?.state === "failed" && upd.install.message && upd.install.message !== lastUpdateFail) {
    lastUpdateFail = upd.install.message;
    note(`Update failed: ${upd.install.message}`, "", "err");
    toast(`Update failed: ${upd.install.message}`, { bad: true });
  } else if (!upd || upd.install?.state !== "failed") {
    lastUpdateFail = "";
  }
  const updUrl = upd && /^https:/.test(upd.url) ? upd.url : "#/";
  const canInstall = !!(upd && state.allowControl && upd.canInstall);
  const busyInstall = sendingUpdate || upd?.install?.state === "busy";
  const busyLabel = upd?.install?.state === "busy" && upd.install.message ? upd.install.message : "Installing…";
  const updBar = upd ? `<span class="update-wrap"><a class="chip" href="${esc(updUrl)}" target="_blank" rel="noopener">Update to ${esc(upd.version)}</a>${canInstall ? (busyInstall ? `<span class="chip chip-busy" role="status">${esc(busyLabel)}</span>` : `<button type="button" class="chip chip-act" data-do="install-update">${icon("download")}<span>Install update</span></button>`) : ""}</span>` : "";
  patch($("#update"), updBar);
  const updMenu = upd ? `<a class="item" href="${esc(updUrl)}" target="_blank" rel="noopener">${icon("download")}<span>Update to ${esc(upd.version)}</span></a>${canInstall ? `<button type="button" class="item" data-do="install-update"${busyInstall ? " disabled" : ""}>${icon("download")}<span>${esc(busyInstall ? busyLabel : "Install update")}</span></button>` : ""}` : "";
  patch($("#menuUpdate"), updMenu);
  $("#about").textContent = state ? `Turu ${state.version}, up ${clock(state.uptimeSeconds)}` : "";
  document.body.classList.toggle("old", !!state && link !== "live");

  patch($("#notice"), locked ? `<section class="sheet empty"><h2>${app.key ? "Invalid monitor key" : "Monitor key required"}</h2><p>${app.key ? "This key didn't match, or Turu generated a new one." : "Enter the monitor key to connect from this device."} Copy it in Turu under Options › Application › Monitor &amp; Control (Copy Link or Copy Key).</p><form id="keyForm" class="fields"><label>Monitor key<input type="password" name="key" data-keep autocomplete="off" required></label><button class="btn pri">Connect</button></form></section>` : "");

  const bare = locked && !state;
  const onBot = place.page === "bot" && !bare;
  const onBots = (place.page === "bots" || place.page === "bot") && !bare;
  const onLaunch = place.page === "launch" && !bare;
  const onQueue = place.page === "queue" && !bare;
  const onButler = place.page === "butler" && !bare;
  const onMachines = place.page === "machines" && !bare;
  for (const [id, hidden] of [
    ["needs", !onBots],
    ["tools", !onBots || !bots().length],
    ["list", !onBots],
    ["launch", !onLaunch],
    ["queue", !onQueue],
    ["butler", !onButler],
    ["machines", !onMachines],
    ["bot", !onBot],
  ]) $(`#${id}`).hidden = hidden;
  const stage = $("#stage");
  stage.dataset.page = onBot ? "bot" : here;
  document.body.dataset.page = stage.dataset.page;
  if (onLaunch) patch($("#launch"), launch.launchPage());
  else if (onQueue) patch($("#queue"), queue.queuePage());
  else if (onButler) patch($("#butler"), butler.butlerPage());
  else if (onMachines) patch($("#machines"), machinesPage(machines));
  else if (!bare) {
    patch($("#needs"), needsHtml(list, machines));
    patch($("#views"), VIEWS.map(([id, label]) => `<button type="button" data-view="${id}" aria-pressed="${id === fleet.view}">${label}</button>`).join(""));
    patch($("#list"), listHtml(onBot ? place.id : null));
  }
  launch.syncLaunch(onLaunch);
  queue.syncQueue(onQueue);
  butler.syncButler(onButler);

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
  const bulk = (fleet.picked.size > 0 || !!job) && onBots && !!state;
  $("#bulk").hidden = !bulk;
  document.body.classList.toggle("selecting", fleet.selecting || fleet.picked.size > 0);
  document.body.classList.toggle("bulking", bulk);
  $("#select").setAttribute("aria-pressed", fleet.selecting);
  $("#select").textContent = fleet.selecting ? "Done" : "Select";
  if (bulk) patch($("#bulk"), bulkHtml());
  const menu = $("#bulkMore");
  if (menu.matches(":popover-open")) { if (bulk && $("#bulkMoreButton")) patch(menu, bulkMoreHtml()); else menu.hidePopover(); }
  const bmenu = $("#botMenu");
  if (bmenu.matches(":popover-open")) {
    const b = onBot ? byId(place.id) : null;
    if (b) patch(bmenu, bot.botMenuHtml(b)); else bmenu.hidePopover();
  }
  const pmenu = $("#pickMenu");
  if (pmenu.matches(":popover-open")) { if (onBots) patch(pmenu, pickMenuHtml()); else pmenu.hidePopover(); }
  if (state) keepHours();
  notify.tell();
  notify.draw();
  drawPicker();
  if ($("#journalDialog").open) drawJournal();
}

// Clicks ---------------------------------------------------------------------------------------

const COMMANDS = Object.fromEntries([START, RESUME, PAUSE, STOP, AUTO, AUTO_STOP, HOUSE, RELOGIN, LOGOUT, LOGIN, FORGET, FOCUS, RESTART, CLOSE, MANUAL_HOLD, MANUAL_RELEASE].map(c => [c.route, c]));
let journalFilter = "all";
let sendingUpdate = false;
let lastUpdateFail = "";

function setStreamer(on) {
  document.body.classList.toggle("streamer", on);
  $("#streamer").setAttribute("aria-pressed", on);
  patch($("#streamer"), icon(on ? "eyeoff" : "eye"));
  store.set(STREAMER, on ? "1" : null);
  if (on) notify.hide();
}
function drawJournal() {
  const { state, link } = app;
  const linkInfo = {
    live: ["ok", "Live"],
    connecting: ["warn", "Connecting"],
    lost: ["bad", "Reconnecting"],
    key: ["bad", "Key needed"],
  }[link] ?? ["off", link];
  const sinceText = link === "live" && app.since ? `Connected ${clock((performance.now() - app.since) / 1000)}` : app.heard ? `Last state ${clock((performance.now() - app.heard) / 1000)} ago` : "No state yet";
  const hostText = state ? `Turu ${esc(state.version)} · up ${clock(state.uptimeSeconds)}` : "Host not reached";
  patch($("#journalMeta"), `<span class="state ${linkInfo[0]}"><i class="dot"></i><span>${linkInfo[1]}</span></span><span>${esc(sinceText)}</span><span>${plural(app.reconnects, "reconnect")}</span><span>${hostText}</span>${app.lastError ? `<span class="bad">${esc(app.lastError)}</span>` : ""}`);
  const errs = journal.filter(e => e[3] === "err").length;
  const conns = journal.filter(e => e[3] === "conn").length;
  const filters = [["all", `All (${journal.length})`], ["err", `Errors (${errs})`], ["conn", `Connection (${conns})`]];
  patch($("#journalFilter"), filters.map(([id, label]) => `<button type="button" data-journal-filter="${id}" aria-pressed="${journalFilter === id}">${label}</button>`).join(""));
  const shown = journalFilter === "all" ? journal : journal.filter(e => e[3] === journalFilter);
  const formatEntry = text => {
    const q = text.indexOf("?");
    if (q < 0) return esc(text);
    const space = text.indexOf(" ", q);
    const head = esc(text.slice(0, q));
    const query = space < 0 ? text.slice(q) : text.slice(q, space);
    const tail = space < 0 ? "" : esc(text.slice(space));
    return `${head}<span class="priv">${esc(query)}</span>${tail}`;
  };
  patch($("#journal"), shown.length ? [...shown].reverse().map(([at, text, name, kind]) => `<p class="${kind === "err" ? "bad" : kind === "conn" ? "conn" : ""}"><time>${exact(at)}</time> ${name ? `${who(name)} ` : ""}${formatEntry(text)}</p>`).join("") : `<p class="quiet">${journal.length ? "No entries match this filter." : "No commands sent yet."}</p>`);
}
function showJournal() {
  drawJournal();
  $("#journalDialog").showModal();
}
function journalReportText() {
  const { state, link } = app;
  const header = [
    "Turu Monitor & Control diagnostics",
    `Version: ${state?.version ?? "unknown"}`,
    `Uptime: ${state ? clock(state.uptimeSeconds) : "unknown"}`,
    `Connection: ${link} (${app.reconnects} reconnects, ${app.drops} drops)`,
    `Viewport: ${innerWidth}x${innerHeight}`,
    "---",
  ];
  const lines = journal.map(([at, text, name, kind]) => `${new Date(at).toISOString()} [${kind || "cmd"}] ${name ? `${name}: ` : ""}${text}`);
  return [...header, ...(lines.length ? lines : ["(no entries)"])].join("\n");
}
async function installUpdate() {
  if ($("#menu").matches(":popover-open")) $("#menu").hidePopover();
  const upd = app.state?.update;
  if (!upd || !upd.canInstall || !app.state?.allowControl || sendingUpdate || upd.install?.state === "busy") return;
  const running = bots().filter(b => !b.machine && b.online && (scriptRuns(b) || b.snapshot?.script.scheduler)).length;
  const body = running
    ? `Turu will download ${esc(upd.version)} and restart. ${plural(running, "running script or playlist")} on this machine will stop.`
    : `Turu will download ${esc(upd.version)} and restart. Bots on this machine will disconnect briefly.`;
  if (!await ask(`Install Turu ${upd.version}?`, body, "Install update", false)) return;
  sendingUpdate = true;
  render();
  try {
    let reply;
    try {
      reply = await postHost(running ? "/api/host/update?stop=1" : "/api/host/update");
    } catch (e) {
      if (e.status === 409 && e.body?.code === "script_running") {
        sendingUpdate = false;
        render();
        const active = Number(e.body.runningScripts) || 1;
        if (!await ask(`Stop running scripts and install ${upd.version}?`, `${plural(active, "running script or playlist")} started on this machine. Stop them and install the update?`, "Stop and install", true)) return;
        sendingUpdate = true;
        render();
        reply = await postHost("/api/host/update?stop=1");
      } else {
        throw e;
      }
    }
    const msg = reply?.updating ? `Update started: ${reply.updating}` : `Installing Turu ${upd.version}…`;
    note(`Install update ${upd.version}: ${reply?.updating || "started"}`, "", "cmd");
    toast(msg);
  } catch (e) {
    note(`Install update ${upd.version}: ${e.message}`, "", "err");
    toast(e.message, { bad: true });
  } finally {
    sendingUpdate = false;
    render();
  }
}
function pickOne(id, on) {
  on ? fleet.picked.add(id) : fleet.picked.delete(id);
  render();
}
/** Opens Search Scripts for the open bot, or for a selection. */
async function pickScript(ids, many) {
  if (options.unsaved() && ids.includes(place.id)) {
    if (!await ask("Discard unsaved Script Options?", "Your Script Options changes haven't been saved yet.", "Discard", true)) return;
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
    const missed = reply => reply.map != null && roomless(reply.map).toLowerCase() !== roomless(to.map).toLowerCase() ? `ended up in ${roomless(reply.map)}` : "";
    each({ ...command, label: `Join ${roomless(to.map)}` }, list.map(b => ({ id: b.id, route: `${command.route}?${query}`, missed })));
  },
  goto: async (command, list, title, names) => {
    const to = await fill(title, `${names}. Only works if the player is on the same server.`, `<label class="wide">Player<input type="text" name="name" class="priv" required pattern=".*\\S.*" maxlength="64" autocomplete="off" autocapitalize="none" spellcheck="false"></label>`, "Go");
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
  "raw-packet": control.toggleRawPacket,
  "raw-clear": control.clearRawHistory,
  "install-update": installUpdate,
  "close-bot": closeBot,
  picker: () => pickScript([place.id], false),
  "clear-filter": () => { $("#filter").value = fleet.filter = ""; render(); $("#filter").focus(); },
  "clear-picked": () => { fleet.picked.clear(); fleet.selecting = false; render(); },
  "clear-job": () => { clearJob(); fleet.picked.clear(); fleet.selecting = false; render(); },
  retry,
  "options-again": options.again,
  "options-discard": options.discard,
  "options-reset": options.toDefaults,
  "start-opts-close": options.closeStartOptions,
  "start-opts-reset": options.resetStartOptions,
  "copy-log": bot.copyLog,
  "copy-journal": () => copy(journalReportText()),
  "clear-journal": () => { clearJournal(); drawJournal(); },
  key: () => { $("#menu").hidePopover(); $("#keyInput").value = app.key; $("#keyDialog").returnValue = ""; $("#keyDialog").showModal(); },
  journal: () => { $("#menu").hidePopover(); showJournal(); },
  notify: notify.openPanel,
  "notify-close": () => $("#notifyDialog").close(),
  "notify-test": notify.test,
  "quiet-bot": () => { if ($("#botMenu").matches(":popover-open")) $("#botMenu").hidePopover(); const b = byId(place.id); if (b) notify.quiet(b); },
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
  else if (d.scriptsTab) { bot.look.scriptsTab = d.scriptsTab; render(); }
  else if (d.command) {
    if ($("#botMenu").matches(":popover-open")) $("#botMenu").hidePopover();
    const b = byId(d.id);
    if (b && d.command === START.route) {
      options.startBot(b);
    } else if (b && COMMANDS[d.command]) {
      const done = d.command === FOCUS.route ? "Shown on PC." : d.command === CLOSE.route ? "Closed." : d.command === RESTART.route ? "Restarting." : "";
      run(b, COMMANDS[d.command], done);
    }
  }
  else if (d.bulk) bulk(d.bulk);
  else if (d.pickQuick) { $("#pickMenu").hidePopover(); pickQuick(d.pickQuick); render(); }
  else if (d.launchGroup) launch.launchGroup(d.launchGroup);
  else if (d.launchUser) launch.launchAccount(d.launchUser, d.launchLabel || d.launchUser);
  else if (d.launch === "again") launch.keepAccounts(true);
  else if (d.queue === "again") queue.readQueue(true);
  else if (d.queue) queue.queueAction(d.queue);
  else if (d.queuePick != null) queue.chooseStepScript(Number(d.queuePick), d.queueMember != null ? Number(d.queueMember) : null);
  else if (d.queueClear != null) queue.clearStepScript(Number(d.queueClear), d.queueMember != null ? Number(d.queueMember) : null);
  else if (d.butler === "again") butler.readButler(true);
  else if (d.butlerCmd) {
    const label = d.butlerMsg && d.butlerUser ? `${esc(d.butlerMsg)} ${who(d.butlerUser)}.`
      : d.butlerMsg ? esc(d.butlerMsg) : "";
    butler.butlerAction(d.butlerCmd, d.butlerRoute, label);
  }
  else if (d.sched === "again") { const b = byId(place.id); if (b) scheduler.read(b, true); }
  else if (d.sched === "add") { const b = byId(place.id); if (b) scheduler.addScript(b); }
  else if (d.schedCmd) { const b = byId(place.id); if (b) scheduler.action(b, d.schedCmd, d.schedRoute); }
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
  else if (d.rawTarget) control.setRawTarget(d.rawTarget);
  else if (d.rawPick != null) control.pickRawHistory(Number(d.rawPick));
  else if (d.journalFilter) { journalFilter = d.journalFilter; drawJournal(); }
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
$("#botMenu").addEventListener("beforetoggle", e => {
  if (e.newState !== "open") return;
  const b = byId(place.id);
  patch(e.target, bot.botMenuHtml(b));
  const btn = $("#botMenuBtn");
  if (!btn) return;
  const at = btn.getBoundingClientRect();
  e.target.style.maxHeight = `${Math.max(120, innerHeight - at.bottom - 16)}px`;
  e.target.style.top = `${at.bottom + 6}px`;
  e.target.style.right = `${Math.max(8, innerWidth - at.right)}px`;
  e.target.style.left = "auto";
});
$("#pickMenu").addEventListener("beforetoggle", e => {
  if (e.newState !== "open") return;
  launch.keepAccounts(false);
  patch(e.target, pickMenuHtml());
  const at = $("#pickMenuBtn").getBoundingClientRect();
  e.target.style.maxHeight = `${Math.max(120, innerHeight - at.bottom - 16)}px`;
  e.target.style.top = `${at.bottom + 6}px`;
  e.target.style.left = `${Math.max(8, Math.min(at.left, innerWidth - 268))}px`;
  e.target.style.right = "auto";
});
$("#fillCancel").addEventListener("click", () => $("#fillDialog").close());
document.addEventListener("change", e => {
  const d = e.target.dataset, b = place.page === "bot" ? byId(place.id) : null;
  if (d.form != null) control.edit(e.target);
  else if (d.raw != null) control.editRaw(e.target);
  else if (d.vault) vault.edit(e.target);
  else if (d.notify) notify.edit(e.target);
  else if (d.game && b) control.toggle(b, e.target);
  else if (d.number && b) control.number(b, e.target);
  else if (d.queuePreset != null && e.target.value) queue.queueAction("preset", { name: e.target.value });
  else if (d.butlerMaster != null) butler.selectMaster(e.target.value);
  if (e.target.dataset.pick != null) pickOne(e.target.dataset.pick, e.target.checked);
  else if (e.target.dataset.option != null) options.edit(e.target);
  else if (e.target.dataset.startOpt != null) options.editStartOption(e.target);
});
document.addEventListener("input", e => {
  const d = e.target.dataset;
  if (d.option != null) options.edit(e.target);
  else if (d.startOpt != null) options.editStartOption(e.target);
  else if (d.form != null) control.edit(e.target);
  else if (d.raw != null) control.editRaw(e.target);
  else if (d.vault) vault.edit(e.target);
  else if (d.say) chat.edit(e.target);
  else if (d.notify === "items") notify.edit(e.target);
  else if (d.number) control.typeNumber(e.target);
  else if (d.launchFilter != null) launch.setFilter(e.target.value);
  else if (d.butlerTarget != null) butler.setFollowTarget(e.target.value);
});
document.addEventListener("submit", async e => {
  const form = e.target;
  if (form.method === "dialog") return;
  e.preventDefault();
  if (form.id === "options") options.save();
  else if (form.id === "startOptionsForm") options.submitStartOptions();
  else if (form.id === "keyForm") setKey(form.elements.key.value);
  else if (form.id === "move" || form.id === "goto" || form.id === "rawPacket") control.submit(form);
  else if (form.id === "quest") vault.submit();
  else if (form.id === "say") chat.submit();
  else if (form.id === "butlerFollow") butler.submitFollow();
  else if (form.id === "join") {
    const b = byId(place.id), value = name => form.elements[name].value.trim();
    if (!b || !value("map")) { form.elements.map.focus(); return; }
    const query = ["map", "cell", "pad"].filter(value).map(n => `${n}=${encodeURIComponent(value(n))}`).join("&");
    if (await run(b, { label: "Join", route: `/map/join?${query}` })) say(b.id, `Joined ${value("map")}.`);
  }
});
$("#keyDialog").addEventListener("close", () => { if ($("#keyDialog").returnValue === "save") setKey($("#keyInput").value); $("#keyInput").value = ""; });
$("#startOptionsDialog").addEventListener("cancel", e => { if (options.isStartOptionsSending()) e.preventDefault(); });
$("#startOptionsDialog").addEventListener("close", () => { if (!$("#startOptionsDialog").open) options.closeStartOptions(true); });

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
  for (const [menuId, btnId] of [["bulkMore", "bulkMoreButton"], ["botMenu", "botMenuBtn"], ["pickMenu", "pickMenuBtn"]]) {
    const pop = $(`#${menuId}`);
    const item = e.target.closest(`#${menuId} .item`), opens = e.target.id === btnId && pop?.matches(":popover-open");
    if (item || opens) {
      const items = [...document.querySelectorAll(`#${menuId} .item`)];
      if (!items.length) return;
      e.preventDefault();
      items[(item ? items.indexOf(item) + move + items.length : move > 0 ? 0 : items.length - 1) % items.length]?.focus();
      return;
    }
  }
  const tab = e.target.closest("[role=tab]"), row = e.target.closest("#list [data-open]");
  const all = tab ? [...tab.closest("[role=tablist]").querySelectorAll("[role=tab]")] : row ? [...document.querySelectorAll("#list [data-open]")] : null;
  if (!all || (row && !e.key.match(/Up|Down/))) return;
  e.preventDefault();
  const next = all[(all.indexOf(tab ?? row) + move + all.length) % all.length];
  next.focus();
  if (tab) {
    if (next.dataset.vaultTab) vault.show(next.dataset.vaultTab);
    else if (next.dataset.scriptsTab) { bot.look.scriptsTab = next.dataset.scriptsTab; render(); }
    else open(place.id, next.dataset.tab);
  }
});

// Going ----------------------------------------------------------------------------------------

const saved = store.get(VIEW);
// Nila's names for the same tables.
fleet.view = { resources: "totals" }[saved] ?? (VIEWS.some(v => v[0] === saved) ? saved : "status");
setStreamer(store.get(STREAMER) === "1");
onChange(render);
wireCommands(render, () => place.page === "bot" ? place.id : null);
wireMachines(render);
launch.wire(render);
queue.wire(render);
butler.wire(render);
scheduler.wire(render);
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
