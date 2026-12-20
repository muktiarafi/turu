// The machines: CPU, memory and the Turu processes on each, with the last hour from
// /api/machines/<host>/history, and what's wrong with them (docs/MONITOR_RESOURCES_PROPOSAL.md).

import { app, get } from "./api.js";
import { memoryChart } from "./charts.js";
import { bots, nameOf } from "./model.js";
import { bar, esc, plural } from "./ui.js";

const GB = 1024 ** 3, MB = 1024 ** 2;
// "Needs you": starting points, to tune after a week of real servers.
const LOW_FREE_SHARE = 0.10, LOW_FREE_BYTES = 300 * MB; // free memory under either...
const CONTAINER_SHARE = 0.90; // a container using more of its limit than this
const GROWTH_PER_HOUR = 100 * MB; // a Turu process growing faster than this...
const GROWTH_WARMUP_MS = 10 * 60000, GROWTH_SPAN_MS = 20 * 60000; // ...after its first 10 minutes, seen for 20
const BUSY_FOR_MS = 5 * 60000; // the machine's CPU over 90% (resources.rs, BUSY_PERCENT) this long
const ASK_EVERY_MS = 180000;

const bytes = n => n == null ? "–" : n >= GB ? `${(n / GB).toFixed(1)} GB` : `${Math.round(n / MB)} MB`;
const gb = n => (n / GB).toFixed(1);
const cpu = p => p == null ? "–" : `${Math.round(p)}%`;
const memoryOf = t => t.footprint ?? t.rss;
const SYSTEMS = new Map([["macos", "macOS"], ["linux", "Linux"], ["windows", "Windows"], ["android", "Android"]]);
/** "922 to 976 MB"; "980 MB to 1.1 GB" when the units differ. */
function range(a, b) {
  const x = bytes(a), y = bytes(b);
  return x.slice(-2) === y.slice(-2) ? `${x.slice(0, -3)} to ${y}` : `${x} to ${y}`;
}

const machines = () => app.state?.machines ?? [];
const machineName = m => m.turu[0]?.machine ?? "This PC";
/** The machine a group of bots runs on, by the name they carry. */
export const machineNamed = name => machines().find(m => m.turu.some(t => (t.machine ?? "This PC") === name));
export const processLine = t => `${cpu(t.cpuPercent)} of a core, ${bytes(memoryOf(t))}${t.container ? `, container ${gb(t.container.used)} of ${gb(t.container.limit)} GB` : ""}`;
/** "CPU 38% · 9.2 GB free of 24.0 GB". */
export const machineLine = m => [m.cpuPercent != null && `CPU ${cpu(m.cpuPercent)}`, `${bytes(m.memoryAvailable)} free of ${bytes(m.memoryTotal)}`].filter(Boolean).join(" · ");

// The hours -----------------------------------------------------------------------------------

const hours = new Map(), asked = new Map();
let changed = () => {};
export const wire = f => { changed = f; };
/** Reads each machine's hour again every few minutes: the warnings need it as much as the page. */
export function keepHours() {
  for (const m of machines()) {
    if (Date.now() - (asked.get(m.host) ?? 0) < ASK_EVERY_MS) continue;
    asked.set(m.host, Date.now());
    get(`/api/machines/${encodeURIComponent(m.host)}/history`).then(h => { hours.set(m.host, h); changed(); }, () => {});
  }
}

// What's wrong ---------------------------------------------------------------------------------

/** A process in a few words: an Army client by its label, else where Turu runs. */
const processName = t => t.id == null ? "Turu on this PC" : t.id.endsWith(":") ? `Turu on ${t.machine}` : t.label;

/** What's wrong with the machines, worst first: { host, who, secret, kind, why, about, id }. */
export function machineTrouble() {
  const out = [];
  for (const m of machines()) {
    const who = machineName(m), h = hours.get(m.host);
    const low = free => free < m.memoryTotal * LOW_FREE_SHARE || free < LOW_FREE_BYTES;
    // Two readings in a row: this one and the minute's point before it. Phones keep their memory
    // full on purpose, so they're left out.
    const before = h?.points.filter(p => p[0] <= m.at - 30000).at(-1);
    if (m.os !== "android" && low(m.memoryAvailable) && before && low(before[2])) {
      out.push({ host: m.host, who, kind: "bad", about: "memory", why: `Almost out of memory: ${bytes(m.memoryAvailable)} free of ${gb(m.memoryTotal)} GB. Stop a bot or add memory.` });
    }
    for (const t of m.turu) {
      if (t.container && t.container.used > t.container.limit * CONTAINER_SHARE) {
        out.push({ host: m.host, who: processName(t), secret: true, kind: "bad", about: "container", id: t.id, why: `At ${gb(t.container.used)} of its container's ${gb(t.container.limit)} GB limit.` });
      }
    }
    if (m.cpuBusySince && m.at - m.cpuBusySince >= BUSY_FOR_MS) {
      out.push({ host: m.host, who, kind: "warn", about: "cpu", why: `CPU over 90% for ${Math.round((m.at - m.cpuBusySince) / 60000)} minutes.` });
    }
    for (const series of h?.turu ?? []) {
      const t = m.turu.find(t => t.id === series.id);
      // A full hour started before it; a shorter one started with the process, whose first
      // minutes (the first joins) always climb.
      const pts = series.points.length >= 60 ? series.points : series.points.filter(p => p[0] >= series.points[0][0] + GROWTH_WARMUP_MS);
      if (!t || pts.length < 6) continue;
      const ms = pts.at(-1)[0] - pts[0][0];
      const average = list => list.reduce((a, p) => a + p[1], 0) / list.length;
      const from = average(pts.slice(0, 3)), to = average(pts.slice(-3));
      if (ms >= GROWTH_SPAN_MS && (to - from) / ms * 3600000 > GROWTH_PER_HOUR) {
        const minutes = Math.round(ms / 60000);
        out.push({ host: m.host, who: processName(t), secret: true, kind: "warn", about: "growth", id: t.id, why: `Grew from ${range(from, to)} in the last ${minutes >= 55 ? "hour" : `${minutes} minutes`}.` });
      }
    }
  }
  return out.sort((a, b) => (a.kind === "bad" ? 0 : 1) - (b.kind === "bad" ? 0 : 1));
}

