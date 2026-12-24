// The Vault section: a bot's bag and bank, its loadouts, what lies on the ground and its quests.
// The stream says only how full the bag is and how many drops wait, so the rest is read when the
// section opens, when a tab of it does, and when the stream shows that something changed.

import { app, botPath, get } from "./api.js";
import { SLOW_MS, button, send, sentAt } from "./commands.js";
import { LOGIN, byId, inGame, machineOf, nameOf, readOnly, scriptRuns } from "./model.js";
import { $, ask, esc, fill, fmt, icon, plural, span, toast, who } from "./ui.js";

/** While a script farms, the stream shows a change every second: no read goes out sooner after the last one of its kind. */
const READ_GAP_MS = 5000;
/** The chips over the bag and the bank: [id, label, whether an item is one]. */
const KINDS = [
  ["all", "All", () => true], ["weapon", "Weapons", i => i.slot === "weapon"], ["class", "Classes", i => i.slot === "class"], ["armor", "Armor", i => i.slot === "armor"],
  ["helm", "Helms", i => i.slot === "helm"], ["cape", "Capes", i => i.slot === "cape"], ["pet", "Pets", i => i.slot === "pet"],
  ["misc", "Misc", i => !["weapon", "class", "armor", "helm", "cape", "pet"].includes(i.slot)], ["ac", "AC", i => i.ac], ["equipped", "Equipped", i => i.equipped],
];
const { compare } = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });
const byName = (a, b) => compare(a.name, b.name);
const ORDERS = { name: ["Name", byName], amount: ["Amount", (a, b) => b.quantity - a.quantity || byName(a, b)], level: ["Level", (a, b) => b.level - a.level || byName(a, b)], type: ["Type", (a, b) => compare(a.category, b.category) || byName(a, b)] };

let changed = () => {};
export const wire = f => { changed = f; };

// What's kept ------------------------------------------------------------------------------------

const unread = () => ({ key: null, asking: null, turn: 0, at: -Infinity, value: null, problem: "" });
const fresh = id => ({
  id, reads: { bag: unread(), bank: unread(), sets: unread(), drops: unread(), quests: unread() },
  /** What each list is narrowed to. */
  shows: { bag: { q: "", kind: "all", order: "name" }, bank: { q: "", kind: "all", order: "name" } },
  /** The question open in a row: { place, title, text, ok, go }. */
  question: null,
  /** Where something was pressed -> what came of it: { text, bad, until }. */
  said: new Map(),
  /** The quest looked up: { id, asking, found, problem }. */
  lookup: { id: "", asking: false, found: null, problem: "" },
  /** The quest whose reward has to be chosen. */
  choosing: null, reward: 0,
  /** The bag and the bank as they're listed, until what they're listed from changes. */
  listed: {},
});
let now = fresh(null), tab = "bag", shown = false;

// The answers as the page goes through them: they come from the bot's machine as they are.
const list = value => Array.isArray(value) ? value.filter(v => v && typeof v === "object") : [];
const number = value => Number.isFinite(Number(value)) ? Number(value) : 0;
const texts = value => (Array.isArray(value) ? value : []).map(String);
const tidyItem = i => ({
  id: number(i.id), name: String(i.name ?? ""), category: String(i.category ?? ""), slot: String(i.slot ?? "").toLowerCase(),
  quantity: number(i.quantity), max: number(i.maxStack), level: number(i.enhancementLevel), enhancement: String(i.enhancement ?? ""),
  equipped: i.equipped === true, ac: i.ac === true,
});
const tidyNeeds = value => list(value).map(r => ({ name: String(r.name ?? ""), quantity: number(r.quantity), have: number(r.have), temp: r.temp === true }));
const tidyQuest = q => ({
  id: number(q.id), name: String(q.name ?? ""), level: number(q.level), member: q.member === true, ready: q.completable === true,
  needs: tidyNeeds(q.requirements), rewards: list(q.rewards).map(r => ({ id: number(r.id), name: String(r.name ?? "") })).filter(r => r.name),
});
const READERS = {
  bag: async id => list((await get(botPath(id, "/inventory?container=inventory&full=1"))).inventory?.items).map(tidyItem),
  // What the game sent this session, or what Turu wrote down the last time it did: wearable items only.
  bank: async id => {
    const { bank } = await get(botPath(id, "/inventory?container=bank&full=1"));
    if (bank?.loaded === true) return { loaded: true, asOf: number(bank.asOf), used: number(bank.used), slots: number(bank.slots), items: list(bank.items).map(tidyItem) };
    const gear = await get(botPath(id, "/gear"));
    return { loaded: false, asOf: number(gear.bankAsOf), items: list(gear.items).filter(i => i.where === "bank").map(i => ({ ...tidyItem(i), quantity: 1 })) };
  },
  sets: async id => {
    const read = await get(botPath(id, "/loadouts"));
    return {
      problems: texts(read.problems),
      list: list(read.loadouts).map(l => ({ id: String(l.id ?? ""), name: String(l.name ?? ""), source: String(l.source ?? ""), worn: l.worn === true, items: list(l.items).map(i => ({ name: String(i.name ?? ""), place: String(i.place ?? "") })) })),
    };
  },
  drops: async id => {
    const [drops, bag] = await Promise.all([get(botPath(id, "/drops")), get(botPath(id, "/inventory?container=temp"))]);
    return {
      items: list(drops.items).map(tidyItem), refused: new Set(Array.isArray(drops.refused) ? drops.refused : []), temp: list(bag.temp?.items).map(tidyItem),
      takes: drops.running === true ? texts(drops.names) : [], rest: drops.running === true && drops.rejectElse === true,
      all: drops.acceptAll === true, ac: drops.acceptAc === true, none: drops.rejectAll === true,
    };
  },
  quests: async id => {
    const read = await get(botPath(id, "/quests"));
    return { list: list(read.quests).map(tidyQuest), auto: (Array.isArray(read.registered) ? read.registered : []).map(number) };
  },
};
/** The reads each tab shows. */
const NEEDS = { bag: ["bag", "sets"], bank: ["bank"], drops: ["drops"], quests: ["quests"] };
/** What the stream says that makes a read old. */
const KEYS = {
  bag: s => `${s.inventory.used} ${s.stats.drops} ${s.stats.questsCompleted} ${s.class} ${(s.equipment ?? []).join()}`,
  bank: () => "",
  sets: s => `${s.class} ${(s.equipment ?? []).join()}`,
  drops: s => `${s.pendingDrops} ${s.stats.drops} ${s.stats.questsCompleted}`,
  quests: s => `${(s.quests ?? []).join()} ${s.stats.drops} ${s.stats.questsCompleted}`,
};

