// The Control section: moving a bot, fighting with it, and its game options. What the stream
// doesn't carry (the map's cells and monsters, the skill bar, the options) is read when the section
// opens and when something it depends on changed: never on a timer, since each read asks the game.

import { app, botPath, get } from "./api.js";
import { SLOW_MS, button, say, send, sentAt } from "./commands.js";
import { mapHtml } from "./fleet.js";
import { AUTO, AUTO_STOP, HOUSE, HUNT, LOGIN, LOGOUT, MANUAL_RELEASE, RELOGIN, STOP, applies, byId, can, inGame, machineOf, readOnly, roomless, scriptRuns } from "./model.js";
import { bar, esc, fmt, icon, store } from "./ui.js";

// The options of Options > Game shown here, with its names and descriptions. As JSON: a test in
// bot/src/monitor/hub.rs reads these and checks them against what a monitor may set.
/** Switches always shown: [name, label]. */
const DAILY = [["lagKiller", "Lag Killer"], ["autoRelogin", "Auto Relogin"], ["infiniteRange", "Infinite Range"], ["headlessMode", "Headless Mode"], ["streamerMode", "Streamer Mode"]];
/** Switches under "more options": [name, label, what it does]. */
const MORE = [
  ["skipCutscenes", "Skip Cutscenes", "Skips cutscenes as they start"],
  ["disableFx", "Disable FX", "Turns off combat animations for a higher frame rate"],
  ["hidePlayers", "Hide Players", "Hides player characters"],
  ["magnetise", "Magnetise", "Pulls targeted monsters to you"],
  ["attackWithoutTarget", "Attack Without Target", "Uses skills even with nothing targeted. Use with caution"],
  ["disableCollisions", "Disable Collisions", "Turns off the map's walls and barriers"],
  ["restPackets", "Rest Packets", "Rests about once a second out of combat, so you heal between fights"],
  ["aggroMonsters", "Aggro Monsters", "Makes every monster in your room attack you. It can keep you in combat, so quests won't turn in"]
];
/** Numbers under "more options": [name, label, what it does, least, most]. */
const NUMBERS = [
  ["walkSpeed", "Walk Speed", "1 to 100; the game's normal speed is 8", 1, 100],
  ["setFps", "Set FPS", "Frame rate to force in game, up to 240; 0 leaves it to the game", 0, 240]
];
/** The pads the Jump window offers when it doesn't know a cell's own. */
const PADS = ["Spawn", "Center", "Left", "Right", "Up", "Down", "Top", "Bottom"];

let changed = () => {};
export const wire = f => { changed = f; };

// What's kept ------------------------------------------------------------------------------------

const PACKET_HISTORY = "turu-monitor-packets";
const MAX_PACKET_HISTORY = 10;
const RAW_KINDS = {
  server: [["String", "String (%xt%)"], ["Xt", "Xt"]],
  client: [["str", "String (str)"], ["json", "JSON"], ["xml", "XML"]],
};
function loadPacketHistory() {
  try {
    const raw = JSON.parse(store.get(PACKET_HISTORY) || "[]");
    return Array.isArray(raw) ? raw.filter(x => x && typeof x.packet === "string" && (x.target === "server" || x.target === "client") && RAW_KINDS[x.target].some(([v]) => v === x.kind)).slice(0, MAX_PACKET_HISTORY) : [];
  } catch { return []; }
}
let rawHistory = loadPacketHistory();
let rawOpen = false;
function savePacketHistory() {
  store.set(PACKET_HISTORY, rawHistory.length ? JSON.stringify(rawHistory) : null);
}
const canRawPackets = b => !!app.state?.capabilities?.allowRawPackets && (!b.machine || !!b.capabilities?.allowRawPackets);

const unread = () => ({ key: null, of: null, asking: null, turn: 0, value: null, problem: "" });
const fresh = id => ({
  id, map: unread(), bar: unread(), options: unread(),
  /** What's typed and chosen; `pad` null is the cell's usual one. */
  form: { map: "", cell: "", pad: null, player: "", monster: "" },
  raw: { target: "server", kind: "String", packet: "" },
  /** Where something was pressed -> what came of it: { html, bad, until }. */
  said: new Map(),
  /** The options on their way: name -> the value asked for. */
  sending: new Map(),
  /** Number fields being typed in. */
  typed: new Map(),
});
let now = fresh(null), more = false, shown = false;

