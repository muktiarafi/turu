// The Chat section: what the game's chat says to a bot, as it's said, and a line to answer with.
// Everything in the feed but the times was written by strangers: it goes through `esc` and nothing
// in it becomes a link. The stream is open only while the section is.

import { app, botPath, headers, readEvents } from "./api.js";
import { SLOW_MS, send, sentAt } from "./commands.js";
import { byId, inGame, machineOf, nameOf, readOnly } from "./model.js";
import { $, esc, icon, patch, plural, short, toast } from "./ui.js";

const CHANNELS = [["zone", "Zone", "Say it in the zone"], ["party", "Party", "Say it to the party"], ["guild", "Guild", "Say it to the guild"], ["whisper", "Whisper", "Whisper it"]];
const LABEL = Object.fromEntries(CHANNELS);
const isChannel = name => typeof name === "string" && Object.hasOwn(LABEL, name);
/** Lines kept on the page: as many as a bot's Turu keeps (bot/src/chat.rs, `KEPT`). */
const LINES = 300;
/** How long the game has to show a line that was sent. */
const ECHO_MS = 10000;
/** Why a line the game took may never show. */
const UNSEEN = {
  zone: "The game hasn't shown it yet: it may have held it back.",
  party: "The game hasn't shown it: the bot may not be in a party.",
  guild: "The game hasn't shown it: the bot may not be in a guild.",
  whisper: "The game hasn't shown it: the player may be offline.",
};

let changed = () => {};
export const wire = f => { changed = f; };

const fresh = id => ({
  id, lines: null, available: true, lost: false, unseen: 0,
  /** Raised with each change of the lines. */
  version: 0,
  form: { channel: "zone", to: "", text: "" },
  /** What came of the last line: { text, bad, until }. */
  said: null,
  /** The line that was sent and hasn't shown: { region, after, until }. */
  echo: null,
});
let now = fresh(null);

// The stream -------------------------------------------------------------------------------------

let reads = null;
/** Follows `b`'s chat; with null, the section isn't open. */
export function sync(b) {
  if (b && now.id !== b.id) now = fresh(b.id);
  const id = b?.online ? b.id : null;
  if (reads && reads.id !== id) { reads.stop.abort(); reads = null; now.unseen = 0; now.echo = null; }
  if (!id) return;
  draw(b);
  if (now.echo && performance.now() > now.echo.until) {
    const said = UNSEEN[now.echo.region], of = now;
    now.echo = null;
    // Not at once: this runs while the page is drawn.
    queueMicrotask(() => { if (of === now) tell(said); });
  }
  if (reads) return;
  const mine = reads = { id, stop: new AbortController() };
  follow(mine, now).catch(() => {}).finally(() => {
    // It ended: the bot's Turu started again, or the connection dropped. Again in 2 s.
    if (reads !== mine) return;
    now.lost = true;
    changed();
    setTimeout(() => { if (reads === mine) { reads = null; changed(); } }, 2000);
  });
}
async function follow(mine, of) {
  const r = await fetch(botPath(mine.id, "/chat/stream"), { headers: headers(), cache: "no-store", signal: mine.stop.signal });
  if (!r.ok || !r.body) throw new Error(`HTTP ${r.status}`);
  let first = true;
  await readEvents(r, "chat", data => {
    if (reads !== mine || of !== now) return;
    const read = JSON.parse(data) ?? {}, lines = tidy(read.lines);
    // The first has every line there is, so a page that lost some, or whose bot started again, is right.
    now.lines = (first ? lines : [...now.lines, ...lines]).slice(-LINES);
    now.available = read.available !== false;
    now.lost = false;
    const box = $feed();
    if (!first && box && !box.ends) now.unseen += lines.length;
    first = false;
    if (now.echo && now.lines.some(l => l.mine && l.region === now.echo.region && l.seq > now.echo.after)) now.echo = null;
    now.version++;
    changed();
  });
}
const tidy = lines => (Array.isArray(lines) ? lines : []).filter(l => l && typeof l === "object").map(l => ({
  seq: Number(l.seq), at: Number(l.at), region: isChannel(l.region) ? l.region : "zone",
  sender: String(l.sender ?? ""), to: l.to == null ? "" : String(l.to), text: String(l.text ?? ""), mine: l.mine === true,
}));

// The feed ---------------------------------------------------------------------------------------

