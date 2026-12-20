// Turu's side: the state stream (GET /api/events), and requests with the monitor key.

import { store } from "./ui.js";

const KEY = "turu-monitor-key";

export const app = {
  /** The last state (bot/src/monitor/server.rs, `State`); null before the first. */
  state: null,
  /** "connecting", "live", "lost" or "key" (it's missing or wrong). */
  link: "connecting",
  key: store.get(KEY) || "",
  /** performance.now() of the last state, and of when this connection began. */
  heard: 0,
  since: 0,
  /** SSE connection diagnostics for the Connection & Command Log drawer. */
  connects: 0,
  reconnects: 0,
  drops: 0,
  lastDrop: null,
  lastError: "",
};

/** What happened on this page, for Recent commands: [ms since 1970, text, the bot's name or "", kind ("cmd" | "err" | "conn")]. */
export const journal = [];
export function note(text, name = "", kind = "cmd") {
  journal.push([Date.now(), text, name, kind]);
  if (journal.length > 300) journal.shift();
}
export function clearJournal() {
  journal.length = 0;
  changed();
}

let changed = () => {};
export const onChange = f => { changed = f; };

export const headers = () => app.key ? { Authorization: `Bearer ${app.key}` } : {};

let waiting = [], reading = null;
export function setKey(value) {
  app.key = value.trim();
  store.set(KEY, app.key || null);
  again();
}
/** Opens the stream again at once, with the key as it is now. */
function again() {
  reading?.abort();
  waiting.splice(0).forEach(go => go());
}

function link(to, detail = "") {
  if (to === "lost") {
    if (app.link !== "lost") {
      if (app.link === "live") app.drops += 1;
      app.lastDrop = Date.now();
      app.lastError = detail;
      const prefix = app.link === "live" ? "Connection lost" : "Connection failed";
      note(detail ? `${prefix} (${detail})` : prefix, "", "conn");
      app.link = to;
      changed();
    } else if (detail && detail !== app.lastError) {
      app.lastError = detail;
      note(`Reconnect failed (${detail})`, "", "conn");
      changed();
    }
    return;
  }
  if (app.link === to) return;
  if (to === "live") {
    app.since = performance.now();
    if (app.connects > 0) app.reconnects += 1;
    app.connects += 1;
    app.lastError = "";
    note(app.connects > 1 ? "Reconnected" : "Connected", "", "conn");
  }
  if (to === "key") {
    app.lastError = "Monitor key rejected";
    note("Monitor key needed", "", "conn");
  }
  app.link = to;
  changed();
}
/** A request was refused while the stream went on: opening it again tells whether the key is wrong. */
const unauthorized = () => { if (app.link === "live") again(); };

// The stream sends a state only when something moved, so the page runs the server's clock on in
// between. Without a connection it stands still: the figures are as old as they are.
let server = null;
function receive(text) {
  let state;
  try { state = JSON.parse(text); } catch { return; }
  app.state = state;
  app.heard = performance.now();
  server = { now: state.now, uptime: state.uptimeSeconds };
  changed();
}
setInterval(() => {
  if (app.state && app.link === "live") {
    const passed = performance.now() - app.heard;
    app.state.now = server.now + Math.round(passed);
    app.state.uptimeSeconds = server.uptime + Math.floor(passed / 1000);
  }
  changed();
}, 1000);

/** Reads Server-Sent Events from a fetch (EventSource can't send the key) until they end. */
export async function readEvents(response, event, each) {
  const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
  let buffer = "";
  for (;;) {
    const { value, done } = await reader.read();
    if (done) return;
    buffer += value;
    let end;
    while ((end = buffer.indexOf("\n\n")) >= 0) {
      const lines = buffer.slice(0, end).split("\n");
      buffer = buffer.slice(end + 2);
      const data = lines.filter(l => l.startsWith("data:")).map(l => l.slice(5).trimStart()).join("\n");
      if (data && lines.includes(`event: ${event}`)) each(data);
    }
  }
}

export async function stream() {
  for (let tries = 0; ;) {
    const mine = reading = new AbortController();
    let errText = "";
    try {
      const r = await fetch("/api/events", { headers: headers(), cache: "no-store", signal: mine.signal });
      if (r.status === 401) {
        link("key");
        await new Promise(go => waiting.push(go));
        continue;
      }
      if (!r.ok || !r.body) throw new Error(`HTTP ${r.status}`);
      link("live");
      tries = 0;
      await readEvents(r, "state", receive);
    } catch (e) { errText = e?.message || ""; }
    if (mine.signal.aborted) continue;
    link("lost", errText);
    await new Promise(go => setTimeout(go, Math.min(10000, 1000 * 2 ** tries++)));
  }
}

/** Reads a route; answers its JSON, or throws an Error with the reason. */
export async function get(path) {
  const r = await fetch(path, { headers: headers(), cache: "no-store" });
  const body = await r.json().catch(() => ({}));
  if (r.status === 401) unauthorized();
  if (!r.ok) throw Object.assign(new Error(body.error ?? `HTTP ${r.status}`), { status: r.status });
  return body;
}

export const botPath = (id, route = "") => `/api/bots/${encodeURIComponent(id)}${route}`;

/** When this page last started, stopped or logged a bot in or out (performance.now()): what comes of that is no news. */
export const commanded = new Map();
const ENDS = /^\/(script\/(load|start|stop)|login|logout|relogin|auto\/)/;

/** Sends a command; answers its JSON, or throws an Error with the reason. */
export async function post(id, route, payload) {
  const init = { method: "POST", headers: headers() };
  if (payload !== undefined) init.body = JSON.stringify(payload);
  const mark = () => { if (ENDS.test(route) || /[?&]stop=1(&|$)/.test(route)) commanded.set(id, performance.now()); };
  mark();
  const r = await fetch(botPath(id, route), init);
  const body = await r.json().catch(() => ({}));
  mark();
  if (r.status === 401) unauthorized();
  if (!r.ok) throw new Error(body.error ?? `HTTP ${r.status}`);
  return body;
}

/** Sends a host-level POST request (`/api/host/...`); answers its JSON or throws an Error. */
export async function postHost(path, payload) {
  const init = { method: "POST", headers: headers() };
  if (payload !== undefined) {
    init.headers = { ...init.headers, "Content-Type": "application/json" };
    init.body = JSON.stringify(payload);
  }
  const r = await fetch(path, init);
  const body = await r.json().catch(() => ({}));
  if (r.status === 401) unauthorized();
  if (!r.ok) {
    const msg = body.error ?? `HTTP ${r.status}`;
    throw Object.assign(new Error(msg), { status: r.status, body });
  }
  return body;
}