const list = value => Array.isArray(value) ? value.filter(v => v && typeof v === "object") : [];
const record = value => value && typeof value === "object" && !Array.isArray(value);
/** The answers as the page goes through them: they come from the bot's machine as they are. */
const tidyMap = read => ({
  cells: (Array.isArray(read?.cells) ? read.cells : []).filter(c => typeof c === "string"),
  monsters: list(read?.monsters).flatMap(c => list(c.monsters).map(m => ({ cell: String(c.cell ?? ""), id: Number(m.mapId), name: String(m.name ?? "") }))).filter(m => m.name && Number.isSafeInteger(m.id)),
});
const tidyBar = read => [1, 2, 3, 4, 5].map(slot => {
  const s = list(read?.slots).find(s => s.slot === slot);
  return { slot, name: String(s?.name ?? ""), empty: !s || s.empty === true };
});
const tidyOptions = read => { if (!record(read)) throw new Error("the answer has no options"); return read; };

async function read(name, id, route, key, tidy) {
  const mine = now, at = mine[name];
  if (at.key === key || at.asking === key) return;
  at.asking = key;
  const turn = ++at.turn;
  // Another map's cells or another class's skills; the options stay until there are new ones.
  if (name !== "options" && at.of !== key) at.value = null;
  let value = null, problem = "";
  try { value = tidy(await get(botPath(id, route))); } catch (e) { problem = e.message; }
  // An answer for another bot, or one a later read or a sent option made old.
  if (mine !== now || turn !== at.turn) return;
  // Kept with its key when it failed too, or it would be asked for again every second.
  Object.assign(at, { key, asking: null, problem });
  if (value) Object.assign(at, { value, of: key });
  changed();
}

/** Reads what the open section needs of `b`; with null, the section isn't open. A bot that's offline or logged out has nothing to show and counts as closed, so it's read again once it's back. */
export function sync(b) {
  const drawn = !!b && inGame(b), opened = drawn && !shown;
  shown = drawn;
  if (!drawn) return;
  if (now.id !== b.id) now = fresh(b.id);
  // Opened again: what was read may be old, and stays until the new answer is there.
  else if (opened) for (const at of [now.map, now.bar, now.options]) Object.assign(at, { key: null, asking: null, turn: at.turn + 1 });
  const s = b.snapshot;
  if (!b.online || !["playing", "dead"].includes(s?.state) || s.relogging) return;
  if ((can(b, "goto") || can(b, "fight")) && !readOnly(b)) read("map", b.id, "/map", `${s.map} ${s.roomId}`, tidyMap);
  if (can(b, "fight") && !readOnly(b)) read("bar", b.id, "/skills/bar", s.class ?? "", tidyBar);
  // A stopping script turns several off, Auto sets Infinite Range, and most scripts set theirs in
  // their first seconds.
  if (can(b, "gameOptions") && !now.sending.size) {
    const early = s.script.running && (s.stats.runSeconds ?? 0) < 10;
    read("options", b.id, "/game/options", `${s.script.running} ${early} ${s.auto ?? ""}`, tidyOptions);
  }
}
export function again(name) { if (now[name]) { now[name].key = null; changed(); } }

// Saying how it went -------------------------------------------------------------------------------

function tell(place, html, bad = false) {
  if (html) now.said.set(place, { html, bad, until: performance.now() + (bad ? 15000 : 7000) });
  else now.said.delete(place);
  changed();
}
function said(place) {
  const a = now.said.get(place);
  if (a && performance.now() > a.until) now.said.delete(place);
  const live = now.said.get(place);
  // Always there, so that a screen reader hears what comes into it.
  return `<p class="said${live?.bad ? " bad" : ""}" role="status" data-key="said ${place}">${live?.html ?? ""}</p>`;
}
/**
 * Sends a command and says beside it how it went: `done` makes the reply's markup. `as` tells apart
 * two that go to one route. Answers the reply, or null.
 */
async function press(id, place, route, done, { payload, as } = {}) {
  const mine = now;
  if (mine.id === id) tell(place, "");
  try {
    const reply = await send(id, route, payload, true, as);
    if (reply && mine === now) tell(place, done(reply));
    return reply;
  } catch (e) {
    if (mine === now && shown) tell(place, esc(sentence(e.message)), true);
    else say(id, e.message, true);
    return null;
  }
}