// The page ------------------------------------------------------------------------------------

/** A process by the characters it runs: tabs share their window's, a reporting process's bots carry its prefix, and an Army client is its own. */
function processLabel(t) {
  if (t.id != null && !t.id.endsWith(":")) return `<b class="priv">${esc(t.label)}</b>`;
  const runs = bots().filter(b => b.online && (t.id == null ? b.kind === "tab" : b.id.startsWith(t.id) && !b.id.slice(t.id.length).startsWith("army:")));
  const base = t.id == null ? "Turu (this monitor)" : `Turu on ${esc(t.machine)}`;
  return `<b>${base}</b>${runs.length ? `<small>${runs.map(b => `<span class="priv">${esc(nameOf(b))}</span>`).join(", ")}</small>` : ""}`;
}

function machineCard(m, troubles) {
  const flag = about => troubles.find(t => t.host === m.host && t.about === about)?.kind ?? "";
  const meter = (about, label, value, share) => `<div class="meter"><p><span>${label}</span><span class="${flag(about)}">${value}</span></p>${bar(share, flag(about) || "act")}</div>`;
  const one = m.turu.length === 1 ? m.turu[0].container : null;
  const meters = [
    m.os === "android" && m.cpuPercent == null ? "" : meter("cpu", "CPU", `<b>${cpu(m.cpuPercent)}</b> of ${plural(m.cores, "core")}`, (m.cpuPercent ?? 0) / 100),
    meter("memory", "Memory", `<b>${bytes(m.memoryAvailable)}</b> free of ${gb(m.memoryTotal)} GB`, 1 - m.memoryAvailable / m.memoryTotal),
    one ? meter("container", "Container", `<b>${gb(one.used)} GB</b> of ${gb(one.limit)} GB`, one.used / one.limit) : "",
  ].join("");
  const points = hours.get(m.host)?.points ?? [];
  const hour = points.length >= 2
    ? memoryChart(points, `${range(points[0][1], points.at(-1)[1])}; at least ${bytes(Math.min(...points.map(p => p[2])))} was free`)
    : `<p class="quiet">History collects one data point per minute.</p>`;
  const rows = m.turu.map(t => {
    const mine = troubles.filter(x => x.host === m.host && x.id === t.id);
    const kind = about => mine.find(x => x.about === about)?.kind ?? "";
    const notes = [
      t.container && `<span class="${kind("container")}">container ${gb(t.container.used)} of ${gb(t.container.limit)} GB</span>`,
      t.footprint != null && `resident ${bytes(t.rss)}`,
    ].filter(Boolean).join(", ");
    return `<tr data-key="${esc(t.id ?? "this")}"><td>${processLabel(t)}${notes ? `<small>${notes}</small>` : ""}</td><td class="num">${cpu(t.cpuPercent)}</td><td class="num ${kind("growth")}">${bytes(memoryOf(t))}</td><td class="num">${bytes(Math.max(t.peakFootprint ?? t.peakRss, memoryOf(t)))}</td></tr>`;
  }).join("");
  return `<article class="sheet machine" data-key="${esc(m.host)}"><h2>${esc(machineName(m))}<small>${esc(m.osVersion ?? SYSTEMS.get(m.os) ?? m.os)}</small></h2>
    <div class="meters">${meters}</div>
    <h3>Turu's memory, last hour</h3>${hour}
    <div class="scroll"><table><thead><tr><th scope="col">Process</th><th scope="col" class="num">CPU</th><th scope="col" class="num">Memory</th><th scope="col" class="num">Peak</th></tr></thead><tbody>${rows}</tbody></table></div></article>`;
}
export function machinesPage(troubles) {
  const list = machines();
  if (!list.length) return `<div class="sheet empty"><h2>No readings yet</h2><p>CPU and memory stats appear within a minute after Turu starts.</p></div>`;
  return `<h2 class="sr">Machines</h2>${list.map(m => machineCard(m, troubles)).join("")}<p class="quiet">Per-process CPU is shown relative to a single core (so it can exceed 100%). Machine CPU is across all cores.</p>`;
}
