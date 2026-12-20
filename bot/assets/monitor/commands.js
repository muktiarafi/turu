// Sending commands: one bot's, with its answer beside the button, and a selection's, bot by bot.

import { note, post } from "./api.js";
import { byId, machineOf, nameOf, readOnly } from "./model.js";
import { ask, esc, icon, plural, toast, who } from "./ui.js";

/** A command that takes longer than this says whom it waits for. */
export const SLOW_MS = 3000;

let changed = () => {};
/** The bot open beside the list, whose answers show there instead of in a toast. */
let openBot = () => null;
export function wire(onChange, open) { changed = onChange; openBot = open; }

/** What's on its way: "<bot> <what>" -> performance.now(). What is the route, or a name for one of several that go to it (two skills). */
const pending = new Map();
/** The last answer of each bot: { text, bad, until }. */
const said = new Map();

const path = route => route.split("?")[0];
/** When a bot's command was sent, while it's on its way (as performance.now()). */
export const sentAt = (id, route, as = path(route)) => pending.get(`${id} ${as}`);
/** Marks a command route as busy while preparing (e.g. checking Script Options before Start); returns a release function. */
export function hold(id, route, as = path(route)) {
  const key = `${id} ${as}`;
  if (pending.has(key)) return null;
  pending.set(key, performance.now());
  changed();
  return () => { pending.delete(key); changed(); };
}
export function answerOf(id) {
  const a = said.get(id);
  if (a && performance.now() > a.until) { said.delete(id); return null; }
  return a ?? null;
}
export function say(id, text, bad = false) {
  const b = byId(id);
  if (openBot() === id) said.set(id, { text, bad, until: performance.now() + (bad ? 15000 : 5000) });
  else toast(text, { name: b ? nameOf(b) : "", bad });
  changed();
}

/** A command's button for a bot: it spins while the command is on its way. A form's `submit` one leaves the sending to its form, one with an `act` to control.js. */
export function button(b, command, { filled = true, submit = false } = {}) {
  const sent = sentAt(b.id, command.route);
  const slow = sent != null && performance.now() - sent > SLOW_MS;
  const look = command.look === "pri" && !filled ? "" : command.look;
  const label = slow ? `Waiting for ${machineOf(b)}` : command.label;
  const does = submit ? 'type="submit"' : command.act ? `type="button" data-act="${esc(command.act)}"` : `type="button" data-command="${esc(command.route)}" data-id="${esc(b.id)}"`;
  return `<button ${does} class="btn ${look}${slow ? " slow" : ""}" data-key="${esc(command.key ?? command.route)}"${sent != null ? ' aria-busy="true"' : ""}>${command.icon ? icon(command.icon) : ""}<span>${esc(label)}</span></button>`;
}

/** Posts a command and keeps the page's record of it; answers the reply, or null once it has said why not (with `throws`, its caller says it). `as` is what it's known by on its way ([`sentAt`]). */
export async function send(id, route, payload, throws = false, as = path(route)) {
  const b = byId(id), name = b ? nameOf(b) : id, key = `${id} ${as}`;
  if (pending.has(key)) return null;
  pending.set(key, performance.now());
  said.delete(id);
  changed();
  try {
    const reply = await post(id, route, payload);
    note(`POST ${route} done`, name, "cmd");
    return reply;
  } catch (e) {
    note(`POST ${route} failed: ${e.message}`, name, "err");
    if (throws) throw e;
    say(id, e.message, true);
    return null;
  } finally {
    pending.delete(key);
    changed();
  }
}

// A start that showed no Script Options window and had none saved.
export const usedDefaults = reply => reply?.options === "defaults" && reply.optionsWindow === false;

/** Asks if the command needs it, sends it, and says what's worth saying. */
export async function run(b, command, done = "") {
  if (command.ask && !await ask(`${command.label}?`, command.ask(b), command.label, command.look === "dan")) return null;
  const reply = await send(b.id, command.route);
  if (reply && usedDefaults(reply)) say(b.id, "Started with default Script Options (none were saved).");
  else if (reply && done) say(b.id, done);
  else if (reply && openBot() !== b.id && command.route !== "/forget") toast(`${command.label}: done.`, { name: nameOf(b) });
  return reply;
}

// A selection -------------------------------------------------------------------------------

/** The command a selection is running or ran: { command, items: [{ id, name, route, payload, missed, state, why }] }. */
export let job = null;
export const clearJob = () => { job = null; };

async function work(items) {
  for (const item of items) Object.assign(item, { state: "wait", why: "" });
  changed();
  await Promise.all(items.map(async item => {
    const { route, payload } = item;
    try {
      const reply = await post(item.id, route, payload);
      // A 200 may still say that it didn't work out.
      const missed = item.missed?.(reply);
      item.state = missed ? "bad" : "ok";
      item.why = missed || (usedDefaults(reply) ? "used default Script Options (none saved)" : "");
      note(`POST ${route} ${missed ? `answered: ${missed}` : "done"}`, item.name, missed ? "err" : "cmd");
    } catch (e) {
      item.state = "bad";
      item.why = e.message;
      note(`POST ${route} failed: ${e.message}`, item.name, "err");
    }
    changed();
  }));
}
export async function runMany(list, command) {
  const able = list.filter(b => !readOnly(b));
  if (!able.length) return;
  const title = `${command.label}: ${plural(able.length, "bot")}?`;
  if (!await ask(title, able.map(b => who(nameOf(b))).join(", "), command.label, command.look === "dan")) return;
  await each(command, able.map(b => ({ id: b.id, route: command.route, payload: command.payload })));
}
/** Sends each bot its own request ({ id, route, payload, missed }), and shows how they do as `command`'s; `missed` answers why a reply means it didn't work. */
export async function each(command, items) {
  job = { command, items: items.map(item => ({ ...item, name: nameOf(byId(item.id) ?? { label: item.id }) })) };
  // The bar's buttons give way to the list, so focus goes on to the list's own.
  const focused = document.activeElement?.closest("#bulk");
  const working = work(job.items);
  if (focused) document.querySelector('#bulk [data-do="clear-job"]')?.focus();
  await working;
}
export const retry = () => job && work(job.items.filter(i => i.state === "bad"));