async function read(name, b) {
  const mine = now, at = mine.reads[name], key = KEYS[name](b.snapshot);
  if (at.key === key || at.asking != null || performance.now() - at.at < (at.key == null ? 0 : READ_GAP_MS)) return;
  at.asking = key;
  const turn = ++at.turn;
  let value = null, problem = "";
  try { value = await READERS[name](b.id); } catch (e) { problem = e.message; }
  // An answer for another bot, or one a command has made old.
  if (mine !== now || turn !== at.turn) return;
  // Kept with its key when it failed too, or it would be asked for again every second.
  Object.assign(at, { key, asking: null, at: performance.now(), problem });
  if (value) at.value = value;
  changed();
}
/** What was read of these is old: what's there stays until the new answer is. */
function old(names = Object.keys(now.reads), of = now) {
  for (const name of names) Object.assign(of.reads[name], { key: null, asking: null, turn: of.reads[name].turn + 1 });
}
const answers = b => b.online && ["playing", "dead"].includes(b.snapshot?.state) && !b.snapshot.relogging;

/** Reads what the open section needs of `b`; with null, the section isn't open. A bot that's offline or logged out has nothing to show and counts as closed, so it's read again once it's back. */
export function sync(b) {
  const drawn = !!b && inGame(b), opened = drawn && !shown;
  shown = drawn;
  if (!drawn) { now.question = null; return; }
  if (now.id !== b.id) now = fresh(b.id);
  else if (opened) old();
  if (!answers(b)) return;
  // The other tabs' names say how old the bank is and which quests are ready, so those are read once.
  for (const name of Object.keys(now.reads)) if (NEEDS[tab].includes(name) || ["bank", "quests"].includes(name) && now.reads[name].at < 0) read(name, b);
}
export function again(name) { if (now.reads[name]) { old([name]); changed(); } }

// Saying how it went -------------------------------------------------------------------------------

/** A reason as it came, as a sentence. */
const sentence = text => { const t = String(text).trim(); return `${t.charAt(0).toUpperCase()}${t.slice(1)}`.replace(/[^.!?]$/, "$&."); };
function tell(place, text, bad = false) {
  if (text) now.said.set(place, { text, bad, until: performance.now() + (bad ? 15000 : 8000) });
  else now.said.delete(place);
  changed();
}
function live(place) {
  const a = now.said.get(place);
  if (a && performance.now() > a.until) now.said.delete(place);
  return now.said.get(place);
}
/** Always there, so that a screen reader hears what comes into it. */
const said = place => { const a = live(place); return `<p class="said${a?.bad ? " bad" : ""}" role="status" data-key="said ${place}">${esc(a?.text ?? "")}</p>`; };

/** The tab each place something is pressed in is on, by its first word. */
const TAB_OF = { bag: "bag", sets: "bag", bank: "bank", load: "bank", drop: "drops", drops: "drops", quest: "quests", accept: "quests" };
/** The reads a command makes old, by how its route starts. */
const CHANGES = [["/loadout/save", ["sets"]], ["/drops/", ["drops", "bag", "quests"]], ["/quest", ["quests", "drops", "bag"]], ["", ["bag", "bank", "sets"]]];
/**
 * Sends a command. `done` says what came of it: { text }, with `here` for beside what was pressed
 * and not in a toast (which then starts with what it's `of`), and `bad` when it didn't happen. `stops` is how to ask before a script is stopped for it.
 */