// Move ---------------------------------------------------------------------------------------------

/** A reason as it came, with its full stop. */
const sentence = text => String(text).trim().replace(/[^.!?]$/, "$&.");
const sameText = (a, b) => String(a ?? "").trim().toLowerCase() === String(b ?? "").trim().toLowerCase();
/** The map typed is the one it's in: the form jumps in it. Another room of it can't be joined from inside it. While it's joining, the form stays as it was sent. */
const jumps = b => sentAt(b.id, "/map/join") == null && (!now.form.map.trim() || sameText(roomless(now.form.map.trim()), roomless(b.snapshot.map)));
const padOf = (b, cell = now.form.cell.trim()) => now.form.pad ?? (sameText(cell, "Enter") || (!cell && !jumps(b)) ? "Spawn" : "Left");
const place = reply => `${mapHtml(String(reply.map ?? ""))}, ${esc(reply.cell)}`;
const problemHtml = (what, name) => now[name].problem ? `<p class="said bad" role="status">Couldn't read ${what}: ${esc(sentence(now[name].problem))} <button type="button" class="link" data-again="${name}">Try again</button></p>` : "";
const options = (names, chosen) => names.map(n => `<option value="${esc(n)}"${n === chosen ? " selected" : ""}>${esc(n)}</option>`).join("");

function moveHtml(b) {
  const s = b.snapshot, jump = jumps(b), f = now.form, read = now.map.value;
  const cells = read?.cells ?? [], chosen = cells.includes(f.cell) ? f.cell : "";
  const cell = jump
    ? `<label class="pick" data-key="cells">Cell<select data-form="cell"><option value="">${!read && !now.map.problem ? "Loading…" : "Choose"}</option>${cells.map(c => `<option value="${esc(c)}"${c === chosen ? " selected" : ""}>${esc(c)}${sameText(c, s.cell) ? " (here)" : ""}</option>`).join("")}</select></label>`
    : `<label class="pick" data-key="cell">Cell<input type="text" data-form="cell" value="${esc(f.cell)}" placeholder="Enter" autocomplete="off" autocapitalize="none" spellcheck="false" maxlength="64"></label>`;
  const send = jump ? { label: "Jump", route: "/map/jump", icon: "pin", look: "" } : { label: "Join", route: "/map/join", icon: "pin", look: "" };
  const note = !jump ? "Add a room number to join a specific room, e.g. battleon-1234."
    : /-\d+$/.test(f.map.trim()) && !sameText(f.map, s.map) ? "Already in this map. Join a different map first to switch rooms."
    : `Currently in <b>${mapHtml(s.map)}</b> (${esc(s.cell)}, ${esc(s.pad)}). Enter another map name to join it.`;
  return `<section data-key="move"><h3>Move</h3>
    <form id="move" class="fields" novalidate><label class="wide">Map<input type="text" class="priv" data-form="map" value="${esc(f.map)}" placeholder="${esc(roomless(s.map) || "battleon")}" autocomplete="off" autocapitalize="none" spellcheck="false" maxlength="64"></label>${cell}<label class="pick">Pad<select data-form="pad">${options(PADS, padOf(b))}</select></label>${button(b, send, { submit: true })}</form>
    ${said("move")}${now.said.has("move") ? "" : `<p class="quiet">${note}</p>`}${problemHtml("this map", "map")}
    <form id="goto" class="fields" novalidate><label class="wide">Player<input type="text" class="priv" data-form="player" value="${esc(f.player)}" placeholder="Go to player" autocomplete="off" autocapitalize="none" spellcheck="false" maxlength="64"></label>${button(b, { label: "Go", route: "/player/goto", look: "" }, { submit: true })}${act(b, "house", HOUSE)}${act(b, "rest", { label: "Rest", route: "/player/rest", look: "" })}</form>
    ${said("goto")}</section>`;
}
/** A command's button that this module carries out. */
const act = (b, name, command) => button(b, { ...command, icon: "", act: name }, { filled: false });

