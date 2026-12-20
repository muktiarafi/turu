// What's new since the page last looked, and whether someone wants to be told. No page and no
// browser in here: tools/monitor/news.test.mjs runs it in Node.

/** What to be told about: [id, label, what it means]. Machines aren't a bot's, so no bot overrides them. */
export const KINDS = [
  ["script", "Script stopped or failed", "Not when you stop it from this page"],
  ["gains", "No gains", "A script runs, but gained nothing for 20 minutes"],
  ["connection", "Disconnected or logged out", "Or the game, or the bot's Turu, stopped answering"],
  ["death", "Death", "The character died"],
  ["drops", "Item dropped", ""],
  ["machine", "Machine trouble", "Memory or CPU running out, as Needs you shows it"],
];
export const DROPS = [["off", "Never"], ["list", "Only these"], ["all", "Every item"]];
/** The kind each event of a bot is (bot/src/monitor/mod.rs, `EventKind`); the others are no news. */
const OF_EVENT = { scriptStopped: "script", scriptError: "script", death: "death", connectionLost: "connection", relogin: "connection", logout: "connection", drop: "drops" };

// What's wanted ----------------------------------------------------------------------------------

const USUAL = { script: true, gains: true, connection: true, death: false, drops: "off", machine: true };
const record = v => v && typeof v === "object" && !Array.isArray(v) ? v : {};
const wants = (from, usual) => Object.fromEntries(Object.entries(usual).map(([kind, was]) => {
  const is = record(from)[kind];
  return [kind, kind === "drops" ? (DROPS.some(d => d[0] === is) ? is : was) : typeof is === "boolean" ? is : was];
}));
/** What was saved, as the page goes through it. `bots` (without a prototype: the names are anyone's) is by name in lower case: { name, muted, own }, `own` being a bot's own choices or null. */
export function tidyPrefs(saved) {
  const from = record(saved), tell = wants(from.tell, USUAL), bots = Object.create(null);
  for (const [key, bot] of Object.entries(record(from.bots))) {
    const { name, muted, own } = record(bot);
    if (muted === true || own) bots[keyOf(key)] = { name: String(name ?? key), muted: muted === true, own: own ? wants(own, tell) : null };
  }
  return { on: from.on === true, tell, items: typeof from.items === "string" ? from.items : "", bots };
}
const keyOf = name => String(name).toLowerCase();
export const prefOf = (prefs, name) => Object.hasOwn(prefs.bots, keyOf(name)) ? prefs.bots[keyOf(name)] : null;
/** Sets a bot's { muted, own }; one with neither is as all bots are. */
export function setPref(prefs, name, change) {
  const next = { muted: false, own: null, ...prefOf(prefs, name), name, ...change };
  if (next.muted || next.own) prefs.bots[keyOf(name)] = next;
  else delete prefs.bots[keyOf(name)];
}
/** Whether an item is in the list: a part of its name, as Turu's own Drop List has it. */
export const listed = (items, name) => items.split(",").map(s => s.trim().toLowerCase()).some(s => s && name.toLowerCase().includes(s));
/** Whether `item` ({ kind, text }) of the bot called `name` is to be told (null: of no bot). */
export function wanted(prefs, name, item) {
  const bot = name == null ? null : prefOf(prefs, name);
  if (bot?.muted) return false;
  const is = (bot?.own ?? prefs.tell)[item.kind];
  return item.kind === "drops" ? is === "all" || (is === "list" && listed(prefs.items, item.text.replace(/ x\d+$/, ""))) : is === true;
}

// What's new -------------------------------------------------------------------------------------

/** A bot that wasn't there before may have events from before it was seen. */
const JUST_NOW_MS = 30000;
/** A lost connection is told once, not again as it relogs. */
const ONE_LOSS_MS = 60000;
/** Machine trouble takes the machines' hours, which come after the first state. */
const SETTLING_MS = 20000;
/** A game that answers does so every 2 s, or twice a minute while nobody watched. */
const FROZEN_MS = 15000;
/** Looks come every second; a longer gap is a lost connection or a computer asleep. */
const GAP_MS = 5000;
/** Trouble that was gone for less than this is the same trouble. */
const SAME_TROUBLE_MS = 10 * 60000;

/**
 * Keeps what was seen of each bot and machine. `scan(state, at, { machines, late })` answers what's
 * new in `state`: [{ bot, items: [{ kind, event, text, at, seq }] }], `bot` null for machines. `at`
 * runs on the page's own clock. What's there when the page opens is seen, and never new; nor is
 * anything a second time when the connection comes back.
 */