async function press(b, place, route, as, done, stops = null) {
  const mine = now, [, changes] = CHANGES.find(([start]) => route.startsWith(start));
  // Of the bot it was sent to, opened again since or not.
  const stale = () => { old(changes, mine); if (now !== mine && now.id === b.id) old(changes); };
  const seen = () => mine === now && shown && TAB_OF[place.split(" ")[0]] === tab;
  mine.question = null;
  tell(place, "");
  try {
    const reply = await send(b.id, route, undefined, true, as);
    if (!reply) return null;
    stale();
    const { text, here = false, bad = false, of = "" } = done(reply);
    if (text && here && seen()) tell(place, text, bad);
    else if (text) toast(`${of ? `${of}: ` : ""}${text}`, { name: nameOf(b), bad });
    changed();
    return reply;
  } catch (e) {
    // It may have got part of the way.
    stale();
    // A script that started meanwhile, or a playlist between two of its scripts.
    if (stops && seen() && /script is running/i.test(e.message)) question(b, place, stops);
    else if (seen()) tell(place, sentence(e.message), true);
    else toast(sentence(e.message), { name: nameOf(b), bad: true });
    return null;
  }
}
/** Sends what a script would have to stop for: asks in the row first when one runs. */
function gear(b, place, route, as, verb, done) {
  const stops = { title: `Stop the script and ${verb}?`, ok: verb, go: () => press(b, place, `${route}${route.includes("?") ? "&" : "?"}stop=1`, as, done) };
  if (scriptRuns(b)) question(b, place, stops);
  else press(b, place, route, as, done, stops);
}
function question(b, place, { title, ok, go }) {
  const script = b.snapshot?.script.name;
  now.said.delete(place);
  now.question = { place, title, text: `${script ? `${script} is` : "A script is"} running and will stay stopped afterward.`, ok: `Stop and ${ok.split(" ")[0]}`, go };
  changed();
  document.querySelector(".stops [data-act=no]")?.focus();
}
const questionHtml = place => now.question?.place !== place ? "" : `<div class="stops" role="group" aria-label="${esc(now.question.title)}" data-key="question"><p><b>${esc(now.question.title)}</b><span>${esc(now.question.text)}</span></p><div class="acts"><button type="button" class="btn" data-act="no">Cancel</button><button type="button" class="btn pri" data-act="yes">${esc(now.question.ok)}</button></div></div>`;
const also = reply => reply.stoppedScript ? ` ${reply.stoppedScript} is stopped.` : "";

// Pieces -------------------------------------------------------------------------------------------

/** A button this module carries out; `name` is also what its command goes by on its way. */
function act(b, name, label, { look = "", about = "" } = {}) {
  const sent = sentAt(b.id, "", name);
  return `<button type="button" class="btn ${look}" data-key="${esc(name)}" data-act="${esc(name)}"${about ? ` aria-label="${esc(about)}"` : ""}${sent != null ? ' aria-busy="true"' : ""}><span>${esc(label)}</span></button>`;
}
/** "Waiting for vps-1" under what was pressed, when one of these takes long. */
const slow = (b, names) => names.some(name => performance.now() - (sentAt(b.id, "", name) ?? Infinity) > SLOW_MS) ? `<p class="said" role="status">Waiting for ${esc(machineOf(b))}</p>` : "";
/** What's under a row: the question, how it went, or whom it waits for. */
function under(b, place, names) {
  const a = live(place);
  return questionHtml(place) || (a ? `<p class="said${a.bad ? " bad" : ""}" role="alert">${esc(a.text)}</p>` : slow(b, names));
}
const waiting = what => `<div class="waiting" role="status" aria-label="Reading ${what}"><i></i><i></i><i></i></div>`;
const problem = (name, what) => now.reads[name].problem ? `<p class="said bad" role="status">Couldn't load ${what}: ${esc(sentence(now.reads[name].problem))} <button type="button" class="link" data-again="${name}">Try again</button></p>` : "";
/** "Lv 100 Dauntless", "Dauntless", "Lv 100", or "" when unenhanced/non-wearable. */
const enhLabel = i => {
  if (!i.slot) return "";
  if (i.level > 0 && i.enhancement) return `Lv ${i.level} ${i.enhancement}`;
  if (i.enhancement) return i.enhancement;
  if (i.level > 0) return `Lv ${i.level}`;
  return "";
};
/** "Sword · Lv 100 Dauntless · AC", omitting unknown/unenhanced parts. */
const about = i => [i.category, enhLabel(i), i.ac && "AC"].filter(Boolean).map(esc).join(" · ");
const amount = i => i.max > 1 ? `${fmt(i.quantity)} / ${fmt(i.max)}` : i.quantity > 1 ? fmt(i.quantity) : "";
const row = (b, place, i, acts, names = [], extra = "") => `<li data-key="${esc(place)}"><b>${esc(i.name)}</b><span>${about(i)}${extra}</span><em>${amount(i)}</em><div class="acts">${acts}</div>${under(b, place, names)}</li>`;

// The bag and the bank -----------------------------------------------------------------------------