const $feed = () => $("#feed");
const atEnd = box => box.scrollHeight - box.scrollTop - box.clientHeight < 24;
const toEnd = box => { box.scrollTop = box.scrollHeight; };
/** Stays at the newest line while it's there, also when a phone's keyboard or another field takes room from the feed. */
function tend(box) {
  box.ends = true;
  box.addEventListener("scroll", () => {
    box.ends = atEnd(box);
    if (box.ends && now.unseen) { now.unseen = 0; changed(); }
  }, { passive: true });
  new ResizeObserver(() => { if (box.ends) toEnd(box); }).observe(box);
}
/** Fills the feed, which the page's drawing leaves alone: three hundred lines needn't be looked through every second. */
function draw(b) {
  const box = $feed();
  if (!box) return;
  const may = maySay(b), key = `${now.id} ${now.version} ${may} ${dayOf(app.state.now)}`;
  if (box.drawn === key) return;
  if (!box.drawn) tend(box);
  // The same box goes on to the next bot.
  if (box.of !== now) { box.of = now; box.ends = true; }
  box.drawn = key;
  patch(box, now.lines == null ? `<div class="waiting" role="status" aria-label="Reading the chat"><i></i><i></i><i></i></div>`
    : now.lines.length ? `<ol>${now.lines.map((l, i) => dayHtml(l, now.lines[i - 1]) + lineHtml(l, may)).join("")}</ol>`
    : `<p class="quiet">Nobody has said anything since this bot's Turu started.</p>`);
  if (!box.ends) return;
  toEnd(box);
  now.unseen = 0;
}
const dayOf = at => new Date(at).toDateString();
/** The day over a day's first line; today's only after another's. */
const dayHtml = (l, before) => dayOf(l.at) === dayOf(before?.at ?? app.state.now) ? "" : `<li class="day" data-key="day ${esc(dayOf(l.at))}">${dayOf(l.at) === dayOf(app.state.now) ? "Today" : new Date(l.at).toLocaleDateString([], { weekday: "long", day: "numeric", month: "long" })}</li>`;
function lineHtml(l, may) {
  const name = `<span class="priv">${esc(l.sender)}</span>`;
  const from = l.mine ? `<b>You${l.to ? ` to <span class="priv">${esc(l.to)}</span>` : ""}</b>`
    : may ? `<button type="button" class="from" data-act="to ${esc(l.sender)}" title="Whisper to this player">${name}<span class="sr">, whisper to them</span></button>` : `<b>${name}</b>`;
  return `<li data-key="${l.seq} ${l.at}" class="${l.region}${l.mine ? " mine" : ""}"><time>${short(l.at)}</time><em>${LABEL[l.region]}</em><p>${from} <span>${esc(l.text)}</span></p></li>`;
}

// Saying something -------------------------------------------------------------------------------

/** What's typed as the bot's Turu reads it (bot/src/chat.rs, `is_hidden`): an unseen character before /w would tell the zone. */
const typed = text => text.replace(/[\p{Cc}\u061C\u200E\u200F\u2028-\u202E\u2066-\u2069]/gu, "").trim();
const maySay = b => inGame(b) && !readOnly(b);
function tell(text, bad = false) {
  now.said = text ? { text, bad, until: performance.now() + (bad ? 15000 : 8000) } : null;
  changed();
}
const busy = b => sentAt(b.id, "/chat/send") != null;