export function watcher() {
  const seen = new Map(), troubles = new Map();
  let began = null, last = null, going = new Set();
  function ofBot(b, first, clock, late) {
    const was = seen.get(b.id), events = b.recent ?? [], newest = events[0];
    const is = { ...(was ?? { seq: -1, at: 0, known: new Set(), stalled: null, late: null, loss: -Infinity }), online: b.online };
    seen.set(b.id, is);
    const keys = events.map(e => `${e.seq} ${e.at}`);
    // Numbers start over when the bot's Turu does, and the times go on. One still in the list from
    // the last look is never new: the clock may have been set back between two of them.
    const fresh = was ? events.filter((e, i) => (e.seq > was.seq || e.at > was.at) && !was.known.has(keys[i])) : first || !b.online ? [] : events.filter(e => e.at > clock - JUST_NOW_MS);
    if (newest) Object.assign(is, { seq: newest.seq, at: Math.max(is.at, ...events.map(e => e.at)), known: new Set(keys) });
    const items = fresh.reverse().flatMap(e => Object.hasOwn(OF_EVENT, e.kind) ? [{ kind: OF_EVENT[e.kind], event: e.kind, text: String(e.text ?? ""), at: e.at, seq: e.seq }] : []);
    const edge = (kind, text, key) => items.push({ kind, event: kind, text, at: key, seq: -1 });
    if (b.stalledSince != null && b.stalledSince !== is.stalled) {
      is.stalled = b.stalledSince;
      if (was) edge("gains", "Its script runs, but gained nothing for 20 minutes", b.stalledSince);
    }
    if (was?.online && !b.online) edge("connection", "Its Turu stopped answering", b.lastSeen ?? clock);
    // Once for each time it froze: its last answer stays the same while it's frozen.
    const answered = b.snapshot?.sampledAt;
    // Frozen already when the page opened; `late` says so only after a while.
    if (!was && clock - answered > FROZEN_MS) is.late = answered;
    if (late && answered !== is.late) {
      is.late = answered;
      if (was) edge("connection", "The game hasn't answered for a while", answered);
    }
    return items.filter(i => {
      if (i.kind !== "connection") return true;
      const again = i.at - is.loss < ONE_LOSS_MS;
      is.loss = i.at;
      return !again;
    });
  }
  return {
    scan(state, at, { machines = [], late = () => false } = {}) {
      const first = began == null, news = [];
      began ??= at;
      // Trouble there before a gap went on through it: it wasn't gone, only not looked at.
      if (last != null && at - last > GAP_MS) for (const key of going) troubles.set(key, at);
      last = at;
      going = new Set();
      for (const b of state.bots) {
        const items = ofBot(b, first, state.now, late(b));
        if (items.length) news.push({ bot: b, items });
      }
      for (const t of machines) {
        const key = [t.host, t.about, t.id ?? ""].join(" "), before = troubles.get(key);
        troubles.set(key, at);
        going.add(key);
        if (at - began > SETTLING_MS && (before == null || at - before > SAME_TROUBLE_MS)) news.push({ bot: null, items: [{ kind: "machine", event: t.about, text: t.why, who: t.who, secret: t.secret === true, host: t.host, id: t.id ?? "", at: state.now, seq: -1 }] });
      }
      return news;
    },
  };
}

// What it says -----------------------------------------------------------------------------------

const LINES = 3, LONGEST = 160;
const cut = text => text.length > LONGEST ? `${text.slice(0, LONGEST - 1)}…` : text;
/** What an event is called with names hidden: its own words may have one. */
const PLAINLY = { scriptStopped: "Its script stopped", scriptError: "Its script failed", death: "Died", connectionLost: "Connection lost", relogin: "Disconnected, relogging", logout: "Logged out" };
/** An item as a line. */
export function lineOf(item, hidden) {
  if (item.kind === "drops") return cut(`Dropped ${item.text}`);
  return cut(hidden && Object.hasOwn(PLAINLY, item.event) ? PLAINLY[item.event] : item.text);
}
/** The notification for `items` of one bot (or of a machine): { title, body, tag }. The same news has the same tag, so two open pages show it once. */
export function compose(name, items, hidden) {
  const last = items.at(-1), machine = last.kind === "machine";
  const title = machine ? (hidden && last.secret ? "One of your bots" : last.who) : hidden ? "One of your bots" : name;
  const lines = items.slice(0, LINES).map(i => lineOf(i, hidden));
  if (items.length > LINES) lines.push(`and ${items.length - LINES} more`);
  return { title, body: lines.join("\n"), tag: [machine ? last.host : name, last.event, machine ? last.id : last.at, machine ? "" : last.seq].join(" ") };
}
/** What can be told on this device: { can, why } from what the browser says of itself. */
export function support({ secure, api, permission, apple, standalone, port }) {
  if (!secure) return { can: false, why: "This address isn't secure, so the browser gives it no notifications. Open the page over HTTPS: on the computer that serves it, Tailscale Serve makes such an address with", command: `tailscale serve --bg ${port || 80}` };
  if (apple && !standalone) return { can: false, why: "On an iPhone or iPad they work once the page is on the Home Screen. Tap Share, then Add to Home Screen, and open it from there." };
  if (!api) return { can: false, why: "This browser has no notifications." };
  if (permission === "denied") return { can: false, why: "This browser blocks them for this page. Allow notifications in its settings for this site, then come back." };
  return { can: true, why: "" };
}