/** The items as the list is narrowed and ordered: kept, since the page is drawn every second and a bank has over a thousand. */
function listed(name, items) {
  const f = now.shows[name], q = f.q.trim().toLowerCase(), key = `${f.kind} ${f.order} ${q}`, at = now.listed[name];
  if (at?.items === items && at.key === key) return at.left;
  const is = KINDS.find(k => k[0] === f.kind)[2], left = items.filter(i => is(i) && (!q || `${i.name} ${i.category} ${i.enhancement} ${enhLabel(i)}`.toLowerCase().includes(q) || String(i.id) === q)).sort(ORDERS[f.order][1]);
  now.listed[name] = { items, key, left };
  return left;
}
function listHtml(b, name, items, acts) {
  const f = now.shows[name], q = f.q.trim(), kinds = KINDS.filter(([id]) => id !== "equipped" || name === "bag"), left = listed(name, items);
  const none = !items.length ? (name === "bag" ? "Your bag is empty." : "Your bank is empty.") : q ? `No items in your ${name} match “${esc(q)}”.` : `No ${name} items in this category.`;
  return `<div class="narrow" data-key="narrow"><label class="search">${icon("search")}<span class="sr">Search ${name}</span><input type="search" data-vault="q" value="${esc(f.q)}" placeholder="Search ${name}" autocomplete="off" spellcheck="false"></label>
      <label class="order"><span class="sr">Sort by</span><select data-vault="order">${Object.entries(ORDERS).map(([id, [label]]) => `<option value="${id}"${id === f.order ? " selected" : ""}>${label}</option>`).join("")}</select></label>
      <div class="chips" role="group" aria-label="Category">${kinds.map(([id, label]) => `<button type="button" data-key="${id}" data-act="kind ${id}" aria-pressed="${id === f.kind}">${label}</button>`).join("")}</div></div>
    ${left.length ? `<ul class="items" data-key="items">${left.map(i => row(b, `${name} ${i.id}`, i, acts(i), [`equip ${i.id}`, `bank ${i.id}`, `withdraw ${i.id}`])).join("")}</ul>` : `<p class="quiet" data-key="none">${none}</p>`}`;
}
const worn = '<span class="worn">Equipped</span>';
function bagHtml(b, may) {
  const items = now.reads.bag.value;
  const acts = i => i.equipped ? worn : !may ? "" : `${i.slot ? act(b, `equip ${i.id}`, "Equip", { about: `Equip ${i.name}` }) : ""}${act(b, `bank ${i.id}`, "To bank", { about: `${i.name} to the bank` })}`;
  return `${setsHtml(b, may)}${problem("bag", "the bag")}${items ? listHtml(b, "bag", items, acts) : now.reads.bag.problem ? "" : waiting("the bag")}`;
}
const bankAge = value => { const age = app.state.now - value.asOf; return !value.asOf ? "" : age < 120000 ? "just now" : `${span(age)} ago`; };
function bankHtml(b, may) {
  const { value } = now.reads.bank;
  if (!value) return problem("bank", "the bank") || waiting("the bank");
  const age = bankAge(value), load = may ? act(b, "load", value.loaded ? "Reload" : "Load bank", { look: value.loaded || value.items.length ? "" : "pri" }) : "";
  const text = value.loaded ? `${fmt(value.used)}${value.slots ? ` / ${fmt(value.slots)}` : ""} slots used. Loaded ${age || "this session"}.`
    : age ? `Showing wearable items cached ${age}. Click Load bank to see everything.`
    : "Your bank hasn't been loaded yet. Click Load bank to open and read it.";
  const acts = i => may ? `${i.slot ? act(b, `equip ${i.id}`, "Equip", { about: `Equip ${i.name}` }) : ""}${act(b, `withdraw ${i.id}`, "To bag", { about: `${i.name} to the bag` })}` : "";
  return `<div class="title" data-key="bank state"><p class="quiet">${text}</p>${load}</div>${under(b, "load", ["load"])}${problem("bank", "it again")}${value.loaded || value.items.length ? listHtml(b, "bank", value.items, acts) : ""}`;
}

// Loadouts -----------------------------------------------------------------------------------------

const SOURCES = [["account", "Loadouts"], ["army", "Army"], ["cbo", "CoreBots"]];
const lacks = set => set.items.filter(i => i.place === "missing").map(i => i.name);
function setHtml(b, set, may) {
  const missing = lacks(set), title = set.items.map(i => i.name).join(", ");
  const label = `<span>${esc(set.name)}</span>${missing.length ? `<small>${missing.length} missing</small>` : ""}`;
  if (set.worn || !may) return `<span class="set${set.worn ? " worn" : ""}" data-key="${esc(set.id)}" title="${esc(title)}">${set.worn ? icon("check") : ""}${label}${set.worn ? '<span class="sr">, equipped</span>' : ""}</span>`;
  const sent = sentAt(b.id, "", `set ${set.id}`);
  return `<button type="button" class="btn" data-key="${esc(set.id)}" data-act="set ${esc(set.id)}" title="${esc(title)}"${sent != null ? ' aria-busy="true"' : ""}>${label}</button>`;
}
function setsHtml(b, may) {
  const { value } = now.reads.sets, sets = value?.list ?? [];
  const groups = SOURCES.map(([source, label]) => [label, sets.filter(s => s.source === source)]).filter(([, of]) => of.length);
  const rows = groups.map(([label, of]) => `<div class="sets" data-key="${label}" role="group" aria-label="${label}"><h3>${label}</h3>${of.map(s => setHtml(b, s, may)).join("")}</div>`).join("");
  const none = !value && !now.reads.sets.problem ? `<div class="sets" data-key="none"><h3>Loadouts</h3><p class="quiet" role="status">Loading…</p></div>` : value && !groups.length ? `<div class="sets" data-key="none"><h3>Loadouts</h3><p class="quiet">No loadouts yet. ${may ? "Use Save current to save your equipped gear." : ""}</p></div>` : "";
  const acts = may ? `<div class="acts" data-key="acts">${act(b, "save", "Save current")}${act(b, "misc", "Bank AC misc")}</div>` : "";
  return `<div class="loadouts" data-key="sets"><div>${rows || none}</div>${acts}</div>
    ${questionHtml("sets") || `${said("sets")}${slow(b, ["misc", "save", ...sets.map(s => `set ${s.id}`)])}`}${problem("sets", "the loadouts")}${(value?.problems ?? []).map(p => `<p class="said bad">${esc(sentence(p))}</p>`).join("")}`;
}
/** What didn't go on, of an equip's report. */
const short = reply => [...texts(reply.missing).map(name => `${name} (not owned)`), ...list(reply.failed).map(f => `${f.item} (${f.reason})`)];
const equipped = (reply, name, whole) => {
  const missed = short(reply);
  if (missed.length) return { text: `${name} ${whole && texts(reply.equipped).length + texts(reply.alreadyWorn).length ? "was only partially equipped" : "couldn't be equipped"}: ${missed.join(", ")}.${also(reply)}`, here: true, bad: true };
  const from = texts(reply.fromBank).length ? " (withdrawn from bank)" : "";
  return { text: `${name} ${texts(reply.equipped).length ? `equipped${from}` : "is already equipped"}.${also(reply)}` };
};
async function saveSet(b) {
  const mine = now;
  const to = await fill("Save current loadout", "Save your currently equipped gear as a reusable loadout.", `<label class="wide">Name<input type="text" name="name" required pattern=".*\\S.*" maxlength="64" autocomplete="off" value="${esc(b.snapshot?.class ?? "")}"></label><label class="pick">Scope<select name="to"><option value="account">This account</option><option value="army">All accounts</option></select></label>`, "Save");
  if (!to || mine !== now || !shown) return;
  const save = replace => press(b, "sets", `/loadout/save?${new URLSearchParams({ name: to.name, to: to.to, ...(replace ? { replace: 1 } : {}) })}`, "save", reply =>
    reply.saved === true ? { text: `Saved loadout "${to.name}".`, here: true } : reply.reason === "exists" ? {} : { text: sentence(reply.message ?? "Couldn't save loadout"), here: true, bad: true });
  const reply = await save(false);
  if (reply?.reason !== "exists") return;
  if (mine !== now || !shown) toast(`Couldn't save "${to.name}": a loadout with that name already exists.`, { name: nameOf(b), bad: true });
  else if (await ask(`Replace "${to.name}"?`, `A loadout named ${esc(to.name)} already exists. Overwrite it with your currently equipped gear?`, "Replace") && mine === now && shown) save(true);
}