async function move(b) {
  const f = now.form, jump = jumps(b), map = f.map.trim();
  // A cell of the map it was in before isn't one of this one's.
  const cell = jump && !now.map.value?.cells.includes(f.cell) ? "" : f.cell.trim(), pad = padOf(b, cell);
  if (jump && !cell) {
    tell("move", "Choose a cell to jump to, or enter another map to join.");
    document.querySelector('#move [data-form="cell"]')?.focus();
    return;
  }
  const query = new URLSearchParams({ ...(jump ? {} : { map }), ...(cell ? { cell } : {}), pad });
  const mine = now;
  const reply = await press(b.id, "move", `/map/${jump ? "jump" : "join"}?${query}`, reply => {
    const there = (jump || sameText(reply.map, roomless(map))) && sameText(reply.cell, cell || "Enter");
    return there ? `Moved to ${place(reply)}.` : `Ended up in ${place(reply)}.`;
  });
  // The map joined is the one it's in now: the form is ready to jump in it.
  if (reply && mine === now && !jump && f.map.trim() === map && sameText(reply.map, roomless(map))) {
    Object.assign(f, { map: "", cell: "", pad: null });
    const field = document.querySelector('#move [data-form="map"]');
    if (field) field.value = "";
    changed();
  }
}
function goTo(b) {
  const name = now.form.player.trim();
  if (!name) { document.querySelector('#goto [data-form="player"]')?.focus(); return; }
  press(b.id, "goto", `/player/goto?name=${encodeURIComponent(name)}`, () => `Going to <b class="priv">${esc(name)}</b> (only works if they're on the same server).`);
}

// Fight --------------------------------------------------------------------------------------------

/** The monster names of the map, those in its cell first: [name, { here: [...], all: [...] }]. */
function monsters(b) {
  const names = new Map();
  for (const m of now.map.value?.monsters ?? []) {
    const at = names.get(m.name) ?? { here: [], all: [] };
    at.all.push(m);
    if (sameText(m.cell, b.snapshot.cell)) at.here.push(m);
    names.set(m.name, at);
  }
  return names;
}
const targetHtml = s => s.target
  ? `<div class="meter"><p><span>${esc(s.target.name)}</span><span><b>${fmt(s.target.hp)}</b> / ${fmt(s.target.maxHp)}</span></p>${bar(s.target.hp / s.target.maxHp, "bad")}</div>`
  : `<p class="quiet">No target.</p>`;
/** Only a Turu with these controls says whether it's in combat. */
const fightTitle = b => `<div class="title"><h3>Fight</h3>${can(b, "fight") ? `<span class="quiet">${b.snapshot.inCombat ? "In combat" : "Not in combat"}</span>` : ""}</div>`;

function fightHtml(b) {
  const s = b.snapshot, names = monsters(b), chosen = names.has(now.form.monster) ? now.form.monster : "";
  const group = (label, list) => list.length ? `<optgroup label="${label}">${options(list.map(([n]) => n), chosen)}</optgroup>` : "";
  const all = [...names], auto = applies[AUTO.route](b);
  // Stop takes the place of the one that started it, focus included.
  const autos = s.auto ? act(b, "auto-stop", { ...AUTO_STOP, label: `Stop ${s.auto}`, key: s.auto === HUNT.label ? HUNT.route : AUTO.route }) : auto ? `${act(b, "auto", AUTO)}${act(b, "hunt", HUNT)}` : "";
  return `<section data-key="fight">${fightTitle(b)}${targetHtml(s)}
    <div class="fields fight"><label class="wide"><span class="sr">Monster</span><select data-form="monster"><option value="">Any monster here</option>${group("In this cell", all.filter(([, at]) => at.here.length))}${group("Elsewhere on this map", all.filter(([, at]) => !at.here.length))}</select></label>${act(b, "attack", { label: "Attack", route: "/combat/attack", look: "" })}${autos}</div>
    <div class="acts">${act(b, "cancel", { label: "Cancel target", route: "/combat/cancel-target", look: "" })}${act(b, "exit", { label: "Leave combat", route: "/combat/exit", look: "" })}</div>
    ${said("fight")}${scriptRuns(b) ? `<p class="quiet">A script is handling combat. Stop it to use Auto Attack or Auto Hunt.</p>` : ""}
    ${skillsHtml(b)}</section>`;
}
function skillsHtml(b) {
  if (now.bar.problem) return problemHtml("the skills", "bar");
  const slots = now.bar.value ?? [1, 2, 3, 4, 5].map(slot => ({ slot, name: "", empty: true }));
  const buttons = slots.map(({ slot, name, empty }) => {
    const sent = sentAt(b.id, "/skills/use", `skill ${slot}`);
    const label = !now.bar.value ? "" : empty ? "Empty" : name;
    return `<button type="button" class="btn skill" data-key="${slot}" data-skill="${slot}"${empty ? " disabled" : ""}${sent != null ? ' aria-busy="true"' : ""}${label ? "" : ` aria-label="Skill ${slot}, being read"`}><b>${slot}</b><span>${esc(label)}</span></button>`;
  }).join("");
  return `<div class="skills" role="group" aria-label="Skills">${buttons}</div>${slow(b, slots.map(s => ["/skills/use", `skill ${s.slot}`])) || said("skills")}`;
}
/** "Waiting for vps-1", when one of these takes long; their buttons have no room for it. */
function slow(b, sent) {
  const since = sent.map(([route, as]) => sentAt(b.id, route, as)).filter(at => at != null);
  return since.some(at => performance.now() - at > SLOW_MS) ? `<p class="said" role="status">Waiting for ${esc(machineOf(b))}</p>` : "";
}