/** Sends what's typed. Text that starts with a / goes without the channel, for the bot's Turu to read as /p, /g or /w. */
export async function submit() {
  const b = byId(now.id), mine = now, { channel, to, text } = now.form;
  if (!b || busy(b) || !maySay(b)) return;
  const line = typed(text), whom = to.trim(), slash = line.startsWith("/");
  if (!slash && channel === "whisper" && !whom) { tell("Who is it for?", true); $("#sayTo")?.focus(); return; }
  if (!line) { $("#sayText")?.focus(); return; }
  tell("");
  // Send was pressed: the next line is typed where this one was, and a phone keeps its keyboard.
  $("#sayText")?.focus();
  const after = mine.lines?.at(-1)?.seq ?? -1;
  try {
    const reply = await send(b.id, "/chat/send", slash ? { text: line } : { channel, text: line, ...(channel === "whisper" ? { to: whom } : {}) }, true);
    if (!reply) return;
    // What was typed while it was on its way stays.
    if (mine.form.text === text) {
      mine.form.text = "";
      // The page's drawing leaves a field alone while it's typed in.
      if (mine === now && $("#sayText")) $("#sayText").value = "";
    }
    const region = isChannel(reply.channel) ? reply.channel : channel;
    if (mine === now && !now.lines?.some(l => l.mine && l.region === region && l.seq > after)) now.echo = { region, after, until: performance.now() + ECHO_MS };
    if (mine === now && slash) tell({ zone: "Said in the zone.", party: "Said to the party.", guild: "Said to the guild.", whisper: "Whispered." }[region]);
    changed();
  } catch (e) {
    const why = `${e.message.charAt(0).toUpperCase()}${e.message.slice(1)}`.replace(/[^.!?]$/, "$&.");
    if (mine === now && $("#say")) tell(why, true);
    else toast(`It wasn't said. ${why}`, { name: nameOf(b), bad: true });
  }
}
export function edit(field) {
  now.form[field.dataset.say] = field.value;
  changed();
}
export function pressed(b, act) {
  if (act === "latest") { const box = $feed(); now.unseen = 0; if (box) { box.ends = true; toEnd(box); box.focus({ preventScroll: true }); } changed(); return; }
  const [what, ...rest] = act.split(" "), value = rest.join(" ");
  if (what === "channel") now.form.channel = value;
  else if (what === "to") Object.assign(now.form, { channel: "whisper", to: value });
  changed();
  // After a name in the feed the text is next, and after Whisper the name.
  if (what === "to") { if ($("#sayTo")) $("#sayTo").value = value; $("#sayText")?.focus(); } else if (value === "whisper" && !now.form.to) $("#sayTo")?.focus();
}

function sayHtml(b) {
  const { channel, to, text } = now.form, whisper = channel === "whisper", sent = busy(b);
  const slow = sent && performance.now() - sentAt(b.id, "/chat/send") > SLOW_MS;
  if (now.said && performance.now() > now.said.until) now.said = null;
  return `<form id="say" data-key="say"><div class="seg" role="group" aria-label="Where to say it">${CHANNELS.map(([id, label]) => `<button type="button" data-key="${id}" data-act="channel ${id}" aria-pressed="${id === channel}">${label}</button>`).join("")}</div>
      ${whisper ? `<label class="to" data-key="to"><span class="sr">Whisper to</span><input type="text" id="sayTo" class="priv" data-say="to" value="${esc(to)}" placeholder="Player" maxlength="40" autocomplete="off" autocapitalize="none" spellcheck="false"></label>` : ""}
      <label class="text" data-key="text"><span class="sr">${CHANNELS.find(c => c[0] === channel)[2]}</span><input type="text" id="sayText"${/^\/w/i.test(typed(text)) ? ' class="priv"' : ""} data-say="text" value="${esc(text)}" placeholder="${CHANNELS.find(c => c[0] === channel)[2]}" autocomplete="off" enterkeyhint="send"></label>
      <button class="btn pri" data-key="send"${sent ? ' aria-busy="true"' : ""}>${icon("send")}<span>Send</span></button></form>
    <p class="said${now.said?.bad ? " bad" : ""}" role="status" data-key="said">${now.said ? esc(now.said.text) : slow ? `Waiting for ${esc(machineOf(b))}` : ""}</p>`;
}

export function chatHtml(b) {
  if (!b.online) return `<p class="quiet">Chat is there only while the bot runs.</p>`;
  if (now.id !== b.id) now = fresh(b.id);
  if (!now.available) return `<p class="quiet">This bot's host can't read chat, so there's nothing to show or to answer.</p>`;
  const why = readOnly(b);
  const says = why ? `<p class="aside" data-key="why">${esc(why)}</p>` : inGame(b) ? sayHtml(b) : `<p class="aside" data-key="why">The bot isn't in the game, so it can't say anything.</p>`;
  return `${now.lost ? `<p class="quiet" role="status" data-key="lost">The chat stopped coming. Trying again.</p>` : ""}
    <div class="feed" id="feed" data-live data-key="feed" tabindex="0" role="log" aria-label="Chat"></div>
    ${now.unseen ? `<button type="button" class="btn latest" data-key="latest" data-act="latest">${icon("down")}<span>${plural(now.unseen, "new line")}</span></button>` : ""}
    ${says}`;
}