// Drops --------------------------------------------------------------------------------------------

const names = (all, most = 6) => all.length > most ? `${all.slice(0, most).join(", ")} and ${fmt(all.length - most)} more` : all.join(", ");
const dropReport = did => reply => {
  const left = list(reply.left), taken = texts(reply.picked), gone = texts(reply.rejected);
  const done = [taken.length && `Picked up ${names(taken)}.`, gone.length && `Rejected ${names(gone)}.`].filter(Boolean).join(" ");
  const rest = left.length ? `${done ? " " : ""}Not ${did}: ${names(left.map(l => `${l.item} (${l.reason})`))}.` : "";
  return { text: `${done}${rest}` || "No drops left.", here: true, bad: left.length > 0 };
};
function dropsHtml(b, may) {
  const { value } = now.reads.drops;
  if (!value) return problem("drops", "the drops") || waiting("the drops");
  const { items, temp } = value;
  const does = value.all ? "Accept All Drops is on — Turu picks up everything." : value.none ? "Reject All Drops is on — Turu rejects unlisted drops."
    : [value.ac && "Accept AC Drops is on.", value.takes.length && `The script automatically picks up ${names(value.takes)}${value.rest ? " and rejects the rest" : ""}.`].filter(Boolean).join(" ");
  const acts = may && items.length ? `<div class="acts">${act(b, "take-all", "Pick up all")}${act(b, "reject", "Reject all", { look: "dan" })}</div>` : "";
  return `<section data-key="ground"><div class="title"><h3>Pending drops</h3>${acts}</div>${said("drops")}${slow(b, ["take-all", "reject"])}${problem("drops", "drops")}
      ${items.length ? `<ul class="items">${items.map(i => row(b, `drop ${i.id}`, i, may ? act(b, `take ${i.id}`, "Pick up", { about: `Pick up ${i.name}` }) : "", [`take ${i.id}`], value.refused.has(i.id) ? `${about(i) ? " · " : ""}refused last time` : "")).join("")}</ul>` : `<p class="quiet">No pending drops.</p>`}${does ? `<p class="quiet">${esc(does)}</p>` : ""}</section>
    <section data-key="temp"><h3>Temporary items</h3>${temp.length ? `<ul class="items">${temp.sort(byName).map(i => row(b, `temp ${i.id}`, i, "")).join("")}</ul>` : `<p class="quiet">No temporary items. Quest items that disappear on logout will appear here.</p>`}</section>`;
}

// Quests -------------------------------------------------------------------------------------------