const missed = reply => esc(sentence(reply.message || "The game didn't take it"));
/** The map IDs to send for the chosen monster, or null once it has said why there are none. */
function aim(b, everywhere) {
  const name = now.form.monster, at = monsters(b).get(name);
  if (!name || !at) return { name: "", ids: [] };
  const ids = (everywhere ? at.all : at.here);
  if (ids.length) return { name, ids };
  const cell = at.all[0].cell;
  tell("fight", `${esc(name)} isn't in this cell. ${applies[AUTO.route](b) ? "Auto Hunt goes to it." : `It's in ${esc(cell)}: jump there first.`}`);
  return null;
}
const ACTS = {
  house: b => press(b.id, "goto", HOUSE.route, () => "Going to house."),
  rest: b => press(b.id, "goto", "/player/rest", () => "Resting."),
  attack(b) {
    const to = aim(b, false);
    if (!to) return;
    // All of that name: the list may be old by now, so which one is alive is the bot's to say.
    press(b.id, "fight", `/combat/attack${to.ids.length ? `?maps=${to.ids.map(m => m.id).join(",")}` : ""}`, reply => {
      if (reply.attacked !== true) return missed(reply);
      const got = String(reply.target?.name ?? "");
      return to.name && got && !sameText(got, to.name) ? `Attacking ${esc(got)} instead of ${esc(to.name)}.` : `Attacking ${esc(got || "a monster")}.`;
    });
  },
  auto(b) { start(b, AUTO, false); },
  hunt(b) { start(b, HUNT, true); },
  "auto-stop": b => press(b.id, "fight", AUTO_STOP.route, () => ""),
  cancel: b => press(b.id, "fight", "/combat/cancel-target", reply => reply.target?.name ? `Targeted ${esc(reply.target.name)} again.` : "Target cleared."),
  exit: b => press(b.id, "fight", "/combat/exit", reply => reply.inCombat === true ? "Still in combat." : "Left combat."),
};
function start(b, command, everywhere) {
  const to = aim(b, everywhere);
  if (to) press(b.id, "fight", `${command.route}${to.ids.length ? `?maps=${to.ids.map(m => m.id).join(",")}` : ""}`, () => `${command.label} started${to.name ? ` on ${esc(to.name)}` : ""}.`);
}
export const pressed = (b, name) => ACTS[name]?.(b);
export function skill(b, slot) {
  press(b.id, "skills", `/skills/use?index=${slot}`, reply => reply.used === true ? `Pressed ${esc(reply.name || `skill ${slot}`)}.` : missed(reply), { as: `skill ${slot}` });
}

// Game options -------------------------------------------------------------------------------------

const as = name => `option ${name}`;
const current = name => now.sending.has(name) ? now.sending.get(name) : now.options.value?.[name];
const waits = (b, name) => slow(b, [["/game/options", as(name)]]);
// The spinner is always in its place: putting one before a field would take the focus off it.
function switchHtml(b, [name, label, about]) {
  const sent = now.sending.has(name), id = `game-${name}`;
  return `<div class="opt" data-key="${name}"><label for="${id}">${label}${about ? `<small>${about}</small>` : ""}</label><i class="spin"${sent ? "" : " hidden"}></i><input type="checkbox" role="switch" class="switch" id="${id}" data-game="${name}"${current(name) === true ? " checked" : ""}${sent ? ' aria-busy="true"' : ""}>${waits(b, name) || said(name)}</div>`;
}
function numberHtml(b, [name, label, about]) {
  const sent = now.sending.has(name), id = `game-${name}`;
  return `<div class="opt" data-key="${name}"><label for="${id}">${label}<small id="${id}-about">${about}</small></label><i class="spin"${sent ? "" : " hidden"}></i><input type="text" inputmode="numeric" id="${id}" data-number="${name}" value="${esc(now.typed.get(name) ?? current(name) ?? "")}" aria-describedby="${id}-about" autocomplete="off" maxlength="6"${sent ? ' readonly aria-busy="true"' : ""}>${waits(b, name) || said(name)}</div>`;
}
function gameHtml(b) {
  const title = "<h3>Game options</h3>";
  if (!now.options.value) return `<section data-key="game">${title}${problemHtml("the options", "options") || `<div class="waiting" role="status" aria-label="Reading the game options"><i></i><i></i></div>`}</section>`;
  return `<section data-key="game">${title}${problemHtml("them again", "options")}<div class="opts">${DAILY.map(o => switchHtml(b, o)).join("")}<button type="button" class="opt more-options" data-key="more" data-do="more-options" aria-expanded="${more}" aria-controls="moreOptions"><span>${MORE.length + NUMBERS.length} more options</span>${icon("down")}</button></div>
    <div class="opts" id="moreOptions"${more ? "" : " hidden"}>${MORE.map(o => switchHtml(b, o)).join("")}${NUMBERS.map(o => numberHtml(b, o)).join("")}</div>
    <p class="quiet">Changes apply until Turu closes. Save them in Options › Game to keep them permanently.</p></section>`;
}
export function toggleMore() { more = !more; changed(); }

/** Sends one option, and shows what the bot's options are then: the answer, not the click. `note` is said once it's done. */
async function set(b, name, value, note = "") {
  const mine = now;
  if (mine.sending.has(name) || !record(mine.options.value)) return;
  mine.sending.set(name, value);
  // An answer still on its way was made before this.
  Object.assign(mine.options, { asking: null, turn: mine.options.turn + 1 });
  const reply = await press(b.id, name, "/game/options", () => note, { payload: { [name]: value }, as: as(name) });
  mine.sending.delete(name);
  mine.typed.delete(name);
  // Only this one: answers may come in another order than they were made.
  if (record(reply)) mine.options.value = { ...mine.options.value, [name]: reply[name] };
  // The section was left for another bot's and opened again: what it read may be from before this.
  if (mine !== now && now.id === b.id) Object.assign(now.options, { key: null, asking: null, turn: now.options.turn + 1 });
  // A field in focus isn't patched: it would keep, and send again, what was refused.
  const field = mine === now && document.querySelector(`[data-number="${name}"]`);
  if (field) field.value = String(current(name) ?? "");
  changed();
}
export function toggle(b, field) {
  const name = field.dataset.game;
  if (now.sending.has(name)) { field.checked = current(name) === true; return; }
  set(b, name, field.checked);
}
/** A number is sent as it's left or with Enter, within what it takes. */
export function number(b, field) {
  const name = field.dataset.number, [, label, , least, most] = NUMBERS.find(n => n[0] === name), text = field.value.trim();
  if (now.sending.has(name)) return;
  if (!/^-?\d+$/.test(text)) {
    cancelNumber(field);
    tell(name, `${label} must be a whole number between ${least} and ${most}.`, true);
    return;
  }
  const value = Math.min(most, Math.max(least, Number(text)));
  field.value = String(value);
  now.typed.delete(name);
  const note = value === Number(text) ? "" : `${label} must be between ${least} and ${most} — set to ${value}.`;
  if (value !== current(name)) set(b, name, value, note);
  else tell(name, note);
}
export function cancelNumber(field) {
  now.typed.delete(field.dataset.number);
  field.value = String(current(field.dataset.number) ?? "");
  changed();
}
export function typeNumber(field) { now.typed.set(field.dataset.number, field.value); changed(); }

// The section --------------------------------------------------------------------------------------

/** What a Turu from before these controls can do: join, go home and Auto Attack. */
function olderMove(b) {
  const s = b.snapshot;
  return `<section><h3>Move</h3>
    <form id="join" class="fields"><label class="wide">Map<input type="text" name="map" class="priv" data-keep placeholder="${esc(roomless(s.map) || "battleon")}" autocomplete="off" autocapitalize="none" spellcheck="false" required></label><label class="pick">Cell<input type="text" name="cell" data-keep placeholder="Enter" autocomplete="off" spellcheck="false"></label><label class="pick">Pad<input type="text" name="pad" data-keep placeholder="Spawn" autocomplete="off" spellcheck="false"></label>${button(b, { label: "Join", route: "/map/join", icon: "pin", look: "" }, { submit: true })}</form>
    <p class="quiet">Currently in <b>${mapHtml(s.map)}</b> (${esc(s.cell)}). Add a room number to pick a room, e.g. battleon-1234.</p>${button(b, HOUSE)}</section>`;
}
function olderFight(b) {
  const s = b.snapshot;
  return `<section>${fightTitle(b)}${targetHtml(s)}
    ${s.auto ? button(b, { ...AUTO_STOP, label: `Stop ${s.auto}` }) : applies[AUTO.route](b) ? button(b, AUTO) : `<p class="quiet">${scriptRuns(b) ? "A script is handling combat. Stop it to use Auto Attack." : ""}</p>`}</section>`;
}
/** Where nothing can be changed: what can be read. */
function readable(b, why) {
  const s = b.snapshot, read = can(b, "gameOptions") && now.id === b.id ? now.options.value : null;
  const rows = read ? [...DAILY, ...MORE].map(([name, label]) => [label, read[name] === true ? "On" : "Off"]).concat(NUMBERS.map(([name, label]) => [label, esc(read[name])])) : [];
  return `<p class="aside">${esc(why)}</p>
    <section><h3>Location</h3><p>${mapHtml(s.map)}, ${esc(s.cell)}, ${esc(s.pad)}</p></section>
    <section>${fightTitle(b)}${targetHtml(s)}</section>
    ${rows.length ? `<section><h3>Game options</h3><dl class="opts">${rows.map(([k, v]) => `<div><dt>${k}</dt><dd>${v}</dd></div>`).join("")}</dl></section>` : ""}`;
}
// Raw packet sender (opt-in via Allow Raw Packets) ------------------------------------------------

function rawPacketHtml(b) {
  if (!canRawPackets(b)) return "";
  const r = now.raw;
  const kinds = RAW_KINDS[r.target] ?? RAW_KINDS.server;
  const placeholder = r.target === "client" && r.kind === "json" ? '{"t":"xt","b":{"r":-1,"o":{}}}' : "%xt%zm%...%";
  const hist = rawHistory.length ? `<div class="raw-hist"><div class="raw-hist-head"><span>Recent packets</span><button type="button" class="link" data-do="raw-clear">Clear</button></div>
    <ul>${rawHistory.map((item, i) => `<li><button type="button" data-raw-pick="${i}"><span class="raw-tag">${esc(item.target)} · ${esc(item.kind)}</span><code class="priv">${esc(item.packet)}</code></button></li>`).join("")}</ul></div>` : "";
  return `<section class="raw-packet" data-key="raw-packet">
    <button type="button" class="opt raw-packet-toggle" data-do="raw-packet" aria-expanded="${rawOpen}" aria-controls="rawPacketBody"><span>Raw packet</span>${icon("down")}</button>
    <div id="rawPacketBody" class="raw-body"${rawOpen ? "" : " hidden"}>
      <p class="quiet">Sends a packet directly to the server or client. Malformed packets can disconnect the account.</p>
      <form id="rawPacket" class="raw-form">
        <div class="raw-row">
          <div class="seg" role="group" aria-label="Packet destination">
            <button type="button" data-raw-target="server" aria-pressed="${r.target === "server"}">To server</button>
            <button type="button" data-raw-target="client" aria-pressed="${r.target === "client"}">To client</button>
          </div>
          <label class="raw-kind"><span>Format</span><select data-raw="kind">${kinds.map(([v, label]) => `<option value="${esc(v)}"${v === r.kind ? " selected" : ""}>${esc(label)}</option>`).join("")}</select></label>
        </div>
        <div class="raw-send">
          <label class="raw-input"><span class="sr">Packet</span><input type="text" class="mono priv" data-raw="packet" value="${esc(r.packet)}" placeholder="${esc(placeholder)}" maxlength="16384" autocomplete="off" autocapitalize="none" spellcheck="false" required></label>
          ${button(b, { label: "Send", route: "/packet/send", icon: "send", look: "pri" }, { submit: true })}
        </div>
      </form>
      ${said("rawPacket")}
      ${hist}
    </div>
  </section>`;
}
export function toggleRawPacket() { rawOpen = !rawOpen; changed(); }
export function setRawTarget(target) {
  if (target !== "server" && target !== "client") return;
  if (now.raw.target === target) return;
  now.raw.target = target;
  now.raw.kind = RAW_KINDS[target][0][0];
  changed();
}
export function editRaw(field) {
  now.raw[field.dataset.raw] = field.value;
  if (field.dataset.raw === "kind") changed();
}
export function pickRawHistory(index) {
  const item = rawHistory[index];
  if (!item) return;
  now.raw = { target: item.target, kind: item.kind, packet: item.packet };
  rawOpen = true;
  changed();
  const input = document.querySelector('#rawPacket [data-raw="packet"]');
  if (input) { input.value = item.packet; input.focus(); }
}
export function clearRawHistory() {
  rawHistory = [];
  savePacketHistory();
  changed();
}
async function sendRawPacket(b) {
  const mine = now;
  const { target, kind, packet } = mine.raw;
  if (!packet.trim()) {
    tell("rawPacket", "Enter a packet first.", true);
    document.querySelector('#rawPacket [data-raw="packet"]')?.focus();
    return;
  }
  const reply = await press(b.id, "rawPacket", "/packet/send", () => `Sent to ${target} (${esc(kind)}).`, { payload: { packet, target, kind } });
  if (reply?.sent) {
    rawHistory = [{ target, kind, packet }, ...rawHistory.filter(x => !(x.target === target && x.kind === kind && x.packet === packet))].slice(0, MAX_PACKET_HISTORY);
    savePacketHistory();
    if (mine === now && mine.raw.packet === packet) {
      mine.raw.packet = "";
      const input = document.querySelector('#rawPacket [data-raw="packet"]');
      if (input) input.value = "";
    }
    changed();
  }
}

export function controlHtml(b) {
  const why = readOnly(b), s = b.snapshot;
  if (now.id !== b.id) now = fresh(b.id);
  if (!b.online) return `${why ? `<p class="aside">${esc(why)}</p>` : ""}<p class="quiet">This bot is offline. Controls will be available once it's running again.</p>`;
  if (why) return inGame(b) ? readable(b, why) : `<p class="aside">${esc(why)}</p>`;
  if (s?.state === "loggedOut") return `<section><h3>Logged out</h3><p class="quiet">Log in to move it, fight or start its script.</p>${button(b, LOGIN)}</section>`;
  if (!inGame(b)) return `<p class="quiet">The game isn't loaded yet.</p>`;
  const scriptGuard = scriptRuns(b)
    ? `<p class="aside warn" data-key="scriptGuard"><span><strong>${esc(s.script.name ?? "A script")}</strong> is running — manual controls may conflict with it.</span> ${button(b, STOP)}</p>`
    : "";
  const holdNote = s?.manualHold
    ? `<p class="aside" data-key="manualHold"><span>Manual hold is active — external drivers won't start jobs on this bot.</span> ${button(b, MANUAL_RELEASE, { filled: false })}</p>`
    : "";
  return `${scriptGuard}${holdNote}${can(b, "goto") ? moveHtml(b) : can(b, "move") ? olderMove(b) : ""}${can(b, "fight") ? fightHtml(b) : can(b, "auto") ? olderFight(b) : ""}${can(b, "gameOptions") ? gameHtml(b) : ""}
    <section data-key="account"><h3>Account</h3><div class="acts">${button(b, RELOGIN)}${button(b, LOGOUT)}</div></section>${rawPacketHtml(b)}`;
}

/** A field of the forms was typed in or chosen from. */
export function edit(field) {
  const name = field.dataset.form, f = now.form, b = byId(now.id);
  const jumped = b?.snapshot && jumps(b);
  f[name] = field.value;
  if (name === "cell" && sameText(f.cell, "Enter")) f.pad = null;
  // Its cell field turned from a list into text, or back: a cell of one map isn't one of another.
  if (name === "map" && b?.snapshot && jumps(b) !== jumped) Object.assign(f, { cell: "", pad: null });
  changed();
}
export function submit(form) {
  const b = byId(now.id);
  if (!b?.snapshot) return;
  if (form.id === "rawPacket") sendRawPacket(b);
  else (form.id === "move" ? move : goTo)(b);
}
