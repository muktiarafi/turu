// Sending commands: one bot's, with its answer beside the button, and a selection's, bot by bot.

import { note, post } from "./api.js";
import { byId, machineOf, nameOf, readOnly } from "./model.js";
import { ask, esc, icon, plural, toast, who } from "./ui.js";

/** A command that takes longer than this says whom it waits for. */
const SLOW_MS = 3000;

let changed = () => {};
/** The bot open beside the list, whose answers show there instead of in a toast. */
let openBot = () => null;
export function wire(onChange, open) { changed = onChange; openBot = open; }

/** What's on its way: "<bot> <route>" -> performance.now(). */
const pending = new Map();
/** The last answer of each bot: { text, bad, until }. */
const said = new Map();

const path = route => route.split("?")[0];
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

/** A command's button for a bot: it spins while the command is on its way. A form's `submit` one leaves the sending to its form. */
export function button(b, command, { filled = true, submit = false } = {}) {
  const sent = pending.get(`${b.id} ${path(command.route)}`);
  const slow = sent != null && performance.now() - sent > SLOW_MS;
  const look = command.look === "pri" && !filled ? "" : command.look;
  const label = slow ? `Waiting for ${machineOf(b)}` : command.label;
  const does = submit ? 'type="submit"' : `type="button" data-command="${esc(command.route)}" data-id="${esc(b.id)}"`;
  return `<button ${does} class="btn ${look}" data-key="${esc(command.route)}"${sent != null ? ' aria-busy="true"' : ""}>${icon(command.icon)}<span>${esc(label)}</span></button>`;
}

/** Posts a command and keeps the page's record of it; answers the reply, or null once it has said why not. */
export async function send(id, route, payload) {
  const b = byId(id), name = b ? nameOf(b) : id, key = `${id} ${path(route)}`;
  if (pending.has(key)) return null;
  pending.set(key, performance.now());
  said.delete(id);
  changed();
  try {
    const reply = await post(id, route, payload);
    note(`POST ${route} done`, name);
    return reply;
  } catch (e) {
    note(`POST ${route} failed: ${e.message}`, name);
    say(id, e.message, true);
    return null;
  } finally {
    pending.delete(key);
    changed();
  }
}

// A start that showed no Script Options window and had none saved.
const usedDefaults = reply => reply?.options === "defaults" && reply.optionsWindow === false;

/** Asks if the command needs it, sends it, and says what's worth saying. */
export async function run(b, command, done = "") {
  if (command.ask && !await ask(`${command.label}?`, command.ask(b), command.label, command.look === "dan")) return null;
  const reply = await send(b.id, command.route);
  if (reply && usedDefaults(reply)) say(b.id, "Started with the default Script Options: none were saved.");
  else if (reply && done) say(b.id, done);
  else if (reply && openBot() !== b.id && command.route !== "/forget") toast(`${command.label}: done.`, { name: nameOf(b) });
  return reply;
}

// A selection -------------------------------------------------------------------------------

/** The command a selection is running or ran: { command, items: [{ id, name, state, why }] }. */
export let job = null;
export const clearJob = () => { job = null; };

async function work({ route }, items) {
  for (const item of items) Object.assign(item, { state: "wait", why: "" });
  changed();
  await Promise.all(items.map(async item => {
    try {
      const reply = await post(item.id, route);
      item.state = "ok";
      item.why = usedDefaults(reply) ? "with the default Script Options (none saved)" : "";
      note(`POST ${route} done`, item.name);
    } catch (e) {
      item.state = "bad";
      item.why = e.message;
      note(`POST ${route} failed: ${e.message}`, item.name);
    }
    changed();
  }));
}
export async function runMany(list, command) {
  const able = list.filter(b => !readOnly(b));
  if (!able.length) return;
  const title = `${command.label}: ${plural(able.length, "bot")}?`;
  if (!await ask(title, able.map(b => who(nameOf(b))).join(", "), command.label, command.look === "dan")) return;
  job = { command, items: able.map(b => ({ id: b.id, name: nameOf(b) })) };
  await work(command, job.items);
}
export const retry = () => job && work(job.command, job.items.filter(i => i.state === "bad"));