function questHtml(b, q, auto, may) {
  const place = `quest ${q.id}`, choosing = may && q.ready && now.choosing === q.id;
  const acts = may ? `${q.ready ? act(b, `hand-in ${q.id}`, "Turn in", { look: "pri", about: `Turn in ${q.name}` }) : ""}${auto ? act(b, `manual ${q.id}`, "Stop repeating", { about: `Stop repeating ${q.name}` }) : ""}${act(b, `abandon ${q.id}`, "Abandon", { about: `Abandon ${q.name}` })}` : "";
  const choose = choosing ? `<div class="fields choose"><label class="wide">Choose a reward<select data-vault="reward">${q.rewards.map(r => `<option value="${r.id}"${r.id === now.reward ? " selected" : ""}>${esc(r.name)}</option>`).join("")}</select></label>${act(b, `hand-in-for ${q.id}`, "Turn in", { look: "pri" })}</div>` : "";
  return `<li data-key="${place}"><div><b>${esc(q.name)}</b> <small>${q.id}</small>${q.ready ? '<span class="ok ready">Ready</span>' : ""}${auto ? "<small>Auto-repeat</small>" : ""}</div><div class="acts">${acts}</div>
    <ul class="needed">${q.needs.map(n => `<li class="${n.have >= n.quantity ? "ok" : ""}"><span>${esc(n.name)}${n.temp ? " <small>(Temp)</small>" : ""}</span><em>${fmt(n.have)} / ${fmt(n.quantity)}</em></li>`).join("")}</ul>${choose}${under(b, place, [`hand-in ${q.id}`, `hand-in-for ${q.id}`, `abandon ${q.id}`, `manual ${q.id}`])}</li>`;
}
function lookupHtml(b) {
  const l = now.lookup, q = l.found;
  const asks = q && [q.level > 1 && `level ${q.level}`, q.member && "members only"].filter(Boolean).join(", ");
  return `<section data-key="accept"><h3>Accept a quest</h3><form id="quest" class="fields" novalidate><label class="pick">Quest ID<input type="text" inputmode="numeric" data-vault="quest" value="${esc(l.id)}" placeholder="2857" autocomplete="off" maxlength="9"></label><button class="btn"${l.asking ? ' aria-busy="true"' : ""}><span>Look up</span></button></form>
    ${said("accept")}${l.problem ? `<p class="said bad" role="alert">${esc(l.problem)}</p>` : ""}${q ? `<div class="stops" data-key="found" role="group" aria-label="${esc(q.name)}"><p><b>${esc(q.name)}</b><span>${esc([`Quest ${q.id}`, asks, names(q.needs)].filter(Boolean).join(" · "))}</span></p><div class="acts">${act(b, `repeat ${q.id}`, "Auto-repeat")}${act(b, `accept ${q.id}`, "Accept", { look: "pri" })}</div></div>${slow(b, [`accept ${q.id}`, `repeat ${q.id}`])}` : l.problem ? "" : `<p class="quiet">We look up the quest name first because the game disconnects if you accept an invalid ID. Auto-repeat accepts and turns in the quest automatically.</p>`}</section>`;
}
function questsHtml(b, may) {
  const { value } = now.reads.quests;
  if (!value) return problem("quests", "quests") || waiting("quests");
  const quests = [...value.list].sort((a, b) => b.ready - a.ready || byName(a, b)), others = value.auto.filter(id => !quests.some(q => q.id === id));
  return `<section data-key="doing"><h3>Active quests</h3>${problem("quests", "quests")}${quests.length ? `<ul class="quests">${quests.map(q => questHtml(b, q, value.auto.includes(q.id), may)).join("")}</ul>` : `<p class="quiet">No active quests.</p>`}
      ${others.map(id => `<div class="title" data-key="auto ${id}"><p class="quiet">Quest ${id} is set to auto-repeat.</p>${may ? act(b, `manual ${id}`, "Stop repeating") : ""}</div>${under(b, `quest ${id}`, [`manual ${id}`])}`).join("")}</section>
    ${may ? lookupHtml(b) : ""}`;
}
/** A quest looked up is dealt with: the next one can be, unless it was typed already. */
function found(l, id) {
  if (l.found?.id === Number(id)) Object.assign(l, { id: "", found: null });
  changed();
}
async function look(b) {
  const l = now.lookup, mine = now, id = l.id.trim();
  Object.assign(l, { found: null, problem: "" });
  if (!/^\d+$/.test(id) || !Number(id)) {
    l.problem = "Enter a numeric Quest ID (from the wiki or a script).";
    changed();
    $("#quest input")?.focus();
    return;
  }
  l.asking = true;
  changed();
  try {
    const q = list((await get(botPath(b.id, `/quests/data?id=${Number(id)}`))).quests)[0];
    if (l.id.trim() !== id) return;
    if (q) l.found = { id: number(q.id), name: String(q.name ?? ""), level: number(q.level), member: q.member === true, needs: list(q.requirements).map(r => `${fmt(number(r.quantity))} ${r.name}`) };
    else l.problem = `Quest ${id} was not found.`;
  } catch (e) {
    if (l.id.trim() === id) l.problem = `Couldn't look up quest: ${sentence(e.message)}`;
  } finally {
    l.asking = false;
    if (mine === now) changed();
  }
}

// What each button does ----------------------------------------------------------------------------

const itemOf = (name, id) => (name === "bank" ? now.reads.bank.value?.items : now.reads[name].value?.items ?? now.reads[name].value)?.find(i => i.id === id);
const moved = (where) => reply => reply.moved === true ? { text: `Moved ${reply.item} to ${where}.${also(reply)}` } : { text: sentence(reply.message ?? "Couldn't move item") + also(reply), here: true, bad: true, of: reply.item };
const quest = done => reply => reply.done === true ? { text: done(reply) } : { text: sentence(reply.message ?? "Quest action failed"), here: true, bad: true, of: reply.name };
const ACTS = {
  no() { const { place } = now.question; now.question = null; changed(); focusRow(place); },
  yes() { const { place, go } = now.question; go(); focusRow(place); },
  kind(b, id) { now.shows[tab].kind = id; changed(); },
  equip(b, id) {
    const item = itemOf(tab, Number(id));
    if (item) gear(b, `${tab} ${id}`, `/equip?item=${id}`, `equip ${id}`, `equip ${item.name}`, reply => equipped(reply, item.name, false));
  },
  bank(b, id) {
    const item = itemOf("bag", Number(id));
    if (item) gear(b, `bag ${id}`, `/inventory/to-bank?item=${id}`, `bank ${id}`, `bank ${item.name}`, moved("bank"));
  },
  withdraw(b, id) {
    const item = itemOf("bank", Number(id));
    if (item) gear(b, `bank ${id}`, `/bank/to-inventory?item=${id}`, `withdraw ${id}`, `withdraw ${item.name}`, moved("bag"));
  },
  load: b => gear(b, "load", "/bank/load", "load", "load the bank", reply => ({ text: `The bank is loaded.${also(reply)}` })),
  misc: b => gear(b, "sets", "/bank/deposit-ac-misc", "misc", "bank AC misc items", reply => {
    const banked = texts(reply.banked), left = number(reply.left);
    const rest = left ? ` ${plural(left, "item remains", "items remain")} in your bag — click again to bank the rest.` : "";
    return { text: `${banked.length ? `Banked ${names(banked)}.` : left ? "Couldn't bank any items." : "No AC misc items to bank."}${rest}${also(reply)}`, here: true, bad: !banked.length && left > 0 };
  }),
  set(b, id) {
    const set = now.reads.sets.value?.list.find(s => s.id === id);
    if (set) gear(b, "sets", `/loadout/equip?name=${encodeURIComponent(id)}`, `set ${id}`, `equip ${set.name}`, reply => ({ ...equipped(reply, set.name, true), here: true }));
  },
  save: saveSet,
  take(b, id) { press(b, `drop ${id}`, `/drops/pickup?id=${id}`, `take ${id}`, reply => texts(reply.picked).length ? { text: `Picked up ${texts(reply.picked)[0]}.` } : { text: sentence(`It ${list(reply.left)[0]?.reason ?? "wasn't picked up"}`.replace(/^It the /, "The ")), here: true, bad: true, of: list(reply.left)[0]?.item }); },
  "take-all": b => press(b, "drops", "/drops/pickup-all", "take-all", dropReport("picked up")),
  async reject(b) {
    const items = now.reads.drops.value?.items ?? [], mine = now;
    if (!items.length || !await ask(`Reject ${plural(items.length, "drop")}?`, `${esc(names(items.map(i => i.name), 12))}. Rejected drops are gone permanently.`, "Reject", true) || mine !== now || !shown) return;
    press(b, "drops", `/drops/reject-all?ids=${items.map(i => i.id).join(",")}`, "reject", dropReport("rejected"));
  },
  async "hand-in"(b, id) {
    const mine = now, q = mine.reads.quests.value?.list.find(q => q.id === Number(id));
    const reply = await press(b, `quest ${id}`, `/quests/complete?id=${id}`, `hand-in ${id}`, quest(r => `Turned in ${r.name}.`));
    // A quest that gives one of several things is taken only with the one that's picked.
    if (mine === now && reply?.reason === "refused" && q?.rewards.length > 1) { now.choosing = Number(id); now.reward = q.rewards[0].id; changed(); }
  },
  "hand-in-for"(b, id) {
    const mine = now;
    press(b, `quest ${id}`, `/quests/complete?id=${id}&reward=${mine.reward}`, `hand-in-for ${id}`, quest(r => {
      if (mine.choosing === Number(id)) mine.choosing = null;
      return `Turned in ${r.name}.`;
    }));
  },
  async abandon(b, id) {
    const q = now.reads.quests.value?.list.find(q => q.id === Number(id)), mine = now;
    if (q && await ask(`Abandon ${q.name}?`, "Progress and temporary quest items may be lost.", "Abandon", true) && mine === now && shown) press(b, `quest ${id}`, `/quests/abandon?id=${id}`, `abandon ${id}`, quest(r => `Abandoned ${r.name}.`));
  },
  manual: (b, id) => press(b, `quest ${id}`, `/quest/unregister?id=${id}`, `manual ${id}`, () => ({ text: "Auto-repeat disabled. The quest may still be active." })),
  async accept(b, id) {
    const l = now.lookup, reply = await press(b, "accept", `/quests/accept?id=${id}`, `accept ${id}`, r => r.done === true ? { text: `Accepted ${r.name}.`, here: true } : { text: sentence(r.message ?? "Couldn't accept quest"), here: true, bad: true });
    if (reply?.done === true) found(l, id);
  },
  async repeat(b, id) {
    const l = now.lookup, name = l.found?.name ?? `Quest ${id}`, reply = await press(b, "accept", `/quest/register?id=${id}`, `repeat ${id}`, () => ({ text: `${name} is now set to auto-repeat.`, here: true }));
    if (reply) found(l, id);
  },
};
/** Focus goes back to the row a question was in, or to the button it was about. */
function focusRow(place) {
  const at = [...document.querySelectorAll(".section.vault [data-key]")].find(e => e.dataset.key === place);
  (at?.matches(".btn") ? at : at?.querySelector("button"))?.focus({ preventScroll: true });
}
/** `name` is a button's: what it does, then what with ("equip 1234"). */
export function pressed(b, name) {
  const [does, ...rest] = name.split(" ");
  ACTS[does]?.(b, rest.join(" "));
}
export function show(name) {
  tab = name;
  now.question = null;
  if (shown) old(NEEDS[tab]);
  changed();
}
export function edit(field) {
  const name = field.dataset.vault;
  if (name === "q" || name === "order") now.shows[tab][name] = field.value;
  else if (name === "reward") now.reward = Number(field.value);
  else if (name === "quest") Object.assign(now.lookup, { id: field.value, found: null, problem: "" });
  else return;
  changed();
}
export function submit() { const b = byId(now.id); if (b && !now.lookup.asking) look(b); }

// The section --------------------------------------------------------------------------------------

function tabsHtml(b) {
  const s = b.snapshot, { bank, quests } = now.reads;
  // Which are ready is as old as their read; how many there are, the stream says.
  const ready = (tab === "quests" || quests.key === KEYS.quests(s)) && quests.value?.list.filter(q => q.ready).length;
  const counts = {
    bag: s.inventory.slots ? `${fmt(s.inventory.used)} / ${fmt(s.inventory.slots)}` : "",
    bank: !bank.value ? "" : bankAge(bank.value) || (bank.value.loaded ? "" : "not loaded"),
    drops: fmt(s.pendingDrops), quests: ready ? `${fmt(ready)} ready` : fmt((s.quests ?? []).length),
  };
  return `<div class="tabs" role="tablist" aria-label="Vault" data-key="tabs">${[["bag", "Bag"], ["bank", "Bank"], ["drops", "Drops"], ["quests", "Quests"]].map(([id, label]) => `<button type="button" role="tab" id="vault-${id}" data-key="${id}" data-vault-tab="${id}" aria-selected="${id === tab}" aria-controls="vaultBody" tabindex="${id === tab ? 0 : -1}"><b>${label}</b><span>${counts[id]}</span></button>`).join("")}</div>`;
}
export function vaultHtml(b) {
  const s = b.snapshot;
  if (now.id !== b.id) now = fresh(b.id);
  if (!b.online) return `<p class="quiet">This bot is offline${b.lastSeen ? ` (last seen ${span(app.state.now - b.lastSeen)} ago)` : ""}. Bag and bank data will be available once it's running again.</p>`;
  if (s?.state === "loggedOut") return `<section><h3>Logged out</h3><p class="quiet">Log in to view bag, bank, drops, and quests.</p>${readOnly(b) ? "" : button(b, LOGIN)}</section>`;
  if (!inGame(b)) return `<p class="quiet">The game isn't loaded yet.</p>`;
  const why = readOnly(b), html = { bag: bagHtml, bank: bankHtml, drops: dropsHtml, quests: questsHtml }[tab](b, !why);
  return `${tabsHtml(b)}${why ? `<p class="aside" data-key="why">${esc(why)}</p>` : ""}<div id="vaultBody" role="tabpanel" aria-labelledby="vault-${tab}" data-key="${tab}">${html}</div>`;
}

// Several bots -------------------------------------------------------------------------------------

/**
 * Asks which loadout these bots put on. Answers { name, stop, ids } (the bots that have it), or
 * null. What each has is read while the window is already open.
 */
export async function chooseSet(bots) {
  const ok = $("#fillOk"), fields = $("#fillFields"), dialog = $("#fillDialog");
  if (dialog.open) return null;
  const read = new Map(), sets = new Map();
  const asked = fill(`Equip loadout: ${plural(bots.length, "bot")}`, bots.map(b => who(nameOf(b))).join(", "), `<p class="quiet" role="status">Loading loadouts…</p>`, "Equip");
  let open = true;
  asked.then(() => { open = false; ok.disabled = false; });
  ok.disabled = true;
  await Promise.all(bots.map(async b => { try { read.set(b.id, await READERS.sets(b.id)); } catch (e) { read.set(b.id, { list: [], failed: e.message }); } }));
  if (!open) return null;
  // One name is one choice, whether an account has its own of it or the army's; a role is another.
  for (const b of bots) for (const set of read.get(b.id).list) {
    const key = set.source === "cbo" ? set.id.toLowerCase() : set.name.toLowerCase();
    const at = sets.get(key) ?? { name: set.source === "cbo" ? set.id : set.name, label: set.source === "cbo" ? `${set.name} (CoreBots)` : set.name, of: new Map() };
    at.of.set(b.id, set);
    sets.set(key, at);
  }
  const choices = [...sets].sort(([, a], [, b]) => b.of.size - a.of.size || compare(a.label, b.label));
  if (!choices.length) {
    const failed = bots.map(b => [b, read.get(b.id).failed]).filter(([, why]) => why);
    fields.innerHTML = `<p class="quiet" role="status">${failed.length ? failed.map(([b, why]) => `${who(nameOf(b))}: ${esc(sentence(why))}`).join(" ") : "No loadouts saved yet. Use Save current in a bot's Vault to create one."}</p>`;
    await asked;
    return null;
  }
  fields.innerHTML = `<label class="wide">Loadout<select name="set">${choices.map(([key, at]) => `<option value="${esc(key)}">${esc(at.label)}${at.of.size < bots.length ? ` (${at.of.size} of ${bots.length} have it)` : ""}</option>`).join("")}</select></label><label class="tick"><input type="checkbox" name="stop">Stop running scripts first</label><ul class="lacks" id="fillLacks" role="status"></ul>`;
  const select = fields.querySelector("select"), stop = fields.querySelector("[name=stop]");
  const note = () => {
    const at = sets.get(select.value);
    const lines = bots.map(b => {
      const set = at.of.get(b.id), { failed } = read.get(b.id), missing = set ? lacks(set) : [], b2 = byId(b.id) ?? b;
      const why = failed ? `couldn't be loaded: ${failed}` : !set ? "doesn't have this loadout (will be skipped)" : [missing.length && `missing ${names(missing, 3)}`, scriptRuns(b2) && !stop.checked && "running a script (will be skipped)"].filter(Boolean).join("; ");
      return why && `<li>${who(nameOf(b))} ${esc(why)}</li>`;
    }).filter(Boolean);
    $("#fillLacks").innerHTML = lines.join("") || "<li>All selected bots have every item in this loadout.</li>";
  };
  select.addEventListener("change", note);
  stop.addEventListener("change", note);
  note();
  ok.disabled = false;
  select.focus();
  const answer = await asked, at = answer && sets.get(answer.set);
  return at ? { name: at.name, label: at.label, stop: answer.stop === true, ids: [...at.of.keys()] } : null;
}
/** Why a bot's equip didn't fully work, for the list of a selection. */
export const notAll = reply => { const missed = short(reply); return missed.length ? `missing: ${names(missed, 3)}` : ""; };
